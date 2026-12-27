//! Stands in for tauri: events go to the terminal.
#[derive(Clone)]
pub struct AppHandle;
pub trait Emitter { fn emit<T: serde::Serialize>(&self, e: &str, p: T) -> Result<(), ()>; }
impl Emitter for AppHandle { fn emit<T: serde::Serialize>(&self, e: &str, p: T) -> Result<(), ()> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if e != "meter" || N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 30 == 0 { eprintln!("{e} {}", serde_json::to_string(&p).unwrap()); }
    Ok(())
} }