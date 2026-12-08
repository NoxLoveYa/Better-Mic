//! Renders the lighting effects into a frame of 108 RGB LEDs. A `Renderer` is a function of (config, time, level, mute)
//! plus the little state some effects keep (flames, stars, drops), so every effect can be tested without a device.
//! The LEDs form 12 columns around the mic of 9 rows (see `proto::led_index`); the top zone is rows 0..4, the bottom
//! zone rows 5..9 and the middle row 4 blends both colours. The config fields `upper` and `lower` are the top and
//! bottom colours, and "colour A" and "colour B" in the effects that use two colours.
//!
//! Motion advances by the real time between two frames, never by the frame count, so the speed doesn't change with
//! the adaptive frame rate. A frame takes about 45 ms over USB (about 18 fps), so every effect is slow to medium and
//! fades softly instead of flashing.

use super::proto::{led_index, Frame, COLUMNS, LEDS, ROWS};
use super::{Config, Effect};
use std::f64::consts::{PI, TAU};

/// Unlit rows of the voice meter glow at this fraction of their colour.
const VOICE_BASE: f32 = 0.12;
const MUTED: [u8; 3] = [255, 0, 0];

/// The slider is perceptual (50 % should look half as bright), the LEDs are linear: gamma on the brightness factor only,
/// so the colours the user picked keep their hue.
const GAMMA: f32 = 2.2;
/// Breathing never goes fully dark; a floor this high keeps the bottom of the fade from stepping through 8-bit levels.
const BREATH_FLOOR: f32 = 0.08;
/// With "React to voice" on, an effect shows this fraction of its brightness in silence and all of it at the loudest.
const REACT_FLOOR: f32 = 0.6;
/// The longest step of time one frame advances the effects by (after a stall they don't jump ahead).
const MAX_DT: f64 = 0.5;
/// Heat steps run before the first Fire frame, so the flames are already up when the effect starts.
const FIRE_WARMUP: usize = 14;
/// Heat steps one frame may run at most (a stalled thread doesn't burn through a backlog).
const FIRE_MAX_TICKS: usize = 6;
const MAX_DROPS: usize = 24;

/// A colour with channels 0..255 as floats, so fades don't step through 8-bit levels before the final rounding.
type Rgbf = [f32; 3];
const WHITE: Rgbf = [255.0; 3];

/// Linear gain for a brightness setting of 0..=100. Pure gamma would turn the lowest settings into black, so the
/// curve starts at 0.4 % (about one 8-bit step of a full colour); only 0 is truly off.
fn gain(brightness: u8) -> f32 {
    match brightness.min(100) {
        0 => 0.0,
        100 => 1.0,
        b => 0.004 + 0.996 * (b as f32 / 100.0).powf(GAMMA),
    }
}

