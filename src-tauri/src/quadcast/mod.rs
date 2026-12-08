//! HyperX QuadCast 2 S lighting. A dedicated thread owns the HID handle, renders the current effect and keeps
//! sending frames (the mic falls back to its own rainbow as soon as they stop). Nothing is ever written to the mic's
//! flash; letting go of the device is what brings its own lighting back.

mod effects;
mod proto;

use hidapi::HidApi;
use proto::FrameError;
use serde::{Deserialize, Deserializer, Serialize};
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// Status line text when frames keep going unacknowledged, or another app's ACKs keep showing up.
pub const CONTENDED: &str = "Another app (e.g. NGENUITY) is controlling the LEDs";
/// How often to look for the mic while the effect is Off or the mic is absent.
const RESCAN: Duration = Duration::from_secs(5);
/// A freshly plugged-in mic is given this long to finish enumerating before it is opened.
const SETTLE: Duration = Duration::from_millis(300);
/// Waits after a failed or contended attempt: each failure moves one step down, a stretch of clean frames resets.
const BACKOFF: [Duration; 5] = [
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(40),
    Duration::from_secs(60),
];
/// Consecutive frames without stray ACKs before the backoff starts over.
const CLEAN_FRAMES: u32 = 10;
const MAX_FAILED_FRAMES: u32 = 10;
/// After a contention backoff the mic is only listened to this long before anything is written.
const LISTEN: Duration = Duration::from_millis(300);
/// How long to wait before retrying `HidApi::new`.
const HID_RETRY: Duration = Duration::from_secs(10);
/// The wait before the first reopen after a write error (an unplug or a device reset); later ones go through `BACKOFF`.
const REOPEN: Duration = Duration::from_millis(500);
/// Config changes that don't change the effect wake a thread that has no link at most this often.
const WAKE_EVERY: Duration = Duration::from_secs(1);

fn backoff(step: u32) -> Duration {
    BACKOFF[(step as usize).min(BACKOFF.len() - 1)]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    /// What a colour that can't be read falls back to (the frontend's default teal).
    const FALLBACK: Rgb = Rgb([0x2e, 0xe6, 0xd6]);

    /// "#rrggbb" (the # is optional). Only hex digits: `u8::from_str_radix` alone would take "+f".
    fn parse(s: &str) -> Option<Rgb> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Rgb([byte(0)?, byte(2)?, byte(4)?]))
    }
}

impl Default for Rgb {
    fn default() -> Self {
        Self::FALLBACK
    }
}

impl<'de> Deserialize<'de> for Rgb {
    /// Colours arrive as "#rrggbb" from the colour inputs. A bad one falls back to the default colour instead of
    /// rejecting the whole config.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(Rgb::parse(&s).unwrap_or_else(|| {
            eprintln!("QuadCast 2 S: bad colour {s:?}, using the default");
            Rgb::FALLBACK
        }))
    }
}

/// A 0..=100 setting. Out of range values clamp and NaN falls back to the middle, instead of rejecting the config.
fn percent<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let v = f64::deserialize(d)?;
    Ok(if v.is_nan() { 50 } else { v.round().clamp(0.0, 100.0) as u8 })
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(from = "String")]
pub enum Effect {
    /// Stop sending frames: the mic shows its own lighting.
    #[default]
    Off,
    Solid,
    Breathing,
    Rainbow,
    Wave,
    Voice,
}

impl From<String> for Effect {
    /// An unknown effect means Off (hands off the mic) rather than a rejected config.
    fn from(s: String) -> Self {
        match s.as_str() {
            "solid" => Self::Solid,
            "breathing" => Self::Breathing,
            "rainbow" => Self::Rainbow,
            "wave" => Self::Wave,
            "voice" => Self::Voice,
            _ => Self::Off,
        }
    }
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub effect: Effect,
    /// The top zone colour (the field name is kept for saved configs).
    pub upper: Rgb,
    /// The bottom zone colour.
    pub lower: Rgb,
    /// 0..=100
    #[serde(deserialize_with = "percent")]
    pub brightness: u8,
    /// 0..=100, for the animated effects
    #[serde(deserialize_with = "percent")]
    pub speed: u8,
    /// While Better Mic's mute is on, show solid red instead of the effect.
    pub mute_indicator: bool,
}

