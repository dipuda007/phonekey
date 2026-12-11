//! v28 Latency X-ray: the whole chain from the mouse to the phone's screen, stage by stage, each one marked
//! measured ("meas") or estimated ("est"), the total, a minute of history, the biggest bottleneck right now and tips
//! that the UI turns into one-click setting changes. Pure logic: the app gathers the inputs twice a second
//! (`app.rs`, `xray_tick`) and pushes the JSON as `{"t":"xray", ...}` (contract: PLAN.md section 3).
//!
//! Sources: the PC stage is timed by the engine itself (newest mouse report -> its touches handed to the socket,
//! `engine::PcSamples`); the link numbers are the Health section's windows; frames, refresh rate and the screen
//! queue come from the phone server (S_FRAMES); phone health from S_PHONE; the camera finger from the mapper.
//! What nobody can measure from here (the mouse's own delay, the game's input wait, the scan-out) is estimated
//! from what is measured, and says so in its hint.

use std::collections::VecDeque;

use serde_json::{Value, json};

use crate::contract::{CameraState, FrameStats};
use crate::engine::PcSamples;
use crate::health::{LinkStats, PhoneNow};

/// the test game's frame rate on the tester's phone (2026-11): assumed while the phone sends no frame statistics.
pub const FF_FPS: f64 = 60.5;
/// The game's camera takes input in a ~30 Hz rhythm (every other frame at 60 fps; memory notes, 2026-11).
pub const FF_CAMERA_HZ: f64 = 30.0;
/// The screen queue (queue -> present) measured with `v24/lab/sflat.py` on the game's layer (2026-11): 19 ms with
/// the display at 120 Hz, 48 ms at 60 Hz.
pub const QUEUE_120_MS: f64 = 19.0;
pub const QUEUE_60_MS: f64 = 48.0;
/// The adb round trip on the tester's phone, median (2026-11-28).
pub const RTT_TYPICAL_MS: f64 = 1.3;
/// Injection -> Android's input dispatcher -> the game's input channel, with instant delivery (estimate).
pub const DELIVER_MS: f64 = 0.3;
/// A stage this much above its usual value is "the biggest bottleneck right now", even next to a bigger normal one.
pub const ANOMALY_MS: f64 = 2.0;
/// Totals kept: one minute at 2 Hz.
pub const HISTORY: usize = 120;
/// PC stage samples kept: about 5 s of camera movement at 500 moves a second.
pub const PC_WINDOW: usize = 2500;
/// Fewer PC samples than this: not measured yet.
pub const PC_MIN_SAMPLES: usize = 20;
/// Tips shown at once.
pub const MAX_TIPS: usize = 4;

/// Nearest-rank percentile of sorted values.
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    Some(sorted[rank.clamp(1, sorted.len()) - 1])
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The usual mouse rate nearest to a measured one (in log scale): 125, 250, 500, 1000 ... 8000 Hz.
pub fn nominal_hz(hz: f64) -> f64 {
    const RATES: [f64; 7] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
    let l = hz.max(1.0).ln();
    RATES.into_iter().min_by(|a, b| (a.ln() - l).abs().total_cmp(&(b.ln() - l).abs())).unwrap_or(1000.0)
}

// ---- the PC stage --------------------------------------------------------------------------------------------

/// The engine's PC stage samples of the last few seconds, and the mouse's report rate.
#[derive(Debug, Default)]
pub struct PcWindow {
    ms: VecDeque<f32>,
    /// (reports, seconds they spanned) of the last 20 rounds (10 s)
    rate: VecDeque<(u64, f64)>,
}

impl PcWindow {
    pub fn add(&mut self, s: &PcSamples) {
        for &v in &s.ms {
            if self.ms.len() == PC_WINDOW {
                self.ms.pop_front();
            }
            self.ms.push_back(v);
        }
        if s.reports > 0 && s.span_s > 0.0 {
            self.rate.push_back((s.reports, s.span_s));
            if self.rate.len() > 20 {
                self.rate.pop_front();
            }
        }
    }

    pub fn clear(&mut self) {
        self.ms.clear();
        self.rate.clear();
    }

    /// (p50, p95, samples) in ms; None before any sample.
    pub fn stage(&self) -> Option<(f64, f64, usize)> {
        let mut v: Vec<f64> = self.ms.iter().map(|&x| f64::from(x)).collect();
        v.sort_by(f64::total_cmp);
        Some((percentile(&v, 50.0)?, percentile(&v, 95.0)?, v.len()))
    }

    /// Reports a second while the mouse moves (None: not enough movement seen).
    pub fn mouse_hz(&self) -> Option<f64> {
        let (n, span) = self.rate.iter().fold((0u64, 0.0), |(n, s), (rn, rs)| (n + rn, s + rs));
        (n >= 50 && span >= 0.1).then(|| n as f64 / span)
    }
}

