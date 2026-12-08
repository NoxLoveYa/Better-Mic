//! Renders the lighting effects into a frame of 108 RGB LEDs. Pure functions of (config, time, level, mute), so every
//! effect can be tested without a device. The LEDs form 12 columns around the mic of 9 rows (see `proto::led_index`);
//! the top zone is rows 0..4, the bottom zone rows 5..9 and the middle row 4 blends both colours. The config fields
//! `upper` and `lower` are the top and bottom colours.

use super::proto::{led_index, Frame, COLUMNS, LEDS, ROWS};
use super::{Config, Effect};

/// Unlit rows of the voice meter glow at this fraction of their colour.
const VOICE_BASE: f32 = 0.12;
const MUTED: [u8; 3] = [255, 0, 0];

/// The slider is perceptual (50 % should look half as bright), the LEDs are linear: gamma on the brightness factor only,
/// so the colours the user picked keep their hue.
const GAMMA: f32 = 2.2;
/// Breathing never goes fully dark; a floor this high keeps the bottom of the fade from stepping through 8-bit levels.
const BREATH_FLOOR: f32 = 0.08;

/// Linear gain for a brightness setting of 0..=100. Pure gamma would turn the lowest settings into black, so the
/// curve starts at 0.4 % (about one 8-bit step of a full colour); only 0 is truly off.
fn gain(brightness: u8) -> f32 {
    match brightness.min(100) {
        0 => 0.0,
        100 => 1.0,
        b => 0.004 + 0.996 * (b as f32 / 100.0).powf(GAMMA),
    }
}