/// xorshift64*: tiny and the same on every run for one seed, which is what the tests rely on.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // Zero would stay zero for ever; the warm-up spreads small seeds over the whole state.
        let mut r = Rng((seed ^ 0x9E37_79B9_7F4A_7C15).max(1));
        for _ in 0..8 {
            r.next();
        }
        r
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1).
    fn f32(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[derive(Clone, Copy, Default)]
struct Raindrop {
    on: bool,
    col: usize,
    /// Row of the bright head, from the top; above 0 while the drop is still entering.
    head: f32,
    /// Rows per second at tempo 1.
    speed: f32,
    /// Rows of fading tail behind the head.
    len: f32,
}

/// Renders frames and keeps what the stateful effects need between them. Allocation-free per frame.
pub struct Renderer {
    rng: Rng,
    /// The effect the state belongs to; the state starts over when it changes.
    effect: Effect,
    last_t: Option<f64>,
    /// Effect time in the effect's own unit (cycles for most), advanced by the elapsed time times the tempo.
    phase: f64,
    /// Fire: heat 0..1 per (column, rows up from the bottom), before and after the last heat step.
    heat: [[f32; ROWS]; COLUMNS],
    prev_heat: [[f32; ROWS]; COLUMNS],
    /// Fire: the fraction of the next heat step already elapsed.
    fire_acc: f64,
    /// Twinkle: how far each LED's star is through its life (0..1), or -1 without one.
    star_age: [f32; LEDS],
    star_len: [f32; LEDS],
    drops: [Raindrop; MAX_DROPS],
}

impl Renderer {
    pub fn new(seed: u64) -> Self {
        Renderer {
            rng: Rng::new(seed),
            effect: Effect::Off,
            last_t: None,
            phase: 0.0,
            heat: [[0.0; ROWS]; COLUMNS],
            prev_heat: [[0.0; ROWS]; COLUMNS],
            fire_acc: 0.0,
            star_age: [-1.0; LEDS],
            star_len: [1.0; LEDS],
            drops: [Raindrop::default(); MAX_DROPS],
        }
    }

    /// Starts `effect` from a clean state.
    fn enter(&mut self, effect: Effect) {
        self.effect = effect;
        self.phase = 0.0;
        self.heat = [[0.0; ROWS]; COLUMNS];
        self.prev_heat = self.heat;
        self.fire_acc = 0.0;
        self.star_age = [-1.0; LEDS];
        self.drops = [Raindrop::default(); MAX_DROPS];
        match effect {
            Effect::Fire => (0..FIRE_WARMUP).for_each(|_| self.fire_tick(0.0)),
            Effect::Twinkle => {
                for i in 0..LEDS {
                    if self.rng.f32() < 0.2 {
                        self.star_age[i] = self.rng.f32();
                        self.star_len[i] = 1.6 + 1.8 * self.rng.f32();
                    }
                }
            }
            Effect::Rain => (0..30).for_each(|_| self.rain_step(0.1, 0.0)),
            _ => {}
        }
    }

    /// `t` is seconds on any clock that never runs backwards, `level` the smoothed voice level 0..1.
    pub fn render(&mut self, cfg: &Config, t: f64, level: f32, muted: bool) -> Frame {
        let dt = self.last_t.map_or(0.0, |last| (t - last).clamp(0.0, MAX_DT));
        self.last_t = Some(t);
        if self.effect != cfg.effect {
            self.enter(cfg.effect);
        }
        let base = gain(cfg.brightness);
        if muted && cfg.mute_indicator && cfg.effect != Effect::Off {
            return [scale(MUTED, base); LEDS];
        }
        let speed = cfg.speed.min(100) as f64 / 100.0;
        let reacts = cfg.voice && cfg.effect.reacts();
        let v = if reacts { level.clamp(0.0, 1.0) } else { 0.0 };
        let k = if reacts { base * (REACT_FLOOR + (1.0 - REACT_FLOOR) * v) } else { base };

        let adv = dt * tempo(cfg.effect, speed);
        self.phase += adv * (1.0 + v as f64);
        match cfg.effect {
            Effect::Fire => self.fire_step(adv, v),
            Effect::Twinkle => self.twinkle_step(adv, v),
            Effect::Rain => self.rain_step(adv, v),
            _ => {}
        }

        let phase = self.phase;
        let (a, b) = (rgbf(cfg.upper.0), rgbf(cfg.lower.0));
        // Two stripes of one colour would be no stripes: against a dark version of it instead.
        let b_spiral = if a == b { mul3(a, 0.12) } else { b };
        let tail = 5.0 + v as f64;
        let rain = (cfg.effect == Effect::Rain).then(|| self.rain_cells());

        let mut frame = [[0u8; 3]; LEDS];
        // Every effect goes through (column, row from the top), so the wiring order never leaks into the looks.
        for col in 0..COLUMNS {
            for row in 0..ROWS {
                let i = led_index(col, row);
                let (x, y) = (col as f64, row as f64);
                frame[i] = match cfg.effect {
                    Effect::Off => [0, 0, 0],
                    Effect::Solid => scale(zone(cfg, row), k),
                    Effect::Paint => scale(cfg.paint.0[i], k),
                    Effect::Breathing => {
                        // One breath takes 5 s at speed 0 and 1 s at speed 100; it never goes fully dark.
                        let f = (0.5 - 0.5 * (phase * TAU).cos()) as f32;
                        scale(zone(cfg, row), k * (BREATH_FLOOR + (1.0 - BREATH_FLOOR) * f))
                    }
                    // A horizontal band of hues travelling around the mic; column 11 -> 0 wraps seamlessly.
                    Effect::Rainbow => scale(hsv((phase + x / COLUMNS as f64).rem_euclid(1.0) as f32), k),
                    // The hue changes from row to row, so the colours travel vertically (the same in every column).
                    Effect::Wave => scale(hsv((phase - y / ROWS as f64).rem_euclid(1.0) as f32), k),
                    Effect::Voice => {
                        // The meter fills row by row from the bottom (row 8) up; the partial row is interpolated.
                        let filled = level.clamp(0.0, 1.0) * ROWS as f32;
                        let from_bottom = (ROWS - 1 - row) as f32;
                        let lit = (filled - from_bottom).clamp(0.0, 1.0);
                        scale(zone(cfg, row), k * (VOICE_BASE + (1.0 - VOICE_BASE) * lit))
                    }
                    Effect::Aurora => finish(aurora_at(x, y, phase, v as f64), k),
                    Effect::Fire => finish(self.fire_colour(col, row), k),
                    Effect::Lava => finish(lava_at(x, y, phase, a, b, v as f64), k),
                    Effect::Plasma => finish(plasma_at(x, y, phase), k),
                    Effect::Twinkle => finish(self.twinkle_colour(i, a, b), k),
                    Effect::Rain => {
                        let (drop, hot) = rain.as_ref().map_or((0.0, 0.0), |(d, h)| (d[col][row], h[col][row]));
                        finish(lerp3(mul3(b, 0.07), lerp3(a, WHITE, 0.5 * hot), drop), k)
                    }
                    Effect::Spiral => finish(spiral_at(x, y, phase, a, b_spiral), k),
                    Effect::Comet => finish(comet_at(x, y, phase, a, b, tail), k),
                };
            }
        }
        frame
    }

    /// One step of the flames: heat rises, cools, is fed at the bottom and bleeds sideways, all around the mic.
    fn fire_tick(&mut self, v: f32) {
        self.prev_heat = self.heat;
        // Louder voice: less cooling and a hotter source, so the flames reach higher.
        let cool = 0.17 - 0.07 * v;
        for col in 0..COLUMNS {
            for h in (1..ROWS).rev() {
                let lifted = self.heat[col][h] * 0.45 + self.heat[col][h - 1] * 0.55;
                self.heat[col][h] = (lifted - cool * self.rng.f32()).max(0.0);
            }
            self.heat[col][0] = (0.55 + 0.45 * self.rng.f32() + 0.1 * v).min(1.0);
            // Now and then a spark flares up a little higher.
            if self.rng.f32() < 0.12 + 0.2 * v {
                let h = 1 + (self.rng.f32() * 2.0) as usize;
                self.heat[col][h] = (self.heat[col][h] + 0.35 + 0.3 * self.rng.f32()).min(1.0);
            }
        }
        let before = self.heat;
        for col in 0..COLUMNS {
            let (left, right) = ((col + COLUMNS - 1) % COLUMNS, (col + 1) % COLUMNS);
            for h in 0..ROWS {
                self.heat[col][h] = 0.5 * before[col][h] + 0.25 * (before[left][h] + before[right][h]);
            }
        }
    }

    fn fire_step(&mut self, adv: f64, v: f32) {
        self.fire_acc += adv * (1.0 + 0.4 * v as f64);
        let whole = self.fire_acc.floor();
        self.fire_acc -= whole;
        for _ in 0..(whole as usize).min(FIRE_MAX_TICKS) {
            self.fire_tick(v);
        }
    }

    /// The flame colour of an LED; the heat is blended between the last two steps so the motion is smooth.
    fn fire_colour(&self, col: usize, row: usize) -> Rgbf {
        let h = ROWS - 1 - row;
        let f = self.fire_acc as f32;
        let heat = self.prev_heat[col][h] + (self.heat[col][h] - self.prev_heat[col][h]) * f;
        fire_palette(heat)
    }

    fn twinkle_step(&mut self, adv: f64, v: f32) {
        // Each dark LED lights a star with this probability per frame; a louder voice lights more of them.
        // The advance is capped for spawning, so a long stall can't light a burst of stars at once.
        let p = (1.0 - (-0.085 * (1.0 + 2.5 * v as f64) * adv.min(0.1)).exp()) as f32;
        for i in 0..LEDS {
            if self.star_age[i] >= 0.0 {
                self.star_age[i] += adv as f32 / self.star_len[i];
                if self.star_age[i] >= 1.0 {
                    self.star_age[i] = -1.0;
                }
            } else if self.rng.f32() < p {
                self.star_age[i] = 0.0;
                self.star_len[i] = 1.6 + 1.8 * self.rng.f32();
            }
        }
    }

    fn twinkle_colour(&self, i: usize, a: Rgbf, b: Rgbf) -> Rgbf {
        let base = mul3(b, 0.15);
        let age = self.star_age[i];
        if age < 0.0 {
            return base;
        }
        let s = (age as f64 * PI).sin() as f32;
        // A star that is nearly black would not show against the base: it turns white.
        let star = if luma(a) < 40.0 { WHITE } else { a };
        lerp3(base, star, s * s)
    }

    fn rain_step(&mut self, adv: f64, v: f32) {
        let adv = adv as f32;
        for d in self.drops.iter_mut().filter(|d| d.on) {
            d.head += d.speed * adv * (1.0 + 0.6 * v);
            if d.head - d.len > ROWS as f32 {
                d.on = false;
            }
        }
        let p = (2.0 * (1.0 + 2.0 * v) * adv).min(1.0);
        if self.rng.f32() < p {
            let col = (self.rng.f32() * COLUMNS as f32) as usize % COLUMNS;
            let speed = 5.0 * (0.75 + 0.5 * self.rng.f32());
            let len = 3.5 + 2.0 * self.rng.f32();
            // Not on top of a drop that has only just started in this column.
            let busy = self.drops.iter().any(|d| d.on && d.col == col && d.head < d.len + 1.0);
            if !busy {
                if let Some(slot) = self.drops.iter_mut().find(|d| !d.on) {
                    *slot = Raindrop { on: true, col, head: -0.5, speed, len };
                }
            }
        }
    }

    /// Per (column, row): how much of a drop is there (0..1) and how close it is to a head (for a whiter tip).
    fn rain_cells(&self) -> ([[f32; ROWS]; COLUMNS], [[f32; ROWS]; COLUMNS]) {
        let mut drop = [[0.0f32; ROWS]; COLUMNS];
        let mut hot = [[0.0f32; ROWS]; COLUMNS];
        for d in self.drops.iter().filter(|d| d.on) {
            for row in 0..ROWS {
                let behind = d.head - row as f32;
                let amount = if behind < -1.0 {
                    0.0
                } else if behind < 0.0 {
                    1.0 + behind
                } else {
                    (1.0 - behind / d.len).max(0.0).powf(1.7)
                };
                drop[d.col][row] = drop[d.col][row].max(amount);
                hot[d.col][row] = hot[d.col][row].max((1.0 - behind.abs()).max(0.0));
            }
        }
        (drop, hot)
    }
}

/// How fast the effect moves at `speed` (0..1): cycles per second for most, heat steps per second for Fire, and a
/// tempo around 1 for Twinkle and Rain.
fn tempo(effect: Effect, speed: f64) -> f64 {
    match effect {
        Effect::Breathing => 0.2 + 0.8 * speed,
        Effect::Rainbow => 0.03 + 0.37 * speed,
        Effect::Wave => 0.05 + 0.45 * speed,
        Effect::Aurora => 0.03 + 0.12 * speed,
        Effect::Fire => 10.0 + 18.0 * speed,
        Effect::Lava => 0.35 + 1.15 * speed,
        Effect::Plasma => 0.04 + 0.16 * speed,
        Effect::Twinkle | Effect::Rain => 0.5 + speed,
        Effect::Spiral => 0.08 + 0.32 * speed,
        Effect::Comet => 0.07 + 0.23 * speed,
        Effect::Off | Effect::Solid | Effect::Paint | Effect::Voice => 0.0,
    }
}

/// The colour of a row: the top colour on rows 0..4, the bottom colour on rows 5..9 and an even blend on row 4.
fn zone(cfg: &Config, row: usize) -> [u8; 3] {
    let (top, bottom) = (cfg.upper.0, cfg.lower.0);
    match row.cmp(&(ROWS / 2)) {
        std::cmp::Ordering::Less => top,
        std::cmp::Ordering::Greater => bottom,
        std::cmp::Ordering::Equal => [0, 1, 2].map(|i| ((top[i] as u16 + bottom[i] as u16 + 1) / 2) as u8),
    }
}

fn rgbf(c: [u8; 3]) -> Rgbf {
    c.map(|v| v as f32)
}

fn lerp3(a: Rgbf, b: Rgbf, t: f32) -> Rgbf {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn mul3(a: Rgbf, k: f32) -> Rgbf {
    a.map(|c| c * k)
}

fn luma(c: Rgbf) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `rgb` times the linear gain `k`, rounded. A channel that is visible at full brightness (at least 0.5) stays at 1
/// at least while `k` > 0, so dim colours keep their hue instead of losing their small channels first; channels
/// that are fading to nothing do end up at 0.
fn finish(rgb: Rgbf, k: f32) -> [u8; 3] {
    rgb.map(|c| {
        let v = (c * k).round().clamp(0.0, 255.0) as u8;
        if c >= 0.5 && k > 0.0 { v.max(1) } else { v }
    })
}

fn scale(rgb: [u8; 3], k: f32) -> [u8; 3] {
    finish(rgbf(rgb), k)
}

/// Fully saturated colour at `h` (0..1 around the colour wheel).
fn hsv(h: f32) -> [u8; 3] {
    let x = (h * 6.0).rem_euclid(6.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [byte((x - 3.0).abs() - 1.0), byte(2.0 - (x - 2.0).abs()), byte(2.0 - (x - 4.0).abs())]
}

/// Black, red, orange, yellow for heat 0..1, with a hint of warm white at the very top.
fn fire_palette(heat: f32) -> Rgbf {
    let t = heat.clamp(0.0, 1.0);
    [255.0 * (t * 2.4).min(1.0), 255.0 * ((t - 0.3) * 1.8).clamp(0.0, 1.0), 255.0 * ((t - 0.88) * 4.0).clamp(0.0, 0.4)]
}

/// Signed distance in columns from `x` to 0 around the mic, in [-6, 6).
fn wrap_dx(d: f64) -> f64 {
    (d + COLUMNS as f64 / 2.0).rem_euclid(COLUMNS as f64) - COLUMNS as f64 / 2.0
}

/// The angle around the mic of column `x` (columns are 12 steps of the full circle).
fn angle(x: f64) -> f64 {
    x / COLUMNS as f64 * TAU
}

const AURORA_GREEN: Rgbf = [40.0, 255.0, 110.0];
const AURORA_TEAL: Rgbf = [30.0, 215.0, 205.0];
const AURORA_PURPLE: Rgbf = [150.0, 70.0, 235.0];

/// Slow curtains of green, teal and purple: layered sines, with whole multiples of the angle so the pattern closes
/// around the mic. `x` is a column (any real number), `row` from the top.
fn aurora_at(x: f64, row: f64, phase: f64, v: f64) -> Rgbf {
    let th = angle(x);
    let y = row / (ROWS - 1) as f64;
    let t = phase * TAU;
    let c1 = 0.5 + 0.5 * (2.0 * th + 0.6 * t + 1.4 * (2.3 * y + 0.35 * t).sin()).sin();
    let c2 = 0.5 + 0.5 * (3.0 * th - 0.45 * t + 1.1 * (1.7 * y - 0.5 * t).sin()).sin();
    let curtain = (0.6 * c1 + 0.4 * c2).powf(1.4);
    let env = 0.5 + 0.5 * (3.2 * y - 0.4 * t + (2.0 * th + 0.3 * t).sin()).sin();
    let light = (0.07 + 0.93 * curtain * (0.35 + 0.65 * env) + 0.3 * v).clamp(0.0, 1.0) as f32;
    let s = (0.5 + 0.5 * (th + 1.4 * y - 0.3 * t + 0.9 * (2.0 * th + 0.2 * t).sin()).sin()) as f32;
    let hue = if s < 0.5 { lerp3(AURORA_GREEN, AURORA_TEAL, s * 2.0) } else { lerp3(AURORA_TEAL, AURORA_PURPLE, (s - 0.5) * 2.0) };
    mul3(hue, light)
}

/// Home column, vertical frequency, vertical phase, sideways frequency, sideways phase and radius (rows) of each blob.
const BLOBS: [(f64, f64, f64, f64, f64, f64); 4] = [
    (1.0, 0.13, 0.0, 0.05, 1.0, 1.7),
    (4.0, 0.19, 2.1, 0.07, 3.0, 1.5),
    (7.0, 0.11, 4.0, 0.06, 5.0, 1.8),
    (10.0, 0.16, 5.3, 0.08, 0.5, 1.6),
];

/// Metaballs: blobs of colour `a` rise and sink over a dim `b` background and melt into each other.
fn lava_at(x: f64, row: f64, phase: f64, a: Rgbf, b: Rgbf, v: f64) -> Rgbf {
    let mut field = 0.0;
    for &(home, fv, pv, fs, ps, r) in &BLOBS {
        let cx = home + 1.2 * (TAU * fs * phase + ps).sin();
        let cy = 4.0 + 3.7 * (TAU * fv * phase + pv).sin();
        // A column is narrower than a row on the real body, hence the 0.75.
        let dx = wrap_dx(x - cx) * 0.75;
        let dy = row - cy;
        let r = r * (1.0 + 0.3 * v);
        field += r * r / (dx * dx + dy * dy + 0.35);
    }
    lerp3(mul3(b, 0.18), a, smoothstep(0.9, 1.9, field as f32))
}

/// Classic sine plasma over the full colour wheel. Whole multiples of the angle only, so it closes around the mic.
fn plasma_at(x: f64, row: f64, phase: f64) -> Rgbf {
    let th = angle(x);
    let yy = row * 0.6;
    let t = phase * TAU;
    let v = (2.0 * th + t).sin()
        + (1.3 * yy + 0.7 * t).sin()
        + (3.0 * th + 0.9 * yy - 0.6 * t).sin()
        + (th + 1.5 * (0.8 * yy + 0.4 * t).sin() - 0.5 * t).sin();
    let hue = (0.5 + v * 0.18 + phase * 0.08).rem_euclid(1.0);
    rgbf(hsv(hue as f32))
}

/// Diagonal stripes of `a` and `b`, three of each around the mic, turning like a barber pole.
fn spiral_at(x: f64, row: f64, phase: f64, a: Rgbf, b: Rgbf) -> Rgbf {
    let u = 3.0 * x / COLUMNS as f64 + 1.5 * row / (ROWS - 1) as f64 - phase;
    let w = (0.5 + 0.5 * (TAU * u).cos()) as f32;
    lerp3(b, a, smoothstep(0.3, 0.7, w))
}

/// A bright head of colour `a` circling the mic, its tail of `b` fading to black and following the head's earlier
/// up and down path. `tail` is its length in columns (at most 6, half the way round). `phase` counts orbits.
fn comet_at(x: f64, row: f64, phase: f64, a: Rgbf, b: Rgbf, tail: f64) -> Rgbf {
    let head_x = (phase * COLUMNS as f64).rem_euclid(COLUMNS as f64);
    // Columns behind the head; negative just ahead of it.
    let ds = wrap_dx(head_x - x);
    if ds > tail || ds < -1.5 {
        return [0.0; 3];
    }
    let behind = ds.max(0.0);
    let path = 4.0 + 3.0 * (TAU * 0.37 * (phase - behind / COLUMNS as f64) + 0.7).sin();
    let dy = row - path;
    let across = (-dy * dy / 1.6).exp();
    let along = if ds < 0.0 { (-ds * ds * 2.5).exp() } else { (1.0 - ds / tail).powf(1.5) };
    let fade = smoothstep(0.0, 0.8, (behind / tail) as f32);
    let hot = (-ds * ds * 0.9).exp() as f32;
    mul3(lerp3(lerp3(a, b, fade), WHITE, 0.35 * hot), (across * along) as f32)
}

/// Maps a linear peak (0..1) to the 0..1 fill of the voice meter: -45 dBFS is empty, -8 dBFS is full.
pub fn level_from_peak(peak: f32) -> f32 {
    let db = 20.0 * peak.max(1e-6).log10();
    ((db + 45.0) / 37.0).clamp(0.0, 1.0)
}

/// Fast attack, slow release, for `dt` seconds since the previous step.
pub fn smooth(prev: f32, target: f32, dt: f32) -> f32 {
    let tau = if target > prev { 0.04 } else { 0.35 };
    prev + (target - prev) * (1.0 - (-dt / tau).exp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quadcast::{Paint, Rgb};

    fn cfg(effect: Effect) -> Config {
        Config {
            effect,
            upper: Rgb([200, 100, 0]),
            lower: Rgb([0, 50, 250]),
            brightness: 100,
            speed: 50,
            mute_indicator: true,
            voice: false,
            paint: Paint::default(),
        }
    }

    const TOP: [u8; 3] = [200, 100, 0];
    const BOTTOM: [u8; 3] = [0, 50, 250];
    const MIX: [u8; 3] = [100, 75, 125];

    const NEW: [Effect; 8] = [
        Effect::Aurora,
        Effect::Fire,
        Effect::Lava,
        Effect::Plasma,
        Effect::Twinkle,
        Effect::Rain,
        Effect::Spiral,
        Effect::Comet,
    ];
    const ANIMATED: [Effect; 11] = [
        Effect::Breathing,
        Effect::Rainbow,
        Effect::Wave,
        Effect::Aurora,
        Effect::Fire,
        Effect::Lava,
        Effect::Plasma,
        Effect::Twinkle,
        Effect::Rain,
        Effect::Spiral,
        Effect::Comet,
    ];
    const EVERY: [Effect; 15] = [
        Effect::Off,
        Effect::Solid,
        Effect::Paint,
        Effect::Voice,
        Effect::Breathing,
        Effect::Rainbow,
        Effect::Wave,
        Effect::Aurora,
        Effect::Fire,
        Effect::Lava,
        Effect::Plasma,
        Effect::Twinkle,
        Effect::Rain,
        Effect::Spiral,
        Effect::Comet,
    ];

    const STEP: f64 = 0.05;

    /// What a fresh renderer with `seed` shows after `secs` seconds of frames 50 ms apart.
    fn run_seeded(c: &Config, secs: f64, level: f32, seed: u64) -> Frame {
        let mut r = Renderer::new(seed);
        let mut f = r.render(c, 0.0, level, false);
        for i in 1..=(secs / STEP).round() as usize {
            f = r.render(c, i as f64 * STEP, level, false);
        }
        f
    }

    fn run(c: &Config, secs: f64, level: f32) -> Frame {
        run_seeded(c, secs, level, 7)
    }

    fn total(f: &Frame) -> u32 {
        f.iter().flatten().map(|&b| b as u32).sum()
    }

    /// The colour of row `r`, which must be the same in every column.
    fn row(f: &Frame, r: usize) -> [u8; 3] {
        let first = f[led_index(0, r)];
        for c in 0..COLUMNS {
            assert_eq!(f[led_index(c, r)], first, "row {r} column {c}");
        }
        first
    }

    #[test]
    fn off_is_black() {
        assert!(run(&cfg(Effect::Off), 1.0, 0.5).iter().all(|p| *p == [0, 0, 0]));
    }

    #[test]
    fn solid_has_top_bottom_and_blended_middle() {
        let f = run(&cfg(Effect::Solid), 0.0, 0.0);
        for r in 0..4 {
            assert_eq!(row(&f, r), TOP, "row {r}");
        }
        assert_eq!(row(&f, 4), MIX);
        for r in 5..ROWS {
            assert_eq!(row(&f, r), BOTTOM, "row {r}");
        }
        // The serpentine wiring: LED 45 is the top of column 5, LED 53 its bottom.
        assert_eq!(f[45], TOP);
        assert_eq!(f[53], BOTTOM);
        // Zones are not index ranges: LEDs 0..54 hold both colours.
        assert!(f[..54].contains(&TOP) && f[..54].contains(&BOTTOM));
    }

    #[test]
    fn zone_blend_rounds_up_and_stays_in_range() {
        let mut c = cfg(Effect::Solid);
        c.upper = Rgb([255, 255, 1]);
        c.lower = Rgb([255, 0, 0]);
        assert_eq!(zone(&c, 4), [255, 128, 1]);
        assert_eq!(zone(&c, 3), [255, 255, 1]);
        assert_eq!(zone(&c, 5), [255, 0, 0]);
    }

    #[test]
    fn brightness_scales_every_effect() {
        let mut c = cfg(Effect::Solid);
        c.brightness = 50;
        let f = run(&c, 0.0, 0.0);
        // Gamma: half brightness is well under half the light.
        let g = gain(50);
        assert!(g > 0.2 && g < 0.25, "{g}");
        assert_eq!(f[led_index(0, 0)], scale(TOP, g));
        assert_eq!(f[led_index(11, 8)], scale(BOTTOM, g));
        assert_eq!(gain(100), 1.0);
        assert_eq!(gain(0), 0.0);
        assert_eq!(gain(250), 1.0);
        c.brightness = 0;
        assert!(run(&c, 0.0, 0.0).iter().all(|p| *p == [0, 0, 0]));
        for e in [Effect::Breathing, Effect::Rainbow, Effect::Wave, Effect::Voice] {
            let mut c = cfg(e);
            let full = total(&run(&c, 0.7, 0.6));
            c.brightness = 50;
            let half = total(&run(&c, 0.7, 0.6));
            let want = full as f32 * gain(50);
            assert!(full > 0 && (half as f32 - want).abs() < LEDS as f32 * 3.0, "{e:?}: {half} vs {full}");
        }
    }

    #[test]
    fn dim_settings_still_light_the_leds() {
        let mut c = cfg(Effect::Solid);
        c.brightness = 1;
        let f = run(&c, 0.0, 0.0);
        let lit = f[led_index(0, 0)];
        assert!(lit[0] >= 1, "1 % must not be black: {lit:?}");
        // The small channel (100 vs 200) and the blue-only bottom keep their hue instead of dropping out.
        assert!(lit[1] >= 1 && lit[2] == 0, "{lit:?}");
        assert!(f[led_index(0, 8)][1] >= 1 && f[led_index(0, 8)][0] == 0);
        // Gain grows with the setting.
        assert!(gain(1) > 0.0 && gain(1) < gain(2) && gain(99) < 1.0);
        assert_eq!(scale([255, 1, 0], 0.001), [1, 1, 0]);
        assert_eq!(scale([255, 1, 0], 0.0), [0, 0, 0]);
    }

    #[test]
    fn brightness_zero_is_black_in_every_effect() {
        for e in EVERY {
            let mut c = cfg(e);
            c.brightness = 0;
            c.voice = true;
            for level in [0.0, 0.6, 1.0] {
                assert!(run(&c, 2.0, level).iter().all(|p| *p == [0, 0, 0]), "{e:?}");
            }
            c.mute_indicator = true;
            let mut r = Renderer::new(1);
            assert!(r.render(&c, 0.3, 0.6, true).iter().all(|p| *p == [0, 0, 0]), "{e:?} muted");
        }
    }

    #[test]
    fn render_is_deterministic_in_time() {
        for e in ANIMATED.into_iter().chain([Effect::Voice]) {
            let c = cfg(e);
            assert_eq!(run(&c, 3.25, 0.4), run(&c, 3.25, 0.4), "{e:?}");
        }
        let c = cfg(Effect::Rainbow);
        assert_ne!(run(&c, 0.0, 0.0), run(&c, 5.0, 0.0));
    }

    #[test]
    fn breathing_fades_between_dim_and_full() {
        let mut c = cfg(Effect::Breathing);
        c.speed = 0; // 5 s per breath
        let at = |t: f64| run(&c, t, 0.0)[led_index(0, 0)];
        let (dark, bright) = (at(0.0), at(2.5));
        // Dim but not off: the floor is 8 % of the colour.
        assert!(dark[0] > 0 && dark[0] <= 20, "{dark:?}");
        assert_eq!(bright, TOP);
        assert_eq!(at(5.0), dark);
    }

    #[test]
    fn rainbow_is_a_band_around_the_mic_and_cycles() {
        let c = cfg(Effect::Rainbow);
        let f = run(&c, 0.0, 0.0);
        // Same colour down a column, a different hue in each column.
        for col in 0..COLUMNS {
            let first = f[led_index(col, 0)];
            assert!((0..ROWS).all(|r| f[led_index(col, r)] == first), "column {col}");
        }
        let col = |c: usize| f[led_index(c, 0)];
        assert_eq!(col(0), hsv(0.0));
        assert_eq!(col(11), hsv(11.0 / 12.0));
        // Columns 11 and 0 are one hue step apart, like every other neighbouring pair: the band wraps seamlessly.
        let step = |a: usize, b: usize| {
            let h = |c: usize| (c as f32 / COLUMNS as f32).rem_euclid(1.0);
            (h(b) - h(a)).rem_euclid(1.0)
        };
        assert!((step(11, 0) - 1.0 / 12.0).abs() < 1e-6 && (step(5, 6) - 1.0 / 12.0).abs() < 1e-6);
        let distinct: std::collections::HashSet<_> = (0..COLUMNS).map(col).collect();
        assert_eq!(distinct.len(), COLUMNS);
        // It travels with time.
        assert_ne!(f, run(&c, 5.0, 0.0));
        // Hue 0 is red, a third of the way round is green.
        assert_eq!(hsv(0.0), [255, 0, 0]);
        assert_eq!(hsv(1.0 / 3.0), [0, 255, 0]);
        assert_eq!(hsv(2.0 / 3.0), [0, 0, 255]);
    }

    #[test]
    fn rainbow_wraps_across_the_seam_over_time() {
        // Whatever the time, the column behind column 0 (11) is exactly one step behind it on the colour wheel.
        let c = cfg(Effect::Rainbow);
        let phase = |t: f64| t * (0.03 + 0.37 * 0.5);
        for t in [0.0, 1.3, 7.9, 100.25] {
            let f = run(&c, t, 0.0);
            let want = |col: usize| scale(hsv((phase(t) + col as f64 / 12.0).rem_euclid(1.0) as f32), 1.0);
            assert_eq!(f[led_index(0, 3)], want(0), "t {t}");
            assert_eq!(f[led_index(11, 3)], want(11), "t {t}");
        }
    }

    #[test]
    fn wave_varies_by_row_not_by_column() {
        let f = run(&cfg(Effect::Wave), 1.0, 0.0);
        for r in 0..ROWS {
            row(&f, r); // asserts the same colour in every column
        }
        assert_ne!(row(&f, 0), row(&f, 4));
        // It moves: a later frame differs.
        assert_ne!(f, run(&cfg(Effect::Wave), 2.0, 0.0));
    }

    #[test]
    fn voice_fills_bottom_to_top() {
        let c = cfg(Effect::Voice);
        let base = |rgb: [u8; 3]| scale(rgb, VOICE_BASE);
        // Silent: nothing above the base glow, in any row.
        let silent = run(&c, 0.0, 0.0);
        for r in 0..ROWS {
            assert_eq!(row(&silent, r), base(zone(&c, r)), "row {r}");
        }

        // Half level: 4.5 rows, so rows 5..9 (the bottom zone) are full, row 4 is half lit, rows 0..4 stay at base.
        let mid = run(&c, 0.0, 0.5);
        for r in 5..ROWS {
            assert_eq!(row(&mid, r), BOTTOM, "row {r}");
        }
        for r in 0..4 {
            assert_eq!(row(&mid, r), base(TOP), "row {r}");
        }
        let half = row(&mid, 4);
        assert!(half[2] > base(MIX)[2] && half[2] < MIX[2], "{half:?}");

        // Full: all nine rows lit.
        let full = run(&c, 0.0, 1.0);
        for r in 0..ROWS {
            assert_eq!(row(&full, r), zone(&c, r), "row {r}");
        }
        assert_eq!(row(&full, 0), TOP);
        assert_eq!(row(&full, 8), BOTTOM);
        // Beyond full and below empty clamp.
        assert_eq!(run(&c, 0.0, 7.0), full);
        assert_eq!(run(&c, 0.0, -1.0), silent);
    }

    #[test]
    fn voice_partial_row_is_between_base_and_full() {
        let c = cfg(Effect::Voice);
        // Half a row of level lights half of the bottom row (row 8).
        let f = run(&c, 0.0, 0.5 / ROWS as f32);
        let b = row(&f, 8);
        assert!(b[2] > scale(BOTTOM, VOICE_BASE)[2] && b[2] < 250, "{b:?}");
        assert_eq!(row(&f, 7), scale(BOTTOM, VOICE_BASE));
    }

    #[test]
    fn mute_indicator_overrides_every_effect() {
        for e in EVERY {
            if e == Effect::Off {
                continue;
            }
            let mut c = cfg(e);
            c.brightness = 40;
            c.paint = Paint([[1, 2, 3]; LEDS]);
            let red = scale(MUTED, gain(40));
            assert!(red[0] > 0 && red[1] == 0 && red[2] == 0);
            let mut r = Renderer::new(3);
            assert!(r.render(&c, 1.0, 0.9, true).iter().all(|p| *p == red), "{e:?}");
            c.mute_indicator = false;
            let mut r = Renderer::new(3);
            let frame = r.render(&c, 1.0, 0.9, true);
            assert!(!frame.iter().all(|p| *p == red), "{e:?}");
        }
        // Off stays off, muted or not.
        let mut r = Renderer::new(3);
        assert!(r.render(&cfg(Effect::Off), 1.0, 0.9, true).iter().all(|p| *p == [0, 0, 0]));
    }

    #[test]
    fn level_mapping_and_smoothing() {
        assert_eq!(level_from_peak(0.0), 0.0);
        assert_eq!(level_from_peak(1.0), 1.0);
        let mid = level_from_peak(10f32.powf(-26.5 / 20.0));
        assert!((mid - 0.5).abs() < 0.01, "{mid}");
        // Attack is faster than release.
        let up = smooth(0.0, 1.0, 0.033);
        let down = 1.0 - smooth(1.0, 0.0, 0.033);
        assert!(up > 0.5 && down < 0.2 && up > down, "{up} {down}");
        assert_eq!(smooth(0.3, 0.3, 0.033), 0.3);
    }

    // ---------- the new effects ----------

    #[test]
    fn new_effects_are_finite_deterministic_and_alive() {
        for e in NEW {
            let c = cfg(e);
            let mut a = Renderer::new(42);
            let mut b = Renderer::new(42);
            let mut seen = std::collections::HashSet::new();
            for i in 0..400 {
                let t = i as f64 * STEP;
                let fa = a.render(&c, t, 0.0, false);
                let fb = b.render(&c, t, 0.0, false);
                assert_eq!(fa, fb, "{e:?} step {i}");
                seen.insert(fa);
            }
            let f = run(&c, 6.0, 0.0);
            assert!(total(&f) > 0, "{e:?} is dark");
            assert!(seen.len() > 50, "{e:?} barely moves ({} different frames of 400)", seen.len());
            // Nothing is NaN-black or stuck: the colours of a frame are not all the same.
            assert!(f.iter().any(|p| *p != f[0]), "{e:?} is one flat colour");
        }
    }

    #[test]
    fn effects_do_not_depend_on_the_frame_rate() {
        // 20 frames per second and 12 frames per second show the same motion after 8 s (state effects: statistically).
        for e in [Effect::Aurora, Effect::Plasma, Effect::Lava, Effect::Spiral, Effect::Comet] {
            let c = cfg(e);
            let at = |step: f64| {
                let mut r = Renderer::new(5);
                let mut f = r.render(&c, 0.0, 0.0, false);
                for i in 1..=(8.0 / step).round() as usize {
                    f = r.render(&c, i as f64 * step, 0.0, false);
                }
                f
            };
            assert_eq!(at(0.05), at(0.08333333333333333), "{e:?}");
        }
    }

    #[test]
    fn a_stall_does_not_jump_the_motion_ahead() {
        let c = cfg(Effect::Plasma);
        let mut r = Renderer::new(1);
        r.render(&c, 0.0, 0.0, false);
        let after_stall = r.render(&c, 3600.0, 0.0, false);
        let mut s = Renderer::new(1);
        s.render(&c, 0.0, 0.0, false);
        assert_eq!(after_stall, s.render(&c, MAX_DT, 0.0, false));
    }

    #[test]
    fn effects_start_clean_after_a_switch() {
        let mut r = Renderer::new(9);
        let mut c = cfg(Effect::Fire);
        for i in 0..100 {
            r.render(&c, i as f64 * STEP, 0.0, false);
        }
        c.effect = Effect::Rainbow;
        let first = r.render(&c, 5.0, 0.0, false);
        // The same as a renderer that never ran anything else: its phase starts at 0 and only this frame's step counts.
        let mut fresh = Renderer::new(9);
        fresh.render(&c, 4.95, 0.0, false);
        assert_eq!(first, fresh.render(&c, 5.0, 0.0, false), "the phase starts over");
        // Fire starts already burning (the warm-up), not from a cold dark mic.
        c.effect = Effect::Fire;
        let lit = r.render(&c, 5.05, 0.0, false);
        assert!(total(&lit) > 0 && lit[led_index(0, ROWS - 1)][0] > 100, "{lit:?}");
    }

    #[test]
    fn fire_is_hotter_at_the_bottom() {
        let c = cfg(Effect::Fire);
        let mut r = Renderer::new(11);
        let (mut bottom, mut top, mut middle) = (0u32, 0u32, 0u32);
        for i in 0..400 {
            let f = r.render(&c, i as f64 * STEP, 0.0, false);
            for col in 0..COLUMNS {
                bottom += f[led_index(col, ROWS - 1)].iter().map(|&b| b as u32).sum::<u32>();
                middle += f[led_index(col, 4)].iter().map(|&b| b as u32).sum::<u32>();
                top += f[led_index(col, 0)].iter().map(|&b| b as u32).sum::<u32>();
            }
        }
        assert!(bottom > middle && middle > top, "bottom {bottom}, middle {middle}, top {top}");
        assert!(bottom > top * 4, "bottom {bottom}, top {top}");
        // Colours run from red through orange to yellow: no blue to speak of.
        let f = run(&c, 4.0, 0.0);
        assert!(f.iter().all(|p| p[2] <= p[1].max(1) && p[1] <= p[0].max(1)), "{f:?}");
    }

    #[test]
    fn fire_columns_are_independent_but_blend_around_the_seam() {
        // Heat bleeds across the seam: the columns on both sides of column 11 -> 0 are as alike as any other pair.
        let c = cfg(Effect::Fire);
        let mut r = Renderer::new(13);
        let (mut seam, mut others) = (0u32, 0u32);
        for i in 0..400 {
            let f = r.render(&c, i as f64 * STEP, 0.0, false);
            let d = |a: usize, b: usize| -> u32 {
                (0..ROWS).map(|row| f[led_index(a, row)][0].abs_diff(f[led_index(b, row)][0]) as u32).sum()
            };
            seam += d(11, 0);
            others += (0..11).map(|col| d(col, col + 1)).sum::<u32>();
        }
        let mean = others as f32 / 11.0;
        assert!(seam as f32 <= mean * 1.3 && seam as f32 >= mean * 0.7, "seam {seam}, mean {mean}");
    }

    #[test]
    fn voice_makes_fire_burn_higher_and_brighter() {
        let mut c = cfg(Effect::Fire);
        c.voice = true;
        let quiet = run(&c, 6.0, 0.0);
        let loud = run(&c, 6.0, 1.0);
        assert!(total(&loud) > total(&quiet), "{} vs {}", total(&loud), total(&quiet));
        // The flames reach higher up: more light in the top rows.
        let top = |f: &Frame| -> u32 { (0..3).flat_map(|r| (0..COLUMNS).map(move |c| (c, r))).map(|(c, r)| f[led_index(c, r)].iter().map(|&b| b as u32).sum::<u32>()).sum() };
        assert!(top(&loud) > top(&quiet), "{} vs {}", top(&loud), top(&quiet));
        // Still visible in silence.
        assert!(total(&quiet) > 0);
        // Off: the level is ignored.
        c.voice = false;
        assert_eq!(run(&c, 6.0, 1.0), run(&c, 6.0, 0.0));
    }

    #[test]
    fn voice_toggle_changes_every_animated_effect_but_never_the_static_ones() {
        for e in ANIMATED {
            let mut c = cfg(e);
            let plain = run(&c, 4.0, 1.0);
            c.voice = true;
            let reacting = run(&c, 4.0, 1.0);
            assert_ne!(plain, reacting, "{e:?}");
            // In silence the effect is still there, just dimmer.
            let quiet = run(&c, 4.0, 0.0);
            assert!(total(&quiet) > 0, "{e:?}");
            assert!(total(&quiet) <= total(&reacting) + total(&reacting) / 2 || e == Effect::Breathing, "{e:?}");
        }
        for e in [Effect::Solid, Effect::Paint, Effect::Voice] {
            let mut c = cfg(e);
            c.paint = Paint([[9, 8, 7]; LEDS]);
            let plain = run(&c, 1.0, 1.0);
            c.voice = true;
            assert_eq!(plain, run(&c, 1.0, 1.0), "{e:?}");
        }
    }

    #[test]
    fn voice_brightens_twinkle_and_rain() {
        for e in [Effect::Twinkle, Effect::Rain] {
            let mut c = cfg(e);
            c.voice = true;
            let sum = |level: f32| -> u32 {
                let mut r = Renderer::new(21);
                (0..400).map(|i| total(&r.render(&c, i as f64 * STEP, level, false))).sum()
            };
            assert!(sum(1.0) > sum(0.0), "{e:?}");
        }
    }

    #[test]
    fn rain_and_twinkle_follow_the_seed() {
        for e in [Effect::Rain, Effect::Twinkle, Effect::Fire] {
            let c = cfg(e);
            assert_eq!(run_seeded(&c, 5.0, 0.0, 1), run_seeded(&c, 5.0, 0.0, 1), "{e:?}");
            assert_ne!(run_seeded(&c, 5.0, 0.0, 1), run_seeded(&c, 5.0, 0.0, 2), "{e:?}");
        }
    }

    #[test]
    fn rain_falls_down_with_a_tail_behind_the_head() {
        let c = cfg(Effect::Rain);
        let mut r = Renderer::new(4);
        let mut checked = 0;
        for i in 0..300 {
            let f = r.render(&c, i as f64 * STEP, 0.0, false);
            // In a column with a visible drop the brightest LED is the head, and the tail above it fades upwards.
            for col in 0..COLUMNS {
                let lum: Vec<u32> = (0..ROWS).map(|row| f[led_index(col, row)].iter().map(|&b| b as u32).sum()).collect();
                let max = *lum.iter().max().unwrap();
                if max < 300 {
                    continue;
                }
                let head = lum.iter().rposition(|&l| l == max).unwrap();
                if head >= 2 {
                    assert!(lum[head - 1] >= lum[head - 2], "tail of column {col}: {lum:?}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 20, "{checked}");
    }

    #[test]
    fn twinkle_lights_a_fraction_of_the_leds_over_a_dim_base() {
        let c = cfg(Effect::Twinkle);
        let mut r = Renderer::new(6);
        let mut lit_sum = 0usize;
        for i in 0..400 {
            let f = r.render(&c, i as f64 * STEP, 0.0, false);
            lit_sum += f.iter().filter(|p| p[0] > 60).count();
        }
        let mean = lit_sum as f32 / 400.0;
        // A third of the LEDs at most is brightly lit on average, and some of them always are.
        assert!(mean > 1.0 && mean < LEDS as f32 * 0.35, "{mean}");
        // The dark ones are not black: a dim wash of colour B.
        let f = run(&c, 3.0, 0.0);
        assert!(f.iter().any(|p| p[2] > 0 && p[2] < 60), "{f:?}");
        // A star that is almost black turns white.
        let mut dark = cfg(Effect::Twinkle);
        dark.upper = Rgb([5, 5, 5]);
        dark.lower = Rgb([0, 0, 0]);
        let f = run(&dark, 4.0, 0.0);
        assert!(f.iter().any(|p| p[0] > 100 && p[0] == p[1] && p[1] == p[2]), "no white star");
    }

    #[test]
    fn spiral_alternates_the_two_colours_diagonally() {
        let c = cfg(Effect::Spiral);
        let f = run(&c, 0.0, 0.0);
        // Both colours show, and the stripe moves from one row to the next (not the same in every row).
        assert!(f.contains(&TOP) || f.iter().any(|p| p[0] > 150), "colour A is missing");
        assert!(f.iter().any(|p| p[2] > 200), "colour B is missing");
        assert_ne!(f[led_index(0, 0)], f[led_index(0, 4)]);
        // It rotates.
        assert_ne!(f, run(&c, 2.0, 0.0));
        // With one colour in both fields the stripes run against a dark version of it.
        let mut one = cfg(Effect::Spiral);
        one.lower = one.upper;
        let f = run(&one, 0.0, 0.0);
        assert!(f.iter().any(|p| *p == TOP));
        assert!(f.iter().any(|p| p[0] < 40));
    }

    #[test]
    fn comet_has_a_bright_head_and_a_fading_tail() {
        let mut c = cfg(Effect::Comet);
        c.speed = 0;
        let f = run(&c, 0.0, 0.0);
        // At time 0 the head is on column 0 (the back).
        let lum = |col: usize| -> u32 { (0..ROWS).map(|r| f[led_index(col, r)].iter().map(|&b| b as u32).sum::<u32>()).sum() };
        assert!(lum(0) > lum(11) && lum(11) > lum(10) && lum(10) > lum(9), "{} {} {} {}", lum(0), lum(11), lum(10), lum(9));
        // The tail is long, but not all the way round: the far side is dark.
        assert_eq!(lum(6), 0);
        // The head is colour A, the end of the tail is colour B.
        let brightest = f.iter().max_by_key(|p| p.iter().map(|&b| b as u32).sum::<u32>()).unwrap();
        assert!(brightest[0] > brightest[2], "{brightest:?}");
        // It circles: after a while the head is elsewhere.
        assert_ne!(f, run(&c, 4.0, 0.0));
        // A louder voice (with the toggle on) lengthens the tail and speeds it up.
        c.voice = true;
        assert_ne!(run(&c, 4.0, 1.0), run(&c, 4.0, 0.0));
    }

    #[test]
    fn lava_blobs_are_colour_a_over_a_dim_colour_b() {
        let c = cfg(Effect::Lava);
        let f = run(&c, 5.0, 0.0);
        // Some LEDs are the bright colour A (mostly red), the rest a dim wash of colour B (mostly blue).
        assert!(f.iter().any(|p| p[0] > 150), "no blob");
        let dim = f.iter().filter(|p| p[0] < 10 && p[2] > 0 && p[2] <= 60).count();
        assert!(dim >= 20, "{dim} background LEDs");
        assert_ne!(f, run(&c, 8.0, 0.0));
    }

    #[test]
    fn aurora_is_green_teal_and_purple_and_never_dark() {
        let c = cfg(Effect::Aurora);
        let f = run(&c, 3.0, 0.0);
        // The user's colours play no part: it is green, teal and purple whatever they are.
        let mut other = cfg(Effect::Aurora);
        other.upper = Rgb([255, 0, 0]);
        other.lower = Rgb([255, 255, 0]);
        assert_eq!(f, run(&other, 3.0, 0.0));
        assert!(f.iter().all(|p| p[1] > 0 || p[2] > 0), "a dark LED");
        assert!(f.iter().all(|p| p[0] <= p[2].max(p[1]) + 1), "red must not dominate");
    }

    #[test]
    fn plasma_uses_the_whole_colour_wheel() {
        let c = cfg(Effect::Plasma);
        let mut hues = std::collections::HashSet::new();
        let mut r = Renderer::new(1);
        for i in 0..400 {
            for p in r.render(&c, i as f64 * STEP, 0.0, false) {
                hues.insert(if p[0] > p[1] && p[0] > p[2] { 0 } else if p[1] > p[2] { 1 } else { 2 });
            }
        }
        assert_eq!(hues.len(), 3);
    }

    /// The pure per-LED functions repeat every 12 columns, so nothing breaks where column 11 meets column 0.
    #[test]
    fn column_functions_are_periodic_around_the_mic() {
        let (a, b) = (rgbf(TOP), rgbf(BOTTOM));
        let close = |p: Rgbf, q: Rgbf| p.iter().zip(&q).all(|(x, y)| (x - y).abs() < 0.01);
        for phase in [0.0, 0.37, 3.1, 11.77] {
            for x in [-0.6, 0.0, 0.5, 3.3, 5.9, 11.4, 11.99] {
                for row in [0.0, 2.0, 4.5, 8.0] {
                    assert!(close(aurora_at(x, row, phase, 0.3), aurora_at(x + 12.0, row, phase, 0.3)), "aurora {x} {row}");
                    assert!(close(plasma_at(x, row, phase), plasma_at(x + 12.0, row, phase)), "plasma {x} {row}");
                    assert!(close(spiral_at(x, row, phase, a, b), spiral_at(x + 12.0, row, phase, a, b)), "spiral {x} {row}");
                    assert!(close(comet_at(x, row, phase, a, b, 5.5), comet_at(x - 12.0, row, phase, a, b, 5.5)), "comet {x} {row}");
                    assert!(close(lava_at(x, row, phase, a, b, 0.4), lava_at(x + 12.0, row, phase, a, b, 0.4)), "lava {x} {row}");
                }
            }
        }
    }

    /// Whatever the time, column 11 and column 0 differ about as much as any other two neighbours.
    #[test]
    fn rendered_seam_is_no_harder_than_any_other_join() {
        for e in [Effect::Aurora, Effect::Lava, Effect::Plasma, Effect::Spiral, Effect::Comet] {
            let c = cfg(e);
            let mut r = Renderer::new(1);
            let (mut seam, mut others) = (0u32, 0u32);
            for i in 0..1200 {
                let f = r.render(&c, i as f64 * 0.25, 0.0, false);
                let d = |a: usize, b: usize| -> u32 {
                    (0..ROWS).map(|row| (0..3).map(|ch| f[led_index(a, row)][ch].abs_diff(f[led_index(b, row)][ch]) as u32).sum::<u32>()).sum()
                };
                seam += d(11, 0);
                others += (0..11).map(|col| d(col, col + 1)).sum::<u32>();
            }
            let mean = others as f32 / 11.0;
            assert!(seam as f32 <= mean * 1.25 && seam as f32 >= mean * 0.75, "{e:?}: seam {seam}, other joins {mean}");
        }
    }

    // ---------- paint ----------

    #[test]
    fn paint_maps_led_indices_one_to_one() {
        let mut c = cfg(Effect::Paint);
        let mut grid = [[0u8; 3]; LEDS];
        for (i, p) in grid.iter_mut().enumerate() {
            *p = [i as u8 + 1, 200 - i as u8, (i * 2) as u8];
        }
        c.paint = Paint(grid);
        // Full brightness: every LED shows exactly the colour at its own index.
        assert_eq!(run(&c, 0.0, 0.0), grid);
        // The grid position is irrelevant: LED 45 is the top of column 5, whatever is painted there.
        assert_eq!(run(&c, 0.0, 0.0)[led_index(5, 0)], grid[45]);
        // Half brightness goes through the same gamma and floor as every other colour.
        c.brightness = 50;
        let f = run(&c, 0.0, 0.0);
        for i in 0..LEDS {
            assert_eq!(f[i], scale(grid[i], gain(50)), "led {i}");
        }
        c.brightness = 0;
        assert!(run(&c, 0.0, 0.0).iter().all(|p| *p == [0, 0, 0]));
        // Black stays black, and a painted dim colour keeps its channels at 1 or more.
        c.brightness = 1;
        let f = run(&c, 0.0, 0.0);
        assert!(f.iter().zip(&grid).all(|(p, g)| (0..3).all(|ch| (g[ch] == 0) == (p[ch] == 0) || g[ch] < 2)));
    }

    #[test]
    fn paint_is_static_and_ignores_the_zone_colours() {
        let mut c = cfg(Effect::Paint);
        c.paint = Paint([[10, 20, 30]; LEDS]);
        assert_eq!(run(&c, 0.0, 0.0), run(&c, 5.0, 0.8));
        assert!(run(&c, 0.0, 0.0).iter().all(|p| *p == [10, 20, 30]));
    }
}
