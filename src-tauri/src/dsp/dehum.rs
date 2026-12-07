use super::{pf, Filter, Params, FRAME, SR};
use std::f64::consts::PI;

const MAX_HARMONICS: usize = 8;
/// Mains frequencies the auto-detector chooses between.
const MAINS: [f64; 2] = [50.0, 60.0];
/// Goertzel analysis block length: 1 s, so every bin is exactly 1 Hz wide.
const BLOCK: usize = SR as usize;
/// A frame counts as speech (the analysis block restarts) when its mean square is above this many times the quietest
/// frame of the last few seconds. Steady hum is its own floor, so it stays "quiet" at any level; speech bursts don't.
const SPEECH_RATIO: f64 = 4.0;
/// The floor is the minimum over `FLOOR_SLOTS` slots of `FLOOR_SLOT_FRAMES` frames (1 s each), so it follows the level
/// after a silence or a change of room within `FLOOR_SLOTS` seconds.
const FLOOR_SLOTS: usize = 4;
const FLOOR_SLOT_FRAMES: usize = SR as usize / FRAME;
/// Whatever the floor, a frame above this mean square (about -20 dBFS RMS) is never a pause. No mic hum is that loud,
/// and it keeps a steady loud tone (a test signal, a sustained note) from being read as hum.
const LOUD_MS: f64 = 1e-2;
/// The winning mains family must beat the other by this power ratio (6 dB).
const MARGIN: f64 = 3.98;
/// ...and carry at least this share of the block's total power, so noise or silence can't pick a side.
const MIN_SHARE: f64 = 0.02;
/// ...and be above an absolute floor (about -100 dBFS), so digital silence never decides.
const MIN_POWER: f64 = 1e-10;
/// Consecutive blocks that must favour the other mains frequency before switching.
const SWITCH_BLOCKS: u32 = 3;