#[derive(Serialize, Clone, PartialEq, Debug, Default)]
pub struct Status {
    pub connected: bool,
    /// Frames are being sent and acknowledged.
    pub controlling: bool,
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    config: Mutex<Config>,
    status: Mutex<Status>,
    quit: AtomicBool,
    /// The thread holds an open handle and is sending frames (false while off, absent or backing off).
    link_up: AtomicBool,
}

#[derive(Default)]
pub struct Controller {
    shared: Arc<Shared>,
    thread: Mutex<Option<(Thread, JoinHandle<()>)>>,
    /// When a config change last woke a thread without a link.
    last_wake: Mutex<Option<Instant>>,
}

impl Controller {
    /// `mute`, `tune` and `level` are the audio engine's: mute state, whether Auto-tune runs (the engine ignores
    /// mute then, so the mute light must too), and the largest linear peak since the last read (f32 bits, see
    /// `engine::run`).
    pub fn start(&self, app: AppHandle, mute: Arc<AtomicBool>, tune: Arc<AtomicBool>, level: Arc<AtomicU32>) {
        let mut slot = self.thread.lock().unwrap();
        if slot.is_some() {
            return;
        }
        let shared = self.shared.clone();
        let join = thread::Builder::new()
            .name("quadcast-leds".into())
            .spawn(move || run(app, shared, mute, tune, level))
            .expect("spawn LED thread");
        *slot = Some((join.thread().clone(), join));
    }

