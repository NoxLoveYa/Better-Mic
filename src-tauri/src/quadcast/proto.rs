//! QuadCast 2 S lighting protocol over USB HID: packet building, ACK checks and finding the right HID collection.
//! Standalone (std + hidapi only) so `examples/quadcast_probe.rs` can include this file as it is.

use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::ffi::{CStr, CString};
use std::time::{Duration, Instant};

pub const VID: u16 = 0x03F0;
/// The LED controller, a separate USB device from the audio interface (03F0:0D84).
pub const PID: u16 = 0x02B5;

pub const LEDS: usize = 108;
/// The LEDs form 12 columns around the cylindrical body (column 0 at the back, column 5 and 6 at the front) of 9 rows.
pub const COLUMNS: usize = 12;
pub const ROWS: usize = 9;

/// Column `c` holds LEDs `c*9..c*9+9`. The columns are wired serpentine: odd columns run top to bottom, even columns
/// bottom to top (measured on hardware: LED 45 is the top of column 5, LED 54 the bottom of column 6).
fn runs_down(col: usize) -> bool {
    col % 2 == 1
}

/// The LED at column `col` (0..COLUMNS) and row `row_from_top` (0..ROWS).
pub fn led_index(col: usize, row_from_top: usize) -> usize {
    debug_assert!(col < COLUMNS && row_from_top < ROWS);
    let k = if runs_down(col) { row_from_top } else { ROWS - 1 - row_from_top };
    col * ROWS + k
}

/// The (column, row from the top) of LED `i`; the inverse of `led_index`.
pub fn led_pos(i: usize) -> (usize, usize) {
    debug_assert!(i < LEDS);
    let (col, k) = (i / ROWS, i % ROWS);
    (col, if runs_down(col) { k } else { ROWS - 1 - k })
}

pub type Frame = [[u8; 3]; LEDS];

pub const PACKET: usize = 64;
const PER_PACKET: usize = 20;
const DATA_PACKETS: usize = 6;
const ACK_TIMEOUT_MS: i32 = 100;

/// One frame is a header packet followed by six data packets.
pub fn build_packets(frame: &Frame) -> [[u8; PACKET]; DATA_PACKETS + 1] {
    let mut out = [[0u8; PACKET]; DATA_PACKETS + 1];
    out[0][..3].copy_from_slice(&[0x44, 0x01, 0x06]);
    for idx in 0..DATA_PACKETS {
        let p = &mut out[idx + 1];
        p[..4].copy_from_slice(&[0x44, 0x02, idx as u8, 0x00]);
        for slot in 0..PER_PACKET {
            // The 6 x 20 = 120 slots cover the 108 LEDs; the rest stay black.
            if let Some(rgb) = frame.get(idx * PER_PACKET + slot) {
                p[4 + slot * 3..7 + slot * 3].copy_from_slice(rgb);
            }
        }
    }
    out
}

/// What goes to `hid_write`. Without report IDs in the descriptor, Windows wants a leading 0x00 report ID in
/// front of the 64 bytes (the 0x44 is data). With report IDs declared, the packet already starts with its ID.
pub fn wire(packet: &[u8; PACKET], report_ids: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(PACKET + 1);
    if !report_ids {
        v.push(0x00);
    }
    v.extend_from_slice(packet);
    v
}

/// The report IDs a HID report descriptor declares (Report ID global items, prefix 0x85 plus size bits), in order.
pub fn report_ids_in(desc: &[u8]) -> Vec<u8> {
    let (mut i, mut ids) = (0, Vec::new());
    while i < desc.len() {
        let b = desc[i];
        if b == 0xFE {
            // Long item: prefix, data size, tag, data.
            i += 3 + desc.get(i + 1).copied().unwrap_or(0) as usize;
            continue;
        }
        if b & 0xFC == 0x84 {
            ids.push(desc.get(i + 1).copied().unwrap_or(0));
        }
        i += 1 + match b & 3 {
            3 => 4,
            n => n as usize,
        };
    }
    ids
}

