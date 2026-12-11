//! v28 session reports: each play session (the first touch sent after connecting -> disconnect, app close, or 10
//! minutes without a touch) is summed up in `sessions\YYYY-MM-DD_HH-MM-SS.json` in the project folder (newest
//! `KEEP` kept), one log line and the UI's "Last session" card (`{"t":"session", ...}`, PLAN.md section 3).
//! Sessions with less than a minute of play are not kept.
//!
//! The app feeds a `Sample` twice a second (the X-ray round). Numbers are taken only while play is going on (a touch
//! in the last `ACTIVE_SECONDS`), so a phone left connected in a menu does not water them down; a session ends at its
//! last touch.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::contract::FrameStats;
use crate::health::PhoneNow;
use crate::xray::percentile;

/// Session files kept in `sessions\`.
pub const KEEP: usize = 100;
/// Sessions shorter than this (seconds of play) are not kept.
pub const MIN_SECONDS: f64 = 60.0;
/// No touch for this long ends a session (it ends at its last touch).
pub const IDLE_END_SECONDS: f64 = 600.0;
/// Samples count while a touch came within this long.
pub const ACTIVE_SECONDS: f64 = 30.0;
/// Summaries in the "recent" list.
pub const RECENT: usize = 20;
/// Round trips above this are stalls (the Health section's limit).
pub const STALL_MS: f64 = 50.0;

/// What the app sees in one round.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub now: f64,
    pub connected: bool,
    /// touches the mapper sent (counter of the whole run)
    pub touches_sent: u64,
    pub frames: Option<FrameStats>,
    /// the link's current round trip (one new value per pong)
    pub rtt_ms: Option<f64>,
    /// the phone's late / all touches counters (per connection)
    pub late: i64,
    pub phone_touches: i64,
    /// the X-ray's total
    pub e2e_ms: Option<f64>,
    pub phone: Option<PhoneNow>,
    /// glitch watch pairs and black boxes (counters of the whole run)
    pub quick_pairs: u64,
    pub blackboxes: u64,
    /// mouse look is driving the camera
    pub looking: bool,
    pub auto_buffer: bool,
    /// v29: `phone_buffer_ms` is 0 and auto buffer is off: every touch plays the moment it arrives (see `verdict`)
    pub no_buffer: bool,
    pub profile: String,
    pub game: Option<String>,
    pub demo: bool,
    /// the mouse's measured report rate (X-ray)
    pub mouse_hz: Option<f64>,
}

#[derive(Debug, Default)]
struct Live {
    start_t: f64,
    start_wall: String,
    last_touch_t: f64,
    end_wall: String,
    last_touches: u64,
    profile: String,
    game: Option<String>,
    demo: bool,
    auto_buffer: bool,
    no_buffer: bool,
    fps: Vec<f64>,
    frame_p95: Vec<f64>,
    jank: Vec<f64>,
    refresh_n: u32,
    refresh_fast: u32,
    rtt: Vec<f64>,
    last_rtt: Option<f64>,
    late_acc: i64,
    touch_acc: i64,
    counters: Option<(i64, i64)>,
    e2e: Vec<f64>,
    temp: Vec<f64>,
    thermal_max: Option<u8>,
    battery_start: Option<u8>,
    battery_end: Option<u8>,
    pairs_start: u64,
    pairs_end: u64,
    bb_start: u64,
    bb_end: u64,
    active_s: f64,
    last_sample_t: f64,
    touches_start: u64,
    mouse_hz: Vec<f64>,
}

impl Live {
    fn new(s: &Sample, wall: String, touches_start: u64) -> Live {
        Live {
            start_t: s.now,
            start_wall: wall.clone(),
            last_touch_t: s.now,
            end_wall: wall,
            last_touches: s.touches_sent,
            profile: s.profile.clone(),
            game: s.game.clone(),
            demo: s.demo,
            pairs_start: s.quick_pairs,
            pairs_end: s.quick_pairs,
            bb_start: s.blackboxes,
            bb_end: s.blackboxes,
            last_sample_t: s.now,
            touches_start,
            counters: Some((s.late, s.phone_touches)),
            ..Live::default()
        }
    }

