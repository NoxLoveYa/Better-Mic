import { create } from "zustand";
import {
  api,
  QUADCAST_EFFECTS,
  type Devices,
  type Meter,
  type NvidiaGpu,
  type NvidiaInstallProgress,
  type NvidiaStatus,
  type QuadcastConfig,
  type QuadcastStatus,
} from "./api";
import { FILTERS, defaultChain, makeFilter, type FilterCfg, type FilterKind, type ParamValue } from "./filters/schema";
import { normalizeChain, signature } from "./filters/chain";
import { blankPaint, isHex } from "./quadcastGrid";

const STORAGE_KEY = "better-mic";

interface Saved {
  input: string | null;
  output: string | null;
  chain: FilterCfg[];
  closeToTray: boolean;
  /** Whether the "launch on startup" default has been applied once; after that the OS entry is the truth. */
  autostartDefaulted: boolean;
  /** Set once the NVIDIA install popup was closed, so it doesn't reappear on every launch. */
  nvidiaPromptDismissed: boolean;
  /** The preset the chain was last loaded from or saved as, and what it looked like then (see `signature`). */
  activePreset: string | null;
  presetBaseline: string | null;
  /** QuadCast 2 S lighting. Pushed to the backend at startup, so it applies even while the window is hidden. */
  quadcast: QuadcastConfig;
}

export type Tab = "filters" | "quadcast";

const defaultQuadcast = (): QuadcastConfig => ({
  effect: "off",
  upper: "#2ee6d6",
  lower: "#2ee6d6",
  link: true,
  brightness: 100,
  speed: 50,
  muteIndicator: true,
  voice: false,
  paint: blankPaint(),
  paintTouched: false,
});

/** Makes whatever was saved safe to use: unknown effects, malformed colours and out-of-range numbers fall back to the defaults. */
export function normalizeQuadcast(raw: unknown): QuadcastConfig {
  const d = defaultQuadcast();
  const r = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const colour = (v: unknown, fallback: string) => (typeof v === "string" && /^#[0-9a-f]{6}$/i.test(v) ? v : fallback);
  const percent = (v: unknown, fallback: number) => {
    // Number("") and Number("  ") are 0, which is a value, not a missing one.
    const n = typeof v === "number" || (typeof v === "string" && v.trim() !== "") ? Number(v) : NaN;
    return Number.isNaN(n) ? fallback : Math.round(Math.min(100, Math.max(0, n)));
  };
  const effect = QUADCAST_EFFECTS.find((e) => e === r.effect) ?? d.effect;
  const upper = colour(r.upper, d.upper);
  const link = r.link === undefined ? d.link : Boolean(r.link);
  // A paint list of the wrong length or with bad entries keeps what is good and repairs the rest with black.
  const saved = Array.isArray(r.paint) ? r.paint : [];
  const paint = d.paint.map((black, i) => (isHex(saved[i]) ? saved[i].toLowerCase() : black));
  return {
    effect,
    upper,
    lower: link ? upper : colour(r.lower, d.lower),
    link,
    brightness: percent(r.brightness, d.brightness),
    speed: percent(r.speed, d.speed),
    muteIndicator: r.muteIndicator === undefined ? d.muteIndicator : Boolean(r.muteIndicator),
    voice: r.voice === undefined ? d.voice : Boolean(r.voice),
    paint,
    // Configs saved before the flag existed count as touched when they hold any colour.
    paintTouched: r.paintTouched === undefined ? paint.some((c) => c !== d.paint[0]) : Boolean(r.paintTouched),
  };
}

/** What "Undo" restores after loading a preset or resetting. */
interface Snapshot {
  chain: FilterCfg[];
  activePreset: string | null;
  presetBaseline: string | null;
  /** A preset file that Undo must write back (set when a save replaced an existing preset). */
  restoreFile?: { name: string; chain: FilterCfg[] };
}

const loadSaved = (): Saved => {
  const fresh: Saved = {
    input: null,
    output: null,
    chain: defaultChain(),
    closeToTray: false,
    autostartDefaulted: false,
    nvidiaPromptDismissed: false,
    activePreset: null,
    presetBaseline: null,
    quadcast: defaultQuadcast(),
  };
  try {
    const s = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "");
    if (Array.isArray(s.chain)) return { ...fresh, ...s, quadcast: normalizeQuadcast(s.quadcast) };
  } catch {
    /* first run or corrupt data */
  }
  return fresh;
};

