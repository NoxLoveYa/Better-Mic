//! Hardware smoke test for the QuadCast 2 S LED protocol:
//!   cargo run --example quadcast_probe
//! Lists every HID collection of the controller (03F0:02B5), finds the first vendor one that accepts frames, prints
//! whether its report descriptor declares report IDs and all 64 bytes of each ACK of the first frame, then shows solid
//! red (3 s), top green / bottom blue with a blended middle row (3 s), a row sweep from the top row 0 to the bottom
//! row 8 (1 s per row), a sweep around the mic through the 12 columns (0.5 s each, column 0 at the back) and a 3 s
//! frame-timing run (min / avg / max time per frame) before letting go, so the mic returns to its own lighting.
//! The LEDs are 12 columns x 9 rows wired serpentine (see `proto::led_index`).
//!   cargo run --example quadcast_probe order [col]
//! instead walks one LED through two neighbouring columns, to check the wiring order.

#[path = "../src/quadcast/proto.rs"]
#[allow(dead_code)]
mod proto;

use hidapi::HidApi;
use proto::{led_index, Frame, COLUMNS, LEDS, ROWS};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn solid(rgb: [u8; 3]) -> Frame {
    [rgb; LEDS]
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

/// Keeps resending `frame` (the mic reverts to its own effect when frames stop) for `ms` milliseconds.
fn hold(link: &mut proto::Link, frame: &Frame, ms: u64) -> Result<(), String> {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        let t = Instant::now();
        proto::send_frame(&mut link.dev, frame, link.report_ids).map_err(|e| e.to_string())?;
        sleep(proto::frame_gap(10, t.elapsed()));
    }
    Ok(())
}

/// Sends frames at 30 fps for about 3 s and prints how long each send_frame (7 packets, each ACKed) took. The LED
/// thread lowers its rate when the average goes over `proto::SLOW_FRAME_MS`.
fn timing(link: &mut proto::Link) -> Result<(), String> {
    println!("frame timing: 30 fps for 3 s");
    let frame = solid([0, 40, 40]);
    let end = Instant::now() + Duration::from_secs(3);
    let (mut min, mut max, mut total, mut n) = (f64::MAX, 0f64, 0f64, 0u32);
    while Instant::now() < end {
        let t = Instant::now();
        proto::send_frame(&mut link.dev, &frame, link.report_ids).map_err(|e| e.to_string())?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        (min, max, total, n) = (min.min(ms), max.max(ms), total + ms, n + 1);
        sleep(proto::frame_gap(30, t.elapsed()));
    }
    if n > 0 {
        println!("  {n} frames: min {min:.1} ms, avg {:.1} ms, max {max:.1} ms (slow above {} ms)", total / n as f64, proto::SLOW_FRAME_MS);
    }
    Ok(())
}