    fn sample(&mut self, s: &Sample) {
        // the phone's counters: add what changed (a counter going down means it started over)
        if let Some((l, t)) = self.counters {
            if s.late >= l && s.phone_touches >= t {
                self.late_acc += s.late - l;
                self.touch_acc += s.phone_touches - t;
            }
        }
        self.counters = Some((s.late, s.phone_touches));
        self.pairs_end = s.quick_pairs;
        self.bb_end = s.blackboxes;
        self.auto_buffer = s.auto_buffer;
        self.no_buffer = s.no_buffer;
        if let Some(g) = &s.game {
            self.game = Some(g.clone());
        }
        let dt = (s.now - self.last_sample_t).clamp(0.0, 1.0);
        self.last_sample_t = s.now;
        if s.now - self.last_touch_t > ACTIVE_SECONDS {
            return; // not playing right now
        }
        if s.looking {
            self.active_s += dt;
        }
        if let Some(f) = s.frames.as_ref() {
            if f.fps > 0.0 && f.frames > 0 {
                self.fps.push(f.fps);
                self.frame_p95.push(f.frame_p95_ms);
                self.jank.push(f.jank_pct);
            }
            if f.refresh_hz > 1.0 {
                self.refresh_n += 1;
                self.refresh_fast += u32::from(f.refresh_hz >= 110.0);
            }
        }
        if let Some(r) = s.rtt_ms {
            if self.last_rtt != Some(r) {
                self.last_rtt = Some(r);
                self.rtt.push(r);
            }
        }
        if let Some(e) = s.e2e_ms {
            self.e2e.push(e);
        }
        if let Some(m) = s.mouse_hz {
            self.mouse_hz.push(m);
        }
        if let Some(p) = s.phone {
            if let Some(t) = p.battery_temp_c {
                self.temp.push(t);
            }
            if let Some(th) = p.thermal {
                self.thermal_max = Some(self.thermal_max.map_or(th, |m| m.max(th)));
            }
            if p.battery_pct.is_some() {
                self.battery_start = self.battery_start.or(p.battery_pct);
                self.battery_end = p.battery_pct;
            }
        }
    }
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s
}

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// Turns samples into sessions.
#[derive(Debug, Default)]
pub struct Recorder {
    live: Option<Live>,
    /// touches sent when this connection came up (None: not connected)
    base: Option<u64>,
}

impl Recorder {
    /// One round. `wall` gives the local time ("YYYY-MM-DD HH:MM:SS"). Returns a finished session worth keeping.
    pub fn observe(&mut self, s: &Sample, wall: &dyn Fn() -> String) -> Option<Value> {
        if !s.connected {
            self.base = None;
            return self.finish();
        }
        let base = *self.base.get_or_insert(s.touches_sent);
        let Some(live) = self.live.as_mut() else {
            if s.touches_sent > base {
                self.live = Some(Live::new(s, wall(), base));
            }
            return None;
        };
        if s.touches_sent > live.last_touches {
            live.last_touches = s.touches_sent;
            live.last_touch_t = s.now;
            live.end_wall = wall();
        }
        live.sample(s);
        if s.now - live.last_touch_t > IDLE_END_SECONDS {
            self.base = Some(s.touches_sent); // the next touch starts a new session
            return self.finish();
        }
        None
    }

    /// The app closes (or the phone went): the running session's summary, if it is long enough.
    pub fn finish(&mut self) -> Option<Value> {
        let live = self.live.take()?;
        summarize(&live)
    }

    pub fn running(&self) -> bool {
        self.live.is_some()
    }
}

