//! "That felt wrong": a flight recorder of the last 30 seconds of play.
//!
//! The engine thread notes what happened into a ring of fixed-size records that is allocated once: raw input (key
//! and mouse-button changes with their names, mouse movement summed per 4 ms), every touch sent to the phone (with
//! the control it belongs to), mouse look / capture changes, finger re-lands by cause, and the link's round trip and
//! late-touch numbers when they change. Noting something is a copy of 32 bytes into the ring; names (keys, controls)
//! are kept once in a small table and referred to by number, so nothing is allocated per event after a name was seen
//! once.
//!
//! The blackbox key (setting `blackbox_key`, F10 unless the profile uses it) or the app's button copies the last 15
//! seconds out (the ring keeps 30), and a
//! background thread writes them to `blackbox\<date>_<time>.json` in the project folder. The file format is in
//! v24\README.md.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// How much the ring keeps.
pub const KEEP_SECONDS: f64 = 30.0;
/// What the blackbox key (F10) and the app's button save: the last 15 s, the tester's choice (2026-11-19).
pub const KEY_SECONDS: f64 = 15.0;
/// Records in the ring: 30 s of the busiest play (500 camera moves, 250 mouse sums and a few keys per second, about
/// 800 a second) fits more than twice. 64 Ki records of 32 bytes: 2 MiB, allocated once.
pub const CAPACITY: usize = 1 << 16;
/// Mouse movement is summed over windows this long.
pub const MOTION_WINDOW: f64 = 0.004;
/// Names kept at most (keys, controls, notes); later new names show as "?".
const MAX_NAMES: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Empty,
    /// name: the key or button; a: 1 down, 0 up
    Key,
    /// x, y: summed counts; a: reports summed (at most 255); t: start of the window
    Mouse,
    /// a: action (0 down, 1 move, 2 up); b: pointer; x, y: screen fractions; name: the control
    Touch,
    /// a: bits 1 look mode, 2 captured, 4 free cursor held, 8 a fire button aims, 16 mapping on
    Look,
    /// x: round trip ms (-1 unknown); y: late touches; z: touches; w: phone buffer ms (-1 unknown)
    Link,
    /// name: the cause (wall, landing, rest, recenter); x: how many of that cause so far
    Reland,
    /// name: what happened (connected, profile ..., settings, play / edit, focus lost ...)
    Note,
}

/// One thing that happened. 32 bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Record {
    pub t: f64,
    pub kind: Kind,
    pub a: u8,
    pub b: u8,
    pub name: u16,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

/// The last `secs` (at most `KEEP_SECONDS`), copied out of the ring (`BlackBox::snapshot`).
pub struct Snapshot {
    pub now: f64,
    pub secs: f64,
    pub records: Vec<Record>,
    pub names: Vec<String>,
    /// records of the last 30 s the ring had to overwrite (play busier than CAPACITY covers)
    pub lost: u64,
}

pub struct BlackBox {
    ring: Box<[Record]>,
    head: usize,
    len: usize,
    lost: u64,
    names: Vec<String>,
    // the mouse window being summed
    win_start: f64,
    win_dx: f64,
    win_dy: f64,
    win_n: u32,
    /// a whole session written to a text file as it happens (`record_to`): keys, touches, notes, mouse-look state
    tap: Option<std::io::BufWriter<std::fs::File>>,
}

impl Default for BlackBox {
    fn default() -> Self {
        BlackBox::new(CAPACITY)
    }
}

impl BlackBox {
    pub fn new(capacity: usize) -> BlackBox {
        BlackBox {
            ring: vec![Record::default(); capacity.max(16)].into_boxed_slice(),
            head: 0,
            len: 0,
            lost: 0,
            names: Vec::with_capacity(64),
            win_start: f64::NEG_INFINITY,
            win_dx: 0.0,
            win_dy: 0.0,
            win_n: 0,
            tap: None,
        }
    }

    /// From now on also write every key, touch, note and mouse-look change to `path`, one tab-separated line each:
    /// `time  key  name  down|up`, `time  touch  DOWN|MOVE|UP  pointer  x  y  owner` (x, y: fractions of the phone
    /// screen), `time  look  bits`, `time  note  text`. For recording a whole session to replay it later (the ring
    /// only keeps 30 s). Set with the environment variable PHONEKEY_TOUCH_LOG.
    pub fn record_to(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.tap = Some(std::io::BufWriter::new(std::fs::File::create(path)?));
        Ok(())
    }

