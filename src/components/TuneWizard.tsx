import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api } from "../api";
import { PRESET_NAME } from "../filters/chain";
import type { FilterCfg } from "../filters/schema";
import { useStore } from "../store";
import {
  COUNTDOWN_SECONDS,
  FLOOR_DB,
  PHASES,
  TONES,
  TONE_IDS,
  computeChain,
  describeChain,
  evaluate,
  fmtDb,
  measurementChain,
  measurementsFrom,
  newIds,
  pickDenoiseMethod,
  type DenoiseMethod,
  type IdMap,
  type Measurements,
  type PhaseId,
  type PhaseResult,
  type Sample,
  type ToneId,
} from "../wizard/tune";
import { Icon } from "./Icon";
import { pct } from "./Meters";

type Stage = "intro" | "capture" | "result";
type Sub = "countdown" | "recording" | "review";

/** What the wizard changed in the running app, so closing it can put everything back. */
interface Session {
  active: boolean;
  startedEngine: boolean;
  prevPreview: boolean;
  /** The tuned chain was saved: it is already live, so don't push the old chain back. */
  saved: boolean;
}

/**
 * The restore of the last wizard run, while it is still going. It lives outside the component because the modal is
 * unmounted the moment it closes: a new run must wait for it, or the old restore could stop the engine under the new run.
 */
let pendingRestore: Promise<void> | null = null;

export function TuneWizard() {
  const open = useStore((s) => s.tuneOpen);
  return open ? <TuneModal /> : null;
}

function Level() {
  const db = useStore((s) => s.meter?.proc_peak ?? FLOOR_DB);
  return (
    <div className="tune-level" aria-hidden>
      <div className="meter">
        <span>Level</span>
        <div className="track">
          <div className="lit" style={{ clipPath: `inset(0 ${100 - pct(db)}% 0 0)` }} />
        </div>
        <span className="db">{db > FLOOR_DB + 1 ? fmtDb(db) : "−∞"}</span>
      </div>
    </div>
  );
}

