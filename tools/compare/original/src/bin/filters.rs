//! filters <in.f32> <chain.json> <out.f32>: runs the filters of Better Mic 0.3.0 over raw 48 kHz samples.
#![allow(dead_code)]
#[path = "../../../../../out/original/src-tauri/src/dsp/mod.rs"]
mod dsp;
use dsp::{Chain, FilterCfg, FRAME};
use std::time::Instant;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let raw = std::fs::read(&a[1]).unwrap();
    let x: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let cfg: Vec<FilterCfg> = serde_json::from_str(&std::fs::read_to_string(&a[2]).unwrap()).unwrap();
    let mut c = Chain::default();
    c.apply(cfg);
    let mut out = Vec::new();
    let (mut worst, t0) = (0u128, Instant::now());
    for f in x.chunks_exact(FRAME) {
        let mut b = f.to_vec();
        let t = Instant::now();
        c.process(&mut b);
        worst = worst.max(t.elapsed().as_nanos());
        for s in b { out.extend_from_slice(&s.to_le_bytes()); }
    }
    let n = x.len() / FRAME;
    println!("frames {n} mean_ns {} worst_ns {worst}", t0.elapsed().as_nanos() / n as u128);
    std::fs::write(&a[3], out).unwrap();
}