interface State extends Saved {
  autostart: boolean;
  devices: Devices | null;
  running: boolean;
  preview: boolean;
  muted: boolean;
  meter: Meter | null;
  error: string | null;
  notice: string | null;
  /** Bumped on every toast so repeating the same message restarts its timer. */
  noticeSeq: number;
  undo: Snapshot | null;
  collapsed: Record<string, boolean>;
  installingCable: boolean;
  presets: string[];
  nvidia: NvidiaStatus | null;
  gpu: NvidiaGpu | null;
  nvidiaPrompt: boolean;
  nvidiaInstall: NvidiaInstallProgress | null;
  nvidiaError: string | null;
  /** Whether the Auto-tune wizard is open. */
  tuneOpen: boolean;
  tab: Tab;
  quadcastStatus: QuadcastStatus;

  init: () => Promise<void>;
  setTab: (tab: Tab) => void;
  /** Changes the QuadCast lighting and applies it to the mic right away. `save: false` skips writing localStorage (mid-stroke paint updates). */
  setQuadcast: (patch: Partial<QuadcastConfig>, opts?: { save?: boolean }) => void;
  openTune: () => void;
  closeTune: () => void;
  installCable: () => Promise<void>;
  openNvidiaPrompt: () => void;
  closeNvidiaPrompt: () => void;
  installNvidia: () => Promise<void>;
  refreshDevices: () => Promise<void>;
  setInput: (id: string) => void;
  setOutput: (id: string) => void;
  toggleRun: () => Promise<void>;
  togglePreview: () => Promise<void>;
  toggleMute: () => void;
  setAutostart: (on: boolean) => Promise<void>;
  setCloseToTray: (on: boolean) => void;
  dismissError: () => void;
  dismissNotice: () => void;
  undoChain: () => Promise<void>;

  addFilter: (kind: FilterKind) => void;
  removeFilter: (id: string) => void;
  moveFilter: (from: number, to: number) => void;
  toggleFilter: (id: string) => void;
  setParam: (id: string, key: string, value: ParamValue) => void;
  toggleCollapsed: (id: string) => void;
  setAllCollapsed: (on: boolean) => void;

  refreshPresets: () => Promise<void>;
  /** Saves the current chain under `name` (replacing any preset with that name) and makes it the active preset. */
  savePreset: (name: string) => Promise<void>;
  saveActivePreset: () => Promise<void>;
  loadPreset: (name: string) => Promise<void>;
  deletePreset: (name: string) => Promise<void>;
  resetChain: () => void;
  /** Saves `chain` as preset `name`, then makes it the current chain. Resolves false (and changes nothing) if saving failed. Undo also restores a replaced preset file. */
  applyTunedPreset: (chain: FilterCfg[], name: string) => Promise<boolean>;
}