    pub fn set_config(&self, config: Config) {
        let effect_changed = {
            let mut cur = self.shared.config.lock().unwrap();
            let changed = cur.effect != config.effect;
            *cur = config;
            changed
        };
        let wake = if self.shared.link_up.load(Ordering::Relaxed) || effect_changed {
            // Frames are flowing (render the change now), or a new effect deserves an immediate retry.
            true
        } else {
            // No link: every slider tick would otherwise cut a backoff short and reconnect.
            let mut last = self.last_wake.lock().unwrap();
            let due = last.map_or(true, |t| t.elapsed() >= WAKE_EVERY);
            if due {
                *last = Some(Instant::now());
            }
            due
        };
        if wake {
            if let Some((t, _)) = self.thread.lock().unwrap().as_ref() {
                t.unpark();
            }
        }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    /// Stops the thread and lets go of the mic, which then shows its own lighting again.
    pub fn shutdown(&self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        if let Some((t, join)) = self.thread.lock().unwrap().take() {
            t.unpark();
            let _ = join.join();
        }
    }
}

struct Reporter {
    app: AppHandle,
    shared: Arc<Shared>,
}

impl Reporter {
    fn set(&self, status: Status) {
        let mut cur = self.shared.status.lock().unwrap();
        if *cur != status {
            *cur = status.clone();
            drop(cur);
            let _ = self.app.emit("quadcast-status", status);
        }
    }
}

fn run(app: AppHandle, shared: Arc<Shared>, mute: Arc<AtomicBool>, tune: Arc<AtomicBool>, level: Arc<AtomicU32>) {
    let report = Reporter { app, shared: shared.clone() };
    let mut logged = false;
    let mut api = loop {
        if shared.quit.load(Ordering::Relaxed) {
            return;
        }
        match HidApi::new() {
            Ok(a) => break a,
            Err(e) => {
                if !logged {
                    eprintln!("QuadCast 2 S: USB HID unavailable: {e}, retrying every {} s", HID_RETRY.as_secs());
                    logged = true;
                }
                report.set(Status { error: Some(format!("USB HID unavailable: {e}")), ..Status::default() });
                thread::park_timeout(HID_RETRY);
            }
        }
    };
    let mut link: Option<proto::Link> = None;
    // The HID path that took frames last time: tried first on a reconnect.
    let mut last_path: Option<CString> = None;
    let mut failed = 0;
    let mut strays = proto::StrayTracker::default();
    // Failed attempts in a row: the step into `BACKOFF`. It starts over after `CLEAN_FRAMES` frames without strays.
    let mut attempts = 0u32;
    // The last backoff was for contention: the next connect listens before it writes.
    let mut after_contention = false;
    // Moving average of how long a frame takes to send, in ms; 0 until the first one.
    let mut avg_ms = 0.0f32;
    let mut seen = false;
    let mut smoothed = 0.0f32;
    let (begin, mut last) = (Instant::now(), Instant::now());

    while !shared.quit.load(Ordering::Relaxed) {
        let cfg = shared.config.lock().unwrap().clone();
        let frame_start = Instant::now();
        shared.link_up.store(link.is_some(), Ordering::Relaxed);

        if cfg.effect == Effect::Off {
            // Hands off: dropping the handle lets the mic show its own lighting. Only keep watching whether it's there.
            link = None;
            shared.link_up.store(false, Ordering::Relaxed);
            failed = 0;
            attempts = 0;
            avg_ms = 0.0;
            strays.reset();
            let _ = api.refresh_devices();
            let connected = proto::present(&api);
            log_presence(&api, &mut seen, connected);
            report.set(Status { connected, ..Status::default() });
            thread::park_timeout(RESCAN);
            continue;
        }

        let dt = last.elapsed().as_secs_f32().min(0.5);
        last = Instant::now();
        let peak = f32::from_bits(level.swap(0, Ordering::Relaxed));
        smoothed = effects::smooth(smoothed, effects::level_from_peak(peak), dt);
        // The engine ignores mute while Auto-tune runs (the cable is silent anyway), so the mic must not turn red then.
        let muted = mute.load(Ordering::Relaxed) && !tune.load(Ordering::Relaxed);
        let frame = effects::render(&cfg, begin.elapsed().as_secs_f64(), smoothed, muted);

        let Some(l) = link.as_mut() else {
            let _ = api.refresh_devices();
            let connected = proto::present(&api);
            let appeared = log_presence(&api, &mut seen, connected);
            if !connected {
                report.set(Status::default());
                thread::park_timeout(RESCAN);
                continue;
            }
            if appeared {
                // Just plugged in: let Windows finish enumerating it, so a replug doesn't flash the contention message.
                thread::sleep(SETTLE);
                let _ = api.refresh_devices();
            }
            let listen = if after_contention { LISTEN } else { Duration::ZERO };
            match proto::connect(&api, &frame, last_path.as_deref(), listen) {
                Ok(l) => {
                    eprintln!("QuadCast 2 S: driving LEDs through {} (report IDs declared: {})", l.desc, l.report_ids);
                    last_path = Some(l.path.clone());
                    link = Some(l);
                    after_contention = false;
                    failed = 0;
                    avg_ms = 0.0;
                    strays.reset();
                    // Controlling is reported after the first clean frame of the loop, not on connect.
                    report.set(Status { connected: true, ..Status::default() });
                }
                Err(proto::ConnectError::Contended) => {
                    let wait = backoff(attempts);
                    attempts += 1;
                    eprintln!("QuadCast 2 S: another app is still driving the LEDs, waiting {} s", wait.as_secs());
                    report.set(Status { connected: true, error: Some(CONTENDED.into()), ..Status::default() });
                    thread::park_timeout(wait);
                }
                Err(e) => {
                    let wait = backoff(attempts);
                    attempts += 1;
                    eprintln!("QuadCast 2 S: can't drive the LEDs: {e} (retrying in {} s)", wait.as_secs());
                    report.set(Status {
                        connected: true,
                        error: Some(format!("Can't control the LEDs. Another app may be using the mic. ({e})")),
                        ..Status::default()
                    });
                    thread::park_timeout(wait);
                }
            }
            continue;
        };

        let sent_at = Instant::now();
        let contended = match proto::send_frame(&mut l.dev, &frame, l.report_ids) {
            Ok(sent) => {
                let ms = sent_at.elapsed().as_secs_f32() * 1000.0;
                avg_ms = if avg_ms == 0.0 { ms } else { avg_ms * 0.9 + ms * 0.1 };
                failed = 0;
                // Someone else's ACKs in a good share of the recent frames: they drive the LEDs too.
                let contended = strays.frame(sent.stray);
                // A stray frame doesn't raise `attempts`; only a stretch without any strays resets it.
                if strays.clean_frames() >= CLEAN_FRAMES {
                    attempts = 0;
                }
                if !contended {
                    report.set(Status { connected: true, controlling: true, ..Status::default() });
                }
                contended
            }
            Err(FrameError::Io(e)) => {
                // The handle is dead (unplugged, or the device reset): reopen. The first reopen is quick; a device
                // that is there but keeps failing goes through the same backoff as contention.
                let wait = if attempts == 0 { REOPEN } else { backoff(attempts - 1) };
                attempts += 1;
                eprintln!("QuadCast 2 S: write failed, reopening in {} ms: {e}", wait.as_millis());
                link = None;
                shared.link_up.store(false, Ordering::Relaxed);
                failed = 0;
                strays.reset();
                report.set(Status { connected: true, ..Status::default() });
                thread::park_timeout(wait);
                continue;
            }
            Err(FrameError::NoAck(_)) => {
                failed += 1;
                if failed == 1 {
                    // The first unanswered frame already means we aren't in control (any more).
                    report.set(Status { connected: true, ..Status::default() });
                }
                failed >= MAX_FAILED_FRAMES
            }
        };

        if contended {
            // Either the frames go unanswered or someone else's ACKs keep arriving: let go and try again later,
            // waiting longer each time. The retry listens first, so it doesn't flash our colours at the other app.
            // A config change that switches the effect unparks the thread and retries at once.
            let wait = backoff(attempts);
            attempts += 1;
            eprintln!("QuadCast 2 S: another app seems to be driving the LEDs, pausing {} s", wait.as_secs());
            link = None;
            shared.link_up.store(false, Ordering::Relaxed);
            after_contention = true;
            failed = 0;
            strays.reset();
            report.set(Status { connected: true, error: Some(CONTENDED.into()), ..Status::default() });
            thread::park_timeout(wait);
            continue;
        }

        // A steady colour only needs the keep-alive; anything moving or reacting gets a smooth rate, lowered if the
        // frames themselves take too long.
        let base = if cfg.effect == Effect::Solid { 10 } else { 30 };
        thread::park_timeout(proto::frame_gap(proto::fit_fps(base, avg_ms), frame_start.elapsed()));
    }
}

/// Logs when the controller appears or disappears, with every HID collection it exposes. True when it just appeared.
fn log_presence(api: &HidApi, seen: &mut bool, connected: bool) -> bool {
    if connected == *seen {
        return false;
    }
    *seen = connected;
    eprintln!("QuadCast 2 S controller {}", if connected { "found" } else { "gone" });
    if connected {
        for d in proto::all_collections(api) {
            eprintln!("  {}", proto::describe(d));
        }
    }
    connected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_a_minute() {
        let secs: Vec<u64> = (0..8).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(secs, [5, 10, 20, 40, 60, 60, 60, 60]);
    }

    #[test]
    fn colours_need_real_hex_digits() {
        assert_eq!(Rgb::parse("#2ee6d6"), Some(Rgb([0x2e, 0xe6, 0xd6])));
        assert_eq!(Rgb::parse("FF0080"), Some(Rgb([255, 0, 128])));
        // from_str_radix alone would read "+f" as 15.
        assert_eq!(Rgb::parse("#+f0000"), None);
        assert_eq!(Rgb::parse("#12345"), None);
        assert_eq!(Rgb::parse("#12345g"), None);
        assert_eq!(Rgb::parse("#ééé"), None);
    }

    #[test]
    fn a_bad_field_falls_back_instead_of_rejecting_the_config() {
        let cfg: Config = serde_json::from_str(
            r##"{"effect":"sparkle","upper":"#+f0000","lower":"#00ff00","brightness":150,"speed":-4,"muteIndicator":true}"##,
        )
        .unwrap();
        assert_eq!(cfg.effect, Effect::Off);
        assert_eq!(cfg.upper, Rgb::FALLBACK);
        assert_eq!(cfg.lower, Rgb([0, 255, 0]));
        assert_eq!((cfg.brightness, cfg.speed), (100, 0));
        assert!(cfg.mute_indicator);

        let cfg: Config = serde_json::from_str(
            r##"{"effect":"wave","upper":"#112233","lower":"#445566","brightness":42.6,"speed":7,"muteIndicator":false,"link":true}"##,
        )
        .unwrap();
        assert_eq!(cfg.effect, Effect::Wave);
        assert_eq!((cfg.brightness, cfg.speed), (43, 7));
    }
}