// ---- inputs and stages ---------------------------------------------------------------------------------------

/// Everything the X-ray looks at, gathered by the app.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub connected: bool,
    /// why there is nothing to show (when not connected)
    pub why: String,
    /// PC stage (p50, p95, samples) in ms
    pub pc: Option<(f64, f64, usize)>,
    pub mouse_hz: Option<f64>,
    pub look_rate_hz: f64,
    pub link: LinkStats,
    /// the phone's current smoothing delay (STATS), ms
    pub buffer_ms: Option<f64>,
    /// the `phone_buffer_ms` setting (with auto buffer: its upper bound)
    pub buffer_setting_ms: f64,
    pub auto_buffer: bool,
    pub instant_delivery: bool,
    pub fast_display: bool,
    pub frame_stats: bool,
    pub frames: Option<FrameStats>,
    pub phone: Option<PhoneNow>,
    pub camera: Option<CameraState>,
    /// the mapper smooths a slow mouse (feel agent, opt-in)
    pub smooth_mouse: bool,
}

impl Inputs {
    /// The game's frame statistics when a game surface was measured.
    fn game(&self) -> Option<&FrameStats> {
        self.frames.as_ref().filter(|f| f.fps > 0.0 && f.frames > 0)
    }

    /// The display refresh rate: measured, or assumed from the fast display setting.
    fn refresh(&self) -> (f64, bool) {
        match self.frames.as_ref().filter(|f| f.refresh_hz > 1.0) {
            Some(f) => (f.refresh_hz, true),
            None => (if self.fast_display { 120.0 } else { 60.0 }, false),
        }
    }