export const useStore = create<State>((set, get) => {
  const persist = () => {
    const { input, output, chain, closeToTray, autostartDefaulted, nvidiaPromptDismissed, activePreset, presetBaseline, quadcast } =
      get();
    localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        input,
        output,
        chain,
        closeToTray,
        autostartDefaulted,
        nvidiaPromptDismissed,
        activePreset,
        presetBaseline,
        quadcast,
      }),
    );
  };

  /** The QuadCast tab only exists while the mic is plugged in; if it goes away while open, fall back to Filters. */
  const onQuadcastStatus = (quadcastStatus: QuadcastStatus) =>
    set((s) => ({ quadcastStatus, tab: !quadcastStatus.connected && s.tab === "quadcast" ? "filters" : s.tab }));

  const setChain = (chain: FilterCfg[]) => {
    set({ chain });
    persist();
    // While the Auto-tune wizard runs it owns the engine's chain; it pushes the store chain itself when it closes.
    if (get().running && !get().tuneOpen) api.setChain(chain).catch((e) => set({ error: String(e) }));
  };

  const fail = (e: unknown) => set({ error: String(e) });

  /** Shows a toast, optionally with an Undo that restores `undo`. */
  const say = (notice: string, undo: Snapshot | null = null) => set((s) => ({ notice, undo, noticeSeq: s.noticeSeq + 1 }));

  const snapshot = (): Snapshot => {
    const { chain, activePreset, presetBaseline } = get();
    return { chain, activePreset, presetBaseline };
  };

  /** Swaps in a whole chain (preset load, reset, undo) and records which preset it came from. */
  const replaceChain = (chain: FilterCfg[], activePreset: string | null, presetBaseline: string | null) => {
    set({ activePreset, presetBaseline });
    setChain(chain);
  };

  return {
    ...loadSaved(),
    autostart: false,
    devices: null,
    running: false,
    preview: false,
    muted: false,
    meter: null,
    error: null,
    notice: null,
    noticeSeq: 0,
    undo: null,
    collapsed: {},
    installingCable: false,
    presets: [],
    nvidia: null,
    gpu: null,
    nvidiaPrompt: false,
    nvidiaInstall: null,
    nvidiaError: null,
    tuneOpen: false,
    tab: "filters",
    quadcastStatus: { connected: false, controlling: false, error: null },

    setTab: (tab) => set({ tab }),
    setQuadcast: (patch, opts) => {
      const prev = get().quadcast;
      const quadcast = { ...prev, ...patch };
      if (patch.paint !== undefined) quadcast.paintTouched = true;
      // Linked zones share one colour: whichever was just changed wins, and turning the link on copies the top one.
      if (quadcast.link && patch.lower !== undefined && patch.upper === undefined && patch.link === undefined) {
        quadcast.upper = quadcast.lower;
      } else if (quadcast.link) {
        quadcast.lower = quadcast.upper;
      }
      set({ quadcast });
      if (opts?.save !== false) persist();
      api.quadcastSetConfig(quadcast).catch(fail);
    },

    openTune: () => set({ tuneOpen: true }),
    closeTune: () => set({ tuneOpen: false }),

    openNvidiaPrompt: () => set({ nvidiaPrompt: true, nvidiaError: null }),
    closeNvidiaPrompt: () => {
      set({ nvidiaPrompt: false, nvidiaPromptDismissed: true });
      persist();
    },

    installNvidia: async () => {
      const { gpu } = get();
      if (!gpu) return;
      set({ nvidiaInstall: { stage: "download", done: 0, total: 0 }, nvidiaError: null });
      try {
        await api.installNvidiaSdk(gpu.arch);
        const nvidia = await api.nvidiaStatus();
        set({
          nvidia,
          nvidiaPrompt: !nvidia.available,
          nvidiaError: nvidia.available ? null : "The installer finished, but the SDK still isn't found. Restart Better Mic and check again.",
        });
        if (nvidia.available) say("NVIDIA noise removal installed. Pick it under Noise suppression → Method.");
      } catch (e) {
        set({ nvidiaError: String(e) });
      } finally {
        set({ nvidiaInstall: null });
      }
    },

    installCable: async () => {
      set({ installingCable: true, error: null, notice: null });
      try {
        await api.installVbCable();
        await get().refreshDevices();
        const found = get().devices?.outputs.some((d) => /CABLE Input/i.test(d.name));
        say(
          found
            ? "VB-Cable installed. In your apps, choose “CABLE Output” as the microphone."
            : "Installer finished. If CABLE doesn't show up, restart Windows and press Refresh.",
        );
      } catch (e) {
        fail(e);
      } finally {
        set({ installingCable: false });
      }
    },

    init: async () => {
      // A webview reload can leave the cable silenced by a wizard that never got to restore.
      await api.setTune(false).catch(() => {});
      // ...and the preview flag survives a reload too, though no tab is asking for it any more.
      api.quadcastPreview(false).catch(() => {});
      await api.onMeter((meter) => set({ meter }));
      await api.onError((error) => {
        api.stop().catch(() => {});
        set({ error, running: false, preview: false, meter: null });
      });
      await api.onPreviewError((error) => {
        api.setPreview(false).catch(() => {});
        set({ error, preview: false });
      });
      await api.onNvidiaInstall((p) => get().nvidiaInstall && set({ nvidiaInstall: p }));
      await api.onQuadcastStatus(onQuadcastStatus);
      // Hand the saved lighting to the backend before anything else, so the mic follows it from login on.
      await api.quadcastSetConfig(get().quadcast).catch(fail);
      await api.quadcastStatus().then(onQuadcastStatus).catch(fail);
      await Promise.all([
        get().refreshDevices(),
        get().refreshPresets(),
        api.nvidiaStatus().then((nvidia) => set({ nvidia })),
        api.nvidiaGpu().then((gpu) => set({ gpu })),
      ]).catch(fail);
      const { gpu, nvidia, nvidiaPromptDismissed } = get();
      if (gpu && nvidia && !nvidia.available && !nvidiaPromptDismissed) set({ nvidiaPrompt: true });

      // Work out which saved preset (if any) the restored chain still matches, so the toolbar shows the right name.
      const { presets } = get();
      if (get().activePreset && !presets.includes(get().activePreset!)) set({ activePreset: null, presetBaseline: null });
      if (!get().activePreset) {
        const sig = signature(get().chain);
        for (const name of presets) {
          const saved = await api.loadPreset(name).then(normalizeChain).catch(() => null);
          if (saved && signature(saved) === sig) {
            set({ activePreset: name, presetBaseline: sig });
            break;
          }
        }
      }
      persist();

      // Re-check when returning to the window, so installing the NVIDIA SDK doesn't need an app restart.
      window.addEventListener("focus", () => api.nvidiaStatus().then((nvidia) => set({ nvidia })).catch(() => {}));

      try {
        if (!get().autostartDefaulted) {
          await api.setAutostart(true);
          set({ autostartDefaulted: true });
          persist();
        }
        set({ autostart: await api.getAutostart() });
        await api.setCloseToTray(get().closeToTray);
      } catch (e) {
        fail(e);
      }

      if (await api.launchedAtStartup().catch(() => false)) {
        // Right after login the virtual cable may not be up yet, so keep trying for a while.
        for (let i = 0; i < 10 && !get().running; i++) {
          await get().refreshDevices().catch(() => {});
          await get().toggleRun();
          if (!get().running) await new Promise((r) => setTimeout(r, 3000));
        }
      }
    },

    refreshDevices: async () => {
      const devices = await api.listDevices();
      const { input, output } = get();
      const has = (list: Devices["inputs"], id: string | null) => id && list.some((d) => d.id === id);
      set({
        devices,
        input: has(devices.inputs, input) ? input : devices.default_input,
        output: has(devices.outputs, output)
          ? output
          : (devices.outputs.find((d) => /CABLE Input/i.test(d.name))?.id ?? devices.default_output),
      });
    },

    setInput: (input) => {
      set({ input });
      persist();
    },
    setOutput: (output) => {
      set({ output });
      persist();
    },

    toggleRun: async () => {
      const { running, input, output, chain } = get();
      try {
        if (running) {
          await api.stop();
          set({ running: false, preview: false, meter: null });
        } else {
          await api.start(input, output, chain);
          set({ running: true, error: null });
        }
      } catch (e) {
        fail(e);
      }
    },

    togglePreview: async () => {
      const preview = !get().preview;
      try {
        await api.setPreview(preview);
        set({ preview });
      } catch (e) {
        fail(e);
      }
    },

    toggleMute: () => {
      const muted = !get().muted;
      set({ muted });
      api.setMute(muted).catch(fail);
    },

    setAutostart: async (on) => {
      try {
        await api.setAutostart(on);
        set({ autostart: on });
      } catch (e) {
        fail(e);
      }
    },

    setCloseToTray: (closeToTray) => {
      set({ closeToTray });
      persist();
      api.setCloseToTray(closeToTray).catch(fail);
    },

    dismissError: () => set({ error: null, notice: null, undo: null }),
    dismissNotice: () => set({ notice: null, undo: null }),
    undoChain: async () => {
      const u = get().undo;
      if (!u) return;
      set({ undo: null }); // before the await, so a double click can't run it twice
      if (u.restoreFile) {
        // Put the replaced preset file back first; if that fails, change nothing so chain and file stay consistent.
        try {
          await api.savePreset(u.restoreFile.name, u.restoreFile.chain);
        } catch (e) {
          set({ undo: u });
          fail(e);
          return;
        }
      }
      replaceChain(u.chain, u.activePreset, u.presetBaseline);
      say("Undone");
      if (u.restoreFile) await get().refreshPresets().catch(fail);
    },

    addFilter: (kind) => {
      const prev = snapshot();
      setChain([...prev.chain, makeFilter(kind)]);
      say(`Added ${FILTERS[kind].label} as step ${prev.chain.length + 1}`, prev);
    },
    removeFilter: (id) => {
      const prev = snapshot();
      const gone = prev.chain.find((f) => f.id === id);
      setChain(prev.chain.filter((f) => f.id !== id));
      if (gone) say(`Removed ${FILTERS[gone.kind].label}`, prev);
    },
    moveFilter: (from, to) => {
      const chain = [...get().chain];
      chain.splice(to, 0, chain.splice(from, 1)[0]);
      setChain(chain);
    },
    toggleFilter: (id) => setChain(get().chain.map((f) => (f.id === id ? { ...f, enabled: !f.enabled } : f))),
    setParam: (id, key, value) =>
      setChain(get().chain.map((f) => (f.id === id ? { ...f, params: { ...f.params, [key]: value } } : f))),

    toggleCollapsed: (id) => set((s) => ({ collapsed: { ...s.collapsed, [id]: !s.collapsed[id] } })),
    setAllCollapsed: (on) => set((s) => ({ collapsed: Object.fromEntries(s.chain.map((f) => [f.id, on])) })),

    refreshPresets: async () => set({ presets: await api.listPresets() }),
    savePreset: async (name) => {
      const { chain } = get();
      try {
        await api.savePreset(name, chain);
        set({ activePreset: name, presetBaseline: signature(chain) });
        persist();
        await get().refreshPresets();
        say(`Saved “${name}”`);
      } catch (e) {
        fail(e);
      }
    },
    saveActivePreset: async () => {
      const name = get().activePreset;
      if (name) await get().savePreset(name);
    },
    loadPreset: async (name) => {
      try {
        const chain = normalizeChain(await api.loadPreset(name));
        const prev = snapshot();
        replaceChain(chain, name, signature(chain));
        say(`Loaded “${name}”`, signature(prev.chain) === signature(chain) ? null : prev);
      } catch (e) {
        fail(e);
      }
    },
    deletePreset: async (name) => {
      try {
        await api.deletePreset(name);
        if (get().activePreset === name) {
          set({ activePreset: null, presetBaseline: null });
          persist();
        }
        await get().refreshPresets();
        say(`Deleted “${name}”`);
      } catch (e) {
        fail(e);
      }
    },
    resetChain: () => {
      const prev = snapshot();
      replaceChain(defaultChain(), null, null);
      say("Reset to the default chain", prev);
    },
    applyTunedPreset: async (chain, name) => {
      const prev = snapshot();
      const lower = name.toLowerCase();
      const existing = get().presets.find((p) => p.toLowerCase() === lower);
      const undo: Snapshot = { ...prev };
      try {
        if (existing) {
          // Keep the file we are about to overwrite, so Undo can put it back.
          try {
            undo.restoreFile = { name: existing, chain: await api.loadPreset(existing) };
          } catch {
            // Unreadable old file: Undo can't restore it, so don't let the snapshot claim it is still the active preset.
            if (prev.activePreset?.toLowerCase() === lower) Object.assign(undo, { activePreset: null, presetBaseline: null });
          }
        }
        await api.savePreset(name, chain);
      } catch (e) {
        fail(e);
        return false;
      }
      replaceChain(chain, name, signature(chain));
      // The wizard is still open here, so replaceChain didn't push: send the saved chain to the engine ourselves.
      if (get().running) await api.setChain(chain).catch(fail);
      await get().refreshPresets().catch(fail);
      say(`Saved “${name}”`, undo);
      return true;
    },
  };
});