/// Whether a HID report descriptor declares any report ID.
pub fn declares_report_ids(desc: &[u8]) -> bool {
    !report_ids_in(desc).is_empty()
}

/// The firmware acknowledges in one of two shapes, depending on its version: 0xFF with the command echoed at
/// bytes 14..16, or 0x45 with the command's second byte at byte 1.
/// The packet index is not echoed anywhere (full 64-byte ACKs from a QuadCast 2 S, controller interface 1, are
/// `FF 01 00.. 44 0X 00..`), so an ACK can't be tied to one data packet; stray-ACK counting covers other writers.
pub fn is_ack(rsp: &[u8], cmd: [u8; 2]) -> bool {
    let echoed = rsp.len() >= 16 && rsp[0] == 0xFF && rsp[14] == cmd[0] && rsp[15] == cmd[1];
    let short = rsp.len() >= 2 && rsp[0] == 0x45 && rsp[1] == cmd[1];
    echoed || short
}

/// Whether `rsp` looks like the ACK of any lighting command (header 0x44 0x01 or data 0x44 0x02).
fn is_any_ack(rsp: &[u8]) -> bool {
    [[0x44, 0x01], [0x44, 0x02]].into_iter().any(|cmd| is_ack(rsp, cmd))
}

/// ACKs that show up while we haven't written anything mean another app (NGENUITY, OpenRGB) is driving the LEDs:
/// Windows queues the controller's replies to every open handle of the collection. This looks at the last
/// `STRAY_WINDOW` frames, so a slow writer (a frame is about 59 ms here, a writer at 10 fps or less leaves some of our
/// frames clean) still shows up.
#[derive(Default)]
pub struct StrayTracker {
    /// One bit per recent frame, newest in bit 0: set when that frame had stray ACKs.
    recent: u8,
    /// Frames in a row without stray ACKs.
    clean: u32,
}

/// How many of the last `STRAY_WINDOW` frames must have had stray ACKs for the device to count as contended.
pub const STRAY_FRAMES: u32 = 3;
pub const STRAY_WINDOW: u32 = 6;

impl StrayTracker {
    /// Records one frame's stray count; true once `STRAY_FRAMES` of the last `STRAY_WINDOW` frames had some.
    pub fn frame(&mut self, stray: usize) -> bool {
        let hit = stray > 0;
        self.recent = ((self.recent << 1) | hit as u8) & ((1u8 << STRAY_WINDOW) - 1);
        self.clean = if hit { 0 } else { self.clean.saturating_add(1) };
        self.recent.count_ones() >= STRAY_FRAMES
    }

    /// Frames in a row without any stray ACK.
    pub fn clean_frames(&self) -> u32 {
        self.clean
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub trait Port {
    fn write(&mut self, data: &[u8]) -> Result<(), String>;
    /// Returns the number of bytes read; 0 means the timeout passed with nothing to read.
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String>;
}

impl Port for HidDevice {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        HidDevice::write(self, data).map(|_| ()).map_err(|e| e.to_string())
    }

    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        self.read_timeout(buf, timeout_ms).map_err(|e| e.to_string())
    }
}

/// Each response (up to 64 bytes, zero padded), in packet order (the probe prints them).
pub type Acks = Vec<[u8; PACKET]>;

/// A frame that went through.
#[derive(Debug, PartialEq)]
pub struct Sent {
    pub acks: Acks,
    /// ACK-shaped reports that were already waiting before this frame wrote anything: someone else's.
    pub stray: usize,
}

#[derive(Debug, PartialEq)]
pub enum FrameError {
    /// The device didn't take a write or a read: it is gone or the handle is dead, so reopen.
    Io(String),
    /// A packet was written but never acknowledged: most likely another app is driving the LEDs.
    NoAck(usize),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Io(e) => f.write_str(e),
            Self::NoAck(n) => write!(f, "no ACK for packet {n}"),
        }
    }
}