    /// The game's frame rate: measured, or the game's usual.
    fn fps(&self) -> (f64, bool) {
        self.game().map_or((FF_FPS, false), |g| (g.fps, true))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stage {
    pub id: &'static str,
    pub label: &'static str,
    pub ms: f64,
    pub p95: Option<f64>,
    /// measured (true) or estimated
    pub meas: bool,
    pub hint: String,
}

fn stage(id: &'static str, label: &'static str, ms: f64, p95: Option<f64>, meas: bool, hint: String) -> Stage {
    Stage { id, label, ms, p95, meas, hint }
}

/// The game's camera update: frames per update and its period in ms at `fps`.
pub fn camera_tick(fps: f64) -> (f64, f64) {
    let fps = if fps.is_finite() && fps > 1.0 { fps } else { FF_FPS };
    let per = (fps / FF_CAMERA_HZ).round().max(1.0);
    (per, per * 1000.0 / fps)
}

/// The ten stages, mouse to screen.
pub fn stages(inp: &Inputs) -> Vec<Stage> {
    let mut v = Vec::with_capacity(10);
    let (hz, hz_meas) = inp.refresh();
    let (fps, fps_meas) = inp.fps();

    v.push(match inp.mouse_hz {
        // the report rate is measured (reports / time while the mouse moves); the wait is half its interval
        Some(m) => stage("input", "Mouse to PC", 500.0 / m, None, true,
            format!("{:.0} Hz mouse (measured report rate): half a report interval on average", nominal_hz(m))),
        None => stage("input", "Mouse to PC", 0.5, None, false, "1000 Hz mouse assumed: half a poll on average".into()),
    });
    v.push(match inp.pc {
        Some((p50, p95, n)) if n >= PC_MIN_SAMPLES => stage("pc", "PhoneKey on the PC", p50, Some(p95), true,
            format!("newest mouse report to the touch leaving the PC ({n} camera moves)")),
        _ => stage("pc", "PhoneKey on the PC", 0.3, None, false, "not measured yet: turn the camera with the mouse".into()),
    });
    let rate = inp.look_rate_hz.max(30.0);
    v.push(stage("slot", "Camera send slot", 500.0 / rate, None, false,
        format!("camera moves go out {rate:.0} times a second: movement waits half a slot on average")));
    v.push(match inp.link.rtt_median {
        Some(m) => stage("usb", "USB to the phone", m / 2.0, inp.link.rtt_worst.map(|w| w / 2.0), true,
            format!("half the round trip (median {m:.1} ms, worst {:.1} ms in 10 s)", inp.link.rtt_worst.unwrap_or(m))),
        None => stage("usb", "USB to the phone", RTT_TYPICAL_MS / 2.0, None, false,
            format!("not measured yet: a {RTT_TYPICAL_MS} ms round trip is usual on this phone")),
    });
    let set = inp.buffer_setting_ms;
    v.push(match inp.buffer_ms {
        Some(b) => stage("buffer", "Smoothing buffer", b, None, true, if inp.auto_buffer {
            format!("Auto buffer: the phone adapts it to the link (at most {set:.1} ms)")
        } else {
            format!("the phone holds touches this long to smooth USB jitter (setting {set:.1} ms)")
        }),
        None => stage("buffer", "Smoothing buffer", set, None, false, "not reported yet: the setting".into()),
    });
    v.push(if inp.instant_delivery {
        stage("deliver", "Android to the game", DELIVER_MS, None, false,
            "injection, Android's input dispatcher and the game's input channel (instant delivery on)".into())
    } else {
        stage("deliver", "Android to the game", 500.0 / hz, None, false,
            format!("Android hands moves to the game once per screen refresh ({hz:.0} Hz): half a refresh on average"))
    });
    let (per, tick) = camera_tick(fps);
    v.push(stage("wait", "Game waits for its next update", tick / 2.0, None, false, format!(
        "estimate: the game turns the camera about {:.0} times a second ({}), so a move waits half of that on average; {}",
        1000.0 / tick,
        if per <= 1.0 { "every frame".to_string() } else { format!("every {per:.0} frames at {fps:.0} fps") },
        if fps_meas { "from the measured frame rate" } else { "from the game's usual 60.5 fps" },
    )));
    v.push(match inp.game() {
        Some(g) => stage("frame", "Game draws the frame", g.frame_p50_ms, Some(g.frame_p95_ms), true,
            format!("The game's median frame time at {:.1} fps", g.fps)),
        None => stage("frame", "Game draws the frame", 1000.0 / FF_FPS, None, false, no_frames_hint(inp)),
    });
    v.push(match inp.game().filter(|g| g.queue_ms > 0.0) {
        Some(g) => stage("queue", "Screen queue", g.queue_ms, None, true,
            format!("from the game handing a frame over to the screen showing it ({hz:.0} Hz)")),
        None => {
            let q = if hz >= 90.0 { QUEUE_120_MS } else { QUEUE_60_MS };
            stage("queue", "Screen queue", q, None, false,
                format!("not measured: {q:.0} ms at {} Hz (sflat.py on the game, 2026-11)", if hz >= 90.0 { 120 } else { 60 }))
        }
    });
    v.push(stage("scan", "Screen refresh", 500.0 / hz, None, false, format!(
        "the screen refreshes {hz:.0} times a second{}: half a refresh on average",
        if hz_meas { "" } else { " (assumed)" }
    )));
    v
}

fn no_frames_hint(inp: &Inputs) -> String {
    if !inp.frame_stats {
        "frame statistics are off (setting): the game's usual 60.5 fps assumed".into()
    } else if inp.frames.is_some() {
        "no game on the phone's screen: the game's usual 60.5 fps assumed".into()
    } else {
        "no frame data from the phone yet: the game's usual 60.5 fps assumed".into()
    }
}

// ---- worst stage and tips ------------------------------------------------------------------------------------

/// What a stage usually costs on the tester's setup (a stage well above it is the bottleneck to talk about).
fn usual_ms(inp: &Inputs, s: &Stage) -> f64 {
    match s.id {
        "input" => 0.5,
        "pc" => 0.5,
        "slot" => 1.0,
        "usb" => 1.0,
        "buffer" => inp.buffer_setting_ms.max(0.3),
        "deliver" => DELIVER_MS,
        "frame" => 1000.0 / FF_FPS + 0.5,
        "queue" => QUEUE_120_MS,
        "scan" => 500.0 / 120.0,
        _ => s.ms, // The game's input wait: only the game can change it
    }
}

/// The biggest bottleneck right now: a stage well above its usual value, else simply the biggest stage.
pub fn worst(inp: &Inputs, st: &[Stage]) -> Option<(&'static str, String)> {
    let unusual = st
        .iter()
        .map(|s| (s, s.ms - usual_ms(inp, s)))
        .filter(|(_, extra)| *extra >= ANOMALY_MS)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, _)| s);
    let (s, unusual) = match unusual {
        Some(s) => (s, true),
        None => (st.iter().max_by(|a, b| a.ms.total_cmp(&b.ms))?, false),
    };
    Some((s.id, worst_text(inp, s, unusual)))
}

