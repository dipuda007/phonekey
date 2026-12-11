//! Binary wire protocol between the PC client and the on-device server (version 7).
//!
//! Port of `phonekey/protocol.py`. Big-endian, mirrors `server/src/com/phonekey/server/Server.java`.
//! Touch coordinates travel normalized (0..65535 over the display width/height) or as 16.16 fixed point
//! fractions of the screen, so the client never has to know the exact pixel size to inject a touch.
//!
//! The builders return the exact bytes of one message (fixed size ones as arrays, so the hot paths do
//! not allocate). The readers decode one message from any `Read` (put a `BufReader` around a socket:
//! they read a byte at a time at the start of a message).

use std::io::Read;

pub const VERSION: u8 = 7;
pub const MAGIC: &[u8; 4] = b"PKEY";

// client -> device
pub const C_TOUCH: u8 = 0x01;
pub const C_KEY: u8 = 0x02;
pub const C_RESET: u8 = 0x03;
pub const C_PING: u8 = 0x04;
pub const C_BYE: u8 = 0x05;
pub const C_CURSOR: u8 = 0x08; // PhoneKey's cursor drawn on the phone: visible, x, y
pub const C_CROSSHAIR: u8 = 0x09; // a dot in the middle of the phone screen: visible, diameter, argb
pub const C_PACER: u8 = 0x0A; // i32: least time (us) the phone holds touches to smooth USB jitter (default 2000)
pub const C_TUNE: u8 = 0x0C; // u8 key, i32 value: delivery options of the v8 server (see tune())
pub const C_TIMING: u8 = 0x0B; // u8 mode, i32 backdate_us, i32 min_gap_us: how the phone stamps touches (see timing())
pub const C_HUD: u8 = 0x0D; // v28 phone HUD: u8 visible, u8 corner, u8 scale %, u16 len, UTF-8 text (see hud())
pub const C_KEYMAP: u8 = 0x0E; // key hints overlay (each key's name on its button), see keymap()
pub const C_STYLE: u8 = 0x0F; // v32 crosshair shape + cursor look, see style()

// device -> client
pub const S_HELLO: u8 = 0x81;
pub const S_DISPLAY: u8 = 0x82;
pub const S_PONG: u8 = 0x83;
pub const S_ERROR: u8 = 0x84;
pub const S_INFO: u8 = 0x85;
pub const S_CURSOR: u8 = 0x87; // u8: 1 shown, 2 failed
pub const S_STATS: u8 = 0x88; // i32 buffer_us, i32 max_buffer_us, i32 late_events, i32 events (after each PONG)
pub const S_FOREGROUND: u8 = 0x89; // text: package of the app in front on the phone, "" if unknown (once after HELLO, then on change)
pub const S_FRAMES: u8 = 0x8A; // v28: 8 x i32 frame statistics + u16 len + layer name, every TUNE_FRAMES ms (see FrameStats)
pub const S_PHONE: u8 = 0x8B; // v28: 4 x i32 phone health, every TUNE_PHONE_STATS ms (see PhoneStats)

pub const CURSOR_SHOWN: u8 = 1;
pub const CURSOR_FAILED: u8 = 2;

// touch timing modes
pub const TIMING_CLASSIC: u8 = 0; // stamp each touch with the phone's ms clock at injection
pub const TIMING_FRAME: u8 = 1; // frame-aligned: backdated ns stamps, MOVEs kept a minimum gap apart
/// Frame-aligned like TIMING_FRAME, plus key-press smoothing: a finger that lands or lifts while another is down
/// (a key pressed during a turn) waits up to 2 ms and is followed by a repeated camera sample, so the game's next
/// frame still gets a resampled camera position (see server MoveGate). A server older than this takes it as classic.
pub const TIMING_FRAME_SMOOTH: u8 = 2;

// touch / key actions
pub const DOWN: u8 = 0;
pub const MOVE: u8 = 1;
pub const UP: u8 = 2;

// Sizes in bytes of the messages (the type byte included for client messages, as Python's _TOUCH ... structs;
// the device payload sizes exclude the type byte, as Python's HELLO ... structs).
pub const TOUCH_SIZE: usize = 15; // ">BBBiiI"
pub const CROSSHAIR_SIZE: usize = 7; // ">BBBi"
pub const STYLE_SIZE: usize = 11; // ">BBBBBBBi" (v32)
pub const KEY_SIZE: usize = 10; // ">BBii"
pub const PING_SIZE: usize = 9; // ">Bq"
pub const CURSOR_SIZE: usize = 6; // ">BBHH"
pub const PACER_SIZE: usize = 5; // ">Bi"
pub const TIMING_SIZE: usize = 10; // ">BBii"
pub const TUNE_SIZE: usize = 6; // ">BBi"

// tune keys (server v8, PhoneKey v24)
/// value 1: every MOVE is handed to the game at once instead of once per display frame (the server sends an
/// empty scroll event after it, which makes Android deliver what it has collected). 0: Android's batches.
pub const TUNE_FLUSH: u8 = 2;
/// value: the refresh rate (Hz) the phone's display is kept at while connected; 0: leave the display alone.
pub const TUNE_DISPLAY: u8 = 3;
/// value: microseconds; every movement is given to the game in two halves this far apart (one game frame), so
/// The game's alternating long and short frames weigh it the same whenever it arrives. 0: off.
pub const TUNE_EVEN: u8 = 4;
// v28 (server v9; older servers ignore TUNE keys they do not know)
/// value: milliseconds between S_FRAMES messages (the game's frame statistics); 0: off. The app sends 500 on
/// connect when the setting `frame_stats` is on, else 0.
pub const TUNE_FRAMES: u8 = 8;
/// value: upper bound in microseconds of the phone's adaptive smoothing buffer; 0: off (the fixed C_PACER base
/// applies again). The app sends `max(2000, phone_buffer_ms * 1000)` when `auto_buffer` is on, else 0.
pub const TUNE_AUTO_BUFFER: u8 = 9;
/// value: milliseconds between S_PHONE messages (phone health read by the server itself); 0: off.
pub const TUNE_PHONE_STATS: u8 = 10;

// v28 phone HUD (C_HUD): where the overlay sits
pub const HUD_TOP_LEFT: u8 = 0;
pub const HUD_TOP_RIGHT: u8 = 1;
pub const HUD_BOTTOM_LEFT: u8 = 2;
pub const HUD_BOTTOM_RIGHT: u8 = 3;
pub const HUD_TOP_CENTER: u8 = 4;
/// The longest PC line of the HUD, in UTF-8 bytes (longer text is cut on a character boundary).
pub const HUD_TEXT_MAX: usize = 240;
/// The HUD scale range in percent.
pub const HUD_SCALE_MIN: u8 = 50;
pub const HUD_SCALE_MAX: u8 = 200;
pub const HUD_HEADER_SIZE: usize = 6; // ">BBBBH": type, visible, corner, scale, text length (then the text)

pub const HELLO_SIZE: usize = 14; // ">4sBiiB" payload after the type byte
pub const DISPLAY_SIZE: usize = 9; // ">iiB"
pub const PONG_SIZE: usize = 8; // ">q"
pub const STATS_SIZE: usize = 16; // ">iiii"
pub const FRAMES_SIZE: usize = 32; // ">iiiiiiii", then ">H" + the layer name
pub const PHONE_SIZE: usize = 16; // ">iiii"
pub const TEXT_LEN_SIZE: usize = 2; // ">H"

/// The game's frame statistics measured on the phone (S_FRAMES, v28): frames presented in the last 2 s of the
/// game's surface, read from SurfaceFlinger's `--latency` dump by the phone server.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FrameStats {
    /// Frames per second.
    pub fps: f64,
    /// Median and 95th percentile time between presented frames, in ms.
    pub frame_p50_ms: f64,
    pub frame_p95_ms: f64,
    /// Percent of frame intervals longer than 1.5 x the median.
    pub jank_pct: f64,
    /// Median time from the game handing a frame over to the screen showing it (actualPresent - desiredPresent), ms.
    pub queue_ms: f64,
    /// Median frameReady - desiredPresent (>= 0), ms; 0 = unknown.
    pub gpu_ms: f64,
    /// The display refresh rate in Hz.
    pub refresh_hz: f64,
    /// Frames in the window (0 when no game surface was found).
    pub frames: i32,
    /// The SurfaceFlinger layer measured ("" when no game surface was found; then fps and frames are 0).
    pub layer: String,
}

/// Phone health read by the phone server itself (S_PHONE, v28); None = the phone could not tell.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PhoneStats {
    /// PowerManager THERMAL_STATUS: 0 none, 1 light, 2 moderate, 3 severe, 4 critical, 5 emergency, 6 shutdown.
    pub thermal: Option<u8>,
    /// Battery temperature in degrees C.
    pub battery_temp_c: Option<f64>,
    /// Battery level in percent.
    pub battery_pct: Option<u8>,
    /// A CPU temperature in degrees C (from /sys/class/thermal where the phone lets the shell read it).
    pub cpu_temp_c: Option<f64>,
}

/// What S_PHONE sends for an unknown temperature (tenths of a degree).
pub const UNKNOWN_TEMP_DC: i32 = -1000;

/// Screen fraction -> u16 (0..65535), clamped.
fn u16_of(v: f64) -> u16 {
    if v <= 0.0 {
        0
    } else if v >= 1.0 {
        65535
    } else {
        (v * 65535.0 + 0.5) as u16
    }
}

// ---- client -> device encoders -------------------------------------------------

