// Pure logic for the Auto-tune wizard: turns what the user's mic did in each phase into a filter chain.
// No React or Tauri imports, so it can be run with plain node.
//
// All levels are dBFS PEAK values read from the engine's meter ticks (the dynamics filters use a peak detector).
// "out" levels are measured after denoise + EQ and before gain, so they say what the gain/expander/compressor see.

import { FILTERS, defaultParams, isSelect, makeFilter, type FilterCfg, type FilterKind, type ParamValue } from "../filters/schema";

export type DenoiseMethod = "rnnoise" | "nvidia";
export type ToneId = "balanced" | "warm" | "crisp" | "broadcast";
export type PhaseId = "silence" | "normal" | "quiet" | "loud" | "noise";

/** One meter tick: raw mic peak (before the chain) and peak after the measurement chain (`proc_peak`, before mute), both in dBFS. */
export interface Sample {
  t: number;
  inPeak: number;
  outPeak: number;
}

/** What the five phases measured. */
export interface Measurements {
  /** Noise floor: 90th percentile while silent. */
  N: number;
  /** Normal speech: median voiced peak. */
  S: number;
  /** Quiet speech: median voiced peak. */
  Q: number;
  /** Loud speech or shouting: 95th percentile. */
  L: number;
  /** Background noise such as typing: 90th percentile. */
  K: number;
}

export interface PhaseSpec {
  id: PhaseId;
  key: keyof Measurements;
  title: string;
  seconds: number;
  instruction: string;
  /** Text to read aloud, for the speech phases. */
  read?: string;
}

export const COUNTDOWN_SECONDS = 3;

export const PHASES: PhaseSpec[] = [
  { id: "silence", key: "N", title: "Silence", seconds: 5, instruction: "Stay quiet. Don't talk or move." },
  {
    id: "normal",
    key: "S",
    title: "Normal voice",
    seconds: 8,
    instruction: "Read this aloud at your normal streaming volume.",
    read: "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs.",
  },
  {
    id: "quiet",
    key: "Q",
    title: "Quiet voice",
    seconds: 6,
    instruction: "Read this aloud as quietly as you'd ever talk on stream.",
    read: "How vexingly quick daft zebras jump.",
  },
  {
    id: "loud",
    key: "L",
    title: "Loud voice",
    seconds: 5,
    instruction: "Shout, like you just won a match. Don't hold back.",
    read: "YES! LET'S GOOO!",
  },
  { id: "noise", key: "K", title: "Background noise", seconds: 5, instruction: "Type on your keyboard or tap your desk. Don't talk." },
];

export const FLOOR_DB = -120;
/** Ticks needed before a phase counts as having heard anything (the engine sends about 30 per second). */
export const MIN_TICKS = 10;
/** Voiced = this far above the noise floor. */
const NORMAL_MARGIN_DB = 10;
const QUIET_MARGIN_DB = 6;
/** Absolute floors for the voiced threshold: a denoised noise floor near -100 dB must not make word gaps count as voiced. */
const NORMAL_VOICED_FLOOR_DB = -60;
const QUIET_VOICED_FLOOR_DB = -65;

/** Peak level above which a tick counts as voiced in the normal-voice phase. */
export const normalThreshold = (noise: number): number => Math.max(noise + NORMAL_MARGIN_DB, NORMAL_VOICED_FLOOR_DB);
/** Peak level above which a tick counts as voiced in the quiet-voice phase. */
export const quietThreshold = (noise: number): number => Math.max(noise + QUIET_MARGIN_DB, QUIET_VOICED_FLOOR_DB);
/** Share of ticks that must be voiced. */
const MIN_VOICED = 0.25;
/** A median raw mic peak below this means the mic is set too low. */
const TOO_QUIET_IN_DB = -40;
/** A raw mic peak at or above this is clipping. */
const CLIP_DB = -0.5;

// ---------- statistics ----------

const finite = (values: number[]): number[] => values.filter(Number.isFinite);