impl From<String> for FrameError {
    fn from(e: String) -> Self {
        Self::Io(e)
    }
}

/// Sends one frame and waits for each packet's ACK. Stale input reports are drained first, otherwise the firmware
/// may stop accepting; the ACK-shaped ones among them are counted in `Sent::stray`.
pub fn send_frame(port: &mut dyn Port, frame: &Frame, report_ids: bool) -> Result<Sent, FrameError> {
    let mut buf = [0u8; PACKET + 1];
    let mut stray = 0;
    for _ in 0..64 {
        let len = port.read(&mut buf, 0)?;
        if len == 0 {
            break;
        }
        if is_any_ack(&buf[..len]) {
            stray += 1;
        }
    }
    let mut acks = Acks::new();
    for (n, packet) in build_packets(frame).iter().enumerate() {
        port.write(&wire(packet, report_ids))?;
        let start = Instant::now();
        // Skip unrelated input reports until this packet's ACK shows up.
        let rsp = loop {
            let left = ACK_TIMEOUT_MS - start.elapsed().as_millis() as i32;
            if left <= 0 {
                return Err(FrameError::NoAck(n));
            }
            let len = port.read(&mut buf, left)?;
            if len == 0 {
                return Err(FrameError::NoAck(n));
            }
            if is_ack(&buf[..len], [packet[0], packet[1]]) {
                break &buf[..len];
            }
        };
        let mut head = [0u8; PACKET];
        let k = rsp.len().min(PACKET);
        head[..k].copy_from_slice(&rsp[..k]);
        acks.push(head);
    }
    Ok(Sent { acks, stray })
}

/// Reads whatever arrives for `listen` without writing anything and counts the ACK-shaped reports: another app's.
pub fn count_strays(port: &mut dyn Port, listen: Duration) -> Result<usize, String> {
    let mut buf = [0u8; PACKET + 1];
    let (deadline, mut stray) = (Instant::now() + listen, 0);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let len = port.read(&mut buf, left.as_millis().max(1) as i32)?;
        if len == 0 {
            // The read waited out its timeout.
            break;
        }
        if is_any_ack(&buf[..len]) {
            stray += 1;
        }
    }
    Ok(stray)
}

/// When a HID collection is tried, or None if it must never be opened. Only vendor-defined pages (0xFF00 and up) can
/// carry the lighting protocol; the standard mouse/keyboard/consumer collections belong to Windows. The collection that
/// worked last time goes first, then the lighting collection (page 0xFF13, usage 0xFF00: interface 1 on a QuadCast 2 S),
/// then other 0xFF13 collections (interface 0 has that page too but never ACKs), then the other vendor pages.
pub fn priority(usage_page: u16, usage: u16, preferred: bool) -> Option<u8> {
    match (usage_page, usage) {
        _ if usage_page < 0xFF00 => None,
        _ if preferred => Some(0),
        (0xFF13, 0xFF00) => Some(1),
        (0xFF13, _) => Some(2),
        _ => Some(3),
    }
}

/// Every HID collection of the controller, standard ones included (for the log).
pub fn all_collections(api: &HidApi) -> Vec<&DeviceInfo> {
    api.device_list().filter(|d| d.vendor_id() == VID && d.product_id() == PID).collect()
}

/// The vendor collections of the controller, in the order they should be tried.
pub fn collections<'a>(api: &'a HidApi, preferred: Option<&CStr>) -> Vec<&'a DeviceInfo> {
    let mut v: Vec<(u8, &DeviceInfo)> = all_collections(api)
        .into_iter()
        .filter_map(|d| priority(d.usage_page(), d.usage(), preferred == Some(d.path())).map(|p| (p, d)))
        .collect();
    v.sort_by_key(|(p, d)| (*p, d.interface_number()));
    v.into_iter().map(|(_, d)| d).collect()
}