/// Screen fraction -> signed 16.16 fixed point (65536 = the full width or height). Python's
/// `max(-2**31, min(2**31 - 1, int(round(v * 65536))))` (round half to even).
pub fn fixed(v: f64) -> i32 {
    let r = (v * 65536.0).round_ties_even();
    r.clamp(-2147483648.0, 2147483647.0) as i32
}

/// A touch event: `action` is DOWN, MOVE or UP. `nx`, `ny` may be < 0 or > 1: a dragged finger can keep
/// moving past the screen edge. `t_us`: when the event happened on the PC, in microseconds of
/// `clock::now_us()` (the phone replays touches at that rhythm); `None` stamps it now. Only the low
/// 32 bits are sent.
pub fn touch(action: u8, pointer: u8, nx: f64, ny: f64, t_us: Option<i64>) -> [u8; TOUCH_SIZE] {
    let t_us = t_us.unwrap_or_else(crate::clock::now_us);
    let mut b = [0u8; TOUCH_SIZE];
    b[0] = C_TOUCH;
    b[1] = action;
    b[2] = pointer;
    b[3..7].copy_from_slice(&fixed(nx).to_be_bytes());
    b[7..11].copy_from_slice(&fixed(ny).to_be_bytes());
    b[11..15].copy_from_slice(&((t_us & 0xFFFF_FFFF) as u32).to_be_bytes());
    b
}

/// The green dot in the middle of the phone screen. Python defaults: `diameter=8`, `argb=0xFF07FF18`.
/// The diameter is clamped to 2..=255.
pub fn crosshair(visible: bool, diameter: i32, argb: u32) -> [u8; CROSSHAIR_SIZE] {
    let mut b = [0u8; CROSSHAIR_SIZE];
    b[0] = C_CROSSHAIR;
    b[1] = u8::from(visible);
    b[2] = diameter.clamp(2, 255) as u8;
    b[3..7].copy_from_slice(&(argb as i32).to_be_bytes());
    b
}

/// v32 crosshair shapes (C_STYLE byte 1), in the order the phone server numbers them (CursorOverlay.SHAPE_*).
pub const CROSSHAIR_SHAPES: [&str; 9] =
    ["dot", "cross", "cross_dot", "circle", "circle_dot", "t", "x", "chevron", "cross_circle"];
/// v32 cursor shapes (C_STYLE byte 5): CursorOverlay.CURSOR_*.
pub const CURSOR_SHAPES: [&str; 3] = ["arrow", "dot", "ring"];

/// The shape byte of a crosshair shape name (unknown names: the dot).
pub fn crosshair_shape_byte(name: &str) -> u8 {
    CROSSHAIR_SHAPES.iter().position(|s| *s == name).unwrap_or(0) as u8
}

/// The shape byte of a cursor shape name (unknown names: the arrow).
pub fn cursor_shape_byte(name: &str) -> u8 {
    CURSOR_SHAPES.iter().position(|s| *s == name).unwrap_or(0) as u8
}

/// v32: how the crosshair and the cursor look. `shape` / `cursor_shape` are the bytes above; thickness and gap in
/// phone pixels (clamped to 1..=32 and 0..=64), the cursor's size in percent (50..=250).
pub fn style(shape: u8, thickness: i32, gap: i32, outline: bool, cursor_shape: u8, cursor_scale_pct: i32, cursor_argb: u32) -> [u8; STYLE_SIZE] {
    let mut b = [0u8; STYLE_SIZE];
    b[0] = C_STYLE;
    b[1] = shape.min(CROSSHAIR_SHAPES.len() as u8 - 1);
    b[2] = thickness.clamp(1, 32) as u8;
    b[3] = gap.clamp(0, 64) as u8;
    b[4] = u8::from(outline);
    b[5] = cursor_shape.min(CURSOR_SHAPES.len() as u8 - 1);
    b[6] = cursor_scale_pct.clamp(50, 250) as u8;
    b[7..11].copy_from_slice(&(cursor_argb as i32).to_be_bytes());
    b
}

/// An Android key event (`action` DOWN or UP, `keycode` a KeyEvent keycode, `meta` the meta state).
pub fn key(action: u8, keycode: i32, meta: i32) -> [u8; KEY_SIZE] {
    let mut b = [0u8; KEY_SIZE];
    b[0] = C_KEY;
    b[1] = action;
    b[2..6].copy_from_slice(&keycode.to_be_bytes());
    b[6..10].copy_from_slice(&meta.to_be_bytes());
    b
}

/// Lift every finger.
pub fn reset() -> [u8; 1] {
    [C_RESET]
}

pub fn ping(payload: i64) -> [u8; PING_SIZE] {
    let mut b = [0u8; PING_SIZE];
    b[0] = C_PING;
    b[1..9].copy_from_slice(&payload.to_be_bytes());
    b
}

pub fn bye() -> [u8; 1] {
    [C_BYE]
}

/// A delivery option of the v8 server (TUNE_* keys). Older servers do not know this message: send it only to
/// a server this exe pushed itself.
pub fn tune(key: u8, value: i32) -> [u8; TUNE_SIZE] {
    let mut b = [0u8; TUNE_SIZE];
    b[0] = C_TUNE;
    b[1] = key;
    b[2..6].copy_from_slice(&value.to_be_bytes());
    b
}

/// The least time (us) the phone holds touches to smooth USB jitter, clamped to 0..=10000.
pub fn pacer(base_us: i64) -> [u8; PACER_SIZE] {
    let mut b = [0u8; PACER_SIZE];
    b[0] = C_PACER;
    b[1..5].copy_from_slice(&(base_us.clamp(0, 10000) as i32).to_be_bytes());
    b
}

/// How the phone stamps touches. TIMING_FRAME: a touch is stamped with its scheduled time minus
/// `backdate_us` (0..20000; 5000 is the game's 5 ms resampling delay) and a MOVE is stamped at least
/// `min_gap_us` (0..10000; 2000 is the least the resampler accepts) after the previous event: it is
/// stamped ahead, or waits if that would put its stamp ahead of the clock. TIMING_CLASSIC: the phone's
/// ms clock at injection. (Any `mode` but TIMING_FRAME sends TIMING_CLASSIC.)
pub fn timing(mode: u8, backdate_us: i64, min_gap_us: i64) -> [u8; TIMING_SIZE] {
    let mut b = [0u8; TIMING_SIZE];
    b[0] = C_TIMING;
    // modes this client knows go through; anything else is classic (as a server older than the mode reads it)
    b[1] = if mode == TIMING_FRAME || mode == TIMING_FRAME_SMOOTH { mode } else { TIMING_CLASSIC };
    b[2..6].copy_from_slice(&(backdate_us.clamp(0, 20000) as i32).to_be_bytes());
    b[6..10].copy_from_slice(&(min_gap_us.clamp(0, 10000) as i32).to_be_bytes());
    b
}

/// PhoneKey's cursor on the phone: `nx`, `ny` as fractions of the screen (clamped to 0..1).
pub fn cursor(visible: bool, nx: f64, ny: f64) -> [u8; CURSOR_SIZE] {
    let mut b = [0u8; CURSOR_SIZE];
    b[0] = C_CURSOR;
    b[1] = u8::from(visible);
    b[2..4].copy_from_slice(&u16_of(nx).to_be_bytes());
    b[4..6].copy_from_slice(&u16_of(ny).to_be_bytes());
    b
}

/// The longest start of `s` that fits in `max` bytes without cutting a character in two.
pub fn cut_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The phone HUD (v28): `corner` is HUD_TOP_LEFT ... HUD_TOP_CENTER (anything else is HUD_TOP_CENTER, the default),
/// `scale_pct` is clamped to 50..=200, `text` (the PC's line, may be empty) is cut to HUD_TEXT_MAX bytes on a
/// character boundary.
pub fn hud(visible: bool, corner: u8, scale_pct: u8, text: &str) -> Vec<u8> {
    let data = cut_utf8(text, HUD_TEXT_MAX).as_bytes();
    let mut b = Vec::with_capacity(HUD_HEADER_SIZE + data.len());
    b.push(C_HUD);
    b.push(u8::from(visible));
    b.push(if corner <= HUD_TOP_CENTER { corner } else { HUD_TOP_CENTER });
    b.push(scale_pct.clamp(HUD_SCALE_MIN, HUD_SCALE_MAX));
    b.extend_from_slice(&(data.len() as u16).to_be_bytes());
    b.extend_from_slice(data);
    b
}

/// v30: one control on the game controls overlay (C_KEYMAP). Positions are fractions of the phone screen.
#[derive(Debug, Clone, PartialEq)]
pub struct KeymapItem {
    /// KEYMAP_KEY (one pill) or KEYMAP_DPAD (labels up, left, right, down around the centre)
    pub kind: u8,
    pub x: f64,
    pub y: f64,
    /// D-pad radius as a fraction of the screen width
    pub r: f64,
    pub labels: Vec<String>,
}

pub const KEYMAP_KEY: u8 = 0;
pub const KEYMAP_DPAD: u8 = 1;
/// The server keeps at most this many items and 4 labels of at most 40 bytes each (KeymapModel).
pub const KEYMAP_MAX_ITEMS: usize = 96;
pub const KEYMAP_MAX_LABEL: usize = 40;