fn summarize(l: &Live) -> Option<Value> {
    let secs = l.last_touch_t - l.start_t;
    if secs < MIN_SECONDS {
        return None;
    }
    let minutes = secs / 60.0;
    let fps = sorted(&l.fps);
    let rtt = sorted(&l.rtt);
    let e2e = sorted(&l.e2e);
    let temp_max = l.temp.iter().copied().max_by(f64::total_cmp);
    let stalls = l.rtt.iter().filter(|r| **r > STALL_MS).count();
    let touches = if l.touch_acc > 0 { l.touch_acc } else { l.last_touches.saturating_sub(l.touches_start) as i64 };
    let late_pct = (l.touch_acc > 0).then(|| 100.0 * l.late_acc as f64 / l.touch_acc as f64);
    let active_min = l.active_s / 60.0;
    let pairs = l.pairs_end.saturating_sub(l.pairs_start) as f64;
    let per_min = if active_min >= 0.5 { pairs / active_min } else { pairs / minutes };
    let mut v = json!({
        "version": crate::app::VERSION,
        "start": l.start_wall,
        "end": l.end_wall,
        "minutes": (minutes * 100.0).round() / 100.0,
        "profile": l.profile,
        "game": l.game,
        "fps": mean(&fps).map(|avg| json!({"avg": r1(avg), "low1": percentile(&fps, 1.0).map(r1)})),
        "frameP95": percentile(&sorted(&l.frame_p95), 50.0).map(r1),
        "jankPct": mean(&l.jank).map(r1),
        "refresh120Pct": (l.refresh_n > 0).then(|| r1(100.0 * f64::from(l.refresh_fast) / f64::from(l.refresh_n))),
        "rtt": (!rtt.is_empty()).then(|| json!({
            "median": percentile(&rtt, 50.0).map(r1), "p99": percentile(&rtt, 99.0).map(r1), "max": rtt.last().copied().map(r1),
        })),
        "stalls": stalls,
        "latePct": late_pct.map(r1),
        "touches": touches,
        "e2e": (!e2e.is_empty()).then(|| json!({"median": percentile(&e2e, 50.0).map(r1), "p95": percentile(&e2e, 95.0).map(r1)})),
        "phone": (!l.temp.is_empty() || l.thermal_max.is_some() || l.battery_start.is_some()).then(|| json!({
            "tempStart": l.temp.first().copied().map(r1), "tempEnd": l.temp.last().copied().map(r1), "tempMax": temp_max.map(r1),
            "thermalMax": l.thermal_max, "batteryStart": l.battery_start, "batteryEnd": l.battery_end,
        })),
        "quickCtrlPerMin": r1(per_min),
        "mouseHz": percentile(&sorted(&l.mouse_hz), 50.0).map(|m| m.round()),
        "activeMinutes": (active_min * 100.0).round() / 100.0,
        "blackboxes": l.bb_end.saturating_sub(l.bb_start),
    });
    v["verdict"] = json!(verdict(&v, l.auto_buffer, l.no_buffer));
    if l.no_buffer {
        v["noBuffer"] = json!(true); // the late % was measured with nothing waiting (see `verdict`)
    }
    if l.demo {
        v["demo"] = json!(true);
    }
    Some(v)
}

/// One line: how it went and what stood out.
///
/// `no_buffer` (v29): the smoothing buffer was 0 ms with auto buffer off, so every touch played the moment it
/// arrived. The phone still counts a touch "late" when it came more than max(buffer, 1 ms) after the fastest transit
/// (v29 server), which then only says how uneven the USB link was: the number is shown, but it does not make the
/// session "Rough." (or keep it from "Smooth.") on its own, and Auto buffer is not offered as the cure (the tester's v28
/// sessions at 0 ms read 40-83 % late and "Rough." while the camera stream itself was the same).
pub fn verdict(s: &Value, auto_buffer: bool, no_buffer: bool) -> String {
    let f = |p: &str| s.pointer(p).and_then(Value::as_f64);
    let fps = f("/fps/avg");
    let low = f("/fps/low1");
    let late = f("/latePct");
    let judged_late = late.filter(|_| !no_buffer);
    let stalls = s.get("stalls").and_then(Value::as_u64).unwrap_or(0);
    let rough = fps.is_some_and(|x| x < 45.0) || judged_late.is_some_and(|x| x > 10.0) || stalls > 5;
    let smooth =
        fps.is_none_or(|x| x >= 55.0) && low.is_none_or(|x| x >= 40.0) && judged_late.is_none_or(|x| x < 5.0) && stalls <= 2;
    let mut parts = vec![if rough { "Rough." } else if smooth { "Smooth." } else { "Mostly smooth." }.to_string()];
    if stalls > 0 {
        parts.push(format!("{stalls} USB stall{} ({:.0} ms).", if stalls == 1 { "" } else { "s" }, f("/rtt/max").unwrap_or(0.0)));
    }
    if let Some(l) = late.filter(|l| *l > 1.0) {
        parts.push(if no_buffer {
            format!("Late touches {l:.1} % (buffer 0 ms: played on arrival).")
        } else if auto_buffer {
            format!("Late touches {l:.1} %.")
        } else {
            format!("Late touches {l:.1} %: Auto buffer would cut them.")
        });
    }
    if let Some(p) = f("/refresh120Pct").filter(|p| *p < 90.0) {
        parts.push(format!("Display at 120 Hz only {p:.0} % of the time."));
    }
    if let Some(l) = low.filter(|l| *l < 40.0) {
        parts.push(format!("Frame rate dipped to {l:.0} fps."));
    }
    if f("/phone/tempMax").is_some_and(|t| t >= 42.0) || s.pointer("/phone/thermalMax").and_then(Value::as_u64).is_some_and(|t| t >= 2) {
        parts.push("The phone got hot.".into());
    }
    parts.join(" ")
}

