import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { FilterCfg } from "./filters/schema";

export interface DeviceInfo {
  id: string;
  name: string;
}

export interface Devices {
  inputs: DeviceInfo[];
  outputs: DeviceInfo[];
  default_input: string | null;
  default_output: string | null;
}

export interface Meter {
  in_peak: number;
  in_rms: number;
  out_peak: number;
  out_rms: number;
  /** Level after the chain, before mute and before the tune silencing. */
  proc_peak: number;
  proc_rms: number;
  buffered_ms: number;
  exclusive: boolean;
}

export interface NvidiaStatus {
  available: boolean;
  detail: string;
}

export interface NvidiaGpu {
  name: string;
  arch: "turing" | "ampere" | "ada" | "blackwell";
}

export interface NvidiaInstallProgress {
  stage: "download" | "verify" | "install";
  done: number;
  total: number;
}

export const QUADCAST_EFFECTS = [
  "off",
  "solid",
  "paint",
  "breathing",
  "rainbow",
  "wave",
  "aurora",
  "fire",
  "lava",
  "plasma",
  "twinkle",
  "rain",
  "spiral",
  "comet",
  "voice",
] as const;
export type QuadcastEffect = (typeof QUADCAST_EFFECTS)[number];

export interface QuadcastConfig {
  effect: QuadcastEffect;
  /** "#rrggbb"; `upper` is the top zone colour and `lower` the bottom zone colour (names kept for saved configs).
   *  They are also colour A and colour B of the effects with two colours. */
  upper: string;
  lower: string;
  /** UI only: keep the bottom colour equal to the top one. */
  link: boolean;
  /** 0..100 */
  brightness: number;
  /** 0..100, for the animated effects */
  speed: number;
  /** Show solid red while Better Mic's mute is on. */
  muteIndicator: boolean;
  /** Let the voice level drive the animated effects. */
  voice: boolean;
  /** The Paint effect: 108 "#rrggbb", indexed by LED index (see quadcastGrid.ts). */
  paint: string[];
  /** UI only: the user has edited or filled the paint (even to all black), so picking Paint never seeds it again. */
  paintTouched: boolean;
}

export interface QuadcastStatus {
  connected: boolean;
  /** Frames are being sent and acknowledged. */
  controlling: boolean;
  error: string | null;
}

export const api = {
  listDevices: () => invoke<Devices>("list_devices"),
  installVbCable: () => invoke<void>("install_vbcable"),
  nvidiaStatus: () => invoke<NvidiaStatus>("nvidia_status"),
  nvidiaGpu: () => invoke<NvidiaGpu | null>("nvidia_gpu"),
  installNvidiaSdk: (arch: NvidiaGpu["arch"]) => invoke<void>("install_nvidia_sdk", { arch }),
  onNvidiaInstall: (cb: (p: NvidiaInstallProgress) => void) =>
    listen<NvidiaInstallProgress>("nvidia-install", (e) => cb(e.payload)),
  start: (input: string | null, output: string | null, chain: FilterCfg[]) =>
    invoke<void>("start_engine", { input, output, chain }),
  stop: () => invoke<void>("stop_engine"),
  setChain: (chain: FilterCfg[]) => invoke<void>("set_chain", { chain }),
  getAutostart: () => invoke<boolean>("get_autostart"),
  setAutostart: (on: boolean) => invoke<void>("set_autostart", { on }),
  launchedAtStartup: () => invoke<boolean>("launched_at_startup"),
  setCloseToTray: (on: boolean) => invoke<void>("set_close_to_tray", { on }),
  setPreview: (on: boolean) => invoke<void>("set_preview", { on }),
  setMute: (mute: boolean) => invoke<void>("set_mute", { mute }),
  /** While on, the virtual cable stays silent and the meters and preview see the processed signal (Auto-tune wizard). */
  setTune: (on: boolean) => invoke<void>("set_tune", { on }),
  quadcastStatus: () => invoke<QuadcastStatus>("quadcast_status"),
  quadcastSetConfig: (config: QuadcastConfig) => invoke<void>("quadcast_set_config", { config }),
  onQuadcastStatus: (cb: (s: QuadcastStatus) => void) => listen<QuadcastStatus>("quadcast-status", (e) => cb(e.payload)),
  /** While on, the backend emits `quadcast-frame` about ten times a second. */
  quadcastPreview: (on: boolean) => invoke<void>("quadcast_preview", { on }),
  /** The colours the LEDs show right now: 108 [r, g, b], by LED index, mute override included. */
  onQuadcastFrame: (cb: (leds: number[][]) => void) => listen<number[][]>("quadcast-frame", (e) => cb(e.payload)),
  listPresets: () => invoke<string[]>("list_presets"),
  savePreset: (name: string, chain: FilterCfg[]) => invoke<void>("save_preset", { name, chain }),
  loadPreset: (name: string) => invoke<FilterCfg[]>("load_preset", { name }),
  deletePreset: (name: string) => invoke<void>("delete_preset", { name }),
  onMeter: (cb: (m: Meter) => void) => listen<Meter>("meter", (e) => cb(e.payload)),
  onError: (cb: (msg: string) => void) => listen<string>("engine-error", (e) => cb(e.payload)),
  onPreviewError: (cb: (msg: string) => void) => listen<string>("preview-error", (e) => cb(e.payload)),
};