/// The key hints overlay: shown or hidden, opacity (0..=100), size in percent (50..=250: the wire field is one byte)
/// and the controls. Positions are clamped to the screen, labels cut to 40 bytes on a character boundary, at most 4
/// labels per item and 96 items.
pub fn keymap(visible: bool, opacity_pct: u8, scale_pct: u16, items: &[KeymapItem]) -> Vec<u8> {
    let items = &items[..items.len().min(KEYMAP_MAX_ITEMS)];
    let mut b = Vec::with_capacity(6 + items.len() * 16);
    b.push(C_KEYMAP);
    b.push(u8::from(visible));
    b.push(opacity_pct.min(100));
    b.push(scale_pct.clamp(50, 250) as u8);
    b.extend_from_slice(&(items.len() as u16).to_be_bytes());
    let unit = |v: f64| -> [u8; 2] { ((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes() };
    for it in items {
        b.push(it.kind);
        b.extend_from_slice(&unit(it.x));
        b.extend_from_slice(&unit(it.y));
        b.extend_from_slice(&unit(it.r));
        let labels = &it.labels[..it.labels.len().min(4)];
        b.push(labels.len() as u8);
        for l in labels {
            let t = cut_utf8(l, KEYMAP_MAX_LABEL).as_bytes();
            b.push(t.len() as u8);
            b.extend_from_slice(t);
        }
    }
    b
}

// ---- device -> client encoders (used by the mock device) ----------------------

pub fn hello(width: i32, height: i32, rotation: u8) -> [u8; 1 + HELLO_SIZE] {
    let mut b = [0u8; 1 + HELLO_SIZE];
    b[0] = S_HELLO;
    b[1..5].copy_from_slice(MAGIC);
    b[5] = VERSION;
    b[6..10].copy_from_slice(&width.to_be_bytes());
    b[10..14].copy_from_slice(&height.to_be_bytes());
    b[14] = rotation;
    b
}

pub fn display(width: i32, height: i32, rotation: u8) -> [u8; 1 + DISPLAY_SIZE] {
    let mut b = [0u8; 1 + DISPLAY_SIZE];
    b[0] = S_DISPLAY;
    b[1..5].copy_from_slice(&width.to_be_bytes());
    b[5..9].copy_from_slice(&height.to_be_bytes());
    b[9] = rotation;
    b
}

pub fn pong(payload: i64) -> [u8; 1 + PONG_SIZE] {
    let mut b = [0u8; 1 + PONG_SIZE];
    b[0] = S_PONG;
    b[1..9].copy_from_slice(&payload.to_be_bytes());
    b
}

pub fn stats(buffer_us: i32, max_us: i32, late: i32, events: i32) -> [u8; 1 + STATS_SIZE] {
    let mut b = [0u8; 1 + STATS_SIZE];
    b[0] = S_STATS;
    b[1..5].copy_from_slice(&buffer_us.to_be_bytes());
    b[5..9].copy_from_slice(&max_us.to_be_bytes());
    b[9..13].copy_from_slice(&late.to_be_bytes());
    b[13..17].copy_from_slice(&events.to_be_bytes());
    b
}

/// S_CURSOR with CURSOR_SHOWN or CURSOR_FAILED.
pub fn cursor_state(state: u8) -> [u8; 2] {
    [S_CURSOR, state]
}

/// A text message (`kind` S_ERROR, S_INFO or S_FOREGROUND): u16 length, UTF-8 bytes (cut at 65535 bytes).
pub fn text(kind: u8, message: &str) -> Vec<u8> {
    let data = &message.as_bytes()[..message.len().min(65535)];
    let mut b = Vec::with_capacity(1 + TEXT_LEN_SIZE + data.len());
    b.push(kind);
    b.extend_from_slice(&(data.len() as u16).to_be_bytes());
    b.extend_from_slice(data);
    b
}

/// The package of the app in front on the phone ("" if unknown).
pub fn foreground(package: &str) -> Vec<u8> {
    text(S_FOREGROUND, package)
}

/// `v` rounded to the nearest integer and clamped into an i32 (NaN: 0).
fn round_i32(v: f64) -> i32 {
    if v.is_nan() { 0 } else { v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32 }
}

/// S_FRAMES (v28) as the phone server sends it: the fields in their wire units (x100, us), then the layer name
/// (cut at 65535 bytes on a character boundary).
pub fn frame_stats(s: &FrameStats) -> Vec<u8> {
    let name = cut_utf8(&s.layer, 65535).as_bytes();
    let mut b = Vec::with_capacity(1 + FRAMES_SIZE + TEXT_LEN_SIZE + name.len());
    b.push(S_FRAMES);
    for v in [
        round_i32(s.fps * 100.0),
        round_i32(s.frame_p50_ms * 1000.0),
        round_i32(s.frame_p95_ms * 1000.0),
        round_i32(s.jank_pct * 100.0),
        round_i32(s.queue_ms * 1000.0),
        round_i32(s.gpu_ms * 1000.0),
        round_i32(s.refresh_hz * 100.0),
        s.frames,
    ] {
        b.extend_from_slice(&v.to_be_bytes());
    }
    b.extend_from_slice(&(name.len() as u16).to_be_bytes());
    b.extend_from_slice(name);
    b
}

/// S_PHONE (v28) as the phone server sends it (None: -1 for the status and the level, -1000 for temperatures).
pub fn phone_stats(s: &PhoneStats) -> [u8; 1 + PHONE_SIZE] {
    let temp = |t: Option<f64>| t.map_or(UNKNOWN_TEMP_DC, |c| round_i32(c * 10.0).max(UNKNOWN_TEMP_DC + 1));
    let mut b = [0u8; 1 + PHONE_SIZE];
    b[0] = S_PHONE;
    b[1..5].copy_from_slice(&s.thermal.map_or(-1, i32::from).to_be_bytes());
    b[5..9].copy_from_slice(&temp(s.battery_temp_c).to_be_bytes());
    b[9..13].copy_from_slice(&s.battery_pct.map_or(-1, i32::from).to_be_bytes());
    b[13..17].copy_from_slice(&temp(s.cpu_temp_c).to_be_bytes());
    b
}

// ---- decoding -------------------------------------------------------------------

/// Why a message could not be read.
#[derive(Debug)]
pub enum ReadError {
    /// The stream ended in the middle of a message (Python: `EOFError("connection closed")`).
    Closed,
    /// A message type nobody knows (Python: `ValueError`).
    Unknown(u8),
    /// The stream failed (a socket error or timeout).
    Io(std::io::Error),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Closed => write!(f, "connection closed"),
            ReadError::Unknown(kind) => write!(f, "unknown message 0x{kind:02x}"),
            ReadError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::UnexpectedEof { ReadError::Closed } else { ReadError::Io(e) }
    }
}

/// Fill `buf` from `f`; the stream ending first is [`ReadError::Closed`].
fn read_into<R: Read + ?Sized>(f: &mut R, buf: &mut [u8]) -> Result<(), ReadError> {
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => return Err(ReadError::Closed),
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Read exactly `n` bytes (Python `read_exact`).
pub fn read_exact<R: Read + ?Sized>(f: &mut R, n: usize) -> Result<Vec<u8>, ReadError> {
    let mut buf = vec![0u8; n];
    read_into(f, &mut buf)?;
    Ok(buf)
}

fn read_array<R: Read + ?Sized, const N: usize>(f: &mut R) -> Result<[u8; N], ReadError> {
    let mut buf = [0u8; N];
    read_into(f, &mut buf)?;
    Ok(buf)
}

/// The first byte of a message: `None` when the stream ended cleanly before it.
fn read_type<R: Read + ?Sized>(f: &mut R) -> Result<Option<u8>, ReadError> {
    let mut t = [0u8; 1];
    loop {
        match f.read(&mut t) {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(t[0])),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

fn be_i32(b: &[u8]) -> i32 {
    i32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be_i64(b: &[u8]) -> i64 {
    i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// One device -> client message, decoded (Python: `(type, payload)`). (Not `Eq` since v28: FrameStats holds
/// floating point numbers.)
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceMessage {
    /// S_HELLO: the magic bytes, protocol version and the display (check `magic == MAGIC` and `version == VERSION`).
    Hello { magic: [u8; 4], version: u8, width: i32, height: i32, rotation: u8 },
    /// S_DISPLAY: the display changed.
    Display { width: i32, height: i32, rotation: u8 },
    /// S_PONG: the payload of the ping.
    Pong(i64),
    /// S_CURSOR: CURSOR_SHOWN or CURSOR_FAILED.
    Cursor(u8),
    /// S_STATS: the phone's touch buffer figures.
    Stats { buffer_us: i32, max_buffer_us: i32, late_events: i32, events: i32 },
    /// S_ERROR.
    Error(String),
    /// S_INFO.
    Info(String),
    /// S_FOREGROUND: the package in front on the phone, "" if unknown.
    Foreground(String),
    /// S_FRAMES (v28): the game's frame statistics.
    Frames(FrameStats),
    /// S_PHONE (v28): phone health.
    Phone(PhoneStats),
}

impl DeviceMessage {
    /// The type byte (S_HELLO ...).
    pub fn kind(&self) -> u8 {
        match self {
            DeviceMessage::Hello { .. } => S_HELLO,
            DeviceMessage::Display { .. } => S_DISPLAY,
            DeviceMessage::Pong(_) => S_PONG,
            DeviceMessage::Cursor(_) => S_CURSOR,
            DeviceMessage::Stats { .. } => S_STATS,
            DeviceMessage::Error(_) => S_ERROR,
            DeviceMessage::Info(_) => S_INFO,
            DeviceMessage::Foreground(_) => S_FOREGROUND,
            DeviceMessage::Frames(_) => S_FRAMES,
            DeviceMessage::Phone(_) => S_PHONE,
        }
    }
}

/// S_FRAMES fields (after the type byte, before the layer name) in the app's units.
fn decode_frames(b: &[u8; FRAMES_SIZE], layer: String) -> FrameStats {
    let field = |i: usize| f64::from(be_i32(&b[i * 4..i * 4 + 4]));
    FrameStats {
        fps: field(0) / 100.0,
        frame_p50_ms: field(1) / 1000.0,
        frame_p95_ms: field(2) / 1000.0,
        jank_pct: field(3) / 100.0,
        queue_ms: field(4) / 1000.0,
        gpu_ms: field(5) / 1000.0,
        refresh_hz: field(6) / 100.0,
        frames: be_i32(&b[28..32]),
        layer,
    }
}

/// S_PHONE fields; the phone's "unknown" values (-1, -1000) and impossible ones become None.
fn decode_phone(b: &[u8; PHONE_SIZE]) -> PhoneStats {
    let temp = |v: i32| (v > UNKNOWN_TEMP_DC).then(|| f64::from(v) / 10.0);
    let thermal = be_i32(&b[0..4]);
    let pct = be_i32(&b[8..12]);
    PhoneStats {
        thermal: u8::try_from(thermal).ok(),
        battery_temp_c: temp(be_i32(&b[4..8])),
        battery_pct: (0..=100).contains(&pct).then_some(pct as u8),
        cpu_temp_c: temp(be_i32(&b[12..16])),
    }
}

/// Read one device -> client message. `Ok(None)` at the end of the stream; unknown types and garbage
/// are errors.
pub fn read_device_message<R: Read + ?Sized>(f: &mut R) -> Result<Option<DeviceMessage>, ReadError> {
    let Some(kind) = read_type(f)? else { return Ok(None) };
    let msg = match kind {
        S_HELLO => {
            let b: [u8; HELLO_SIZE] = read_array(f)?;
            DeviceMessage::Hello {
                magic: [b[0], b[1], b[2], b[3]],
                version: b[4],
                width: be_i32(&b[5..9]),
                height: be_i32(&b[9..13]),
                rotation: b[13],
            }
        }
        S_DISPLAY => {
            let b: [u8; DISPLAY_SIZE] = read_array(f)?;
            DeviceMessage::Display { width: be_i32(&b[0..4]), height: be_i32(&b[4..8]), rotation: b[8] }
        }
        S_PONG => {
            let b: [u8; PONG_SIZE] = read_array(f)?;
            DeviceMessage::Pong(be_i64(&b))
        }
        S_CURSOR => {
            let b: [u8; 1] = read_array(f)?;
            DeviceMessage::Cursor(b[0])
        }
        S_STATS => {
            let b: [u8; STATS_SIZE] = read_array(f)?;
            DeviceMessage::Stats {
                buffer_us: be_i32(&b[0..4]),
                max_buffer_us: be_i32(&b[4..8]),
                late_events: be_i32(&b[8..12]),
                events: be_i32(&b[12..16]),
            }
        }
        S_ERROR | S_INFO | S_FOREGROUND => {
            let len: [u8; TEXT_LEN_SIZE] = read_array(f)?;
            let n = u16::from_be_bytes(len) as usize;
            let s = String::from_utf8_lossy(&read_exact(f, n)?).into_owned();
            match kind {
                S_ERROR => DeviceMessage::Error(s),
                S_INFO => DeviceMessage::Info(s),
                _ => DeviceMessage::Foreground(s),
            }
        }
        S_FRAMES => {
            let b: [u8; FRAMES_SIZE] = read_array(f)?;
            let len: [u8; TEXT_LEN_SIZE] = read_array(f)?;
            let n = u16::from_be_bytes(len) as usize;
            let layer = String::from_utf8_lossy(&read_exact(f, n)?).into_owned();
            DeviceMessage::Frames(decode_frames(&b, layer))
        }
        S_PHONE => {
            let b: [u8; PHONE_SIZE] = read_array(f)?;
            DeviceMessage::Phone(decode_phone(&b))
        }
        other => return Err(ReadError::Unknown(other)),
    };
    Ok(Some(msg))
}

/// One client -> device message, decoded (Python: `(type, payload)`; the mock device side).
#[derive(Debug, Clone, PartialEq)]
pub enum ClientMessage {
    /// C_TOUCH: action, pointer and the 16.16 fractions (the timestamp is dropped, as in Python).
    Touch { action: u8, pointer: u8, x: i32, y: i32 },
    /// C_CROSSHAIR: visible (0/1), diameter, argb (as the signed i32 on the wire).
    Crosshair { visible: u8, diameter: u8, argb: i32 },
    /// C_STYLE (v32): crosshair shape, thickness, gap, outline (0/1), cursor shape, cursor size %, cursor argb.
    Style { shape: u8, thickness: u8, gap: u8, outline: u8, cursor_shape: u8, cursor_scale_pct: u8, cursor_argb: i32 },
    /// C_KEY.
    Key { action: u8, keycode: i32, meta: i32 },
    /// C_PING: the payload to answer with a pong.
    Ping(i64),
    /// C_CURSOR: visible (0/1), x and y as u16 fractions.
    Cursor { visible: u8, x: u16, y: u16 },
    /// C_PACER: base_us.
    Pacer(i32),
    /// C_TIMING: mode, backdate_us, min_gap_us.
    Timing { mode: u8, backdate_us: i32, min_gap_us: i32 },
    /// C_TUNE: key (TUNE_*), value.
    Tune { key: u8, value: i32 },
    /// C_HUD (v28): visible (0/1), corner (HUD_*), scale percent, the PC's line.
    Hud { visible: u8, corner: u8, scale_pct: u8, text: String },
    /// C_KEYMAP (v30): visible (0/1), opacity percent, scale percent, the overlay's controls.
    Keymap { visible: u8, opacity_pct: u8, scale_pct: u8, items: Vec<KeymapItem> },
    /// C_RESET.
    Reset,
    /// C_BYE.
    Bye,
}

impl ClientMessage {
    /// The type byte (C_TOUCH ...).
    pub fn kind(&self) -> u8 {
        match self {
            ClientMessage::Touch { .. } => C_TOUCH,
            ClientMessage::Crosshair { .. } => C_CROSSHAIR,
            ClientMessage::Style { .. } => C_STYLE,
            ClientMessage::Key { .. } => C_KEY,
            ClientMessage::Ping(_) => C_PING,
            ClientMessage::Cursor { .. } => C_CURSOR,
            ClientMessage::Pacer(_) => C_PACER,
            ClientMessage::Timing { .. } => C_TIMING,
            ClientMessage::Tune { .. } => C_TUNE,
            ClientMessage::Hud { .. } => C_HUD,
            ClientMessage::Keymap { .. } => C_KEYMAP,
            ClientMessage::Reset => C_RESET,
            ClientMessage::Bye => C_BYE,
        }
    }
}

/// Read one client -> device message. `Ok(None)` at the end of the stream.
pub fn read_client_message<R: Read + ?Sized>(f: &mut R) -> Result<Option<ClientMessage>, ReadError> {
    let Some(kind) = read_type(f)? else { return Ok(None) };
    let msg = match kind {
        C_TOUCH => {
            let b: [u8; TOUCH_SIZE - 1] = read_array(f)?;
            ClientMessage::Touch { action: b[0], pointer: b[1], x: be_i32(&b[2..6]), y: be_i32(&b[6..10]) }
        }
        C_CROSSHAIR => {
            let b: [u8; CROSSHAIR_SIZE - 1] = read_array(f)?;
            ClientMessage::Crosshair { visible: b[0], diameter: b[1], argb: be_i32(&b[2..6]) }
        }
        C_STYLE => {
            let b: [u8; STYLE_SIZE - 1] = read_array(f)?;
            ClientMessage::Style {
                shape: b[0],
                thickness: b[1],
                gap: b[2],
                outline: b[3],
                cursor_shape: b[4],
                cursor_scale_pct: b[5],
                cursor_argb: be_i32(&b[6..10]),
            }
        }
        C_KEY => {
            let b: [u8; KEY_SIZE - 1] = read_array(f)?;
            ClientMessage::Key { action: b[0], keycode: be_i32(&b[1..5]), meta: be_i32(&b[5..9]) }
        }
        C_PING => {
            let b: [u8; PING_SIZE - 1] = read_array(f)?;
            ClientMessage::Ping(be_i64(&b))
        }
        C_CURSOR => {
            let b: [u8; CURSOR_SIZE - 1] = read_array(f)?;
            ClientMessage::Cursor {
                visible: b[0],
                x: u16::from_be_bytes([b[1], b[2]]),
                y: u16::from_be_bytes([b[3], b[4]]),
            }
        }
        C_PACER => {
            let b: [u8; PACER_SIZE - 1] = read_array(f)?;
            ClientMessage::Pacer(be_i32(&b))
        }
        C_TIMING => {
            let b: [u8; TIMING_SIZE - 1] = read_array(f)?;
            ClientMessage::Timing { mode: b[0], backdate_us: be_i32(&b[1..5]), min_gap_us: be_i32(&b[5..9]) }
        }
        C_TUNE => {
            // v24 sends it on every connect: a reader that did not know it (the demo phone) dropped the
            // connection, and the demo then reconnected every second
            let b: [u8; TUNE_SIZE - 1] = read_array(f)?;
            ClientMessage::Tune { key: b[0], value: be_i32(&b[1..5]) }
        }
        C_HUD => {
            let b: [u8; HUD_HEADER_SIZE - 1] = read_array(f)?;
            let n = u16::from_be_bytes([b[3], b[4]]) as usize;
            let text = String::from_utf8_lossy(&read_exact(f, n)?).into_owned();
            ClientMessage::Hud { visible: b[0], corner: b[1], scale_pct: b[2], text }
        }
        C_KEYMAP => {
            let b: [u8; 5] = read_array(f)?;
            let count = u16::from_be_bytes([b[3], b[4]]) as usize;
            let mut items = Vec::with_capacity(count.min(KEYMAP_MAX_ITEMS));
            for _ in 0..count {
                let h: [u8; 8] = read_array(f)?;
                let unit = |i: usize| f64::from(u16::from_be_bytes([h[i], h[i + 1]])) / 65535.0;
                let mut labels = Vec::new();
                for _ in 0..h[7] {
                    let len: [u8; 1] = read_array(f)?;
                    labels.push(String::from_utf8_lossy(&read_exact(f, len[0] as usize)?).into_owned());
                }
                items.push(KeymapItem { kind: h[0], x: unit(1), y: unit(3), r: unit(5), labels });
            }
            ClientMessage::Keymap { visible: b[0], opacity_pct: b[1], scale_pct: b[2], items }
        }
        C_RESET => ClientMessage::Reset,
        C_BYE => ClientMessage::Bye,
        other => return Err(ReadError::Unknown(other)),
    };
    Ok(Some(msg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn read_client(h: &str) -> Option<ClientMessage> {
        let mut c = Cursor::new(unhex(h));
        let m = read_client_message(&mut c).unwrap();
        assert_eq!(c.position() as usize, h.len() / 2, "the whole message was consumed");
        m
    }

    fn read_device(h: &str) -> Option<DeviceMessage> {
        let mut c = Cursor::new(unhex(h));
        let m = read_device_message(&mut c).unwrap();
        assert_eq!(c.position() as usize, h.len() / 2, "the whole message was consumed");
        m
    }

    // ---- ports of the protocol tests in tests/test_link.py ----

    #[test]
    fn foreground_message_round_trip() {
        let data = foreground("com.example.shooter");
        let mut want = vec![0x89, 0, 19];
        want.extend_from_slice(b"com.example.shooter");
        assert_eq!(data, want);
        assert_eq!(
            read_device_message(&mut Cursor::new(data)).unwrap(),
            Some(DeviceMessage::Foreground("com.example.shooter".to_string()))
        );
        assert_eq!(
            read_device_message(&mut Cursor::new(foreground(""))).unwrap(),
            Some(DeviceMessage::Foreground(String::new()))
        );
        assert_eq!(
            read_device_message(&mut Cursor::new(foreground("com.\u{e9}.\u{f1}"))).unwrap(),
            Some(DeviceMessage::Foreground("com.\u{e9}.\u{f1}".to_string()))
        );
    }

    #[test]
    fn messages_after_the_foreground_message_still_decode() {
        let mut bytes = foreground("a.b");
        bytes.extend_from_slice(&pong(7));
        bytes.extend(foreground("c.d"));
        let mut stream = Cursor::new(bytes);
        assert_eq!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Foreground("a.b".into())));
        assert_eq!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Pong(7)));
        assert_eq!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Foreground("c.d".into())));
        assert_eq!(read_device_message(&mut stream).unwrap(), None);
    }

    #[test]
    fn pacer_encoding_is_clamped() {
        let mut want = vec![C_PACER];
        want.extend_from_slice(&1500i32.to_be_bytes());
        assert_eq!(pacer(1500).to_vec(), want);
        assert_eq!(pacer(-5)[1..], 0i32.to_be_bytes());
        assert_eq!(pacer(99999)[1..], 10000i32.to_be_bytes());
    }

    #[test]
    fn timing_message_round_trip() {
        let data = timing(TIMING_FRAME, 5000, 2000);
        let mut want = vec![C_TIMING, 1];
        want.extend_from_slice(&5000i32.to_be_bytes());
        want.extend_from_slice(&2000i32.to_be_bytes());
        assert_eq!(data.to_vec(), want);
        assert_eq!(
            read_client_message(&mut Cursor::new(data)).unwrap(),
            Some(ClientMessage::Timing { mode: TIMING_FRAME, backdate_us: 5000, min_gap_us: 2000 })
        );
        let data = timing(TIMING_CLASSIC, 0, 0);
        let mut want = vec![C_TIMING, 0];
        want.extend_from_slice(&[0u8; 8]);
        assert_eq!(data.to_vec(), want);
        assert_eq!(
            read_client_message(&mut Cursor::new(data)).unwrap(),
            Some(ClientMessage::Timing { mode: TIMING_CLASSIC, backdate_us: 0, min_gap_us: 0 })
        );
    }

    #[test]
    fn timing_values_are_clamped() {
        let parse = |m: [u8; TIMING_SIZE]| read_client_message(&mut Cursor::new(m)).unwrap().unwrap();
        assert_eq!(parse(timing(TIMING_FRAME, -5, -1)), ClientMessage::Timing { mode: 1, backdate_us: 0, min_gap_us: 0 });
        assert_eq!(
            parse(timing(TIMING_FRAME, 99999, 99999)),
            ClientMessage::Timing { mode: 1, backdate_us: 20000, min_gap_us: 10000 }
        );
        assert!(matches!(parse(timing(7, 5000, 2000)), ClientMessage::Timing { mode: TIMING_CLASSIC, .. }));
    }

    /// The Python test `test_python_and_java_agree`: a mismatch would only show on a phone ("server
    /// protocol v6, client v7: rebuild the server"), so the constants are checked against Server.java.
    #[test]
    fn rust_and_java_agree() {
        // the server next to this workspace (crates/pk-base/../../server)
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server/src/com/phonekey/server/Server.java");
        let Ok(java) = std::fs::read_to_string(&path) else { return };
        let constant = |name: &str| -> i64 {
            let at = java.find(&format!("{name} = ")).unwrap_or_else(|| panic!("{name} not in Server.java"));
            let rest = &java[at + name.len() + 3..];
            let value = rest[..rest.find(';').unwrap()].trim();
            match value.strip_prefix("0x") {
                Some(h) => i64::from_str_radix(h, 16).unwrap(),
                None => value.parse().unwrap(),
            }
        };
        assert_eq!(constant("PROTOCOL_VERSION"), i64::from(VERSION));
        for (name, value) in [
            ("MSG_TOUCH", C_TOUCH),
            ("MSG_KEY", C_KEY),
            ("MSG_RESET", C_RESET),
            ("MSG_PING", C_PING),
            ("MSG_BYE", C_BYE),
            ("MSG_CURSOR", C_CURSOR),
            ("MSG_CROSSHAIR", C_CROSSHAIR),
            ("MSG_STYLE", C_STYLE),
            ("MSG_PACER", C_PACER),
            ("MSG_TIMING", C_TIMING),
            ("MSG_HELLO", S_HELLO),
            ("MSG_DISPLAY", S_DISPLAY),
            ("MSG_PONG", S_PONG),
            ("MSG_ERROR", S_ERROR),
            ("MSG_INFO", S_INFO),
            ("MSG_CURSOR_STATE", S_CURSOR),
            ("MSG_STATS", S_STATS),
            ("MSG_FOREGROUND", S_FOREGROUND),
        ] {
            assert_eq!(constant(name), i64::from(value), "{name}");
        }
        assert!(java.contains("0x89 FOREGROUND"));
    }

    /// v28's additions against the v28 server's Java sources (this crate's own copy, `v28\server`): each constant is
    /// checked once the server defines it under the name below (written in parallel by another agent, so a name that
    /// is not there yet is skipped).
    #[test]
    fn v28_constants_agree_with_the_v28_server() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server/src/com/phonekey/server");
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        let java: String = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "java"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .collect();
        for (name, value) in [
            ("MSG_HUD", C_HUD),
            ("MSG_FRAMES", S_FRAMES),
            ("MSG_PHONE", S_PHONE),
            ("TUNE_FRAMES", TUNE_FRAMES),
            ("TUNE_AUTO_BUFFER", TUNE_AUTO_BUFFER),
            ("TUNE_PHONE_STATS", TUNE_PHONE_STATS),
        ] {
            let Some(at) = java.find(&format!(" {name} = ")) else { continue };
            let rest = &java[at + name.len() + 4..];
            let text = rest[..rest.find(';').unwrap()].trim();
            let found = match text.strip_prefix("0x") {
                Some(h) => i64::from_str_radix(h, 16),
                None => text.parse(),
            };
            if let Ok(found) = found {
                assert_eq!(found, i64::from(value), "{name} in the v28 server");
            }
        }
    }

    // ---- reading ----

    #[test]
    fn end_of_stream_is_none_and_half_a_message_is_closed() {
        assert!(read_device_message(&mut Cursor::new(Vec::new())).unwrap().is_none());
        assert!(read_client_message(&mut Cursor::new(Vec::new())).unwrap().is_none());
        for len in 1..hello(1, 2, 3).len() {
            let cut = hello(1, 2, 3)[..len].to_vec();
            assert!(matches!(read_device_message(&mut Cursor::new(cut)), Err(ReadError::Closed)), "cut at {len}");
        }
        for len in 1..touch(DOWN, 0, 0.1, 0.1, Some(0)).len() {
            let cut = touch(DOWN, 0, 0.1, 0.1, Some(0))[..len].to_vec();
            assert!(matches!(read_client_message(&mut Cursor::new(cut)), Err(ReadError::Closed)), "cut at {len}");
        }
        // text cut inside its body
        let mut cut = foreground("com.example");
        cut.truncate(cut.len() - 1);
        assert!(matches!(read_device_message(&mut Cursor::new(cut)), Err(ReadError::Closed)));
    }

    #[test]
    fn unknown_types_are_errors() {
        match read_device_message(&mut Cursor::new(vec![0x7f, 0, 0])) {
            Err(ReadError::Unknown(0x7f)) => {}
            other => panic!("{other:?}"),
        }
        match read_client_message(&mut Cursor::new(vec![0x7e])) {
            Err(ReadError::Unknown(0x7e)) => {}
            other => panic!("{other:?}"),
        }
        assert_eq!(ReadError::Closed.to_string(), "connection closed");
        assert_eq!(ReadError::Unknown(0x7f).to_string(), "unknown message 0x7f");
    }

    #[test]
    fn read_exact_collects_short_reads_and_reports_closed() {
        struct OneByte(Vec<u8>);
        impl Read for OneByte {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() || buf.is_empty() {
                    return Ok(0);
                }
                buf[0] = self.0.remove(0);
                Ok(1)
            }
        }
        assert_eq!(read_exact(&mut OneByte(vec![1, 2, 3, 4]), 3).unwrap(), vec![1, 2, 3]);
        assert!(matches!(read_exact(&mut OneByte(vec![1]), 2), Err(ReadError::Closed)));
        assert_eq!(read_exact(&mut OneByte(vec![]), 0).unwrap(), Vec::<u8>::new());
        // a whole HELLO through a reader that hands out one byte at a time
        let bytes = hello(2400, 1080, 1);
        let mut reader = OneByte(bytes.to_vec());
        assert_eq!(
            read_device_message(&mut reader).unwrap(),
            Some(DeviceMessage::Hello { magic: *MAGIC, version: VERSION, width: 2400, height: 1080, rotation: 1 })
        );
    }

    #[test]
    fn invalid_utf8_in_text_is_replaced() {
        let data = vec![S_INFO, 0, 3, b'a', 0xff, b'b'];
        let m = read_device_message(&mut Cursor::new(data)).unwrap();
        assert_eq!(m, Some(DeviceMessage::Info("a\u{fffd}b".to_string())));
    }

    #[test]
    fn kinds_match_the_type_bytes() {
        assert_eq!(read_device("830000000000000007").unwrap().kind(), S_PONG);
        assert_eq!(DeviceMessage::Error(String::new()).kind(), S_ERROR);
        assert_eq!(DeviceMessage::Cursor(1).kind(), S_CURSOR);
        assert_eq!(ClientMessage::Reset.kind(), C_RESET);
        assert_eq!(ClientMessage::Bye.kind(), C_BYE);
        assert_eq!(ClientMessage::Pacer(1).kind(), C_PACER);
    }

    #[test]
    fn every_builder_output_has_its_documented_size() {
        assert_eq!(touch(DOWN, 0, 0.0, 0.0, Some(0)).len(), TOUCH_SIZE);
        assert_eq!(crosshair(true, 8, 0).len(), CROSSHAIR_SIZE);
        assert_eq!(key(DOWN, 4, 0).len(), KEY_SIZE);
        assert_eq!(ping(1).len(), PING_SIZE);
        assert_eq!(cursor(true, 0.0, 0.0).len(), CURSOR_SIZE);
        assert_eq!(pacer(1).len(), PACER_SIZE);
        assert_eq!(timing(0, 0, 0).len(), TIMING_SIZE);
        assert_eq!(hello(1, 1, 1).len(), 1 + HELLO_SIZE);
        assert_eq!(display(1, 1, 1).len(), 1 + DISPLAY_SIZE);
        assert_eq!(pong(1).len(), 1 + PONG_SIZE);
        assert_eq!(stats(1, 1, 1, 1).len(), 1 + STATS_SIZE);
    }

    #[test]
    fn touch_without_a_stamp_uses_the_clock() {
        let before = crate::clock::now_us() & 0xFFFF_FFFF;
        let m = touch(MOVE, 0, 0.5, 0.5, None);
        let stamp = u32::from_be_bytes([m[11], m[12], m[13], m[14]]) as i64;
        let after = crate::clock::now_us() & 0xFFFF_FFFF;
        if before <= after {
            assert!((before..=after).contains(&stamp));
        }
    }

    #[test]
    fn constants_are_the_python_values() {
        assert_eq!(VERSION, 7);
        assert_eq!(MAGIC, b"PKEY");
        assert_eq!((DOWN, MOVE, UP), (0, 1, 2));
        assert_eq!((TIMING_CLASSIC, TIMING_FRAME), (0, 1));
        assert_eq!((CURSOR_SHOWN, CURSOR_FAILED), (1, 2));
        assert_eq!(
            [C_TOUCH, C_KEY, C_RESET, C_PING, C_BYE, C_CURSOR, C_CROSSHAIR, C_PACER, C_TIMING],
            [0x01, 0x02, 0x03, 0x04, 0x05, 0x08, 0x09, 0x0A, 0x0B]
        );
        assert_eq!(
            [S_HELLO, S_DISPLAY, S_PONG, S_ERROR, S_INFO, S_CURSOR, S_STATS, S_FOREGROUND],
            [0x81, 0x82, 0x83, 0x84, 0x85, 0x87, 0x88, 0x89]
        );
    }

    // Golden vectors: the hex of what the Python phonekey/protocol.py builds for the same arguments.
    #[test]
    fn touch_matches_python() {
        let cases: &[(u8, u8, f64, f64, i64, &str)] = &[
            (0, 0, 0.25, 0.5, 123456, "01000000004000000080000001e240"),
            (1, 3, 0.3, 0.5, 4294967300, "01010300004ccd0000800000000004"),
            (2, 1, -0.5, 1.5, 99, "010201ffff80000001800000000063"),
            (1, 2, 0.123456789, 0.987654321, 4294967295, "01010200001f9b0000fcd7ffffffff"),
            (1, 9, 7.62939453125e-06, 2.288818359375e-05, 1, "010109000000000000000200000001"),
            (1, 9, 3.814697265625e-05, 5.340576171875e-05, 2, "010109000000020000000400000002"),
            (0, 0, 40000.0, -40000.0, 0, "0100007fffffff8000000000000000"),
            (0, 0, 1.0, 1.0, -1, "0100000001000000010000ffffffff"),
            (0, 4, 0.0, 0.0, 78187493530, "01000400000000000000003456789a"),
        ];
        for &(a, p, x, y, t, want) in cases {
            assert_eq!(hex(&touch(a, p, x, y, Some(t))), want, "touch({a}, {p}, {x}, {y}, {t})");
        }
    }

    #[test]
    fn crosshair_matches_python() {
        let cases: &[(bool, i32, u32, &str)] = &[
            (true, 14, 0xff07ff18, "09010eff07ff18"),
            (false, 8, 0xff07ff18, "090008ff07ff18"),
            (true, 1, 0x80000000, "09010280000000"),
            (true, 300, 0xffffffff, "0901ffffffffff"),
            (true, -5, 0x0, "09010200000000"),
            (true, 255, 0x7fffffff, "0901ff7fffffff"),
        ];
        for &(v, d, a, want) in cases {
            assert_eq!(hex(&crosshair(v, d, a)), want);
        }
        // Python defaults: diameter 8, argb 0xFF07FF18
        assert_eq!(hex(&crosshair(true, 8, 0xFF07FF18)), "090108ff07ff18");
    }

    #[test]
    fn key_matches_python() {
        let cases: &[(u8, i32, i32, &str)] = &[
            (0, 4, 0, "02000000000400000000"),
            (2, 111, 4096, "02020000006f00001000"),
            (0, -1, -1, "0200ffffffffffffffff"),
            (2, 187, 2147483647, "0202000000bb7fffffff"),
        ];
        for &(a, k, m, want) in cases {
            assert_eq!(hex(&key(a, k, m)), want);
        }
    }

    #[test]
    fn small_messages_match_python() {
        assert_eq!(hex(&reset()), "03");
        assert_eq!(hex(&bye()), "05");
        assert_eq!(hex(&ping(0)), "040000000000000000");
        assert_eq!(hex(&ping(-1)), "04ffffffffffffffff");
        assert_eq!(hex(&ping(1099511627781)), "040000010000000005");
        assert_eq!(hex(&ping(7)), "040000000000000007");
        assert_eq!(hex(&pacer(2000)), "0a000007d0");
        assert_eq!(hex(&pacer(1500)), "0a000005dc");
        assert_eq!(hex(&pacer(0)), "0a00000000");
        assert_eq!(hex(&pacer(-5)), "0a00000000");
        assert_eq!(hex(&pacer(99999)), "0a00002710");
        assert_eq!(hex(&pacer(10000)), "0a00002710");
        assert_eq!(hex(&timing(1, 5000, 2000)), "0b0100001388000007d0");
        assert_eq!(hex(&timing(0, 5000, 2000)), "0b0000001388000007d0");
        assert_eq!(hex(&timing(7, 30000, -1)), "0b0000004e2000000000");
        assert_eq!(hex(&timing(1, -4, 20000)), "0b010000000000002710");
        assert_eq!(hex(&timing(TIMING_FRAME_SMOOTH, 5000, 2000)), "0b0200001388000007d0"); // v21 key-press smoothing
        assert_eq!(hex(&timing(1, 0, 0)), "0b010000000000000000");
        assert_eq!(hex(&timing(0, 20000, 10000)), "0b0000004e2000002710");
        assert_eq!(hex(&cursor(true, 0.5, 0.5)), "080180008000");
        assert_eq!(hex(&cursor(false, -1.0, 2.0)), "08000000ffff");
        assert_eq!(hex(&cursor(true, 0.123456, 0.999999)), "08011f9bffff");
        assert_eq!(hex(&cursor(true, 7.6e-06, 7.62944e-06)), "080100000000");
        assert_eq!(hex(&cursor(true, 1.0, 0.0)), "0801ffff0000");
        assert_eq!(hex(&cursor(true, 0.3333333333333333, 0.6666666666666666)), "08015555aaaa");
    }

    #[test]
    fn device_messages_match_python() {
        assert_eq!(hex(&hello(2400, 1080, 1)), "81504b455907000009600000043801");
        assert_eq!(hex(&hello(-1, 0, 255)), "81504b455907ffffffff00000000ff");
        assert_eq!(hex(&display(1080, 2400, 3)), "82000004380000096003");
        assert_eq!(hex(&pong(7)), "830000000000000007");
        assert_eq!(hex(&pong(-3)), "83fffffffffffffffd");
        assert_eq!(hex(&pong(1099511627776)), "830000010000000000");
        assert_eq!(hex(&stats(2000, 2000, 0, 0)), "88000007d0000007d00000000000000000");
        assert_eq!(hex(&stats(-1, 5, 6, 7)), "88ffffffff000000050000000600000007");
        assert_eq!(hex(&cursor_state(1)), "8701");
        assert_eq!(hex(&cursor_state(2)), "8702");
        assert_eq!(hex(&text(0x85, "hi")), "8500026869");
        assert_eq!(hex(&text(0x84, "\u{e9}")), "840002c3a9");
        assert_eq!(hex(&text(0x85, "")), "850000");
        assert_eq!(hex(&text(0x84, "PhoneKey demo device (no phone connected)")), "84002950686f6e654b65792064656d6f2064657669636520286e6f2070686f6e6520636f6e6e656374656429");
        assert_eq!(hex(&foreground("com.example.shooter")), "890013636f6d2e6578616d706c652e73686f6f746572");
        assert_eq!(hex(&foreground("")), "890000");
        assert_eq!(hex(&foreground("com.\u{e9}.\u{f1}")), "890009636f6d2ec3a92ec3b1");
        let big = text(S_INFO, &"x".repeat(70000));
        assert_eq!(big.len(), 65538);
        assert_eq!(hex(&big[..8]), "85ffff7878787878");
        let cut = text(S_INFO, &("a".repeat(65534) + "\u{e9}"));
        assert_eq!(cut.len(), 65538);
        assert_eq!(hex(&cut[cut.len() - 3..]), "6161c3");
    }

    #[test]
    fn client_messages_parse_like_python() {
        assert_eq!(read_client("010002000040000000c00000000005"), Some(ClientMessage::Touch { action: 0, pointer: 2, x: 16384, y: 49152 }), "kind 1");
        assert_eq!(read_client("010200ffff00000002000000000005"), Some(ClientMessage::Touch { action: 2, pointer: 0, x: -65536, y: 131072 }), "kind 1");
        assert_eq!(read_client("09010eff07ff18"), Some(ClientMessage::Crosshair { visible: 1, diameter: 14, argb: -16253160 }), "kind 9");
        assert_eq!(
            read_client("0f020304010164ffffd21f"),
            Some(ClientMessage::Style { shape: 2, thickness: 3, gap: 4, outline: 1, cursor_shape: 1, cursor_scale_pct: 100, cursor_argb: -11745 }),
            "kind 15 (v32)"
        );
        assert_eq!(read_client("02000000000400000000"), Some(ClientMessage::Key { action: 0, keycode: 4, meta: 0 }), "kind 2");
        assert_eq!(read_client("040000010000000005"), Some(ClientMessage::Ping(1099511627781)), "kind 4");
        assert_eq!(read_client("080180004000"), Some(ClientMessage::Cursor { visible: 1, x: 32768, y: 16384 }), "kind 8");
        assert_eq!(read_client("0a000007d0"), Some(ClientMessage::Pacer(2000)), "kind 10");
        assert_eq!(read_client("0b0100001388000007d0"), Some(ClientMessage::Timing { mode: 1, backdate_us: 5000, min_gap_us: 2000 }), "kind 11");
        assert_eq!(read_client("0c0400004092"), Some(ClientMessage::Tune { key: TUNE_EVEN, value: 16530 }), "kind 12");
        assert_eq!(read_client(&hex(&tune(TUNE_FLUSH, 1))), Some(ClientMessage::Tune { key: TUNE_FLUSH, value: 1 }));
        assert_eq!(read_client("03"), Some(ClientMessage::Reset), "kind 3");
        assert_eq!(read_client("05"), Some(ClientMessage::Bye), "kind 5");
    }

    #[test]
    fn device_messages_parse_like_python() {
        assert_eq!(read_device("81504b455907000009600000043801"), Some(DeviceMessage::Hello { magic: [80, 75, 69, 89], version: 7, width: 2400, height: 1080, rotation: 1 }));
        assert_eq!(read_device("82000004380000096003"), Some(DeviceMessage::Display { width: 1080, height: 2400, rotation: 3 }));
        assert_eq!(read_device("830000000000000007"), Some(DeviceMessage::Pong(7)));
        assert_eq!(read_device("83fffffffffffffffd"), Some(DeviceMessage::Pong(-3)));
        assert_eq!(read_device("88000007d0000007d00000000000000000"), Some(DeviceMessage::Stats { buffer_us: 2000, max_buffer_us: 2000, late_events: 0, events: 0 }));
        assert_eq!(read_device("88ffffffff000000050000000600000007"), Some(DeviceMessage::Stats { buffer_us: -1, max_buffer_us: 5, late_events: 6, events: 7 }));
        assert_eq!(read_device("8701"), Some(DeviceMessage::Cursor(1)));
        assert_eq!(read_device("8702"), Some(DeviceMessage::Cursor(2)));
        assert_eq!(read_device("8500026869"), Some(DeviceMessage::Info("hi".to_string())));
        assert_eq!(read_device("840002c3a9"), Some(DeviceMessage::Error("\u{e9}".to_string())));
        assert_eq!(read_device("890013636f6d2e6578616d706c652e73686f6f746572"), Some(DeviceMessage::Foreground("com.example.shooter".to_string())));
        assert_eq!(read_device("890000"), Some(DeviceMessage::Foreground("".to_string())));
        assert_eq!(read_device("890009636f6d2ec3a92ec3b1"), Some(DeviceMessage::Foreground("com.\u{e9}.\u{f1}".to_string())));
    }

    // ---- v28: phone HUD, frame statistics, phone health ----

    #[test]
    fn v28_constants_are_the_plans() {
        assert_eq!((C_HUD, S_FRAMES, S_PHONE), (0x0D, 0x8A, 0x8B));
        assert_eq!((TUNE_FRAMES, TUNE_AUTO_BUFFER, TUNE_PHONE_STATS), (8, 9, 10));
        assert_eq!(
            [HUD_TOP_LEFT, HUD_TOP_RIGHT, HUD_BOTTOM_LEFT, HUD_BOTTOM_RIGHT, HUD_TOP_CENTER],
            [0, 1, 2, 3, 4]
        );
        assert_eq!((HUD_TEXT_MAX, HUD_SCALE_MIN, HUD_SCALE_MAX), (240, 50, 200));
        assert_eq!(DeviceMessage::Frames(FrameStats::default()).kind(), S_FRAMES);
        assert_eq!(DeviceMessage::Phone(PhoneStats::default()).kind(), S_PHONE);
        assert_eq!(ClientMessage::Hud { visible: 0, corner: 0, scale_pct: 100, text: String::new() }.kind(), C_HUD);
    }

    #[test]
    fn keymap_message_reads_back() {
        let items = vec![
            KeymapItem { kind: KEYMAP_KEY, x: 0.25, y: 0.5, r: 0.0, labels: vec!["Tab".into()] },
            KeymapItem { kind: KEYMAP_DPAD, x: 0.2, y: 0.8, r: 0.09, labels: vec!["W".into(), "A".into(), "D".into(), "S".into()] },
        ];
        let b = keymap(true, 60, 260, &items);
        let mut r = &b[..];
        match read_client_message(&mut r).unwrap() {
            Some(ClientMessage::Keymap { visible, opacity_pct, scale_pct, items: got }) => {
                assert_eq!((visible, opacity_pct, scale_pct), (1, 60, 250), "scale capped at 250 (one byte)");
                assert_eq!(got.len(), 2);
                assert_eq!(got[1].labels, vec!["W", "A", "D", "S"]);
                assert!((got[1].r - 0.09).abs() < 1e-4 && (got[0].x - 0.25).abs() < 1e-4);
            }
            other => panic!("{other:?}"),
        }
        assert!(r.is_empty(), "the whole message was read");
    }

    #[test]
    fn keymap_message_layout() {
        let items = vec![
            KeymapItem { kind: KEYMAP_KEY, x: 0.5, y: 1.2, r: 0.0, labels: vec!["F".into()] },
            KeymapItem { kind: KEYMAP_DPAD, x: 0.25, y: 0.75, r: 0.1, labels: vec!["W".into(), "A".into(), "D".into(), "S".into(), "X".into()] },
        ];
        let b = keymap(true, 130, 20, &items);
        assert_eq!(&b[..6], &[C_KEYMAP, 1, 100, 50, 0, 2]);
        // item 1: kind, x 0.5, y clamped to 1.0, r 0, one label "F"
        assert_eq!(&b[6..16], &[0, 0x80, 0x00, 0xFF, 0xFF, 0, 0, 1, 1, b'F']);
        // item 2: four labels kept of five
        assert_eq!(b[16], KEYMAP_DPAD);
        assert_eq!(b[23], 4);
        assert_eq!(b.len(), 16 + 8 + 4 * 2);
        let long = "é".repeat(30); // 60 bytes: cut to 40 on a character boundary
        let b = keymap(false, 50, 100, &[KeymapItem { kind: 0, x: 0.0, y: 0.0, r: 0.0, labels: vec![long] }]);
        assert_eq!((b[13], b[14]), (1, 40));
        assert!(std::str::from_utf8(&b[15..55]).is_ok());
    }

    #[test]
    fn hud_message_layout() {
        // type, visible, corner, scale %, u16 length, UTF-8
        assert_eq!(hex(&hud(true, HUD_TOP_CENTER, 100, "USB 1.3 ms")), "0d010464000a55534220312e33206d73");
        assert_eq!(hex(&hud(false, HUD_BOTTOM_LEFT, 150, "")), "0d0002960000");
        assert_eq!(hex(&hud(true, HUD_TOP_LEFT, 200, "\u{b7}")), "0d0100c80002c2b7");
        assert_eq!(hud(true, HUD_TOP_RIGHT, 100, "").len(), HUD_HEADER_SIZE);
        assert_eq!(
            read_client(&hex(&hud(true, HUD_BOTTOM_RIGHT, 75, "late 0.4% \u{b7} total \u{2248} 58 ms"))),
            Some(ClientMessage::Hud {
                visible: 1,
                corner: HUD_BOTTOM_RIGHT,
                scale_pct: 75,
                text: "late 0.4% \u{b7} total \u{2248} 58 ms".into()
            })
        );
    }

    #[test]
    fn hud_values_are_clamped_and_long_text_is_cut_on_a_character() {
        let parse = |m: Vec<u8>| match read_client_message(&mut Cursor::new(m)).unwrap() {
            Some(ClientMessage::Hud { visible, corner, scale_pct, text }) => (visible, corner, scale_pct, text),
            other => panic!("{other:?}"),
        };
        assert_eq!(parse(hud(true, 9, 10, "x")), (1, HUD_TOP_CENTER, 50, "x".to_string()));
        assert_eq!(parse(hud(true, 255, 255, "")).2, 200);
        assert_eq!(parse(hud(false, HUD_TOP_LEFT, 100, "")).0, 0);
        // 240 bytes at most, never half a character
        let long = "a".repeat(300);
        assert_eq!(parse(hud(true, 0, 100, &long)).3.len(), 240);
        let tricky = "a".repeat(239) + "\u{e9}tail"; // the 2-byte character would end at byte 241
        let text = parse(hud(true, 0, 100, &tricky)).3;
        assert_eq!(text, "a".repeat(239));
        let m = hud(true, 0, 100, &tricky);
        assert_eq!(u16::from_be_bytes([m[4], m[5]]) as usize, 239);
        assert_eq!(m.len(), HUD_HEADER_SIZE + 239);
        let exact = "\u{2248}".repeat(80); // 3 bytes each: exactly 240
        assert_eq!(parse(hud(true, 0, 100, &exact)).3, exact);
    }

    #[test]
    fn cut_utf8_keeps_whole_characters() {
        assert_eq!(cut_utf8("hello", 10), "hello");
        assert_eq!(cut_utf8("hello", 3), "hel");
        assert_eq!(cut_utf8("h\u{e9}llo", 2), "h");
        assert_eq!(cut_utf8("h\u{e9}llo", 3), "h\u{e9}");
        assert_eq!(cut_utf8("\u{1f600}", 3), "");
        assert_eq!(cut_utf8("", 0), "");
    }

    fn sample_frames() -> FrameStats {
        FrameStats {
            fps: 60.25,
            frame_p50_ms: 16.5,
            frame_p95_ms: 20.125,
            jank_pct: 2.5,
            queue_ms: 19.0,
            gpu_ms: 3.25,
            refresh_hz: 120.0,
            frames: 121,
            layer: "SurfaceView[com.example.shooter/com.example.shooter.game.GameActivity]#0(BLAST)".into(),
        }
    }

    #[test]
    fn frames_message_layout_and_round_trip() {
        let s = FrameStats { layer: "L".into(), ..sample_frames() };
        // fps x100, p50 us, p95 us, jank x100, queue us, gpu us, refresh x100, frames, u16 len, name
        assert_eq!(
            hex(&frame_stats(&s)),
            concat!(
                "8a",
                "00001789", "00004074", "00004e9d", "000000fa", "00004a38", "00000cb2", "00002ee0", "00000079",
                "0001", "4c"
            )
        );
        let full = sample_frames();
        assert_eq!(read_device(&hex(&frame_stats(&full))), Some(DeviceMessage::Frames(full.clone())));
        // no game surface: empty name, zero frames
        let none = FrameStats { refresh_hz: 60.0, ..FrameStats::default() };
        let bytes = frame_stats(&none);
        assert_eq!(bytes.len(), 1 + FRAMES_SIZE + TEXT_LEN_SIZE);
        assert_eq!(read_device(&hex(&bytes)), Some(DeviceMessage::Frames(none)));
    }

    #[test]
    fn frames_fields_decode_in_the_apps_units() {
        // what the Java server writes: ints in x100 / microseconds
        let mut b = vec![S_FRAMES];
        for v in [6043i32, 16550, 20100, 210, 19000, 0, 12000, 120] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&[0, 0]);
        match read_device(&hex(&b)) {
            Some(DeviceMessage::Frames(f)) => {
                assert!((f.fps - 60.43).abs() < 1e-9);
                assert!((f.frame_p50_ms - 16.55).abs() < 1e-9);
                assert!((f.frame_p95_ms - 20.1).abs() < 1e-9);
                assert!((f.jank_pct - 2.1).abs() < 1e-9);
                assert!((f.queue_ms - 19.0).abs() < 1e-9);
                assert_eq!(f.gpu_ms, 0.0); // unknown
                assert!((f.refresh_hz - 120.0).abs() < 1e-9);
                assert_eq!(f.frames, 120);
                assert_eq!(f.layer, "");
            }
            other => panic!("{other:?}"),
        }
        // cut inside the fields or the name: the stream ended in the middle of a message
        let full = frame_stats(&sample_frames());
        for len in [1, 5, 33, 34, full.len() - 1] {
            let cut = full[..len].to_vec();
            assert!(matches!(read_device_message(&mut Cursor::new(cut)), Err(ReadError::Closed)), "cut at {len}");
        }
    }

    #[test]
    fn phone_message_layout_round_trip_and_unknowns() {
        let s = PhoneStats { thermal: Some(1), battery_temp_c: Some(37.5), battery_pct: Some(80), cpu_temp_c: Some(44.2) };
        // thermal status, battery 0.1 C, battery %, CPU 0.1 C
        assert_eq!(hex(&phone_stats(&s)), concat!("8b", "00000001", "00000177", "00000050", "000001ba"));
        assert_eq!(read_device(&hex(&phone_stats(&s))), Some(DeviceMessage::Phone(s)));
        // unknown: -1 status and level, -1000 temperatures
        let unknown = PhoneStats::default();
        assert_eq!(hex(&phone_stats(&unknown)), "8bfffffffffffffc18fffffffffffffc18");
        assert_eq!(read_device("8bfffffffffffffc18fffffffffffffc18"), Some(DeviceMessage::Phone(unknown)));
        // cold and odd values: below zero is a real temperature; impossible values are unknown
        let cold = PhoneStats { thermal: Some(0), battery_temp_c: Some(-5.0), battery_pct: Some(0), cpu_temp_c: None };
        assert_eq!(read_device(&hex(&phone_stats(&cold))), Some(DeviceMessage::Phone(cold)));
        let mut odd = vec![S_PHONE];
        for v in [300i32, -2000, 101, i32::MIN] {
            odd.extend_from_slice(&v.to_be_bytes());
        }
        assert_eq!(read_device(&hex(&odd)), Some(DeviceMessage::Phone(PhoneStats::default())));
        assert_eq!(phone_stats(&s).len(), 1 + PHONE_SIZE);
    }

    #[test]
    fn v28_messages_mix_with_the_old_ones() {
        let mut bytes = pong(5).to_vec();
        bytes.extend(frame_stats(&sample_frames()));
        bytes.extend_from_slice(&phone_stats(&PhoneStats::default()));
        bytes.extend_from_slice(&stats(1000, 2000, 3, 4));
        let mut stream = Cursor::new(bytes);
        assert_eq!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Pong(5)));
        assert_eq!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Frames(sample_frames())));
        assert_eq!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Phone(PhoneStats::default())));
        assert!(matches!(read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Stats { late_events: 3, .. })));
        assert_eq!(read_device_message(&mut stream).unwrap(), None);
        // and the client side: a HUD between touches and tunes
        let mut bytes = touch(DOWN, 1, 0.5, 0.5, Some(1)).to_vec();
        bytes.extend(hud(true, HUD_TOP_CENTER, 100, "hi"));
        bytes.extend_from_slice(&tune(TUNE_FRAMES, 500));
        let mut stream = Cursor::new(bytes);
        assert!(matches!(read_client_message(&mut stream).unwrap(), Some(ClientMessage::Touch { pointer: 1, .. })));
        assert!(matches!(read_client_message(&mut stream).unwrap(), Some(ClientMessage::Hud { ref text, .. }) if text == "hi"));
        assert_eq!(read_client_message(&mut stream).unwrap(), Some(ClientMessage::Tune { key: TUNE_FRAMES, value: 500 }));
    }
}