/// The log line for a finished session.
pub fn log_line(s: &Value) -> String {
    let f = |p: &str| s.pointer(p).and_then(Value::as_f64).map_or("-".to_string(), |v| format!("{v}"));
    format!(
        "session: {} min from {} to {}, {} fps (1% low {}), rtt {}/{}/{} ms, {} stalls, late {} % of {} touches, e2e {} ms, {} quick ctrl/min, {} black boxes: {}",
        f("/minutes"), s["start"].as_str().unwrap_or("?"), s["end"].as_str().unwrap_or("?"), f("/fps/avg"), f("/fps/low1"),
        f("/rtt/median"), f("/rtt/p99"), f("/rtt/max"), s["stalls"], f("/latePct"), s["touches"], f("/e2e/median"),
        f("/quickCtrlPerMin"), s["blackboxes"], s["verdict"].as_str().unwrap_or(""),
    )
}

/// "2026-11-28 16:18:45" -> "2026-11-28_16-18-45" (the file name).
fn file_stamp(wall: &str) -> String {
    wall.replace(' ', "_").replace(':', "-")
}

/// Write the session into `dir` (normally `<root>\sessions`), fill in its "file", keep the newest `KEEP`.
pub fn save(dir: &Path, s: &mut Value) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stamp = file_stamp(s["start"].as_str().unwrap_or("session"));
    let mut path = dir.join(format!("{stamp}.json"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stamp}-{n}.json"));
        n += 1;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    s["file"] = json!(format!("sessions\\{name}"));
    let text = serde_json::to_string_pretty(s).map_err(std::io::Error::other)?;
    crate::settings::write_atomic(&path, text.as_bytes())?;
    crate::glitchwatch::prune(dir, KEEP);
    Ok(path)
}

/// The newest `n` sessions in `dir`, newest first.
pub fn recent(dir: &Path, n: usize) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> =
        rd.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    files
        .iter()
        .rev()
        .filter_map(|p| serde_json::from_str::<Value>(&std::fs::read_to_string(p).ok()?).ok().filter(Value::is_object))
        .take(n)
        .collect()
}