    fn tap_line(&mut self, flush: bool, line: std::fmt::Arguments) {
        use std::io::Write;
        if let Some(w) = self.tap.as_mut() {
            let _ = w.write_fmt(line);
            let _ = w.write_all(b"
");
            if flush {
                let _ = w.flush();
            }
        }
    }

    fn push(&mut self, r: Record) {
        let cap = self.ring.len();
        if self.len == cap {
            let old = self.ring[self.head];
            if r.t - old.t < KEEP_SECONDS {
                self.lost += 1;
            }
        } else {
            self.len += 1;
        }
        self.ring[self.head] = r;
        self.head = (self.head + 1) % cap;
    }

    /// The number of a name (kept once; a new name allocates, once).
    pub fn name_id(&mut self, name: &str) -> u16 {
        // names are kept at 64 characters: compare the same way, or a longer one would never be found again and every
        // use would add another copy (until the table is full)
        // (a slice, not a copy: this runs for every touch, 500+ a second, and v24 allocated a String each time)
        let name = match name.char_indices().nth(64) {
            Some((cut, _)) => &name[..cut],
            None => name,
        };
        if let Some(i) = self.names.iter().position(|n| n == name) {
            return i as u16;
        }
        if self.names.len() >= MAX_NAMES {
            return u16::MAX;
        }
        self.names.push(name.to_string());
        (self.names.len() - 1) as u16
    }

    pub fn key(&mut self, t: f64, name: &str, down: bool) {
        self.tap_line(true, format_args!("{t:.4}	key	{name}	{}", if down { "down" } else { "up" }));
        let name = self.name_id(name);
        self.push(Record { t, kind: Kind::Key, a: u8::from(down), name, ..Record::default() });
    }

    /// Mouse movement of one engine pass (`n` reports): summed into 4 ms windows.
    pub fn mouse(&mut self, t: f64, dx: f64, dy: f64, n: u32) {
        if t - self.win_start >= MOTION_WINDOW {
            self.flush_mouse();
            self.win_start = t;
        }
        self.win_dx += dx;
        self.win_dy += dy;
        self.win_n += n.max(1);
    }

    fn flush_mouse(&mut self) {
        if self.win_n > 0 {
            let r = Record {
                t: self.win_start,
                kind: Kind::Mouse,
                a: self.win_n.min(255) as u8,
                x: self.win_dx as f32,
                y: self.win_dy as f32,
                ..Record::default()
            };
            self.push(r);
        }
        self.win_dx = 0.0;
        self.win_dy = 0.0;
        self.win_n = 0;
    }

    pub fn touch(&mut self, t: f64, action: u8, pointer: u8, nx: f64, ny: f64, owner: &str) {
        if self.tap.is_some() {
            use pk_base::protocol as P;
            let what = if action == P::DOWN { "DOWN" } else if action == P::UP { "UP" } else { "MOVE" };
            self.tap_line(action != P::MOVE, format_args!("{t:.4}	touch	{what}	{pointer}	{nx:.5}	{ny:.5}	{owner}"));
        }
        let name = self.name_id(owner);
        self.push(Record { t, kind: Kind::Touch, a: action, b: pointer, name, x: nx as f32, y: ny as f32, ..Record::default() });
    }

    pub fn look(&mut self, t: f64, bits: u8) {
        self.tap_line(true, format_args!("{t:.4}	look	{bits}"));
        self.push(Record { t, kind: Kind::Look, a: bits, ..Record::default() });
    }

    pub fn link(&mut self, t: f64, rtt_ms: Option<f64>, late: i32, touches: i32, buffer_ms: Option<f64>) {
        self.push(Record {
            t,
            kind: Kind::Link,
            x: rtt_ms.unwrap_or(-1.0) as f32,
            y: late as f32,
            z: touches as f32,
            w: buffer_ms.unwrap_or(-1.0) as f32,
            ..Record::default()
        });
    }

    pub fn reland(&mut self, t: f64, cause: &str, total: u64) {
        let name = self.name_id(cause);
        self.push(Record { t, kind: Kind::Reland, name, x: total as f32, ..Record::default() });
    }

    pub fn note(&mut self, t: f64, what: &str) {
        self.tap_line(true, format_args!("{t:.4}	note	{what}"));
        let name = self.name_id(what);
        self.push(Record { t, kind: Kind::Note, name, ..Record::default() });
    }

    /// Records held (at most the capacity).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Copy out the last KEEP_SECONDS before `now`, oldest first (allocates: only when the key is pressed).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn snapshot(&mut self, now: f64) -> Snapshot {
        self.snapshot_last(now, KEEP_SECONDS)
    }

    /// The same for the last `secs` (at most KEEP_SECONDS).
    pub fn snapshot_last(&mut self, now: f64, secs: f64) -> Snapshot {
        let secs = secs.min(KEEP_SECONDS);
        self.flush_mouse();
        let cap = self.ring.len();
        let start = (self.head + cap - self.len) % cap;
        let mut records = Vec::with_capacity(self.len);
        for i in 0..self.len {
            let r = self.ring[(start + i) % cap];
            if now - r.t <= secs && r.t <= now + 1.0 {
                records.push(r);
            }
        }
        // a mouse window goes into the ring when it closes, after what happened during it: put it in its place
        records.sort_by(|a, b| a.t.total_cmp(&b.t));
        Snapshot { now, secs, records, names: self.names.clone(), lost: self.lost }
    }
}