pub fn render(cfg: &Config, t: f64, level: f32, muted: bool) -> Frame {
    let k = gain(cfg.brightness);
    let speed = cfg.speed.min(100) as f64 / 100.0;
    if muted && cfg.mute_indicator && cfg.effect != Effect::Off {
        return [scale(MUTED, k); LEDS];
    }
    let mut frame = [[0u8; 3]; LEDS];
    // Every effect goes through (column, row from the top), so the wiring order never leaks into the looks.
    for col in 0..COLUMNS {
        for row in 0..ROWS {
            let px = &mut frame[led_index(col, row)];
            match cfg.effect {
                Effect::Off => {}
                Effect::Solid => *px = scale(zone(cfg, row), k),
                Effect::Breathing => {
                    // One breath takes 5 s at speed 0 and 1 s at speed 100; it never goes fully dark.
                    let phase = t * (0.2 + 0.8 * speed);
                    let f = (0.5 - 0.5 * (phase * std::f64::consts::TAU).cos()) as f32;
                    *px = scale(zone(cfg, row), k * (BREATH_FLOOR + (1.0 - BREATH_FLOOR) * f));
                }
                Effect::Rainbow => {
                    // A horizontal band of hues travelling around the mic; column 11 -> 0 wraps seamlessly.
                    let phase = t * (0.03 + 0.37 * speed);
                    let hue = (phase + col as f64 / COLUMNS as f64).rem_euclid(1.0);
                    *px = scale(hsv(hue as f32), k);
                }
                Effect::Wave => {
                    // The hue changes from row to row, so the colours travel vertically (the same in every column).
                    let phase = t * (0.05 + 0.45 * speed);
                    *px = scale(hsv((phase - row as f64 / ROWS as f64).rem_euclid(1.0) as f32), k);
                }
                Effect::Voice => {
                    // The meter fills row by row from the bottom (row 8) up; the partial row is interpolated.
                    let filled = level.clamp(0.0, 1.0) * ROWS as f32;
                    let from_bottom = (ROWS - 1 - row) as f32;
                    let lit = (filled - from_bottom).clamp(0.0, 1.0);
                    *px = scale(zone(cfg, row), k * (VOICE_BASE + (1.0 - VOICE_BASE) * lit));
                }
            }
        }
    }
    frame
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

/// `rgb` times the linear gain `k`. A channel that has some light stays at 1 at least while `k` > 0, so dim colours
/// keep their hue instead of losing their small channels first.
fn scale(rgb: [u8; 3], k: f32) -> [u8; 3] {
    rgb.map(|c| {
        let v = (c as f32 * k).round().clamp(0.0, 255.0) as u8;
        if c > 0 && k > 0.0 { v.max(1) } else { v }
    })
}

/// Fully saturated colour at `h` (0..1 around the colour wheel).
fn hsv(h: f32) -> [u8; 3] {
    let x = (h * 6.0).rem_euclid(6.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [byte((x - 3.0).abs() - 1.0), byte(2.0 - (x - 2.0).abs()), byte(2.0 - (x - 4.0).abs())]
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
    use crate::quadcast::Rgb;

    fn cfg(effect: Effect) -> Config {
        Config {
            effect,
            upper: Rgb([200, 100, 0]),
            lower: Rgb([0, 50, 250]),
            brightness: 100,
            speed: 50,
            mute_indicator: true,
        }
    }

    const TOP: [u8; 3] = [200, 100, 0];
    const BOTTOM: [u8; 3] = [0, 50, 250];
    const MIX: [u8; 3] = [100, 75, 125];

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
        assert!(render(&cfg(Effect::Off), 1.0, 0.5, false).iter().all(|p| *p == [0, 0, 0]));
    }

    #[test]
    fn solid_has_top_bottom_and_blended_middle() {
        let f = render(&cfg(Effect::Solid), 0.0, 0.0, false);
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
        let f = render(&c, 0.0, 0.0, false);
        // Gamma: half brightness is well under half the light.
        let g = gain(50);
        assert!(g > 0.2 && g < 0.25, "{g}");
        assert_eq!(f[led_index(0, 0)], scale(TOP, g));
        assert_eq!(f[led_index(11, 8)], scale(BOTTOM, g));
        assert_eq!(gain(100), 1.0);
        assert_eq!(gain(0), 0.0);
        assert_eq!(gain(250), 1.0);
        c.brightness = 0;
        assert!(render(&c, 0.0, 0.0, false).iter().all(|p| *p == [0, 0, 0]));
        for e in [Effect::Breathing, Effect::Rainbow, Effect::Wave, Effect::Voice] {
            let mut c = cfg(e);
            let full: u32 = render(&c, 0.7, 0.6, false).iter().flatten().map(|&b| b as u32).sum();
            c.brightness = 50;
            let half: u32 = render(&c, 0.7, 0.6, false).iter().flatten().map(|&b| b as u32).sum();
            let want = full as f32 * gain(50);
            assert!(full > 0 && (half as f32 - want).abs() < LEDS as f32 * 3.0, "{e:?}: {half} vs {full}");
        }
    }

    #[test]
    fn dim_settings_still_light_the_leds() {
        let mut c = cfg(Effect::Solid);
        c.brightness = 1;
        let f = render(&c, 0.0, 0.0, false);
        let lit = f[led_index(0, 0)];
        assert!(lit[0] >= 1, "1 % must not be black: {lit:?}");
        // The small channel (100 vs 200) and the blue-only bottom keep their hue instead of dropping out.
        assert!(lit[1] >= 1 && lit[2] == 0, "{lit:?}");
        assert!(f[led_index(0, 8)][1] >= 1 && f[led_index(0, 8)][0] == 0);
        // Gain grows with the setting, and 0 % is black in every effect.
        assert!(gain(1) > 0.0 && gain(1) < gain(2) && gain(99) < 1.0);
        for e in [Effect::Solid, Effect::Breathing, Effect::Rainbow, Effect::Wave, Effect::Voice] {
            let mut c = cfg(e);
            c.brightness = 0;
            assert!(render(&c, 0.3, 0.6, false).iter().all(|p| *p == [0, 0, 0]), "{e:?}");
            c.mute_indicator = true;
            assert!(render(&c, 0.3, 0.6, true).iter().all(|p| *p == [0, 0, 0]), "{e:?} muted");
        }
        assert_eq!(scale([255, 1, 0], 0.001), [1, 1, 0]);
        assert_eq!(scale([255, 1, 0], 0.0), [0, 0, 0]);
    }

    #[test]
    fn render_is_deterministic_in_time() {
        for e in [Effect::Breathing, Effect::Rainbow, Effect::Wave, Effect::Voice] {
            let c = cfg(e);
            assert_eq!(render(&c, 3.25, 0.4, false), render(&c, 3.25, 0.4, false), "{e:?}");
        }
        let c = cfg(Effect::Rainbow);
        assert_ne!(render(&c, 0.0, 0.0, false), render(&c, 5.0, 0.0, false));
    }

    #[test]
    fn breathing_fades_between_dim_and_full() {
        let mut c = cfg(Effect::Breathing);
        c.speed = 0; // 5 s per breath
        let at = |t: f64| render(&c, t, 0.0, false)[led_index(0, 0)];
        let (dark, bright) = (at(0.0), at(2.5));
        // Dim but not off: the floor is 8 % of the colour.
        assert!(dark[0] > 0 && dark[0] <= 20, "{dark:?}");
        assert_eq!(bright, TOP);
        assert_eq!(at(5.0), dark);
    }

    #[test]
    fn rainbow_is_a_band_around_the_mic_and_cycles() {
        let c = cfg(Effect::Rainbow);
        let f = render(&c, 0.0, 0.0, false);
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
        assert_ne!(f, render(&c, 5.0, 0.0, false));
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
            let f = render(&c, t, 0.0, false);
            let want = |col: usize| scale(hsv((phase(t) + col as f64 / 12.0).rem_euclid(1.0) as f32), 1.0);
            assert_eq!(f[led_index(0, 3)], want(0), "t {t}");
            assert_eq!(f[led_index(11, 3)], want(11), "t {t}");
        }
    }

    #[test]
    fn wave_varies_by_row_not_by_column() {
        let f = render(&cfg(Effect::Wave), 1.0, 0.0, false);
        for r in 0..ROWS {
            row(&f, r); // asserts the same colour in every column
        }
        assert_ne!(row(&f, 0), row(&f, 4));
        // It moves: a later frame differs.
        assert_ne!(f, render(&cfg(Effect::Wave), 2.0, 0.0, false));
    }

    #[test]
    fn voice_fills_bottom_to_top() {
        let c = cfg(Effect::Voice);
        let base = |rgb: [u8; 3]| scale(rgb, VOICE_BASE);
        // Silent: nothing above the base glow, in any row.
        let silent = render(&c, 0.0, 0.0, false);
        for r in 0..ROWS {
            assert_eq!(row(&silent, r), base(zone(&c, r)), "row {r}");
        }

        // Half level: 4.5 rows, so rows 5..9 (the bottom zone) are full, row 4 is half lit, rows 0..4 stay at base.
        let mid = render(&c, 0.0, 0.5, false);
        for r in 5..ROWS {
            assert_eq!(row(&mid, r), BOTTOM, "row {r}");
        }
        for r in 0..4 {
            assert_eq!(row(&mid, r), base(TOP), "row {r}");
        }
        let half = row(&mid, 4);
        assert!(half[2] > base(MIX)[2] && half[2] < MIX[2], "{half:?}");

        // Full: all nine rows lit.
        let full = render(&c, 0.0, 1.0, false);
        for r in 0..ROWS {
            assert_eq!(row(&full, r), zone(&c, r), "row {r}");
        }
        assert_eq!(row(&full, 0), TOP);
        assert_eq!(row(&full, 8), BOTTOM);
        // Beyond full and below empty clamp.
        assert_eq!(render(&c, 0.0, 7.0, false), full);
        assert_eq!(render(&c, 0.0, -1.0, false), silent);
    }

    #[test]
    fn voice_partial_row_is_between_base_and_full() {
        let c = cfg(Effect::Voice);
        // Half a row of level lights half of the bottom row (row 8).
        let f = render(&c, 0.0, 0.5 / ROWS as f32, false);
        let b = row(&f, 8);
        assert!(b[2] > scale(BOTTOM, VOICE_BASE)[2] && b[2] < 250, "{b:?}");
        assert_eq!(row(&f, 7), scale(BOTTOM, VOICE_BASE));
    }

    #[test]
    fn mute_indicator_overrides_every_effect() {
        for e in [Effect::Solid, Effect::Breathing, Effect::Rainbow, Effect::Wave, Effect::Voice] {
            let mut c = cfg(e);
            c.brightness = 40;
            let red = scale(MUTED, gain(40));
            assert!(red[0] > 0 && red[1] == 0 && red[2] == 0);
            assert!(render(&c, 1.0, 0.9, true).iter().all(|p| *p == red), "{e:?}");
            c.mute_indicator = false;
            assert_ne!(render(&c, 1.0, 0.9, true)[0], red, "{e:?}");
        }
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
}