fn worst_text(inp: &Inputs, s: &Stage, unusual: bool) -> String {
    let (hz, _) = inp.refresh();
    let (fps, _) = inp.fps();
    let ms = s.ms;
    match (s.id, unusual) {
        ("input", _) => format!(
            "Your mouse reports about {:.0} times a second: a move waits {ms:.1} ms on average before the PC sees it (0.5 ms at 1000 Hz).",
            inp.mouse_hz.map_or(1000.0, nominal_hz)
        ),
        ("pc", true) => format!(
            "PhoneKey needs {ms:.1} ms on the PC (p95 {:.1} ms): close heavy programs or use the Performance power plan.",
            s.p95.unwrap_or(ms)
        ),
        ("pc", false) => format!("PhoneKey's own part: {ms:.2} ms from the newest mouse report to the touch leaving the PC."),
        ("slot", _) => format!(
            "Camera moves go out {:.0} times a second: movement waits {ms:.1} ms on average for its slot.",
            inp.look_rate_hz.max(30.0)
        ),
        ("usb", true) => format!(
            "The USB link is slow right now (round trip {:.1} ms, worst {:.0} ms): use a USB port on the PC itself, not a hub, and close other adb tools.",
            ms * 2.0,
            inp.link.rtt_worst.unwrap_or(ms * 2.0)
        ),
        ("usb", false) => format!("USB to the phone takes {ms:.2} ms (half the round trip)."),
        ("buffer", _) => format!("The phone holds each touch {ms:.1} ms to smooth out USB jitter."),
        ("deliver", true) => format!(
            "Android hands moves to the game only once per screen refresh ({ms:.1} ms on average): Instant delivery hands them over at once."
        ),
        ("deliver", false) => format!("Android takes about {ms:.1} ms to hand a touch to the game."),
        ("wait", _) => format!(
            "The game reads the camera about 30 times a second, so a turn waits {ms:.1} ms on average for the game's next camera update (only the game can change this)."
        ),
        ("frame", true) => format!(
            "The game runs at {fps:.0} fps ({ms:.1} ms a frame): lower its graphics settings or let the phone cool down."
        ),
        ("frame", false) => format!("The game takes {ms:.1} ms to make each frame ({fps:.0} fps)."),
        ("queue", true) => format!(
            "The screen queue holds each game frame {ms:.0} ms: the display runs at {hz:.0} Hz. At 120 Hz it is about 19 ms."
        ),
        ("queue", false) => format!(
            "The screen queue holds each game frame {ms:.1} ms before it shows: Android's compositor, normal at {hz:.0} Hz."
        ),
        ("scan", _) => format!("The screen refreshes {hz:.0} times a second: a new frame takes {ms:.1} ms on average to appear."),
        _ => format!("{}: {ms:.1} ms.", s.label),
    }
}