/** Nearest-rank percentile (p in 0..100). An empty list gives FLOOR_DB, never NaN. */
export const percentile = (values: number[], p: number): number => {
  const v = finite(values).sort((a, b) => a - b);
  if (v.length === 0) return FLOOR_DB;
  const rank = Math.ceil((Math.min(100, Math.max(0, p)) / 100) * v.length);
  return v[Math.min(v.length - 1, Math.max(0, rank - 1))];
};

/** Median. An empty list gives FLOOR_DB, never NaN. */
export const median = (values: number[]): number => {
  const v = finite(values).sort((a, b) => a - b);
  if (v.length === 0) return FLOOR_DB;
  const mid = v.length >> 1;
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
};

/** The ticks whose peak after the measurement chain is above `threshold`. */
export const voiced = (samples: Sample[], threshold: number): Sample[] => samples.filter((s) => s.outPeak > threshold);

// ---------- per-phase evaluation ----------

export type Status = "ok" | "warn" | "fail";

export interface PhaseResult {
  /** The measured level in dB, or null when the phase failed. */
  value: number | null;
  /** ok: carry on. warn: carry on or redo. fail: redo only. */
  status: Status;
  message: string;
}

export const fmtDb = (n: number, digits = 0): string => `${n < 0 ? "−" : ""}${Math.abs(n).toFixed(digits)} dB`;

const NO_AUDIO = "No audio is reaching Better Mic. Check the microphone and try again.";

/** Judges one phase's samples. `prior` holds what earlier phases measured (the noise floor and normal level). */
export function evaluate(id: PhaseId, samples: Sample[], prior: { N?: number | null; S?: number | null }): PhaseResult {
  if (samples.length < MIN_TICKS) return { value: null, status: "fail", message: NO_AUDIO };
  const outs = samples.map((s) => s.outPeak);
  const noise = prior.N ?? FLOOR_DB;

  switch (id) {
    case "silence": {
      const N = percentile(outs, 90);
      return { value: N, status: "ok", message: `Noise floor: ${fmtDb(N)}.` };
    }
    case "normal": {
      const v = voiced(samples, normalThreshold(noise));
      if (v.length / samples.length < MIN_VOICED) {
        return { value: null, status: "fail", message: "We couldn't hear you. Speak a bit louder or closer to the mic, then redo." };
      }
      const S = median(v.map((s) => s.outPeak));
      if (median(v.map((s) => s.inPeak)) < TOO_QUIET_IN_DB) {
        return {
          value: S,
          status: "warn",
          message: "Your mic is very quiet. Raise the Windows input volume or the mic's gain knob, then redo.",
        };
      }
      return { value: S, status: "ok", message: `Normal voice: ${fmtDb(S)}.` };
    }
    case "quiet": {
      const v = voiced(samples, quietThreshold(noise));
      if (v.length / samples.length < MIN_VOICED) {
        return { value: null, status: "fail", message: "We couldn't hear you. Speak closer to the mic, then redo." };
      }
      const Q = median(v.map((s) => s.outPeak));
      if (prior.S != null && Q >= prior.S) {
        return { value: Q, status: "warn", message: "That wasn't quieter than your normal voice. Talk more softly and redo, or continue." };
      }
      return { value: Q, status: "ok", message: `Quiet voice: ${fmtDb(Q)}.` };
    }
    case "loud": {
      const L = percentile(outs, 95);
      if (samples.some((s) => s.inPeak >= CLIP_DB)) {
        return {
          value: L,
          status: "warn",
          message: "Your mic is clipping. Lower the gain knob or the Windows input volume, then redo.",
        };
      }
      return { value: L, status: "ok", message: `Loud voice: ${fmtDb(L)}.` };
    }
    case "noise": {
      const K = percentile(outs, 90);
      return { value: K, status: "ok", message: `Background noise: ${fmtDb(K)}.` };
    }
  }
}

/** Gathers the finished phases into Measurements, or null while one is missing. */
export function measurementsFrom(results: Partial<Record<PhaseId, PhaseResult>>): Measurements | null {
  const out: Partial<Measurements> = {};
  for (const p of PHASES) {
    const v = results[p.id]?.value;
    if (v == null) return null;
    out[p.key] = v;
  }
  return out as Measurements;
}