/// The local time as "YYYY-MM-DD HH:MM:SS".
pub fn wall_now() -> String {
    let s = crate::blackbox::stamp_now();
    match s.split_once('_') {
        Some((d, t)) => format!("{d} {}", t.replace('-', ":")),
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(fps: f64, refresh: f64) -> FrameStats {
        FrameStats { fps, frame_p50_ms: 1000.0 / fps, frame_p95_ms: 20.0, jank_pct: 2.0, queue_ms: 19.0, refresh_hz: refresh, frames: 120, ..FrameStats::default() }
    }

    fn sample(now: f64, touches: u64) -> Sample {
        Sample {
            now,
            connected: true,
            touches_sent: touches,
            frames: Some(frames(60.0, 120.0)),
            rtt_ms: Some(1.3),
            late: (touches / 50) as i64,
            phone_touches: touches as i64,
            e2e_ms: Some(58.0),
            phone: Some(PhoneNow { thermal: Some(0), battery_temp_c: Some(36.0 + now / 300.0), battery_pct: Some(50), cpu_temp_c: None, from_server: true }),
            looking: true,
            profile: "shooter".into(),
            game: Some("com.example.shooter".into()),
            ..Sample::default()
        }
    }

    fn wall() -> String {
        "2026-11-28 16:18:45".into()
    }

    #[test]
    fn a_session_runs_from_the_first_touch_to_the_disconnect_and_sums_up() {
        let mut r = Recorder::default();
        assert!(r.observe(&sample(0.0, 10), &wall).is_none(), "touches before connecting do not count");
        assert!(!r.running());
        let mut t = 0.5;
        let mut touches = 10;
        while t < 300.0 {
            touches += 100;
            let mut s = sample(t, touches);
            if (t * 2.0) as i64 % 100 == 0 {
                s.rtt_ms = Some(51.0 + t / 100.0); // a stall now and then
            } else if (t * 2.0) as i64 % 2 == 0 {
                s.rtt_ms = Some(1.2);
            }
            s.quick_pairs = (t / 10.0) as u64; // 6 a minute
            assert!(r.observe(&s, &wall).is_none());
            t += 0.5;
        }
        assert!(r.running());
        let off = Sample { now: t, ..Sample::default() };
        let s = r.observe(&off, &wall).expect("a 5-minute session is kept");
        assert!((s["minutes"].as_f64().unwrap() - 4.98).abs() < 0.02, "{}", s["minutes"]);
        assert_eq!(s["fps"]["avg"], json!(60.0));
        assert_eq!(s["refresh120Pct"], json!(100.0));
        assert_eq!(s["rtt"]["median"], json!(1.3));
        assert_eq!(s["stalls"], json!(5));
        assert!((s["latePct"].as_f64().unwrap() - 2.0).abs() < 0.05);
        assert_eq!(s["e2e"]["median"], json!(58.0));
        assert_eq!(s["phone"]["batteryStart"], json!(50));
        assert!((s["quickCtrlPerMin"].as_f64().unwrap() - 6.0).abs() < 0.3, "{}", s["quickCtrlPerMin"]);
        assert_eq!(s["game"], json!("com.example.shooter"));
        let v = s["verdict"].as_str().unwrap();
        assert!(v.starts_with("Rough.") || v.contains("5 USB stalls"), "{v}");
        assert!(v.contains("Auto buffer would cut them"), "{v}");
        assert!(r.observe(&off, &wall).is_none(), "only once");
    }

    #[test]
    fn short_sessions_are_dropped_and_idle_ends_a_session_at_its_last_touch() {
        let mut r = Recorder::default();
        r.observe(&sample(0.0, 0), &wall);
        r.observe(&sample(1.0, 5), &wall);
        assert!(r.observe(&Sample { now: 40.0, ..Sample::default() }, &wall).is_none(), "40 s of play is not kept");
        // play 2 minutes, then nothing for 10 minutes: the session ends by itself, 2 minutes long
        r.observe(&sample(100.0, 5), &wall);
        r.observe(&sample(101.0, 6), &wall);
        r.observe(&sample(221.0, 600), &wall);
        assert!(r.observe(&sample(500.0, 600), &wall).is_none());
        let s = r.observe(&sample(222.0 + IDLE_END_SECONDS, 600), &wall).expect("ended by the idle limit");
        assert!((s["minutes"].as_f64().unwrap() - 2.0).abs() < 0.01);
        assert!(!r.running());
        r.observe(&sample(900.0, 601), &wall);
        assert!(r.running(), "the next touch starts a new one");
    }

    #[test]
    fn verdicts_name_what_stood_out() {
        let s = json!({"fps": {"avg": 60.2, "low1": 45.1}, "stalls": 1, "rtt": {"max": 51.0}, "latePct": 2.9, "refresh120Pct": 99.0});
        assert_eq!(verdict(&s, false, false), "Smooth. 1 USB stall (51 ms). Late touches 2.9 %: Auto buffer would cut them.");
        let s = json!({"fps": {"avg": 40.0, "low1": 22.0}, "stalls": 0, "latePct": 0.5, "refresh120Pct": 30.0, "phone": {"tempMax": 44.0}});
        assert_eq!(verdict(&s, true, false), "Rough. Display at 120 Hz only 30 % of the time. Frame rate dipped to 22 fps. The phone got hot.");
        assert_eq!(verdict(&json!({"stalls": 0}), false, false), "Smooth.", "nothing measured: nothing to complain about");
    }

    #[test]
    fn at_buffer_0_late_touches_are_shown_but_do_not_make_the_verdict() {
        // the tester's v28 sessions: buffer 0 ms, auto buffer off, 40-83 % "late", otherwise fine
        let s = json!({"fps": {"avg": 60.0, "low1": 48.0}, "stalls": 0, "latePct": 62.0, "refresh120Pct": 99.0});
        assert_eq!(verdict(&s, false, true), "Smooth. Late touches 62.0 % (buffer 0 ms: played on arrival).");
        let v = verdict(&s, false, false);
        assert!(v.starts_with("Rough.") && v.contains("Auto buffer would cut them"), "with a buffer the number still counts: {v}");
        // the rest still decides at 0 ms
        let s = json!({"fps": {"avg": 40.0, "low1": 30.0}, "stalls": 0, "latePct": 62.0});
        assert!(verdict(&s, false, true).starts_with("Rough."), "a low frame rate is still rough");
        let s = json!({"fps": {"avg": 60.0, "low1": 48.0}, "stalls": 4, "rtt": {"max": 90.0}, "latePct": 3.0});
        assert!(verdict(&s, false, true).starts_with("Mostly smooth."), "stalls still count");
        assert!(!verdict(&s, false, true).contains("Auto buffer"));
    }

    #[test]
    fn a_session_at_buffer_0_is_not_rough_for_late_touches_alone() {
        let mut r = Recorder::default();
        r.observe(&sample(0.0, 0), &wall);
        let mut t = 0.5;
        let mut touches = 0;
        while t < 120.0 {
            touches += 100;
            let mut s = sample(t, touches);
            s.late = (touches / 2) as i64; // half of every touch "late", as the tester's v28 log at 0 ms
            s.no_buffer = true;
            r.observe(&s, &wall);
            t += 0.5;
        }
        let s = r.observe(&Sample { now: t, ..Sample::default() }, &wall).expect("2 minutes are kept");
        assert!((s["latePct"].as_f64().unwrap() - 50.0).abs() < 0.5, "{}", s["latePct"]);
        assert_eq!(s["noBuffer"], json!(true));
        let v = s["verdict"].as_str().unwrap();
        assert!(v.starts_with("Smooth.") && v.contains("played on arrival") && !v.contains("Auto buffer"), "{v}");
    }

    #[test]
    fn files_are_named_by_the_start_and_the_newest_are_kept() {
        let dir = std::env::temp_dir().join(format!("pk32-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = json!({"start": "2026-11-28 16:18:45", "verdict": "Smooth."});
        let p = save(&dir, &mut s).unwrap();
        assert_eq!(p.file_name().unwrap(), "2026-11-28_16-18-45.json");
        assert_eq!(s["file"], json!("sessions\\2026-11-28_16-18-45.json"));
        let mut s2 = json!({"start": "2026-11-28 16:18:45"});
        assert_eq!(save(&dir, &mut s2).unwrap().file_name().unwrap(), "2026-11-28_16-18-45-2.json", "never overwritten");
        for i in 0..KEEP {
            let mut s = json!({"start": format!("2026-11-29 10:{:02}:{:02}", i / 60, i % 60)});
            save(&dir, &mut s).unwrap();
        }
        let n = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(n, KEEP);
        let r = recent(&dir, RECENT);
        assert_eq!(r.len(), RECENT);
        assert_eq!(r[0]["start"], json!("2026-11-29 10:01:39"), "newest first");
        assert!(log_line(&r[0]).starts_with("session: "));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