/// RBJ notch, transposed direct form II. Kept in f64 so a very narrow notch at 50 Hz stays stable.
#[derive(Default, Clone, Copy)]
struct Notch {
    b0: f64,
    b1: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Notch {
    fn set(&mut self, f0: f64, q: f64) {
        let w = 2.0 * PI * f0 / SR as f64;
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        let a0 = 1.0 + al;
        self.b0 = 1.0 / a0;
        self.b1 = -2.0 * c / a0;
        self.a1 = -2.0 * c / a0;
        self.a2 = (1.0 - al) / a0;
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b0 * x - self.a2 * y;
        // All-zero input would otherwise decay the state into subnormals, which are slow on x86.
        if self.z1.abs() < 1e-30 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-30 {
            self.z2 = 0.0;
        }
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

pub struct Dehum {
    notches: [Notch; MAX_HARMONICS],
    base: f64,
    harmonics: usize,
    q: f64,
    auto: bool,
    // Detection: Goertzel for 3 harmonics of each mains frequency, run on the input.
    coef: [[f64; 3]; 2],
    s1: [[f64; 3]; 2],
    s2: [[f64; 3]; 2],
    n: usize,
    energy: f64,
    votes: u32,
    // Quiet-frame floor: per-slot minimum frame mean square, a ring of `FLOOR_SLOTS` one-second slots.
    floor_slots: [f64; FLOOR_SLOTS],
    floor_idx: usize,
    floor_frames: usize,
}

impl Dehum {
    pub fn new() -> Self {
        let mut coef = [[0.0; 3]; 2];
        for (m, f) in MAINS.iter().enumerate() {
            for k in 0..3 {
                coef[m][k] = 2.0 * (2.0 * PI * f * (k + 1) as f64 / SR as f64).cos();
            }
        }
        let mut d = Self {
            notches: [Notch::default(); MAX_HARMONICS],
            base: MAINS[0],
            harmonics: 0,
            q: 0.0,
            auto: true,
            coef,
            s1: [[0.0; 3]; 2],
            s2: [[0.0; 3]; 2],
            n: 0,
            energy: 0.0,
            votes: 0,
            floor_slots: [f64::INFINITY; FLOOR_SLOTS],
            floor_idx: 0,
            floor_frames: 0,
        };
        d.update(&Params::new());
        d
    }

    /// Feeds one frame's mean square to the floor tracker and returns the current floor (this frame included).
    fn track_floor(&mut self, ms: f64) -> f64 {
        let slot = &mut self.floor_slots[self.floor_idx];
        *slot = slot.min(ms);
        self.floor_frames += 1;
        if self.floor_frames >= FLOOR_SLOT_FRAMES {
            self.floor_frames = 0;
            self.floor_idx = (self.floor_idx + 1) % FLOOR_SLOTS;
            self.floor_slots[self.floor_idx] = f64::INFINITY;
        }
        self.floor_slots.iter().fold(f64::INFINITY, |a, &b| a.min(b))
    }

    fn retune(&mut self, base: f64, harmonics: usize, q: f64) {
        if base != self.base || harmonics != self.harmonics || q != self.q {
            for (k, n) in self.notches.iter_mut().enumerate() {
                if (k + 1) as f64 * base < SR as f64 * 0.45 {
                    n.set((k + 1) as f64 * base, q);
                }
                // A moved base keeps the state: both coefficient sets are stable and the switch happens once, so the
                // only effect is a short bounded ring-out (`auto_switch_stays_bounded`: same peak as a reset). Notches
                // that were idle hold stale state, so those are cleared.
                if k >= self.harmonics {
                    n.reset();
                }
            }
            self.base = base;
            self.harmonics = harmonics;
            self.q = q;
        }
    }

    fn restart_block(&mut self) {
        self.s1 = [[0.0; 3]; 2];
        self.s2 = [[0.0; 3]; 2];
        self.n = 0;
        self.energy = 0.0;
    }

    fn analyse(&mut self, buf: &[f32]) {
        let ms = buf.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / buf.len() as f64;
        let floor = self.track_floor(ms);
        if ms > SPEECH_RATIO * floor || ms > LOUD_MS {
            self.restart_block();
            return;
        }
        for &s in buf {
            let x = s as f64;
            for m in 0..2 {
                for k in 0..3 {
                    let s0 = x + self.coef[m][k] * self.s1[m][k] - self.s2[m][k];
                    self.s2[m][k] = self.s1[m][k];
                    self.s1[m][k] = s0;
                }
            }
        }
        self.n += buf.len();
        self.energy += ms * buf.len() as f64;
        if self.n >= BLOCK {
            self.decide();
            self.restart_block();
        }
    }

    fn decide(&mut self) {
        let n = self.n as f64;
        let total = self.energy / n;
        // Goertzel |X|^2 -> mean-square of the tone: 2|X|^2 / N^2.
        let mut power = [0.0; 2];
        for m in 0..2 {
            for k in 0..3 {
                let (a, b) = (self.s1[m][k], self.s2[m][k]);
                power[m] += 2.0 * (a * a + b * b - self.coef[m][k] * a * b) / (n * n);
            }
        }
        let cur = if self.base == MAINS[0] { 0 } else { 1 };
        let other = 1 - cur;
        let favours_other = power[other] >= MARGIN * power[cur] && power[other] >= MIN_SHARE * total && power[other] >= MIN_POWER;
        if !favours_other {
            self.votes = 0;
            return;
        }
        self.votes += 1;
        if self.votes >= SWITCH_BLOCKS {
            self.votes = 0;
            let (h, q) = (self.harmonics, self.q);
            self.retune(MAINS[other], h, q);
        }
    }
}

impl Filter for Dehum {
    fn update(&mut self, p: &Params) {
        let freq = match p.get("frequency") {
            Some(v) => v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())),
            None => None,
        };
        let fixed = freq.filter(|f| *f > 0.0).map(|f| f.clamp(20.0, 400.0));
        let auto = fixed.is_none();
        // Auto only ever picks 50 or 60, so coming from a fixed frequency (e.g. 55) start from the nearer one.
        let base = fixed.unwrap_or(if (self.base - MAINS[0]).abs() < (self.base - MAINS[1]).abs() { MAINS[0] } else { MAINS[1] });
        if auto && !self.auto {
            self.votes = 0;
            self.restart_block();
        }
        self.auto = auto;
        let harmonics = (pf(p, "harmonics", 4.0).round() as i64).clamp(1, MAX_HARMONICS as i64) as usize;
        let q = (pf(p, "q", 25.0) as f64).clamp(1.0, 100.0);
        self.retune(base, harmonics, q);
    }

    fn process(&mut self, buf: &mut [f32]) {
        debug_assert_eq!(buf.len(), FRAME);
        if self.auto {
            self.analyse(buf);
        }
        let limit = SR as f64 * 0.45;
        for s in buf {
            let mut x = *s as f64;
            for (k, n) in self.notches.iter_mut().take(self.harmonics).enumerate() {
                if (k + 1) as f64 * self.base < limit {
                    x = n.run(x);
                }
            }
            *s = x as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_noise_never_switch_auto() {
        let mut d = Dehum::new();
        let mut seed = 1u32;
        for f in 0..1000 {
            let mut buf = [0.0f32; FRAME];
            if f >= 500 {
                for s in buf.iter_mut() {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *s = ((seed >> 16) as f32 / 32768.0 - 1.0) * 0.002;
                }
            }
            d.process(&mut buf);
        }
        assert_eq!(d.base, 50.0);
    }

    #[test]
    fn loud_speech_blocks_never_vote() {
        let mut d = Dehum::new();
        for f in 0..1000 {
            let mut buf: Vec<f32> =
                (0..FRAME).map(|i| 0.3 * (2.0 * std::f32::consts::PI * 60.0 * (f * FRAME + i) as f32 / SR).sin()).collect();
            d.process(&mut buf);
        }
        assert_eq!(d.base, 50.0);
    }
}
