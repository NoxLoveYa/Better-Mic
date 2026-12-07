mod basic;
mod dehum;
mod denoise;
mod dynamics;
mod nvidia;

use serde::Deserialize;

pub use nvidia::{detect_gpu as nvidia_gpu, installer_url as nvidia_installer_url, probe as nvidia_probe, Gpu as NvidiaGpu, Status as NvidiaStatus};

pub const SR: f32 = 48000.0;
pub const FRAME: usize = 480;

pub type Params = serde_json::Map<String, serde_json::Value>;

pub fn pf(p: &Params, k: &str, d: f32) -> f32 {
    p.get(k).and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(d)
}

pub fn ps<'a>(p: &'a Params, k: &str, d: &'a str) -> &'a str {
    p.get(k).and_then(|v| v.as_str()).unwrap_or(d)
}

pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn lin_to_db(x: f32) -> f32 {
    20.0 * x.max(1e-6).log10()
}

/// One-pole smoothing coefficient for a time constant in milliseconds.
pub fn coef(ms: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * SR)).exp()
    }
}

pub trait Filter: Send {
    fn update(&mut self, p: &Params);
    /// `buf` is always exactly `FRAME` mono samples at 48 kHz.
    fn process(&mut self, buf: &mut [f32]);
}

#[derive(Deserialize, Clone)]
pub struct FilterCfg {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub params: Params,
}

struct Slot {
    id: String,
    kind: String,
    enabled: bool,
    filter: Box<dyn Filter>,
}

#[derive(Default)]
pub struct Chain {
    slots: Vec<Slot>,
}

