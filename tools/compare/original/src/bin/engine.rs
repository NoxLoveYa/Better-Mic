//! engine <seconds> <from part> <to part> <chain.json>: runs the engine of Better Mic 0.3.0. `from` may be an output (loopback).
#![allow(dead_code)]
#[path = "../../../../../out/original/src-tauri/src/dsp/mod.rs"]
mod dsp;
#[path = "../../../../../out/original/src-tauri/src/audio/mod.rs"]
mod audio;
use std::sync::{Arc, atomic::{AtomicBool, AtomicU32}};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let d = audio::list_devices().unwrap();
    let find = |v: &Vec<audio::DeviceInfo>, p: &str| v.iter().find(|x| x.name.to_lowercase().contains(&p.to_lowercase())).map(|x| x.id.clone());
    let from = find(&d.inputs, &a[2]).or_else(|| find(&d.outputs, &a[2]));
    let to = find(&d.outputs, &a[3]);
    let cfg = serde_json::from_str(&std::fs::read_to_string(&a[4]).unwrap()).unwrap();
    let f = || Arc::new(AtomicBool::new(false));
    let e = audio::engine::start(tauri::AppHandle, from, to, cfg, f(), f(), Arc::new(AtomicU32::new(0)));
    match e { Ok(e) => { std::thread::sleep(std::time::Duration::from_secs(a[1].parse().unwrap())); e.stop() } Err(e) => eprintln!("failed: {e}") }
}