function TuneModal() {
  const closeTune = useStore((s) => s.closeTune);
  const running = useStore((s) => s.running);
  const preview = useStore((s) => s.preview);
  const presets = useStore((s) => s.presets);
  const engineError = useStore((s) => s.error);

  const [stage, setStage] = useState<Stage>("intro");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [phase, setPhase] = useState(0);
  const [attempt, setAttempt] = useState(0);
  const [sub, setSub] = useState<Sub>("countdown");
  const [count, setCount] = useState(COUNTDOWN_SECONDS);
  const [progress, setProgress] = useState(0);
  const [verdict, setVerdict] = useState<PhaseResult | null>(null);
  const [measured, setMeasured] = useState<Measurements | null>(null);
  const [method, setMethod] = useState<DenoiseMethod>("rnnoise");
  const [tone, setTone] = useState<ToneId>("balanced");
  const [listen, setListen] = useState(false);
  const [name, setName] = useState("Auto-tuned");

  const results = useRef<Partial<Record<PhaseId, PhaseResult>>>({});
  const session = useRef<Session>({ active: false, startedEngine: false, prevPreview: false, saved: false });
  /** One id per filter kind for the whole run, so the engine keeps its filter state across every chain the wizard sends. */
  const ids = useRef<IdMap>({});
  const measureChain = useRef<FilterCfg[]>([]);
  /** The user's chain when the run began: source of the delay and polarity filters carried into the tuned chain. */
  const userChain = useRef<FilterCfg[]>([]);
  /** The engine call in flight (Listen), so closing the wizard can wait for it before restoring. */
  const pendingOp = useRef<Promise<unknown> | null>(null);
  /** True once the modal is unmounted, so a `start` still waiting on the previous restore doesn't begin a session. */
  const gone = useRef(false);
  /** Set once the engine stopped after the run began; it never clears, so a restarted engine can't resume capture. */
  const [lost, setLost] = useState(false);

  /** Runs one engine operation with the buttons disabled; `restore` waits for it. */
  const exclusive = async (fn: () => Promise<void>) => {
    setBusy(true);
    const p = fn();
    pendingOp.current = p;
    try {
      await p;
    } finally {
      if (pendingOp.current === p) pendingOp.current = null;
      setBusy(false);
    }
  };

  /** Moves an error the store reported (hidden behind the backdrop) into the modal. */
  const surfaceStoreError = (fallback: string) => {
    const st = useStore.getState();
    setError(st.error ?? fallback);
    st.dismissError();
  };

  /**
   * Puts the chain, monitoring, engine and the virtual cable back as they were before the wizard. Every step has its own
   * try so one failure doesn't skip the rest. Safe to call more than once: later calls wait for the first.
   */
  const restore = useCallback((): Promise<void> => {
    const s = session.current;
    if (!s.active) return pendingRestore ?? Promise.resolve();
    s.active = false;
    const report = (e: unknown) => useStore.setState({ error: String(e) });
    const st = () => useStore.getState();
    const run = (async () => {
      await pendingOp.current?.catch(() => {});
      try {
        if (st().running && !s.saved) await api.setChain(st().chain);
      } catch (e) {
        report(e);
      }
      try {
        if (st().running && st().preview !== s.prevPreview) {
          await st().togglePreview();
          if (st().preview !== s.prevPreview) throw new Error(st().error ?? "Couldn't restore the preview.");
        }
      } catch (e) {
        report(e);
      }
      try {
        if (s.startedEngine && st().running) await st().toggleRun();
      } catch (e) {
        report(e);
      }
      try {
        await api.setTune(false);
      } catch (e) {
        report(e);
      }
    })();
    const tracked = run.finally(() => {
      if (pendingRestore === tracked) pendingRestore = null;
    });
    pendingRestore = tracked;
    return tracked;
  }, []);

  // However the wizard closes (Cancel, Esc, Save), undo what it did.
  useEffect(() => {
    gone.current = false;
    return () => {
      gone.current = true;
      void restore();
    };
  }, [restore]);

  // Opening the wizard right after closing it: wait for the previous restore.
  useEffect(() => {
    if (!pendingRestore) return;
    let gone = false;
    setBusy(true);
    pendingRestore.finally(() => !gone && setBusy(false));
    return () => {
      gone = true;
    };
  }, []);

  // A close request (the X, Alt+F4, close-to-tray) must restore before the window hides or exits. A JS listener makes
  // Tauri hold the window open until it has run, so the handler always cancels that and then does the one thing itself:
  // hide with close-to-tray (the Rust handler in main.rs hid it already; hiding again is a no-op), else destroy.
  useEffect(() => {
    let off: (() => void) | null = null;
    let unlistened = false;
    getCurrentWindow()
      .onCloseRequested(async (e) => {
        e.preventDefault();
        useStore.getState().closeTune();
        await restore();
        const win = getCurrentWindow();
        if (useStore.getState().closeToTray) await win.hide();
        else await win.destroy();
      })
      .then((f) => (unlistened ? f() : (off = f)))
      .catch(() => {});
    return () => {
      unlistened = true;
      off?.();
    };
  }, [restore]);

  // The engine stopping mid-run (device unplugged, error) ends the wizard for good, even if it is restarted.
  useEffect(() => {
    if (stage !== "intro" && !running) {
      session.current.startedEngine = false; // it isn't ours to stop any more
      setLost(true);
    }
  }, [stage, running]);

  useEffect(() => {
    const esc = (e: KeyboardEvent) => e.key === "Escape" && !busy && closeTune();
    document.addEventListener("keydown", esc);
    return () => document.removeEventListener("keydown", esc);
  }, [busy, closeTune]);

  // One capture: 3-2-1, then collect meter ticks for the phase's duration (by timestamp), then judge them.
  useEffect(() => {
    if (stage !== "capture" || lost) return;
    const spec = PHASES[phase];
    const samples: Sample[] = [];
    const begin = performance.now();
    const recordMs = spec.seconds * 1000;
    let recordStart = 0;
    let unsubscribe: (() => void) | null = null;

    setSub("countdown");
    setCount(COUNTDOWN_SECONDS);
    setProgress(0);
    setVerdict(null);

    const stop = () => {
      clearInterval(timer);
      unsubscribe?.();
      unsubscribe = null;
    };

    const timer = setInterval(() => {
      const now = performance.now();
      if (!recordStart) {
        const left = COUNTDOWN_SECONDS * 1000 - (now - begin);
        if (left > 0) {
          setCount(Math.ceil(left / 1000));
          return;
        }
        recordStart = now;
        setSub("recording");
        unsubscribe = useStore.subscribe((s, prev) => {
          const m = s.meter;
          if (!m || m === prev.meter) return;
          const t = performance.now();
          if (t - recordStart <= recordMs) samples.push({ t, inPeak: m.in_peak, outPeak: m.proc_peak });
        });
        return;
      }
      const p = (now - recordStart) / recordMs;
      setProgress(Math.min(1, p));
      if (p < 1) return;
      stop();
      const r = results.current;
      const result = evaluate(spec.id, samples, { N: r.silence?.value, S: r.normal?.value });
      results.current = { ...r, [spec.id]: result };
      setVerdict(result);
      setSub("review");
    }, 50);

    return stop;
  }, [stage, phase, attempt, lost]);

  /**
   * Gets the engine ready for the first phase. Resolves true when the capture can begin. On false the caller runs `restore`
   * (never call it in here: a close request's restore waits for this very promise). After every await it gives up when the
   * session is no longer active (the wizard was closed meanwhile); whatever it already changed is then undone by that
   * close's `restore`, which reads the live store state.
   */
  const begin = async (): Promise<boolean> => {
    setError(null);
    await pendingRestore?.catch(() => {}); // a previous run may still be putting things back
    if (gone.current) return false; // closed while waiting: no session was ever started
    const st = useStore.getState();
    const s = session.current;
    Object.assign(s, { active: true, startedEngine: !st.running, prevPreview: st.preview, saved: false });
    try {
      // First thing, before the engine can carry anything: keep the virtual cable silent for the whole run, so the shout
      // and the typing never reach Discord or OBS. Mute and Preview are locked in the title bar meanwhile.
      await api.setTune(true);
      if (!s.active) return false;
      if (!st.running) {
        await st.toggleRun();
        if (!s.active) return false;
        if (!useStore.getState().running) {
          surfaceStoreError("Couldn't start the audio engine.");
          return false; // the caller's restore clears the cable silencing; the engine never started
        }
      }
      const now = useStore.getState();
      const m = pickDenoiseMethod(now.chain, !!now.nvidia?.available);
      setMethod(m);
      userChain.current = now.chain;
      ids.current = newIds(m, now.chain);
      measureChain.current = measurementChain(m, ids.current, now.chain);
      // Monitoring would feed the speakers back into the mic.
      if (now.preview) {
        await now.togglePreview();
        if (!s.active) return false;
        if (useStore.getState().preview) {
          surfaceStoreError("Couldn't turn the preview off.");
          return false;
        }
      }
      await api.setChain(measureChain.current);
      if (!s.active) return false;
      results.current = {};
      setPhase(0);
      setAttempt((a) => a + 1);
      setStage("capture");
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    }
  };

  /** Runs `begin` as the pending op, so a close request waits for it before restoring. */
  const start = async () => {
    setBusy(true);
    const p = begin();
    pendingOp.current = p;
    const ok = await p;
    if (pendingOp.current === p) pendingOp.current = null;
    if (!ok) await restore(); // no-op when a close request already restored
    setBusy(false);
  };

  const next = () => {
    if (phase < PHASES.length - 1) {
      setPhase(phase + 1);
      return;
    }
    const m = measurementsFrom(results.current);
    if (!m) return;
    setMeasured(m);
    setStage("result");
  };

  // Same ids for every tone, so switching tone only changes parameters: no filter is rebuilt in the engine.
  const candidate = useMemo(
    () => (measured ? computeChain(measured, tone, method, ids.current, userChain.current) : null),
    [measured, tone, method],
  );
  const listening = listen && preview;

  // Changing the tone while listening swaps the live chain.
  useEffect(() => {
    if (stage === "result" && listen && candidate && !lost) api.setChain(candidate).catch((e) => setError(String(e)));
  }, [stage, listen, candidate, lost]);

  const toggleListen = () => {
    if (!candidate || lost) return;
    return exclusive(async () => {
      setError(null);
      try {
        if (listening) {
          await useStore.getState().togglePreview();
          if (useStore.getState().preview) return surfaceStoreError("Couldn't stop the preview.");
          setListen(false);
          await api.setChain(measureChain.current);
        } else {
          await api.setChain(candidate);
          await useStore.getState().togglePreview();
          if (!useStore.getState().preview) return surfaceStoreError("Couldn't start the preview.");
          setListen(true);
        }
      } catch (e) {
        setError(String(e));
      }
    });
  };

  const trimmed = name.trim();
  const existing = presets.find((p) => p.toLowerCase() === trimmed.toLowerCase());
  const invalid = trimmed !== "" && !PRESET_NAME.test(trimmed);
  const hint = invalid
    ? "Use letters, numbers, spaces, - and _ only."
    : existing
      ? `“${existing}” already exists. Saving replaces it.`
      : "";

  const save = async (e: FormEvent) => {
    e.preventDefault();
    if (!candidate || !trimmed || invalid) return;
    setBusy(true);
    setError(null);
    const ok = await useStore.getState().applyTunedPreset(candidate, existing ?? trimmed);
    if (ok) {
      session.current.saved = true; // the tuned chain is live now: closing must not push the old one back
      closeTune();
      return;
    }
    // Nothing was changed (the chain is only replaced after a successful save), so the engine still runs the candidate.
    surfaceStoreError("Couldn't save the preset.");
    setBusy(false);
  };

  const spec = PHASES[phase];
  const step = `Step ${phase + 1} of ${PHASES.length}`;

  return (
    <div className="backdrop">
      <div className="modal tune" role="dialog" aria-modal="true" aria-labelledby="tune-title">
        <div className="tune-head">
          <div>
            <span className="label">{stage === "capture" ? step : "Auto-tune"}</span>
            <h2 id="tune-title">
              {lost
                ? "Audio stopped"
                : stage === "intro"
                  ? "Tune your mic"
                  : stage === "result"
                    ? "Your tuned chain"
                    : spec.title}
            </h2>
          </div>
          <button className="ghost icon" aria-label="Cancel auto-tune" title="Cancel" disabled={busy} onClick={closeTune}>
            <Icon name="close" />
          </button>
        </div>

        {lost && (
          <>
            <div className="modal-error">The audio engine stopped.{engineError ? ` ${engineError}` : ""}</div>
            <div className="modal-actions">
              <button className="primary" onClick={closeTune}>
                Close
              </button>
            </div>
          </>
        )}

        {!lost && stage === "intro" && (
          <>
            <p>
              You'll stay quiet, talk, whisper, shout and type. It takes about a minute. Better Mic builds a preset from your
              levels.
            </p>
            <ul>
              <li>Set the Windows input volume to about 70.</li>
              <li>If your mic has a gain knob, set it so normal speech lands in the yellow on the Levels meter.</li>
              <li>Speak into the mic the right way. Some mics want you at the side, not in front.</li>
              <li>Wear headphones so the mic doesn't hear your speakers.</li>
            </ul>
            <p>
              While tuning, nothing is sent to your virtual cable, so Discord and OBS won't hear you shout or type. Mute,
              Preview and Start/Stop are locked until you finish.
            </p>
            {error && <div className="modal-error">{error}</div>}
            <div className="modal-actions">
              <button disabled={busy} onClick={closeTune}>
                Cancel
              </button>
              <button className="primary" disabled={busy} onClick={start} autoFocus>
                {busy ? "Starting…" : "Start"}
              </button>
            </div>
          </>
        )}

        {!lost && stage === "capture" && (
          <>
            <p>{spec.instruction}</p>
            {spec.read && <blockquote className="tune-read">{spec.read}</blockquote>}
            <Level />
            <div className="progress-block">
              <div className="progress" aria-hidden>
                <div style={{ width: `${progress * 100}%` }} />
              </div>
            </div>
            <div className="tune-status" aria-live="polite">
              {sub === "countdown" && (
                <>
                  <span className="tune-count">{count}</span>
                  <small>Get ready…</small>
                </>
              )}
              {sub === "recording" && (
                <small className="live-text">Recording… {Math.max(0, Math.ceil(spec.seconds * (1 - progress)))} s left</small>
              )}
              {sub === "review" && verdict && (
                <div className={verdict.status === "ok" ? "tune-ok" : `modal-error${verdict.status === "warn" ? " warn" : ""}`}>
                  {verdict.message}
                </div>
              )}
            </div>
            <div className="modal-actions">
              <button onClick={closeTune}>Cancel</button>
              <button onClick={() => setAttempt((a) => a + 1)}>
                <Icon name="reset" /> Redo
              </button>
              {sub === "review" && verdict && verdict.status !== "fail" && (
                <button className="primary" onClick={next} autoFocus>
                  {phase < PHASES.length - 1 ? "Next" : "See result"}
                </button>
              )}
            </div>
          </>
        )}

        {!lost && stage === "result" && candidate && (
          <>
            <ul className="tune-values">
              {describeChain(candidate).map((r) => (
                <li key={r.label}>
                  <span>{r.label}</span>
                  <b>{r.value}</b>
                </li>
              ))}
            </ul>

            <span className="label">Tone</span>
            <div className="tune-tones" role="radiogroup" aria-label="Tone">
              {TONE_IDS.map((id) => (
                <button
                  key={id}
                  role="radio"
                  aria-checked={tone === id}
                  className={tone === id ? "toggled" : ""}
                  title={TONES[id].hint}
                  disabled={busy}
                  onClick={() => setTone(id)}
                >
                  {TONES[id].label}
                </button>
              ))}
            </div>
            <small className="tune-hint">{TONES[tone].hint}</small>

            <button
              className={`tune-listen${listening ? " toggled" : ""}`}
              disabled={busy}
              onClick={toggleListen}
              aria-pressed={listening}
            >
              {listening ? "Stop listening" : "Listen"}
            </button>

            <form onSubmit={save}>
              <label className="tune-name">
                <span className="label">Preset name</span>
                <input maxLength={40} value={name} onChange={(e) => setName(e.target.value)} aria-label="Preset name" />
              </label>
              {hint && <small className={`tune-hint${invalid ? " bad" : ""}`}>{hint}</small>}
              {error && <div className="modal-error">{error}</div>}
              <div className="modal-actions">
                <button type="button" disabled={busy} onClick={closeTune}>
                  Cancel
                </button>
                <button className="primary" type="submit" disabled={busy || !trimmed || invalid}>
                  {existing ? "Replace" : "Save"}
                </button>
              </div>
            </form>
          </>
        )}
      </div>
    </div>
  );
}