pub fn describe(d: &DeviceInfo) -> String {
    format!(
        "interface {} usage_page 0x{:04X} usage 0x{:04X} path {}",
        d.interface_number(),
        d.usage_page(),
        d.usage(),
        d.path().to_string_lossy()
    )
}

/// An open collection that took a frame.
pub struct Link {
    pub dev: HidDevice,
    pub report_ids: bool,
    pub desc: String,
    /// The HID path, tried first on the next connect.
    pub path: CString,
}

#[derive(Debug, PartialEq)]
pub enum ConnectError {
    /// Another app's ACKs showed up while we only listened: nothing was written.
    Contended,
    Failed(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Contended => f.write_str("another app is driving the LEDs"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

/// Opens the controller's vendor collections in priority order (`preferred`, the path that worked before, first) and
/// keeps the first one that accepts `first`. With a non-zero `listen`, each opened collection is only listened to for
/// that long first, and stray ACKs end the attempt before anything is written (no flash of our colours on a mic that
/// another app is driving).
pub fn connect(api: &HidApi, first: &Frame, preferred: Option<&CStr>, listen: Duration) -> Result<Link, ConnectError> {
    let mut last = String::from("no vendor HID collection found");
    for info in collections(api, preferred) {
        let mut dev = match info.open_device(api) {
            Ok(d) => d,
            Err(e) => {
                last = format!("{}: {e}", describe(info));
                continue;
            }
        };
        if !listen.is_zero() {
            match count_strays(&mut dev, listen) {
                Ok(0) => {}
                Ok(_) => return Err(ConnectError::Contended),
                Err(e) => {
                    last = format!("{}: {e}", describe(info));
                    continue;
                }
            }
        }
        let mut desc = [0u8; 4096];
        let report_ids = dev.get_report_descriptor(&mut desc).map(|n| declares_report_ids(&desc[..n])).unwrap_or(false);
        match send_frame(&mut dev, first, report_ids) {
            Ok(_) => return Ok(Link { dev, report_ids, desc: describe(info), path: info.path().to_owned() }),
            Err(e) => last = format!("{}: {e}", describe(info)),
        }
    }
    Err(ConnectError::Failed(last))
}

pub fn present(api: &HidApi) -> bool {
    api.device_list().any(|d| d.vendor_id() == VID && d.product_id() == PID)
}

/// Pause between two frames at `fps`, minus the time the frame itself took.
pub fn frame_gap(fps: u32, spent: Duration) -> Duration {
    Duration::from_millis(1000 / fps.max(1) as u64).saturating_sub(spent)
}

/// Average frame time above which the frame rate is lowered.
pub const SLOW_FRAME_MS: f32 = 30.0;

/// The rate to run at: `base`, unless frames take longer than `SLOW_FRAME_MS` on average, then whatever leaves some
/// headroom (at least 1, never above `base`). Frames that take longer than the pacing allows simply run back to back.
pub fn fit_fps(base: u32, avg_frame_ms: f32) -> u32 {
    if avg_frame_ms <= SLOW_FRAME_MS {
        return base;
    }
    ((1000.0 / (avg_frame_ms * 1.25)) as u32).clamp(1, base.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Frame {
        let mut f = [[0u8; 3]; LEDS];
        for (i, px) in f.iter_mut().enumerate() {
            *px = [i as u8 + 1, 100 + i as u8 % 50, 200 - i as u8 % 50];
        }
        f
    }

    #[test]
    fn header_packet() {
        let p = build_packets(&gradient());
        assert_eq!(p.len(), 7);
        assert_eq!(&p[0][..4], &[0x44, 0x01, 0x06, 0x00]);
        assert!(p[0][4..].iter().all(|&b| b == 0));
    }

    #[test]
    fn data_packet_headers_and_indices() {
        let p = build_packets(&gradient());
        for idx in 0..6 {
            assert_eq!(&p[idx + 1][..4], &[0x44, 0x02, idx as u8, 0x00]);
        }
    }

    #[test]
    fn rgb_placement() {
        let f = gradient();
        let p = build_packets(&f);
        for led in 0..LEDS {
            let (pk, slot) = (led / 20 + 1, led % 20);
            assert_eq!(&p[pk][4 + slot * 3..7 + slot * 3], &f[led], "led {led}");
        }
        // The 12 slots past LED 107 stay black.
        assert!(p[6][4 + 8 * 3..].iter().all(|&b| b == 0));
    }

    #[test]
    fn serpentine_geometry() {
        assert_eq!(LEDS, COLUMNS * ROWS);
        // Column 5 runs top to bottom, column 6 bottom to top (measured on the mic).
        assert_eq!(led_pos(45), (5, 0));
        assert_eq!(led_pos(53), (5, 8));
        assert_eq!(led_pos(54), (6, 8));
        assert_eq!(led_pos(62), (6, 0));
        // Column 0 (the back) runs bottom to top like every even column.
        assert_eq!(led_pos(0), (0, 8));
        assert_eq!(led_pos(8), (0, 0));
        assert_eq!(led_index(5, 0), 45);
        assert_eq!(led_index(6, 8), 54);
    }

    #[test]
    fn led_index_and_pos_round_trip() {
        let mut seen = [false; LEDS];
        for i in 0..LEDS {
            let (col, row) = led_pos(i);
            assert!(col < COLUMNS && row < ROWS, "led {i}");
            assert_eq!(led_index(col, row), i);
            seen[i] = true;
        }
        assert!(seen.iter().all(|&s| s));
        for col in 0..COLUMNS {
            for row in 0..ROWS {
                assert_eq!(led_pos(led_index(col, row)), (col, row));
            }
        }
    }

    #[test]
    fn report_id_prefix() {
        let pk = build_packets(&gradient())[2];
        let plain = wire(&pk, false);
        assert_eq!(plain.len(), 65);
        assert_eq!(plain[0], 0x00);
        assert_eq!(plain[1], 0x44);
        assert_eq!(&plain[1..], &pk[..]);
        let with_ids = wire(&pk, true);
        assert_eq!(with_ids.len(), 64);
        assert_eq!(&with_ids[..], &pk[..]);
    }

    #[test]
    fn descriptor_report_id_detection() {
        // Vendor page, usage, collection, 64-byte input and output reports: no report IDs.
        let plain = [0x06, 0x13, 0xFF, 0x09, 0x00, 0xA1, 0x01, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95, 0x40, 0x09, 0x01, 0x81, 0x02, 0xC0];
        assert!(!declares_report_ids(&plain));
        let mut with = plain[..7].to_vec();
        with.extend_from_slice(&[0x85, 0x44]);
        with.extend_from_slice(&plain[7..]);
        assert!(declares_report_ids(&with));
        assert_eq!(report_ids_in(&with), vec![0x44]);
        // 0x85 as the data byte of another item is not a Report ID.
        assert!(!declares_report_ids(&[0x15, 0x85, 0xC0]));
    }

    #[test]
    fn ack_shapes() {
        let mut echoed = [0u8; 64];
        echoed[0] = 0xFF;
        echoed[14] = 0x44;
        echoed[15] = 0x02;
        assert!(is_ack(&echoed, [0x44, 0x02]));
        assert!(!is_ack(&echoed, [0x44, 0x01]));
        let mut short = [0u8; 64];
        short[0] = 0x45;
        short[1] = 0x02;
        assert!(is_ack(&short, [0x44, 0x02]));
        assert!(!is_ack(&[0u8; 64], [0x44, 0x02]));
        // The short shape must carry this command's second byte, not just the command class 0x44.
        short[1] = 0x44;
        assert!(!is_ack(&short, [0x44, 0x02]));
        short[1] = 0x01;
        assert!(!is_ack(&short, [0x44, 0x02]));
        assert!(is_ack(&short, [0x44, 0x01]));
    }

    struct Mock {
        written: Vec<Vec<u8>>,
        pending: Vec<Vec<u8>>,
        /// Stale reports (not ACK-shaped) queued before the frame starts.
        stale: usize,
        /// ACK-shaped reports queued before the frame starts: another app's replies.
        stray: usize,
        /// Shape of those strays: 0xFF echoed, or 0x45 short.
        stray_short: bool,
        reply: bool,
    }

    impl Mock {
        fn new(stale: usize, stray: usize, reply: bool) -> Self {
            Mock { written: vec![], pending: vec![], stale, stray, stray_short: false, reply }
        }
    }

    impl Port for Mock {
        fn write(&mut self, data: &[u8]) -> Result<(), String> {
            self.written.push(data.to_vec());
            if self.reply {
                let d = if data.len() == 65 { &data[1..] } else { data };
                let mut r = vec![0u8; 64];
                r[0] = 0xFF;
                r[14] = d[0];
                r[15] = d[1];
                self.pending.push(r);
            }
            Ok(())
        }

        fn read(&mut self, buf: &mut [u8], _: i32) -> Result<usize, String> {
            if self.stale > 0 {
                self.stale -= 1;
                buf[0] = 0x45;
                return Ok(64);
            }
            if self.stray > 0 {
                self.stray -= 1;
                buf[..64].fill(0);
                if self.stray_short {
                    buf[0] = 0x45;
                    buf[1] = 0x02;
                } else {
                    buf[0] = 0xFF;
                    buf[14] = 0x44;
                    buf[15] = 0x02;
                }
                return Ok(64);
            }
            if self.pending.is_empty() {
                return Ok(0);
            }
            let r = self.pending.remove(0);
            buf[..r.len()].copy_from_slice(&r);
            Ok(r.len())
        }
    }

    #[test]
    fn frame_is_seven_acked_writes_after_draining() {
        let mut m = Mock::new(3, 0, true);
        let sent = send_frame(&mut m, &gradient(), false).unwrap();
        assert_eq!(sent.acks.len(), 7);
        assert_eq!(sent.stray, 0, "stale non-ACK reports are not strays");
        assert_eq!(m.written.len(), 7);
        assert_eq!(m.stale, 0);
        assert!(m.written.iter().all(|w| w.len() == 65 && w[0] == 0));
    }

    #[test]
    fn missing_ack_is_an_error() {
        let mut m = Mock::new(0, 0, false);
        assert_eq!(send_frame(&mut m, &gradient(), false), Err(FrameError::NoAck(0)));
        assert_eq!(m.written.len(), 1);
    }

    #[test]
    fn acks_waiting_before_the_frame_are_counted_as_stray() {
        let mut m = Mock::new(2, 5, true);
        let sent = send_frame(&mut m, &gradient(), false).unwrap();
        assert_eq!(sent.stray, 5);
        // They are drained, so they neither pass for this frame's ACKs nor pile up.
        assert_eq!(sent.acks.len(), 7);
        assert_eq!((m.stale, m.stray), (0, 0));

        let mut m = Mock::new(0, 4, true);
        m.stray_short = true;
        assert_eq!(send_frame(&mut m, &gradient(), true).unwrap().stray, 4);
    }

    #[test]
    fn full_acks_are_returned_for_the_probe() {
        let mut m = Mock::new(0, 0, true);
        let sent = send_frame(&mut m, &gradient(), false).unwrap();
        assert_eq!(&sent.acks[0][14..16], &[0x44, 0x01]);
        assert_eq!(&sent.acks[3][14..16], &[0x44, 0x02]);
        assert_eq!(sent.acks[3].len(), PACKET);
    }

    #[test]
    fn contention_needs_three_of_the_last_six_frames() {
        let mut t = StrayTracker::default();
        assert!(!t.frame(7));
        assert!(!t.frame(7));
        assert!(t.frame(7));
        assert!(t.frame(1));
        // Clean frames don't clear it at once: the strays stay in the window.
        assert!(t.frame(0));
        assert!(t.frame(0));
        assert!(t.frame(0));
        // The oldest stray leaves the window after 6 frames.
        assert!(!t.frame(0));
        t.reset();
        assert!(!t.frame(7) && !t.frame(7));
    }

    #[test]
    fn clean_frames_count_in_a_row() {
        let mut t = StrayTracker::default();
        t.frame(0);
        t.frame(0);
        assert_eq!(t.clean_frames(), 2);
        t.frame(3);
        assert_eq!(t.clean_frames(), 0);
        t.frame(0);
        assert_eq!(t.clean_frames(), 1);
        t.reset();
        assert_eq!(t.clean_frames(), 0);
    }

    /// Feeds `frames` through the mock device; `strays(i)` is how many foreign ACKs wait before frame `i`.
    fn contended_at(frames: usize, strays: impl Fn(usize) -> usize) -> Vec<bool> {
        let mut t = StrayTracker::default();
        (0..frames)
            .map(|i| {
                let mut m = Mock::new(1, strays(i), true);
                t.frame(send_frame(&mut m, &gradient(), false).unwrap().stray)
            })
            .collect()
    }

    #[test]
    fn contention_is_detected_through_the_mock_device() {
        // Another app's ACKs arrive before every one of our frames.
        assert_eq!(contended_at(4, |_| 7)[..], [false, false, true, true]);
        // A slow writer: strays on 2 of every 3 frames still trips it (the old 3-in-a-row rule never did).
        let slow = contended_at(12, |i| if i % 3 == 2 { 0 } else { 7 });
        assert!(slow.iter().any(|&c| c), "{slow:?}");
        // Strays on 1 of every 6 frames are noise.
        assert!(!contended_at(30, |i| if i % 6 == 0 { 2 } else { 0 }).iter().any(|&c| c));
        // A quiet device never trips it.
        assert!(!contended_at(10, |_| 0).iter().any(|&c| c));
    }

    #[test]
    fn listening_counts_acks_without_writing() {
        let mut m = Mock::new(2, 4, true);
        assert_eq!(count_strays(&mut m, Duration::from_millis(20)), Ok(4));
        assert!(m.written.is_empty());
        let mut quiet = Mock::new(3, 0, true);
        assert_eq!(count_strays(&mut quiet, Duration::from_millis(20)), Ok(0));
    }

    #[test]
    fn only_vendor_collections_are_candidates() {
        assert_eq!(priority(0x0001, 0x0002, false), None);
        assert_eq!(priority(0x000C, 0x0001, false), None);
        assert_eq!(priority(0x0001, 0x0002, true), None, "a standard collection stays out even if it was preferred");
        // The probe saw interface 0 (0xFF13 / 0x0001) never ACK; interface 1 (0xFF13 / 0xFF00) is the lighting one.
        assert!(priority(0xFF13, 0xFF00, false) < priority(0xFF13, 0x0001, false));
        assert!(priority(0xFF13, 0x0001, false) < priority(0xFF59, 0x0001, false));
        assert!(priority(0xFF00, 0x0001, false).is_some() && priority(0xFFFF, 0x0001, false).is_some());
        // The collection that worked before goes first.
        assert!(priority(0xFF59, 0x0001, true) < priority(0xFF13, 0xFF00, false));
    }

    #[test]
    fn frame_rate_backs_off_when_frames_are_slow() {
        assert_eq!(fit_fps(30, 5.0), 30);
        assert_eq!(fit_fps(30, 30.0), 30);
        let slow = fit_fps(30, 40.0);
        assert!((1..30).contains(&slow), "{slow}");
        // 1000 / 40 ms is already 25 fps; the pacing leaves headroom below that.
        assert!(slow <= 25);
        assert_eq!(fit_fps(30, 500.0), 1);
        // The steady-colour rate is never raised.
        assert_eq!(fit_fps(10, 80.0), 10);
    }
}