// ---------- chain building ----------

export interface Tone {
  label: string;
  hint: string;
  low: number;
  mid: number;
  high: number;
}

export const TONE_IDS: ToneId[] = ["balanced", "warm", "crisp", "broadcast"];

export const TONES: Record<ToneId, Tone> = {
  balanced: { label: "Balanced", hint: "The OBS starting point: a little bass, less mid.", low: 1, mid: -3, high: 0 },
  warm: { label: "Warm", hint: "More bass and softer highs.", low: 3, mid: -3, high: -2 },
  crisp: { label: "Crisp", hint: "A clearer, brighter voice.", low: 0, mid: -3, high: 3 },
  broadcast: { label: "Broadcast", hint: "Deeper, radio-style voice.", low: 2, mid: -6, high: 1 },
};

const clamp = (x: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, x));

/** Snaps a value to the schema step and range, so a generated chain can never fall outside the sliders. */
const fit = (kind: FilterKind, key: string, value: number): number => {
  const def = FILTERS[kind].params.find((p) => p.key === key);
  if (!def || isSelect(def)) return value;
  if (!Number.isFinite(value)) return def.def;
  return clamp(+(Math.round(value / def.step) * def.step).toFixed(3), def.min, def.max);
};

/** Filter ids by kind. One map per wizard run keeps every chain it builds on the same ids, so the engine keeps its filter state. */
export type IdMap = Partial<Record<FilterKind, string>>;

const idFor = (kind: FilterKind, ids: IdMap): string => (ids[kind] ??= makeFilter(kind).id);

const make = (kind: FilterKind, params: Record<string, ParamValue>, ids: IdMap): FilterCfg => {
  const f = makeFilter(kind);
  f.id = idFor(kind, ids);
  const merged: Record<string, ParamValue> = { ...defaultParams(kind), ...params };
  for (const [key, v] of Object.entries(params)) if (typeof v === "number") merged[key] = fit(kind, key, v);
  return { ...f, params: merged };
};

/** The method the wizard measures with: the user's own denoise filter, else NVIDIA when available, else RNNoise. */
export function pickDenoiseMethod(chain: FilterCfg[], nvidiaAvailable: boolean): DenoiseMethod {
  const own = chain.find((f) => f.kind === "denoise")?.params.method;
  if (own === "nvidia") return nvidiaAvailable ? "nvidia" : "rnnoise";
  if (own === "rnnoise") return "rnnoise";
  return nvidiaAvailable ? "nvidia" : "rnnoise";
}

/**
 * The id map for one wizard run. The denoise id is the user's own when they already run the same method, so starting
 * the wizard and restoring afterwards don't reload the model.
 */
export function newIds(method: DenoiseMethod, userChain: FilterCfg[]): IdMap {
  const ids: IdMap = {};
  const own = userChain.find((f) => f.kind === "denoise" && f.params.method === method);
  if (own) ids.denoise = own.id;
  // Reusing the user's de-hum id keeps the mains frequency it already auto-detected.
  const dehum = userChain.find((f) => f.kind === "dehum");
  if (dehum) ids.dehum = dehum.id;
  idFor("dehum", ids);
  idFor("denoise", ids);
  idFor("eq3", ids);
  return ids;
}

/** De-hum step: the user's own settings and on/off state when they have the filter (e.g. a fixed 50/60 Hz), else auto-detect, on. */
const dehumStep = (userChain: FilterCfg[], ids: IdMap): FilterCfg => {
  const own = userChain.find((f) => f.kind === "dehum");
  return { ...make("dehum", own?.params ?? defaultParams("dehum"), ids), enabled: own?.enabled ?? true };
};

/**
 * What runs while the phases are recorded: de-hum, denoise and the Balanced EQ, nothing that depends on the levels.
 * The silence phase also gives de-hum's auto-detect the quiet seconds it needs to pick 50 or 60 Hz.
 */
export const measurementChain = (method: DenoiseMethod, ids: IdMap, userChain: FilterCfg[] = []): FilterCfg[] => [
  dehumStep(userChain, ids),
  make("denoise", { method, intensity: 1 }, ids),
  make("eq3", { low: TONES.balanced.low, mid: TONES.balanced.mid, high: TONES.balanced.high }, ids),
];