/// A tip, maybe with the setting change that follows it (the UI sends it with `ipc('set', ...)`).
#[derive(Debug, Clone, PartialEq)]
pub struct Tip {
    pub text: String,
    pub action: Option<(&'static str, Value)>,
}

fn tip(text: String, action: Option<(&'static str, Value)>) -> Tip {
    Tip { text, action }
}

/// What the tester could do now, most useful first (at most `MAX_TIPS`).
pub fn tips(inp: &Inputs) -> Vec<Tip> {
    let mut v = Vec::new();
    let (hz, hz_meas) = inp.refresh();
    if hz_meas && hz < 70.0 {
        v.push(if inp.fast_display {
            tip(format!("The phone runs at {hz:.0} Hz although Fast display is on: HyperOS may hold the game at 60 Hz. Check the game's frame-rate setting and Game Turbo."), None)
        } else {
            tip(format!("The phone shows {hz:.0} Hz: Fast display keeps it at 120 Hz while connected (the screen queue drops from about 48 to 19 ms)."),
                Some(("fast_display", json!(true))))
        });
    }
    // a slow mouse (the tester's reports at 125 Hz, black boxes 2026-11-19): 4 ms of wait on average, uneven moves
    if let Some(m) = inp.mouse_hz.filter(|m| 1000.0 / m >= 4.0) {
        let n = nominal_hz(m);
        v.push(if inp.smooth_mouse {
            tip(format!("Your mouse reports {n:.0} times a second: set it to 1000 Hz in its own software (\"report rate\" or \"polling rate\") for a smoother, about {:.0} ms quicker camera.", 500.0 / m - 0.5), None)
        } else {
            tip(format!("Your mouse reports {n:.0} times a second: set it to 1000 Hz in its own software (\"report rate\" or \"polling rate\") for a smoother, about {:.0} ms quicker camera, or turn on Smooth slow mouse.", 500.0 / m - 0.5),
                Some(("smooth_mouse", json!(true))))
        });
    }
    if let Some(late) = inp.link.late_pct.filter(|l| *l > 1.0) {
        let bound = inp.buffer_setting_ms;
        if !inp.auto_buffer && bound <= 0.0 {
            // v29: at 0 ms every touch plays the moment it arrives and about half count as "late" by design: the number
            // is not a fault, but the USB jitter reaches the game unsmoothed
            v.push(tip(format!("Smoothing buffer is 0 ms: touches play as they arrive, so {late:.0} % count as late and USB jitter reaches the camera. Auto buffer evens it out with about 1-2 ms."),
                Some(("auto_buffer", json!(true)))));
        } else if !inp.auto_buffer {
            v.push(tip(format!("{late:.1} % of touches arrive late: Auto buffer adapts the smoothing to the link (about 1 % late, as little delay as possible)."),
                Some(("auto_buffer", json!(true)))));
        } else if inp.buffer_ms.is_some_and(|b| b >= bound - 0.2) && bound < 8.0 {
            let more = (bound + 1.0).min(8.0).round();
            v.push(tip(format!("Late touches stay at {late:.1} % with Auto buffer at its upper bound ({bound:.1} ms): a higher Smoothing buffer gives it room."),
                Some(("phone_buffer_ms", json!(more)))));
        }
    }
    if !inp.instant_delivery {
        v.push(tip("Instant delivery hands each move to the game at once instead of once per screen refresh.".into(),
            Some(("instant_delivery", json!(true)))));
    }
    if inp.look_rate_hz < 500.0 {
        v.push(tip(format!("Camera moves go out only {:.0} times a second: 500 (the default) halves the wait for a send slot.", inp.look_rate_hz),
            Some(("look_rate_hz", json!(500)))));
    }
    if inp.link.stalls > 0 {
        let n = inp.link.stalls;
        v.push(tip(format!("USB stalled {n} time{} this connection (a round trip over 50 ms): a USB port on the PC itself (no hub) and no other adb tools help.",
            if n == 1 { "" } else { "s" }), None));
    }
    if let Some(p) = inp.phone {
        let hot_temp = p.battery_temp_c.filter(|t| *t >= 42.0);
        let hot_status = p.thermal.filter(|t| *t >= 2);
        if hot_temp.is_some() || hot_status.is_some() {
            let what = match (hot_temp, hot_status) {
                (Some(t), _) => format!("{t:.0} °C"),
                (None, Some(s)) => format!("thermal status {s}"),
                _ => String::new(),
            };
            v.push(tip(format!("The phone is hot ({what}): it may slow the game down. Take it out of its case or let it cool."), None));
        }
    }
    if !inp.frame_stats {
        v.push(tip("Turn on frame statistics to measure the game's frames and the screen queue.".into(), Some(("frame_stats", json!(true)))));
    }
    let steady = inp.link.late_pct.is_some_and(|l| l < 0.3) && inp.link.rtt_worst.is_some_and(|w| w < 3.0);
    if steady && !inp.auto_buffer && inp.buffer_setting_ms >= 3.0 {
        v.push(tip(format!("The link is steady: Auto buffer could hold touches less than {:.1} ms.", inp.buffer_setting_ms),
            Some(("auto_buffer", json!(true)))));
    }
    if let Some(g) = inp.game().filter(|g| g.jank_pct > 10.0) {
        v.push(tip(format!("{:.0} % of the game's frames are long (uneven pacing): lower the game's graphics or close apps on the phone.", g.jank_pct), None));
    }
    v.truncate(MAX_TIPS);
    v
}

// ---- the message -----------------------------------------------------------------------------------------------

/// The X-ray's state between rounds: the history of totals.
#[derive(Debug, Default)]
pub struct Xray {
    history: VecDeque<f64>,
    /// the last round's total (None: not connected)
    pub total: Option<f64>,
    pub worst: Option<&'static str>,
}

impl Xray {
    /// One round (twice a second): the `{"t":"xray", ...}` message.
    pub fn build(&mut self, inp: &Inputs) -> Value {
        if !inp.connected {
            self.history.clear();
            self.total = None;
            self.worst = None;
            return json!({"t": "xray", "ok": false, "why": inp.why});
        }
        let st = stages(inp);
        let total = r1(st.iter().map(|s| s.ms).sum::<f64>());
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(total);
        self.total = Some(total);
        let worst = worst(inp, &st);
        self.worst = worst.as_ref().map(|w| w.0);
        let stages: Vec<Value> = st
            .iter()
            .map(|s| {
                let mut o = json!({"id": s.id, "label": s.label, "ms": r2(s.ms)});
                if let Some(p) = s.p95 {
                    o["p95"] = json!(r2(p));
                }
                o["kind"] = json!(if s.meas { "meas" } else { "est" });
                o["hint"] = json!(s.hint);
                o
            })
            .collect();
        let game = inp.game().map(|g| {
            json!({
                "fps": r1(g.fps), "p50": r2(g.frame_p50_ms), "p95": r2(g.frame_p95_ms), "jank": r1(g.jank_pct),
                "refresh": r1(g.refresh_hz), "queue": r1(g.queue_ms),
                "gpu": if g.gpu_ms > 0.0 { json!(r1(g.gpu_ms)) } else { Value::Null }, "layer": g.layer,
            })
        });
        let l = &inp.link;
        let link = json!({
            "rtt": l.rtt_median.map(r2), "rttP99": l.rtt_worst.map(r2), "latePct": l.late_pct.map(r1), "stalls": l.stalls,
            "buffer": inp.buffer_ms.map(r2), "auto": inp.auto_buffer,
        });
        let phone = inp.phone.map(|p| {
            json!({"thermal": p.thermal, "temp": p.battery_temp_c.map(r1), "battery": p.battery_pct, "cpuTemp": p.cpu_temp_c.map(r1)})
        });
        let camera = inp.camera.map(|c| {
            json!({
                "down": c.down, "dist": c.dist_x_px.hypot(c.dist_y_px).round(), "gameGain": r2(c.game_gain),
                "netGain": r2(c.net_gain), "relands": c.relands,
            })
        });
        let tips: Vec<Value> = tips(inp)
            .into_iter()
            .map(|t| match t.action {
                Some((key, value)) => json!({"text": t.text, "action": {"op": "set", "key": key, "value": value}}),
                None => json!({"text": t.text}),
            })
            .collect();
        json!({
            "t": "xray", "ok": true,
            "stages": stages,
            "total": total,
            "game": game,
            "link": link,
            "phone": phone,
            "camera": camera,
            "worst": worst.map(|(id, text)| json!({"id": id, "text": text})),
            "tips": tips,
            "history": self.history.iter().copied().collect::<Vec<f64>>(),
        })
    }
}

/// The PC's line on the phone HUD: "USB 1.3 ms · late 0.4% · total ≈ 58 ms" (unknown parts are left out).
pub fn hud_text(rtt_ms: Option<f64>, late_pct: Option<f64>, total_ms: Option<f64>) -> String {
    let mut parts = Vec::with_capacity(3);
    if let Some(r) = rtt_ms {
        parts.push(format!("USB {r:.1} ms"));
    }
    if let Some(l) = late_pct {
        parts.push(format!("late {l:.1}%"));
    }
    if let Some(t) = total_ms {
        parts.push(format!("total ≈ {t:.0} ms"));
    }
    parts.join(" · ")
}

/// One log line with the whole chain (the tester's logs then show it next to the health lines).
pub fn log_line(msg: &Value) -> String {
    let Some(stages) = msg.get("stages").and_then(Value::as_array) else { return "xray: no data".into() };
    let parts: Vec<String> = stages
        .iter()
        .map(|s| {
            let id = s.get("id").and_then(Value::as_str).unwrap_or("?");
            let ms = s.get("ms").and_then(Value::as_f64).unwrap_or(0.0);
            let est = s.get("kind").and_then(Value::as_str) == Some("est");
            match s.get("p95").and_then(Value::as_f64) {
                Some(p) => format!("{id} {ms:.2}/{p:.2}{}", if est { "e" } else { "" }),
                None => format!("{id} {ms:.2}{}", if est { "e" } else { "" }),
            }
        })
        .collect();
    format!(
        "xray: total {:.1} ms | {} | worst {}",
        msg.get("total").and_then(Value::as_f64).unwrap_or(0.0),
        parts.join(" "),
        msg.pointer("/worst/id").and_then(Value::as_str).unwrap_or("-"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contract's example: the tester's phone at 120 Hz with the game at 60 fps.
    fn example() -> Inputs {
        Inputs {
            connected: true,
            pc: Some((0.3, 0.9, 500)),
            mouse_hz: Some(1000.0),
            look_rate_hz: 500.0,
            link: LinkStats { rtt_median: Some(1.3), rtt_worst: Some(2.8), stalls: 0, late_pct: Some(0.6) },
            buffer_ms: Some(1.0),
            buffer_setting_ms: 1.0,
            instant_delivery: true,
            fast_display: true,
            frame_stats: true,
            frames: Some(FrameStats {
                fps: 60.4,
                frame_p50_ms: 16.5,
                frame_p95_ms: 20.1,
                jank_pct: 2.1,
                queue_ms: 19.0,
                gpu_ms: 3.0,
                refresh_hz: 120.0,
                frames: 121,
                layer: "SurfaceView[com.example.shooter/...]#0(BLAST)".into(),
            }),
            phone: Some(PhoneNow { thermal: Some(0), battery_temp_c: Some(38.0), battery_pct: Some(48), cpu_temp_c: None, from_server: true }),
            camera: Some(CameraState { down: true, dist_x_px: 300.0, dist_y_px: 72.0, game_gain: 3.44, damping: 1.6, net_gain: 2.15, relands: 17 }),
            ..Inputs::default()
        }
    }

    #[test]
    fn the_stages_add_up_to_the_contract_example() {
        let inp = example();
        let st = stages(&inp);
        let ids: Vec<&str> = st.iter().map(|s| s.id).collect();
        assert_eq!(ids, ["input", "pc", "slot", "usb", "buffer", "deliver", "wait", "frame", "queue", "scan"]);
        let kinds: Vec<bool> = st.iter().map(|s| s.meas).collect();
        assert_eq!(kinds, [true, true, false, true, true, false, false, true, true, false], "honest meas / est");
        let ms = |id: &str| st.iter().find(|s| s.id == id).unwrap().ms;
        assert!((ms("input") - 0.5).abs() < 1e-9);
        assert!((ms("slot") - 1.0).abs() < 1e-9, "500 moves a second: 1 ms on average");
        assert!((ms("usb") - 0.65).abs() < 1e-9, "half the round trip");
        assert!((ms("scan") - 500.0 / 120.0).abs() < 1e-9);
        // The game's wait: 2 frames per camera update at 60.4 fps
        assert!((ms("wait") - 1000.0 / 60.4).abs() < 1e-6);
        let mut x = Xray::default();
        let msg = x.build(&inp);
        let total = msg["total"].as_f64().unwrap();
        assert!((total - 60.0).abs() < 0.5, "about 60 ms like the contract's 60.2: {total}");
        assert_eq!(msg["ok"], json!(true));
        assert_eq!(msg["stages"][3]["p95"], json!(1.4), "worst round trip / 2");
        assert_eq!(msg["link"]["rtt"], json!(1.3));
        assert_eq!(msg["camera"]["dist"], json!(309.0));
        assert_eq!(msg["phone"]["cpuTemp"], Value::Null);
        assert_eq!(msg["history"].as_array().unwrap().len(), 1);
        assert_eq!(msg["worst"]["id"], json!("queue"), "nothing unusual: the biggest stage");
    }

    #[test]
    fn the_games_input_wait_follows_its_30_hz_camera() {
        assert_eq!(camera_tick(60.0).0, 2.0);
        assert!((camera_tick(60.0).1 - 33.333).abs() < 0.01);
        assert_eq!(camera_tick(30.0).0, 1.0, "at 30 fps every frame is a camera update");
        assert_eq!(camera_tick(120.0).0, 4.0);
        assert_eq!(camera_tick(0.0), camera_tick(FF_FPS), "unknown: the game's usual 60.5 fps");
        let mut inp = example();
        inp.frames = None;
        let st = stages(&inp);
        let wait = st.iter().find(|s| s.id == "wait").unwrap();
        assert!(wait.hint.contains("usual 60.5 fps") && wait.hint.contains("estimate"));
        let frame = st.iter().find(|s| s.id == "frame").unwrap();
        assert!(!frame.meas && frame.hint.contains("no frame data"));
        let queue = st.iter().find(|s| s.id == "queue").unwrap();
        assert!(!queue.meas && (queue.ms - QUEUE_120_MS).abs() < 1e-9, "fast display on: 120 Hz assumed");
    }

    #[test]
    fn sixty_hz_makes_the_queue_the_bottleneck_and_offers_fast_display() {
        let mut inp = example();
        inp.fast_display = false;
        let f = inp.frames.as_mut().unwrap();
        f.refresh_hz = 60.0;
        f.queue_ms = 48.0;
        let st = stages(&inp);
        let (id, text) = worst(&inp, &st).unwrap();
        assert_eq!(id, "queue");
        assert!(text.contains("60 Hz"), "{text}");
        let t = tips(&inp);
        assert_eq!(t[0].action, Some(("fast_display", json!(true))));
        // fast display already on but still 60 Hz: a tip without a switch
        inp.fast_display = true;
        let t = tips(&inp);
        assert!(t[0].action.is_none() && t[0].text.contains("HyperOS"));
    }

    #[test]
    fn a_125_hz_mouse_is_the_bottleneck_and_gets_a_tip() {
        let mut inp = example();
        inp.mouse_hz = Some(125.3);
        let st = stages(&inp);
        let input = &st[0];
        assert!(input.meas && (input.ms - 3.99).abs() < 0.01, "{input:?}");
        assert_eq!(worst(&inp, &st).unwrap().0, "input");
        let t = tips(&inp);
        assert_eq!(t[0].action, Some(("smooth_mouse", json!(true))));
        assert!(t[0].text.starts_with("Your mouse reports 125 times a second"), "{}", t[0].text);
        inp.smooth_mouse = true;
        assert!(tips(&inp)[0].action.is_none(), "already smoothing: only the mouse setting is left");
        inp.mouse_hz = Some(1000.0);
        assert!(tips(&inp).is_empty());
    }

    #[test]
    fn late_touches_suggest_auto_buffer_and_then_more_room() {
        let mut inp = example();
        inp.link.late_pct = Some(2.9);
        let t = tips(&inp);
        assert_eq!(t[0].action, Some(("auto_buffer", json!(true))));
        assert!(t[0].text.starts_with("2.9 %"));
        inp.auto_buffer = true;
        inp.buffer_setting_ms = 2.0;
        inp.buffer_ms = Some(2.0);
        let t = tips(&inp);
        assert_eq!(t[0].action, Some(("phone_buffer_ms", json!(3.0))), "at its bound: more room");
        inp.buffer_ms = Some(0.9);
        assert!(tips(&inp).is_empty(), "auto buffer still has room: nothing to do");
        inp.link.late_pct = Some(0.5);
        assert!(tips(&inp).is_empty(), "under 1 %: no tip");
    }

    #[test]
    fn an_unusual_stage_beats_a_bigger_normal_one() {
        let mut inp = example();
        inp.instant_delivery = false;
        let st = stages(&inp);
        let (id, text) = worst(&inp, &st).unwrap();
        assert_eq!(id, "deliver", "4.2 ms instead of 0.3 is the news, not the normal 19 ms queue");
        assert!(text.contains("Instant delivery"));
        assert!(tips(&inp).iter().any(|t| t.action == Some(("instant_delivery", json!(true)))));
        let mut inp = example();
        inp.pc = Some((4.0, 9.0, 300));
        assert_eq!(worst(&inp, &stages(&inp)).unwrap().0, "pc");
    }

    #[test]
    fn stalls_heat_and_off_switches_make_tips_and_at_most_four() {
        let mut inp = example();
        inp.link.stalls = 2;
        inp.phone = Some(PhoneNow { battery_temp_c: Some(43.5), ..PhoneNow::default() });
        inp.frame_stats = false;
        inp.frames = None;
        inp.instant_delivery = false;
        inp.look_rate_hz = 250.0;
        let t = tips(&inp);
        assert_eq!(t.len(), MAX_TIPS);
        assert!(t.iter().any(|t| t.text.contains("stalled 2 times")));
        assert!(t.iter().any(|t| t.text.contains("44 °C") || t.text.contains("43 °C")), "{t:?}");
    }

    #[test]
    fn not_connected_says_why_and_the_history_keeps_a_minute() {
        let mut x = Xray::default();
        let off = Inputs { why: "No phone connected".into(), ..Inputs::default() };
        let msg = x.build(&off);
        assert_eq!(msg, json!({"t": "xray", "ok": false, "why": "No phone connected"}));
        let inp = example();
        for _ in 0..(HISTORY + 30) {
            x.build(&inp);
        }
        let msg = x.build(&inp);
        assert_eq!(msg["history"].as_array().unwrap().len(), HISTORY);
        x.build(&off);
        assert_eq!(x.build(&inp)["history"].as_array().unwrap().len(), 1, "a new connection starts a new history");
    }

    #[test]
    fn the_pc_window_gives_percentiles_and_the_mouse_rate() {
        let mut w = PcWindow::default();
        assert!(w.stage().is_none() && w.mouse_hz().is_none());
        let mut s = PcSamples::with_capacity(16);
        for i in 0..100 {
            s.ms.push(i as f32 / 100.0);
        }
        s.reports = 400;
        s.span_s = 0.4;
        w.add(&s);
        let (p50, p95, n) = w.stage().unwrap();
        assert_eq!(n, 100);
        assert!((p50 - 0.49).abs() < 1e-6 && (p95 - 0.94).abs() < 1e-6, "{p50} {p95}");
        assert!((w.mouse_hz().unwrap() - 1000.0).abs() < 1e-6);
        assert_eq!(nominal_hz(940.0), 1000.0);
        assert_eq!(nominal_hz(7100.0), 8000.0);
        assert_eq!(nominal_hz(130.0), 125.0);
        for _ in 0..30 {
            w.add(&s);
        }
        assert_eq!(w.stage().unwrap().2, PC_WINDOW, "a rolling window");
    }

    #[test]
    fn the_hud_line_reads_like_the_plan() {
        assert_eq!(hud_text(Some(1.3), Some(0.4), Some(58.2)), "USB 1.3 ms · late 0.4% · total ≈ 58 ms");
        assert_eq!(hud_text(Some(1.24), None, Some(60.6)), "USB 1.2 ms · total ≈ 61 ms");
        assert_eq!(hud_text(None, None, None), "");
        assert!(hud_text(Some(1.3), Some(0.4), Some(58.2)).len() <= 240, "fits the C_HUD text limit");
    }

    #[test]
    fn the_log_line_lists_every_stage() {
        let mut x = Xray::default();
        let line = log_line(&x.build(&example()));
        assert!(line.starts_with("xray: total "), "{line}");
        assert!(line.contains("pc 0.30/0.90") && line.contains("wait 16.56e") && line.ends_with("worst queue"), "{line}");
    }
}