fn s(v: &str) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "\"?\"".into())
}

/// The file's text: a header object, then one event per line (see the format in v24\README.md).
pub fn to_json(snap: &Snapshot, header: Map<String, Value>) -> String {
    let name = |i: u16| snap.names.get(usize::from(i)).map_or("?", String::as_str);
    let mut out = String::with_capacity(64 + snap.records.len() * 48);
    let mut head = header;
    head.insert("format".into(), json!("phonekey-blackbox-1"));
    head.insert("seconds".into(), json!(snap.secs));
    let first = snap.records.first().map_or(0.0, |r| r.t - snap.now);
    head.insert("covers_from".into(), json!((first * 1000.0).round() / 1000.0));
    head.insert("events_count".into(), json!(snap.records.len()));
    head.insert("lost".into(), json!(snap.lost));
    let head_text = serde_json::to_string_pretty(&Value::Object(head)).unwrap_or_else(|_| "{}".into());
    // the header, without its closing brace, then "events"
    let open = head_text.trim_end();
    out.push_str(open.strip_suffix('}').unwrap_or(open).trim_end());
    out.push_str(",\n  \"events\": [\n");
    for (i, r) in snap.records.iter().enumerate() {
        let t = r.t - snap.now;
        out.push_str("    [");
        let _ = write!(out, "{t:.4}, ");
        match r.kind {
            Kind::Key => {
                let _ = write!(out, "\"key\", {}, {}", s(name(r.name)), r.a);
            }
            Kind::Mouse => {
                let _ = write!(out, "\"mouse\", {}, {}, {}", r.x, r.y, r.a);
            }
            Kind::Touch => {
                let action = match r.a {
                    0 => "down",
                    1 => "move",
                    2 => "up",
                    _ => "?",
                };
                let _ = write!(out, "\"touch\", \"{action}\", {}, {:.5}, {:.5}, {}", r.b, r.x, r.y, s(name(r.name)));
            }
            Kind::Look => {
                let b = |bit: u8| r.a & bit != 0;
                let _ = write!(
                    out,
                    "\"look\", {{\"look\": {}, \"captured\": {}, \"free\": {}, \"aiming\": {}, \"enabled\": {}}}",
                    b(1),
                    b(2),
                    b(4),
                    b(8),
                    b(16)
                );
            }
            Kind::Link => {
                let opt = |v: f32| if v < 0.0 { "null".to_string() } else { format!("{v:.2}") };
                let _ = write!(
                    out,
                    "\"link\", {{\"rtt_ms\": {}, \"late\": {}, \"touches\": {}, \"buffer_ms\": {}}}",
                    opt(r.x),
                    r.y as i64,
                    r.z as i64,
                    opt(r.w)
                );
            }
            Kind::Reland => {
                let _ = write!(out, "\"reland\", {}, {}", s(name(r.name)), r.x as u64);
            }
            Kind::Note => {
                let _ = write!(out, "\"note\", {}", s(name(r.name)));
            }
            Kind::Empty => {
                let _ = write!(out, "\"?\"");
            }
        }
        out.push(']');
        if i + 1 < snap.records.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  ]\n}\n");
    out
}

/// `blackbox\2026-11-10_14-30-12.json` (a second file in the same second gets "-2" ...). `stamp` is the local date
/// and time as "YYYY-MM-DD_HH-MM-SS".
pub fn file_path(root: &Path, stamp: &str) -> PathBuf {
    file_path_in(root, None, stamp)
}

/// Like `file_path`, in a subfolder of `blackbox\` when `sub` is given (v26: `auto` for the glitch watch).
pub fn file_path_in(root: &Path, sub: Option<&str>, stamp: &str) -> PathBuf {
    let mut dir = root.join("blackbox");
    if let Some(sub) = sub {
        dir = dir.join(sub);
    }
    let mut path = dir.join(format!("{stamp}.json"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stamp}-{n}.json"));
        n += 1;
    }
    path
}