/** The user's own filter of `kind` as a tuned-chain step: same params and on/off state, id from the run's map. */
const carried = (kind: "polarity" | "delay", userChain: FilterCfg[], ids: IdMap): FilterCfg[] => {
  const own = userChain.find((f) => f.kind === kind);
  return own ? [{ ...make(kind, own.params, ids), enabled: own.enabled }] : [];
};

/**
 * Builds the full chain: [polarity], dehum, denoise, gain, eq3, expander, compressor, limiter, [delay]. Polarity, delay and
 * the de-hum settings and on/off state are copied from `userChain` when it has them; every other user filter is dropped. Pass the same `ids` for every call of a
 * run: missing ids are added to it, so repeated calls give identical ids.
 */
export function computeChain(
  m: Measurements,
  tone: ToneId,
  method: DenoiseMethod,
  ids: IdMap = {},
  userChain: FilterCfg[] = [],
): FilterCfg[] {
  const t = TONES[tone];

  // Gain brings normal speech to about -15 dB.
  const gain = fit("gain", "gain", clamp(-15 - m.S, -10, 30));
  const Q = m.Q + gain;
  const L = m.L + gain;
  const N = m.N + gain;
  const K = m.K + gain;

  // Expander closes just above the louder of the two noises, but stays under quiet speech.
  const expThr = fit("expander", "threshold", clamp(Math.max(N, K) + 3, -60, Q - 6));

  // Makeup lifts quiet speech to the top of the yellow; the threshold puts the shout at -3 dB after makeup.
  const makeup = fit("compressor", "output_gain", clamp(-10 - Q, 0, 24));
  let compThr = clamp(1.5 * (-3 - makeup - L / 3), -60, 0);
  if (compThr >= L) compThr = clamp(L, -60, 0);

  return [
    ...carried("polarity", userChain, ids),
    dehumStep(userChain, ids),
    make("denoise", { method, intensity: 1 }, ids),
    make("gain", { gain }, ids),
    make("eq3", { low: t.low, mid: t.mid, high: t.high }, ids),
    make("expander", { ratio: 3, threshold: expThr, attack_time: 1, release_time: 100, output_gain: 0 }, ids),
    make("compressor", { ratio: 3, threshold: compThr, attack_time: 1, release_time: 100, output_gain: makeup }, ids),
    make("limiter", { threshold: -1, release_time: 60 }, ids),
    ...carried("delay", userChain, ids),
  ];
}

// ---------- display ----------

const signed = (n: number, digits = 0): string => (n === 0 ? "0" : `${n < 0 ? "−" : "+"}${Math.abs(n).toFixed(digits)}`);

/** One readable line per filter of a computed chain, for the result screen. */
export function describeChain(chain: FilterCfg[]): { label: string; value: string }[] {
  return chain.map((f) => {
    const p = f.params as Record<string, number | string>;
    const n = (k: string) => Number(p[k]);
    const label = FILTERS[f.kind].label;
    switch (f.kind) {
      case "dehum":
        return { label, value: `${p.frequency === "auto" ? "Auto 50/60" : `${p.frequency}`} Hz · ${n("harmonics")} harmonics` };
      case "denoise":
        return { label, value: p.method === "nvidia" ? "NVIDIA" : "RNNoise" };
      case "gain":
        return { label, value: `${signed(n("gain"), 1)} dB` };
      case "eq3":
        return { label, value: `Low ${signed(n("low"))} · Mid ${signed(n("mid"))} · High ${signed(n("high"))}` };
      case "expander":
        return { label, value: `${fmtDb(n("threshold"), 1)} · ${n("ratio")}:1` };
      case "compressor":
        return { label, value: `${fmtDb(n("threshold"), 1)} · ${n("ratio")}:1 · ${signed(n("output_gain"), 1)} dB makeup` };
      case "limiter":
        return { label, value: fmtDb(n("threshold"), 1) };
      default:
        return { label, value: "" };
    }
  });
}