fn main() {
    let api = HidApi::new().expect("hidapi init");
    println!("== HID collections of 03F0:02B5 ==");
    let all = proto::all_collections(&api);
    if all.is_empty() {
        println!("none found: is the QuadCast 2 S plugged in?");
        return;
    }
    for d in &all {
        println!("  {}", proto::describe(d));
    }
    let cols = proto::collections(&api, None);
    println!("== vendor collections (usage page 0xFF00 and up), in the order they are tried ==");
    if cols.is_empty() {
        println!("none: the mic exposes no vendor-defined collection");
        return;
    }
    for d in &cols {
        println!("  {}", proto::describe(d));
    }

    let red = solid([255, 0, 0]);
    let mut link = None;
    println!("\n== trying each collection with a solid red frame ==");
    for d in &cols {
        print!("  {} -> ", proto::describe(d));
        let mut dev = match d.open_device(&api) {
            Ok(dev) => dev,
            Err(e) => {
                println!("open failed: {e}");
                continue;
            }
        };
        let mut desc = [0u8; 4096];
        let (n, desc_note) = match dev.get_report_descriptor(&mut desc) {
            Ok(n) => (n, format!("descriptor {n} bytes: {}", hex(&desc[..n.min(48)]))),
            Err(e) => (0, format!("descriptor unavailable ({e}), assuming no report IDs")),
        };
        let ids = proto::report_ids_in(&desc[..n]);
        let report_ids = !ids.is_empty();
        println!("opened; {desc_note}");
        println!("      report IDs declared: {report_ids} {ids:02X?}");
        match proto::send_frame(&mut dev, &red, report_ids) {
            Ok(sent) => {
                // All 64 bytes: shows whether a data packet's index is echoed after byte 15.
                println!("      frame OK, {} stray ACK(s) were waiting; ACKs (all 64 bytes each):", sent.stray);
                for (i, a) in sent.acks.iter().enumerate() {
                    println!("        packet {i}: {}", hex(a));
                }
                link = Some(proto::Link { dev, report_ids, desc: proto::describe(d), path: d.path().to_owned() });
                break;
            }
            Err(e) => println!("      frame failed: {e}"),
        }
    }
    let Some(mut link) = link else {
        println!("\nNo collection accepted a frame.");
        return;
    };
    println!("\nUsing: {}\n       report IDs declared: {}", link.desc, link.report_ids);

    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "order") {
        // Single-LED walk over two groups of 9 starting at column `col` (default 5, which should face the front),
        // 0.5 s each: shows which end of a column comes first and whether the next column runs the same way or back
        // (serpentine). The first LED of the walk stays red as a marker; the two columns glow dim blue so they're easy
        // to find.
        let col: usize = args.get(pos + 1).and_then(|s| s.parse().ok()).unwrap_or(5).min(COLUMNS - 2);
        let start = col * ROWS;
        let span = 2 * ROWS;
        println!(
            "order walk: columns {col} and {}, one white LED steps through LEDs {start}..{}, 0.5 s each (red = LED {start})",
            col + 1,
            start + span - 1
        );
        let mut walk = || -> Result<(), String> {
            for i in start..start + span {
                let mut f = solid([0, 0, 0]);
                f[start..start + span].fill([0, 0, 40]);
                f[start] = [255, 0, 0];
                f[i] = [255, 255, 255];
                let end = Instant::now() + Duration::from_millis(500);
                while Instant::now() < end {
                    let t = Instant::now();
                    proto::send_frame(&mut link.dev, &f, link.report_ids).map_err(|e| e.to_string())?;
                    sleep(proto::frame_gap(10, t.elapsed()));
                }
            }
            Ok(())
        };
        match walk() {
            Ok(()) => println!("done; letting go so the mic returns to its own lighting"),
            Err(e) => println!("write failed mid-run: {e}"),
        }
        return;
    }

    let mut steps = || -> Result<(), String> {
        println!("solid red, 3 s");
        hold(&mut link, &red, 3000)?;
        println!("top green (rows 0-3) / bottom blue (rows 5-8) / blended middle row 4, 3 s");
        let mut split = solid([0, 0, 0]);
        for col in 0..COLUMNS {
            for row in 0..ROWS {
                split[led_index(col, row)] = match row.cmp(&(ROWS / 2)) {
                    std::cmp::Ordering::Less => [0, 255, 0],
                    std::cmp::Ordering::Equal => [0, 128, 128],
                    std::cmp::Ordering::Greater => [0, 0, 255],
                };
            }
        }
        hold(&mut link, &split, 3000)?;
        println!("row sweep: white row moves from row 0 (top) to row {}, 1 s per row", ROWS - 1);
        for row in 0..ROWS {
            let mut f = solid([0, 0, 0]);
            for col in 0..COLUMNS {
                f[led_index(col, row)] = [255, 255, 255];
            }
            hold(&mut link, &f, 1000)?;
        }
        println!("column sweep: white column moves around the mic from column 0 (back) to {}, 0.5 s per column", COLUMNS - 1);
        for col in 0..COLUMNS {
            let mut f = solid([0, 0, 0]);
            for row in 0..ROWS {
                f[led_index(col, row)] = [255, 255, 255];
            }
            hold(&mut link, &f, 500)?;
        }
        timing(&mut link)
    };
    match steps() {
        Ok(()) => println!("done; letting go so the mic returns to its own lighting"),
        Err(e) => println!("write failed mid-run: {e}"),
    }
}