/// Write the file (makes the folder).
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// The local date and time for file names: "YYYY-MM-DD_HH-MM-SS".
pub fn stamp_now() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: SYSTEMTIME is plain integers; GetLocalTime fills it in
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_32_bytes_and_the_ring_never_grows() {
        assert_eq!(std::mem::size_of::<Record>(), 32);
        let mut b = BlackBox::new(64);
        for i in 0..1000 {
            b.touch(f64::from(i) * 0.001, 1, 0, 0.5, 0.5, "Camera");
        }
        assert_eq!(b.len(), 64);
        assert_eq!(b.ring.len(), 64);
        assert_eq!(b.names.len(), 1);
        let snap = b.snapshot(1.0);
        assert_eq!(snap.records.len(), 64); // the newest 64
        assert!((snap.records[0].t - 0.936).abs() < 1e-9);
        assert_eq!(snap.lost, 1000 - 64, "they were all younger than 30 s");
    }

    #[test]
    fn a_name_longer_than_the_limit_is_found_again_and_not_added_every_time() {
        let mut b = BlackBox::new(64);
        let long = "profile loaded: ".to_string() + &"x".repeat(80);
        for i in 0..5 {
            b.note(f64::from(i), &long);
        }
        assert_eq!(b.names.len(), 1, "one entry, not one per note");
        assert_eq!(b.names[0].chars().count(), 64);
    }

    #[test]
    fn only_the_last_30_seconds_go_into_the_file() {
        let mut b = BlackBox::new(1024);
        b.key(0.0, "w", true);
        b.key(5.0, "w", false);
        b.key(20.0, "space", true);
        let snap = b.snapshot(34.0); // 34, 29 and 14 s ago
        assert_eq!(snap.records.iter().map(|r| r.t).collect::<Vec<_>>(), [5.0, 20.0]);
        assert_eq!(snap.lost, 0);
    }

    #[test]
    fn the_blackbox_key_saves_only_the_last_15_seconds_and_says_so() {
        let mut b = BlackBox::new(1024);
        b.key(0.0, "w", true);
        b.key(19.0, "w", false);
        b.key(21.0, "mouse left", true);
        b.key(33.5, "f10", true);
        let snap = b.snapshot_last(34.0, KEY_SECONDS); // 34, 15, 13 and 0.5 s ago
        assert_eq!(snap.records.iter().map(|r| r.t).collect::<Vec<_>>(), [19.0, 21.0, 33.5]);
        let text = to_json(&snap, Map::new());
        assert!(text.contains("\"seconds\": 15.0"), "{text}");
        // the ring itself keeps 30 s
        assert_eq!(b.snapshot(34.0).secs, KEEP_SECONDS);
    }

    #[test]
    fn mouse_movement_is_summed_per_4_ms() {
        let mut b = BlackBox::new(1024);
        for i in 0..10 {
            b.mouse(1.0 + f64::from(i) * 0.001, 2.0, -1.0, 1); // 1 ms reports: 4 per window
        }
        let snap = b.snapshot(1.1);
        let sums: Vec<(f32, f32, u8)> = snap.records.iter().map(|r| (r.x, r.y, r.a)).collect();
        assert_eq!(sums, [(8.0, -4.0, 4), (8.0, -4.0, 4), (4.0, -2.0, 2)]);
    }

    #[test]
    fn the_file_is_json_with_the_header_and_every_kind_of_event() {
        let mut b = BlackBox::new(1024);
        b.note(9.0, "connected");
        b.key(9.5, "mouse left", true);
        b.mouse(9.6, 3.0, 0.0, 2);
        b.touch(9.7, 0, 3, 0.8256, 0.721, "Fire \"1\"");
        b.look(9.8, 1 | 2 | 8 | 16);
        b.link(9.85, Some(1.4), 3, 1200, None);
        b.reland(9.9, "landing", 7);
        let snap = b.snapshot(10.0);
        let mut head = Map::new();
        head.insert("profile".into(), json!({"name": "the test game"}));
        let text = to_json(&snap, head);
        let v: Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(v["format"], "phonekey-blackbox-1");
        assert_eq!(v["profile"]["name"], "the test game");
        let ev = v["events"].as_array().unwrap();
        assert_eq!(ev.len(), 7);
        assert_eq!(ev[0], json!([-1.0, "note", "connected"]));
        assert_eq!(ev[1], json!([-0.5, "key", "mouse left", 1]));
        assert_eq!(ev[2][1], "mouse");
        assert_eq!(ev[3], json!([-0.3, "touch", "down", 3, 0.8256, 0.721, "Fire \"1\""]));
        assert_eq!(ev[4][2], json!({"look": true, "captured": true, "free": false, "aiming": true, "enabled": true}));
        assert_eq!(ev[5][2]["rtt_ms"], 1.4);
        assert!(ev[5][2]["buffer_ms"].is_null());
        assert_eq!(ev[6], json!([-0.1, "reland", "landing", 7]));
    }

    #[test]
    fn file_names_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("pk32-blackbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = file_path(&dir, "2026-11-10_14-30-12");
        write(&a, "{}").unwrap();
        let b = file_path(&dir, "2026-11-10_14-30-12");
        assert_ne!(a, b);
        assert!(b.to_string_lossy().ends_with("2026-11-10_14-30-12-2.json"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(stamp_now().len(), 19);
    }
}