fn make(kind: &str) -> Option<Box<dyn Filter>> {
    Some(match kind {
        "denoise" => Box::new(denoise::Denoise::new()),
        "gate" => Box::new(dynamics::Gate::new()),
        "compressor" => Box::new(dynamics::Compressor::new()),
        "upward" => Box::new(dynamics::Upward::new()),
        "expander" => Box::new(dynamics::Expander::new()),
        "limiter" => Box::new(dynamics::Limiter::new()),
        "eq3" => Box::new(basic::Eq3::new()),
        "gain" => Box::new(basic::Gain::new()),
        "polarity" => Box::new(basic::Polarity),
        "delay" => Box::new(basic::Delay::new()),
        "dehum" => Box::new(dehum::Dehum::new()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kind: &str, params: serde_json::Value, input: impl Fn(usize) -> f32, frames: usize) -> Vec<f32> {
        let mut chain = Chain::default();
        let cfg = serde_json::json!([{ "id": "a", "kind": kind, "enabled": true, "params": params }]);
        chain.apply(serde_json::from_value(cfg).unwrap());
        let mut out = Vec::new();
        for f in 0..frames {
            let mut buf: Vec<f32> = (0..FRAME).map(|i| input(f * FRAME + i)).collect();
            chain.process(&mut buf);
            out.extend(buf);
        }
        out
    }

    fn sine(amp: f32) -> impl Fn(usize) -> f32 {
        move |n| amp * (2.0 * std::f32::consts::PI * 220.0 * n as f32 / SR).sin()
    }

    fn peak(v: &[f32]) -> f32 {
        v.iter().fold(0.0, |a, b| a.max(b.abs()))
    }

    #[test]
    fn every_filter_is_finite() {
        for k in ["denoise", "gate", "eq3", "expander", "compressor", "upward", "limiter", "gain", "polarity", "delay", "dehum"] {
            let out = run(k, serde_json::json!({}), sine(0.5), 20);
            assert!(out.iter().all(|s| s.is_finite()), "{k}");
        }
    }

    #[test]
    fn limiter_caps_peaks() {
        let out = run("limiter", serde_json::json!({ "threshold": -6.0 }), sine(1.0), 10);
        assert!(peak(&out) <= db_to_lin(-6.0) + 1e-4);
    }

    #[test]
    fn gate_closes_on_quiet_and_opens_on_loud() {
        let quiet = run("gate", serde_json::json!({}), sine(0.001), 40);
        assert!(peak(&quiet[quiet.len() - FRAME..]) < 1e-4);
        let loud = run("gate", serde_json::json!({}), sine(0.5), 40);
        assert!(peak(&loud[loud.len() - FRAME..]) > 0.45);
    }

    #[test]
    fn compressor_reduces_loud_signal() {
        let out = run("compressor", serde_json::json!({ "threshold": -30.0, "ratio": 8.0 }), sine(0.5), 40);
        assert!(peak(&out[out.len() - FRAME..]) < 0.3);
    }

    #[test]
    fn eq_flat_is_transparent_and_delay_shifts() {
        let out = run("eq3", serde_json::json!({}), sine(0.5), 20);
        assert!((peak(&out[out.len() - FRAME..]) - 0.5).abs() < 0.01);
        let d = run("delay", serde_json::json!({ "delay": 10.0 }), |n| if n == 0 { 1.0 } else { 0.0 }, 2);
        assert_eq!(d[480], 1.0);
    }

    /// Mains hum: fundamental plus 2nd and 3rd harmonics, `db` dBFS peak for the fundamental.
    fn hum(f0: f64, db: f32) -> impl Fn(usize) -> f32 {
        let amp = db_to_lin(db) as f64;
        move |n| {
            let t = n as f64 / SR as f64;
            let w = 2.0 * std::f64::consts::PI * f0 * t;
            (amp * (w.sin() + 0.5 * (2.0 * w).sin() + 0.25 * (3.0 * w).sin())) as f32
        }
    }

    fn rms(v: &[f32]) -> f32 {
        (v.iter().map(|s| s * s).sum::<f32>() / v.len() as f32).sqrt()
    }

    fn attenuation_db(input: &impl Fn(usize) -> f32, out: &[f32]) -> f32 {
        let tail = out.len() - SR as usize;
        let reference: Vec<f32> = (tail..out.len()).map(input).collect();
        lin_to_db(rms(&reference)) - lin_to_db(rms(&out[tail..]))
    }

    #[test]
    fn dehum_removes_fixed_mains() {
        for f0 in [50.0, 60.0] {
            let input = hum(f0, -30.0);
            let out = run("dehum", serde_json::json!({ "frequency": format!("{}", f0 as u32) }), &input, 200);
            let att = attenuation_db(&input, &out);
            assert!(att >= 20.0, "{f0} Hz attenuated only {att} dB");
        }
    }

    #[test]
    fn dehum_passes_voice_band() {
        let tone = |n: usize| 0.3 * (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / SR as f64).sin() as f32;
        for params in [serde_json::json!({ "frequency": "60", "harmonics": 8 }), serde_json::json!({})] {
            let out = run("dehum", params, tone, 100);
            let tail = &out[out.len() - SR as usize / 2..];
            let reference: Vec<f32> = (out.len() - SR as usize / 2..out.len()).map(tone).collect();
            let diff = lin_to_db(rms(tail)) - lin_to_db(rms(&reference));
            assert!(diff.abs() < 0.5, "1 kHz changed by {diff} dB");
        }
    }

    #[test]
    fn dehum_auto_detects_mains_in_pauses() {
        for f0 in [60.0, 50.0] {
            let input = hum(f0, -45.0);
            let out = run("dehum", serde_json::json!({ "frequency": "auto" }), &input, 800);
            let att = attenuation_db(&input, &out);
            assert!(att >= 20.0, "auto {f0} Hz attenuated only {att} dB");
        }
    }

    #[test]
    fn dehum_auto_detects_strong_hum() {
        // Strong hum makes every frame louder than the old absolute -40 dBFS gate; the relative gate still sees it as quiet.
        let input = hum(60.0, -25.0);
        let out = run("dehum", serde_json::json!({ "frequency": "auto" }), &input, 800);
        let att = attenuation_db(&input, &out);
        assert!(att >= 20.0, "auto 60 Hz at -25 dBFS attenuated only {att} dB");
    }

    #[test]
    fn auto_switch_stays_bounded() {
        // 50 Hz hum (the default) for 4 s, then the mains change to 60 Hz: the notches keep their state through the retune.
        let (h50, h60) = (hum(50.0, -20.0), hum(60.0, -20.0));
        let input = move |n: usize| if n < 400 * FRAME { h50(n) } else { h60(n) };
        let out = run("dehum", serde_json::json!({ "frequency": "auto" }), &input, 1000);
        assert!(out.iter().all(|s| s.is_finite()));
        // The input itself jumps phase at 4 s, which rings the notch; the retune must not add more than that (measured: same peak as with a reset).
        let loudest_in = (0..out.len()).map(|n| input(n).abs()).fold(0.0, f32::max);
        assert!(peak(&out) <= loudest_in * 2.0, "out {} in {loudest_in}", peak(&out));
        let att = attenuation_db(&input, &out);
        assert!(att >= 20.0, "auto 50 -> 60 Hz at -20 dBFS attenuated only {att} dB");
    }

    #[test]
    fn rnnoise_attenuates_steady_noise() {
        let mut seed = 12345u32;
        let noise = move |_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 16) as f32 / 32768.0 - 1.0) * 0.002
        };
        let mut n = noise;
        let input: Vec<f32> = (0..FRAME * 100).map(|i| n(i)).collect();
        let out = run("denoise", serde_json::json!({}), |i| input[i], 100);
        let (o, i) = (peak(&out[out.len() - FRAME * 10..]), peak(&input));
        assert!(o < i * 0.5, "out {o} in {i}");
    }
}

impl Chain {
    /// Rebuilds the chain from `cfg`, keeping the state of filters whose id and kind are unchanged.
    pub fn apply(&mut self, cfg: Vec<FilterCfg>) {
        let mut old = std::mem::take(&mut self.slots);
        for c in cfg {
            let mut slot = match old.iter().position(|s| s.id == c.id && s.kind == c.kind) {
                Some(i) => old.swap_remove(i),
                None => match make(&c.kind) {
                    Some(filter) => Slot { id: c.id, kind: c.kind, enabled: c.enabled, filter },
                    None => continue,
                },
            };
            slot.enabled = c.enabled;
            slot.filter.update(&c.params);
            self.slots.push(slot);
        }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for s in self.slots.iter_mut().filter(|s| s.enabled) {
            s.filter.process(buf);
        }
    }
}
