//! The engine thread: every game input goes through here and nowhere else.
//!
//! One thread owns the touch mapper (`pk_mapper::Mapper`, the camera / joystick / tap / macro logic carried over
//! from v16-v22 unchanged). It waits on the raw-input reader (`pk_win::rawinput`, QPC-stamped mouse and keyboard
//! reports), applies each report the moment it arrives, ticks timers, and sends touches to the phone. The UI (a
//! WebView2 page on the window thread) never sits in this path: it sends [`Cmd`]s, and reads [`Status`].
//!
//! What v22 split between its window thread and its native thread (and guarded with a mutex) is all here, so the
//! order of touches is simply the order this thread makes them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use pk_base::{clock, keys, protocol};
use pk_link::{DeviceLink, LinkEvent};
use pk_mapper::{Mapper, Reland};
use pk_win::rawinput::{NativeEvent, NativeMouse};
use serde_json::{Map, Value, json};

use crate::blackbox::{self, BlackBox};
use crate::contract;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW, SetCursorPos, WM_APP};

/// Posted to the window when the engine has something for it.
pub const WM_ENGINE: u32 = WM_APP + 7;

/// Keys PhoneKey keeps for itself in play mode (they never reach the game). v28: the phone HUD key (setting
/// `hud_key`, F3) is one too, but it can be changed, so it is checked beside this list (`is_hud_key`).
pub const HOTKEYS: [&str; 7] = ["f1", "f2", "f5", "f7", "f8", "f9", "f11"];

/// v28: the phone sends its frame statistics (S_FRAMES) this often while `frame_stats` is on (ms).
pub const FRAMES_EVERY_MS: i32 = 500;
/// v28: the phone sends its health (S_PHONE) this often (ms): sysmon's `adb shell dumpsys` round is not needed.
pub const PHONE_STATS_EVERY_MS: i32 = 5000;

/// v28: the TUNE_AUTO_BUFFER value: the adaptive buffer's upper bound in us (`phone_buffer_ms`, at least 2 ms), or
/// 0 for the fixed buffer.
pub fn auto_buffer_bound_us(auto: bool, phone_buffer_ms: f64) -> i32 {
    if !auto {
        return 0;
    }
    let us = (phone_buffer_ms * 1000.0).round();
    if us.is_finite() { (us as i32).clamp(2000, 100_000) } else { 2000 }
}

/// The settings' opt-in camera options on the mapper: when the engine starts and on every settings change. Both off
/// (their defaults) leave the touch stream as it was (pk-mapper's fingerprint tests).
fn apply_camera_options(m: &mut Mapper, s: &EngineSettings) {
    m.smooth_mouse = s.smooth_mouse; // v28
    m.wide_relands = s.wide_relands; // v29
    m.steady = s.steady_sens; // v30.3
    // the dead-zone jump: 22 px with steady sensitivity (the game's zone is 20-25 px), v29's 20 otherwise
    m.reland_dead_zone_px = if s.steady_sens { pk_mapper::STEADY_KICK_PX } else { pk_mapper::RELAND_DEAD_ZONE_PX };
}

/// v28 X-ray: the PC stage, taken by the window thread twice a second. The two sides swap whole buffers, so the
/// engine thread never allocates for it.
#[derive(Debug, Default)]
pub struct PcSamples {
    /// ms from the newest mouse report of a pass to the end of that pass's flush (passes that fed the camera)
    pub ms: Vec<f32>,
    /// mouse reports in consecutive motion passes and the time they span: the mouse's report rate
    pub reports: u64,
    pub span_s: f64,
}

impl PcSamples {
    pub fn with_capacity(n: usize) -> PcSamples {
        PcSamples { ms: Vec::with_capacity(n), reports: 0, span_s: 0.0 }
    }

    /// Empty it for the next round, keeping the buffer.
    pub fn clear(&mut self) {
        self.ms.clear();
        self.reports = 0;
        self.span_s = 0.0;
    }
}

/// Room for half a second of samples with a 8000 Hz mouse and a 1000 Hz camera, with lots to spare.
const PC_SAMPLES_CAP: usize = 4096;

/// What the mouse cursor does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grab {
    /// a normal cursor
    Free,
    /// hidden, held on one pixel in the window's middle (mouse look, or the phone cursor)
    Pinned,
    /// visible, kept inside the mirrored phone screen
    Phone,
    /// visible, kept inside the window
    Confined,
}

impl Grab {
    pub fn as_str(self) -> &'static str {
        match self {
            Grab::Free => "free",
            Grab::Pinned => "pinned",
            Grab::Phone => "phone",
            Grab::Confined => "confined",
        }
    }
}

/// A rectangle in client pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

/// Where things are in the window (the UI thread keeps it up to date).
#[derive(Clone, Copy, Debug, Default)]
pub struct Geometry {
    pub client_w: i32,
    pub client_h: i32,
    /// the phone picture (mirror or layout preview), client pixels
    pub phone: Option<RectI>,
    /// the scrcpy mirror is showing over `phone`
    pub mirror: bool,
}

/// Where PhoneKey's cursor appears when mouse look goes off (fractions of the phone screen). v24 put it in the exact
/// middle, x 0.500: that is the game's joystick line (a finger landing at x <= 0.495 becomes the movement stick,
/// measured 2026-11-10), so a click there after the slightest move to the left grabbed the stick and the drag walked the
/// character. 0.70 is well right of the line (and of JOYSTICK_TERRITORY_X), on the camera side.
pub const CURSOR_START: (f64, f64) = (0.70, 0.50);

/// "Even turns": the two halves of a movement go out this far apart: one frame of a game that draws 60.5 frames
/// a second (the test game on the tester's phone, at 60 Hz and at 120 Hz).
const EVEN_GAP_US: i32 = 16_530;
/// v27: the server's touch engine key (Injector.TUNE_ENGINE): 0 injection, 1 the virtual touchscreen. Older servers
/// ignore unknown keys.
pub const TUNE_ENGINE: u8 = 6;

/// v27: the camera of `profile` without off-screen travel (see `Engine::reload_profile`).
pub fn no_offscreen(profile: &mut Value) {
    if let Some(controls) = profile.get_mut("controls").and_then(Value::as_array_mut) {
        for c in controls {
            if c.get("type").and_then(Value::as_str) == Some("look") {
                if let Some(o) = c.as_object_mut() {
                    o.insert("offscreen".into(), Value::Bool(false));
                }
            }
        }
    }
}

/// v32: measures how many reports a second the mouse sends while it moves. The native layer hands over reports in
/// batches (count + time of the last one), so the rate is counted over windows of at least 0.3 s of unbroken
/// movement (a pause over 50 ms starts again). A slow hand gives fewer reports than the mouse's setting: the app
/// keeps the highest steady reading.
#[derive(Debug, Default, Clone)]
pub struct MouseRate {
    active: bool,
    start: f64,
    last: f64,
    count: u64,
}

impl MouseRate {
    /// `n` reports, the last at `t` (seconds). Some(Hz) when a window completes.
    pub fn add(&mut self, t: f64, n: u32) -> Option<f64> {
        if !self.active || t - self.last > 0.05 || t < self.last {
            // a new burst: the first report of this batch has no time of its own, so the window starts at its last
            self.active = true;
            self.start = t;
            self.last = t;
            self.count = 0;
            return None;
        }
        self.count += u64::from(n);
        self.last = t;
        let span = t - self.start;
        if span >= 0.3 && self.count >= 40 {
            let hz = self.count as f64 / span;
            self.start = t;
            self.count = 0;
            return Some(hz);
        }
        None
    }
}

/// The settings the engine needs (a copy, sent again when one changes).
#[derive(Clone, Debug)]
pub struct EngineSettings {
    pub cursor_speed: f64,
    pub phone_cursor: bool,
    pub crosshair: String,
    pub crosshair_size: i32,
    pub crosshair_argb: u32,
    /// v32: the crosshair's shape (protocol::CROSSHAIR_SHAPES byte), line thickness and centre gap (phone px), outline
    pub crosshair_shape: u8,
    pub crosshair_thickness: i32,
    pub crosshair_gap: i32,
    pub crosshair_outline: bool,
    /// v32: the cursor's shape (protocol::CURSOR_SHAPES byte), size percent and colour
    pub cursor_shape: u8,
    pub cursor_scale_pct: i32,
    pub cursor_argb: u32,
    pub phone_buffer_ms: f64,
    pub timing_mode: u8,
    pub backdate_ms: f64,
    pub min_gap_ms: f64,
    pub look_rate_hz: f64,
    pub recenter_ms: f64,
    pub record_camera: bool,
    /// every MOVE reaches the game at once, not once per display frame (server v8)
    pub instant_delivery: bool,
    /// the phone's display stays at its fast refresh rate while connected (server v8)
    pub fast_display: bool,
    /// movement goes out in two halves one game frame apart (server v8)
    pub even_turns: bool,
    /// the "that felt wrong" key: saves the last 30 s (unless the profile uses the key)
    pub blackbox_key: String,
    /// v26: a quick look off/on pair (the tester's glitch fix) saves the black box by itself into blackbox\auto
    pub auto_blackbox: bool,
    /// v27: the touch engine: 0 injection (classic), 1 the phone's virtual touchscreen (server UhidTouch)
    pub touch_engine: u8,
    /// v28: the phone HUD is shown, where (C_HUD corner byte) and how big (percent, 50..=200)
    pub phone_hud: bool,
    pub hud_corner: u8,
    pub hud_scale_pct: u8,
    /// v28: the key that shows / hides the phone HUD in play mode ("" none; a profile that uses the key keeps it)
    pub hud_key: String,
    /// v28: the phone measures the game's frames (S_FRAMES) for the X-ray
    pub frame_stats: bool,
    /// v28: the phone adapts its smoothing buffer to the link (`phone_buffer_ms` is the upper bound)
    pub auto_buffer: bool,
    /// v28 (feel agent, opt-in): the mapper smooths a slow mouse into even camera moves
    pub smooth_mouse: bool,
    /// v29 (opt-in): a camera finger that runs out of room lands again on the far side (`Mapper::wide_relands`)
    pub wide_relands: bool,
    /// v30.3: steady sensitivity (`Mapper::steady`)
    pub steady_sens: bool,
    /// the key hints on the phone: shown, opacity (0..=100), size percent
    pub keymap_overlay: bool,
    pub keymap_opacity: u8,
    pub keymap_scale_pct: u16,
    /// v30: the key that shows / hides the overlay in play mode ("" none; a profile that uses the key keeps it)
    pub keymap_key: String,
    /// all the settings, for the black box file
    pub settings_json: Value,
}

impl Default for EngineSettings {
    fn default() -> Self {
        EngineSettings {
            cursor_speed: 1.4,
            phone_cursor: true,
            crosshair: "look".into(),
            crosshair_size: 14,
            crosshair_argb: 0xFF07_FF18,
            crosshair_shape: 0,
            crosshair_thickness: 2,
            crosshair_gap: 4,
            crosshair_outline: true,
            cursor_shape: 0,
            cursor_scale_pct: 100,
            cursor_argb: 0xFFFF_D21F,
            phone_buffer_ms: 2.0,
            timing_mode: protocol::TIMING_FRAME_SMOOTH,
            backdate_ms: 5.0,
            min_gap_ms: 2.0,
            look_rate_hz: 500.0,
            recenter_ms: 90.0,
            record_camera: false,
            instant_delivery: true,
            fast_display: true,
            even_turns: false,
            blackbox_key: "f10".into(),
            auto_blackbox: true,
            touch_engine: 0,
            phone_hud: false,
            hud_corner: contract::HUD_TOP_CENTER,
            hud_scale_pct: 100,
            hud_key: "f3".into(),
            frame_stats: true,
            auto_buffer: false,
            smooth_mouse: false,
            wide_relands: false,
            steady_sens: false,
            keymap_overlay: false,
            keymap_opacity: 60,
            keymap_scale_pct: 100,
            keymap_key: "f4".into(),
            settings_json: Value::Null,
        }
    }
}

/// UI thread -> engine.
#[derive(Debug)]
pub enum Cmd {
    Settings(EngineSettings),
    /// the profile to play with (mapper.load)
    Profile(Value),
    /// live changes to the camera control (sensitivity, style ...): applied without reloading
    LookPatch(Map<String, Value>),
    /// play mode (true) or edit mode
    Play(bool),
    /// the UI has the keyboard and mouse (a dialog, a text field, the command palette)
    Block(bool),
    /// mouse look on / off / toggle (None)
    Look(Option<bool>),
    /// mouse lock on / off / toggle
    Lock(Option<bool>),
    /// mapping on / off / toggle
    Enabled(Option<bool>),
    /// the next key, button or wheel notch is reported as a binding (true), or not any more (false)
    Capture(bool),
    /// macro recorder: start / stop / toggle
    Record(Option<bool>),
    /// play one macro of this profile (index in its controls) once, from the editor
    TestMacro(Value, usize),
    StopTest,
    ReleaseAll,
    /// save the black box now (the button in the UI; the key does it on the engine thread itself)
    SaveBlackBox,
}

/// Engine -> UI thread.
#[derive(Debug)]
pub enum Out {
    /// a PhoneKey hotkey was pressed in play mode
    Hotkey(String),
    /// the cursor should do this now
    Grab(Grab),
    /// a binding was captured (Some("") clears the binding; None: cancelled)
    Captured(Option<String>),
    /// the macro recorder stopped: the recorded track
    Recorded(Vec<Value>),
    /// tell the user something: (text, "good" | "warn" | "bad" | "info")
    Toast(String, &'static str),
    /// what the phone link said (connected, foreground app, screenshot ...)
    Link(LinkEvent),
    /// the editor's macro test finished
    TestDone,
    /// v27: the touch engine's state for the UI ("checking", "off (...)")
    EngineState(String),
}

/// What the UI shows about the engine.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub play: bool,
    pub enabled: bool,
    pub look: bool,
    pub captured: bool,
    pub free_hold: bool,
    pub lock: bool,
    pub cursor_on: bool,
    pub grab: &'static str,
    /// (x, y as screen fractions, owner)
    pub fingers: Vec<(f64, f64, String)>,
    pub held: Vec<String>,
    pub recording: bool,
    pub testing: bool,
    pub capturing: bool,
    pub reports: u64,
    pub native: bool,
}

/// Shared between the engine thread and the UI thread.
pub struct Shared {
    pub running: AtomicBool,
    pub focused: AtomicBool,
    pub hwnd: AtomicIsize,
    pub geom: Mutex<Geometry>,
    pub status: Mutex<Status>,
    pub status_rev: AtomicU64,
    cmds: Mutex<VecDeque<Cmd>>,
    out: Mutex<VecDeque<Out>>,
    pub native: Arc<NativeMouse>,
    /// v28 X-ray: the PC stage samples (see `take_pc`)
    pc: Mutex<PcSamples>,
    /// v28: the camera finger (`Mapper::camera_state`), about 10 times a second while connected
    pub camera: Mutex<Option<contract::CameraState>>,
    /// v28: touches the mapper sent (a session starts with the first one after connecting)
    pub touches: AtomicU64,
    /// v28: quick look off/on pairs the glitch watch saw (the tester's Left Ctrl double-tap)
    pub quick_pairs: AtomicU64,
    /// v28: black box files written
    pub blackboxes: AtomicU64,
    /// v28: engine passes (wake-ups), for the research numbers in the log
    pub passes: AtomicU64,
    /// v28: the PC's line for the phone HUD; the engine sends it on its next pass (no wake-up: within 50 ms)
    hud_text: Mutex<String>,
    hud_text_new: AtomicBool,
    /// v32: the mouse's report rate as last measured (Hz, at clock time), whatever the mode; see `MouseRate`
    pub mouse_rate: Mutex<Option<(f64, f64)>>,
}

impl Shared {
    pub fn new(native: Arc<NativeMouse>) -> Shared {
        Shared {
            running: AtomicBool::new(true),
            focused: AtomicBool::new(true),
            hwnd: AtomicIsize::new(0),
            geom: Mutex::new(Geometry::default()),
            status: Mutex::new(Status::default()),
            status_rev: AtomicU64::new(0),
            cmds: Mutex::new(VecDeque::new()),
            out: Mutex::new(VecDeque::new()),
            native,
            pc: Mutex::new(PcSamples::with_capacity(PC_SAMPLES_CAP)),
            camera: Mutex::new(None),
            touches: AtomicU64::new(0),
            quick_pairs: AtomicU64::new(0),
            blackboxes: AtomicU64::new(0),
            passes: AtomicU64::new(0),
            hud_text: Mutex::new(String::new()),
            hud_text_new: AtomicBool::new(false),
            mouse_rate: Mutex::new(None),
        }
    }

    /// The PC stage samples since the last call: `spare` (emptied) goes to the engine, its buffer comes back in it.
    pub fn take_pc(&self, spare: &mut PcSamples) {
        spare.clear();
        if spare.ms.capacity() < PC_SAMPLES_CAP {
            spare.ms.reserve(PC_SAMPLES_CAP);
        }
        std::mem::swap(&mut *self.pc.lock().unwrap_or_else(|e| e.into_inner()), spare);
    }

    /// The PC's line for the phone HUD (the window thread sets it at most twice a second).
    pub fn set_hud_text(&self, text: &str) {
        let mut t = self.hud_text.lock().unwrap_or_else(|e| e.into_inner());
        if *t != text {
            t.clear();
            t.push_str(text);
            self.hud_text_new.store(true, Ordering::Release);
        }
    }

    /// Give the engine a command (it wakes at once).
    pub fn send(&self, c: Cmd) {
        self.cmds.lock().unwrap_or_else(|e| e.into_inner()).push_back(c);
        self.native.wake();
    }

    pub fn wake(&self) {
        self.native.wake();
    }

    pub fn take_out(&self) -> Vec<Out> {
        self.out.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect()
    }

    pub(crate) fn post(&self, o: Out) {
        self.out.lock().unwrap_or_else(|e| e.into_inner()).push_back(o);
        let hwnd = self.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            // SAFETY: posting to our own window; a stale handle just fails
            unsafe { PostMessageW(hwnd as HWND, WM_ENGINE, 0, 0) };
        }
    }

    fn geometry(&self) -> Geometry {
        *self.geom.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn cursor_pos() -> Option<(i32, i32)> {
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain Win32 call with a valid out pointer
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

fn client_to_screen(hwnd: isize, x: i32, y: i32) -> (i32, i32) {
    let mut p = POINT { x, y };
    // SAFETY: plain Win32 call
    unsafe { ClientToScreen(hwnd as HWND, &mut p) };
    (p.x, p.y)
}

pub struct Engine {
    sh: Arc<Shared>,
    link: Arc<DeviceLink>,
    m: Mapper,
    s: EngineSettings,
    play: bool,
    block: bool,
    focused: bool,
    lock: bool,
    capture: bool,
    capture_mod: Option<String>,
    cursor_on: bool,
    cursor: (f64, f64),
    cursor_dirty: bool,
    cursor_sent: f64,
    /// v32: the phone shows the cursor-mode cursor now (with "show the cursor on the phone" off it is never drawn)
    cursor_drawn: bool,
    /// v32: the last C_STYLE sent (None: send it on the next pass)
    style_sent: Option<(u8, i32, i32, bool, u8, i32, u32)>,
    /// v32: the mouse report-rate meter
    rate: MouseRate,
    mirror_cursor_on: bool,
    mirror_cursor_sent: Option<(i64, i64)>,
    mirror_cursor_time: f64,
    grab: Grab,
    crosshair_sent: Option<(bool, i32, u32, (f64, f64))>,
    test: Option<usize>,
    lock_key: String,
    connected: bool,
    /// the phone's display as last reported (width, height, rotation)
    last_display: Option<(i32, i32, u8)>,
    was_listening: bool,
    reports: u64,
    last_publish: f64,
    status_sig: u64,
    /// the flight recorder ("that felt wrong" key); the mapper's touch observer writes into it too
    bb: Arc<Mutex<BlackBox>>,
    bb_look: u8,
    bb_relands: Reland,
    bb_link: (Option<f64>, i32, i32, Option<f64>),
    bb_link_poll: f64,
    /// a black box file is being written (one at a time)
    bb_saving: Arc<AtomicBool>,
    /// the blackbox key is down (a held key repeats: save once per press)
    bb_key_down: bool,
    /// v26: the tester's quick look off/on gesture saves the black box by itself
    gw: crate::glitchwatch::GlitchWatch,
    /// v27: the profile as it came (the mapper gets a copy without off-screen camera travel on the virtual touchscreen)
    profile_raw: Value,
    /// v27: the touch engine last asked of the phone server this connection (None: nothing sent, the server injects)
    engine_sent: Option<u8>,
    /// v27: the reason the virtual touchscreen was not asked for, already told (not repeated)
    engine_refused: Option<String>,
    /// v28: the phone HUD as last sent this connection (visible, corner, scale; None: nothing sent, it is hidden)
    hud_sent: Option<(bool, u8, u8)>,
    /// v28: the PC's line on the HUD
    hud_text: String,
    /// v28: the HUD key is down (a held key repeats: toggle once per press)
    hud_key_down: bool,
    /// v30: the game controls overlay as last sent this connection (shown, opacity, size; None: nothing sent)
    keymap_sent: Option<(bool, u8, u16)>,
    /// v30: the overlay's controls must be built and sent again (profile, screen or connection changed)
    keymap_dirty: bool,
    /// v30: the overlay key is down
    keymap_key_down: bool,
    /// v28: TUNE_FRAMES / TUNE_AUTO_BUFFER / TUNE_PHONE_STATS as last sent this connection
    tunes_sent: [Option<i32>; 3],
    /// v28 X-ray: the newest mouse report of the last pass that fed the camera (report rate)
    last_motion_t: f64,
    /// v28: when the camera state was last handed to the window thread
    camera_pub: f64,
}

impl Engine {
    pub fn new(sh: Arc<Shared>, link: Arc<DeviceLink>, s: EngineSettings) -> Engine {
        let (l1, l2) = (link.clone(), link.clone());
        let counter = sh.clone();
        let mut m = Mapper::new(
            Box::new(move |action, pointer, nx, ny| {
                l1.touch(action, pointer, nx, ny);
                counter.touches.fetch_add(1, Ordering::Relaxed); // v28: sessions start at the first touch
            }),
            Box::new(move |action, code| l2.key(action, code, 0)),
            s.look_rate_hz.max(30.0),
            s.recenter_ms,
        );
        m.move_interval = crate::settings::move_interval(s.look_rate_hz); // v32: 0 = Max
        // v29: the settings' camera options from the first touch on (v28 applied smooth_mouse only on the next settings
        // change, so a fresh start ran without it while the settings and the black box said it was on)
        apply_camera_options(&mut m, &s);
        let bb = Arc::new(Mutex::new(BlackBox::default()));
        if let Some(path) = std::env::var_os("PHONEKEY_TOUCH_LOG") {
            // a whole session on disk (keys, touches, mouse-look state), for replaying it later
            let path = std::path::PathBuf::from(path);
            match bb.lock().map(|mut b| b.record_to(&path)) {
                Ok(Ok(())) => log::info!(target: "pk32.blackbox", "recording the whole session to {}", path.display()),
                Ok(Err(e)) => log::error!(target: "pk32.blackbox", "cannot record to {}: {e}", path.display()),
                Err(_) => {}
            }
        }
        let recorder = bb.clone();
        // every touch, with the control it belongs to (the lock is only ever taken on this thread: never contended)
        m.set_touch_observer(Some(Box::new(move |action, pointer, nx, ny, owner| {
            if let Ok(mut b) = recorder.lock() {
                b.touch(clock::now(), action, pointer, nx, ny, owner);
            }
        })));
        Engine {
            sh,
            link,
            m,
            s,
            play: true,
            block: false,
            focused: true,
            lock: true, // every session starts locked (F6 toggles), as since v1
            capture: false,
            capture_mod: None,
            cursor_on: false,
            cursor: (0.0, 0.0),
            cursor_dirty: false,
            cursor_sent: 0.0,
            cursor_drawn: false,
            style_sent: None,
            rate: MouseRate::default(),
            mirror_cursor_on: false,
            mirror_cursor_sent: None,
            mirror_cursor_time: 0.0,
            grab: Grab::Free,
            crosshair_sent: None,
            test: None,
            lock_key: "f6".into(),
            connected: false,
            last_display: None,
            was_listening: false,
            reports: 0,
            last_publish: 0.0,
            status_sig: 0,
            bb,
            bb_look: 0,
            bb_relands: Reland::default(),
            bb_link: (None, 0, 0, None),
            bb_link_poll: 0.0,
            bb_saving: Arc::new(AtomicBool::new(false)),
            bb_key_down: false,
            gw: crate::glitchwatch::GlitchWatch::default(),
            profile_raw: Value::Null,
            engine_sent: None,
            engine_refused: None,
            hud_sent: None,
            hud_text: String::new(),
            hud_key_down: false,
            keymap_sent: None,
            keymap_dirty: true,
            keymap_key_down: false,
            tunes_sent: [None; 3],
            last_motion_t: 0.0,
            camera_pub: 0.0,
        }
    }

    fn bb(&self) -> std::sync::MutexGuard<'_, BlackBox> {
        self.bb.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The thread body. Returns when `Shared::running` goes false.
    pub fn run(mut self) {
        pk_sys::winutil::prepare_input_thread();
        let mut errors = 0;
        while self.sh.running.load(Ordering::Acquire) {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.pass())) {
                Ok(()) => errors = 0,
                Err(_) => {
                    errors += 1;
                    log::error!(target: "pk32.engine", "engine pass failed (panic {errors})");
                    self.m.release_all();
                    self.link.flush();
                    if errors > 50 {
                        log::error!(target: "pk32.engine", "engine keeps failing; stopping it");
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
        }
        self.m.release_all();
        if self.cursor_on || self.mirror_cursor_on {
            self.link.cursor(false, 0.0, 0.0);
        }
        self.link.crosshair(false, self.s.crosshair_size, self.s.crosshair_argb);
        self.link.flush();
    }

    /// Input reaches the game: play mode, our window in front, the UI not using the keyboard.
    fn allows(&self) -> bool {
        self.play && self.focused && !self.block && self.test.is_none()
    }

    fn pass(&mut self) {
        self.apply_cmds();
        let focused = self.sh.focused.load(Ordering::Acquire);
        if focused != self.focused {
            self.focused = focused;
            self.bb().note(clock::now(), if focused { "window focused" } else { "window lost the focus" });
            if !focused {
                self.drop_input(); // alt-tab: nothing stays held on the phone
            }
        }
        let native = self.sh.native.clone();
        let busy = self.m.needs_fast_tick() || self.test.is_some();
        let listening = self.allows() && self.m.captured();
        if listening && !self.was_listening {
            native.take(); // movement made before mouse look turned on would jerk the camera
        }
        self.was_listening = listening;
        let geom = self.sh.geometry();
        let mirror_cursor = self.mirror_cursor_wanted(&geom);
        let now = clock::now();
        let (hold, due) = if listening {
            // the camera sends every 2 ms: movement that cannot go out yet does not wake this thread
            let (first, regular) = self.m.motion_send_times();
            ((first - now).max(0.0), (regular - now).max(0.0))
        } else if self.allows() && (self.cursor_on || self.m.direct_pid.is_some()) {
            (0.0, 0.0)
        } else {
            (1.0, 1.0) // movement is not used now: only buttons and keys wake this thread
        };
        let mut timeout = if busy { 2 } else { 50 };
        if mirror_cursor || self.cursor_dirty {
            timeout = timeout.min(8);
        }
        let (dx, dy, t, n) = native.wait(timeout, hold, due);
        let events = native.events();
        let now = clock::now();
        if n > 0 {
            // v32: the mouse's report rate, measured in every mode (the mouse-rate control offers up to it)
            if let Some(hz) = self.rate.add(if t != 0.0 { t } else { now }, n.max(0) as u32) {
                *self.sh.mouse_rate.lock().unwrap_or_else(|e| e.into_inner()) = Some((hz, now));
            }
        }
        if self.capture {
            self.capture_events(&events, &geom);
        } else if self.allows() {
            for ev in &events {
                self.event(ev, now, &geom);
            }
            if n != 0 {
                let t = if t != 0.0 { t } else { now };
                self.bb().mouse(t, dx as f64, dy as f64, n.max(0) as u32);
                self.motion(dx as f64, dy as f64, t, listening, &geom);
            }
        } else if !events.is_empty() {
            // not for the game: still let go of keys that were held when the UI took over
            for ev in &events {
                if let NativeEvent::Key { vk, flags, down: false, t } = *ev {
                    if let Some(name) = keys::name_from_raw(vk, flags) {
                        if self.m.pressed.contains(&name) || self.m.held.contains(&name) {
                            self.m.key(name.as_str(), false, t);
                        }
                    }
                }
            }
        }
        if self.play || self.test.is_some() {
            self.m.update(clock::now());
        }
        self.note_state(now);
        if let Some(i) = self.test {
            if i >= self.m.controls.len() || !self.m.control_busy(i) {
                self.stop_test();
            }
        }
        self.poll_link();
        self.sync_cursor_mode(now, &geom);
        self.sync_mirror_cursor(now, &geom, mirror_cursor);
        self.send_cursor(now, false);
        self.sync_grab(&geom);
        self.sync_crosshair();
        self.sync_hud();
        self.sync_keymap();
        self.link.flush();
        if n != 0 && t != 0.0 && listening && self.allows() {
            // v28 X-ray, the PC stage: the newest mouse report of this pass -> its touches handed to the socket
            self.record_pc(t, n, clock::now());
        }
        self.sh.passes.fetch_add(1, Ordering::Relaxed);
        self.publish(now);
        if self.connected && now - self.camera_pub >= 0.1 {
            self.camera_pub = now;
            let cam = contract::camera_state(&self.m);
            *self.sh.camera.lock().unwrap_or_else(|e| e.into_inner()) = Some(cam);
        }
    }

    /// v28 X-ray: one PC stage sample (see `PcSamples`). Measuring only: nothing here changes what the mapper gets.
    fn record_pc(&mut self, t_last: f64, n: i32, done: f64) {
        let ms = ((done - t_last) * 1000.0) as f32;
        let gap = t_last - self.last_motion_t;
        self.last_motion_t = t_last;
        let mut s = self.sh.pc.lock().unwrap_or_else(|e| e.into_inner());
        if s.ms.len() < s.ms.capacity() && ms.is_finite() && ms >= 0.0 {
            s.ms.push(ms);
        }
        // the reports of this pass came after the newest one of the pass before: n reports in `gap` seconds
        if gap > 0.0 && gap < 0.02 && n > 0 {
            s.reports += n as u64;
            s.span_s += gap;
        }
    }

    // ---- commands ----------------------------------------------------------------------------------

    fn apply_cmds(&mut self) {
        let cmds: Vec<Cmd> = self.sh.cmds.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        for c in cmds {
            self.apply(c);
        }
    }

    fn apply(&mut self, c: Cmd) {
        let now = clock::now();
        match c {
            Cmd::Settings(s) => {
                let timing_changed = (s.timing_mode, s.backdate_ms, s.min_gap_ms)
                    != (self.s.timing_mode, self.s.backdate_ms, self.s.min_gap_ms);
                let buffer_changed = s.phone_buffer_ms != self.s.phone_buffer_ms;
                let delivery_changed = (s.instant_delivery, s.even_turns) != (self.s.instant_delivery, self.s.even_turns);
                let display_changed = s.fast_display != self.s.fast_display;
                let engine_changed = s.touch_engine != self.s.touch_engine;
                self.m.move_interval = crate::settings::move_interval(s.look_rate_hz);
                self.m.recenter_s = s.recenter_ms / 1000.0;
                apply_camera_options(&mut self.m, &s);
                self.s = s;
                self.crosshair_sent = None;
                self.style_sent = None;
                self.bb().note(now, "settings changed");
                if self.connected {
                    if buffer_changed {
                        self.link.pacer(self.s.phone_buffer_ms);
                    }
                    if timing_changed {
                        self.send_timing();
                    }
                    if delivery_changed {
                        self.send_delivery();
                    }
                    if display_changed {
                        self.send_display();
                    }
                    self.send_v28_tunes(); // sends only what changed
                }
                if engine_changed {
                    self.engine_refused = None;
                    self.reload_profile(now);
                    if self.connected {
                        self.send_engine();
                    }
                }
            }
            Cmd::Profile(p) => {
                self.lock_key = p.get("lock_key").and_then(Value::as_str).unwrap_or("").to_string();
                let name = p.get("name").and_then(Value::as_str).unwrap_or("?");
                self.bb().note(now, &format!("profile loaded: {name}"));
                self.profile_raw = p;
                self.reload_profile(now);
                if self.connected {
                    self.send_engine(); // the camera style decides whether the virtual touchscreen can be used
                }
            }
            Cmd::LookPatch(patch) => {
                self.bb().note(now, "camera settings changed");
                let style = patch.get("style").and_then(Value::as_str).map(str::to_string);
                if let Some(d) = self.m.look_data_mut() {
                    if let Some(obj) = d.as_object_mut() {
                        for (k, v) in patch {
                            obj.insert(k, v);
                        }
                    }
                }
                if let Some(style) = style {
                    self.m.set_look_style(&style, now);
                }
                if self.s.touch_engine == 1 {
                    if let Some(obj) = self.m.look_data_mut().and_then(Value::as_object_mut) {
                        obj.insert("offscreen".into(), Value::Bool(false));
                    }
                }
                if self.connected {
                    self.send_engine();
                }
            }
            Cmd::Play(on) => {
                if on != self.play {
                    self.bb().note(now, if on { "play mode" } else { "edit mode" });
                    self.play = on;
                    if self.m.recording.is_some() {
                        self.stop_recording(now);
                    }
                    self.drop_input();
                }
            }
            Cmd::Block(on) => {
                if on != self.block {
                    self.bb().note(now, if on { "the window took the keyboard" } else { "The game has the keyboard again" });
                    self.block = on;
                    if on {
                        self.drop_input();
                    }
                }
            }
            Cmd::Look(v) => {
                let on = v.unwrap_or(!self.m.look_mode);
                self.m.set_look_mode(on, now);
            }
            Cmd::Lock(v) => {
                let on = v.unwrap_or(!self.lock);
                self.set_lock(on);
            }
            Cmd::Enabled(v) => {
                let on = v.unwrap_or(!self.m.enabled);
                self.set_enabled(on);
            }
            Cmd::Capture(on) => {
                self.capture = on;
                self.capture_mod = None;
                if on {
                    self.sh.native.events(); // drop what came before
                }
            }
            Cmd::Record(v) => {
                let recording = self.m.recording.is_some();
                let on = v.unwrap_or(!recording);
                if on && !recording {
                    self.start_recording(now);
                } else if !on && recording {
                    self.stop_recording(now);
                }
            }
            Cmd::TestMacro(profile, idx) => {
                self.stop_test();
                self.m.load(&profile);
                match self.m.control_for_profile_index(idx) {
                    Some(inst) => {
                        self.test = Some(inst);
                        pk_mapper::Macro::begin(&mut self.m, inst, now);
                    }
                    None => self.sh.post(Out::TestDone),
                }
            }
            Cmd::StopTest => self.stop_test(),
            Cmd::ReleaseAll => self.drop_input(),
            Cmd::SaveBlackBox => self.save_blackbox(now, blackbox::KEY_SECONDS, "", None),
        }
    }

    // ---- the black box --------------------------------------------------------------------------------

    /// The blackbox key, unless the profile uses that key for itself.
    fn is_blackbox_key(&self, name: &str) -> bool {
        let k = self.s.blackbox_key.as_str();
        !k.is_empty() && name == k && !self.profile_uses(name)
    }

    /// The profile binds `name` (a control, its own hotkeys, a combo).
    fn profile_uses(&self, name: &str) -> bool {
        let p = &self.m.profile;
        !self.m.controls_for_key(name).is_empty()
            || ["look_toggle_key", "free_cursor_key", "lock_key"]
                .iter()
                .any(|f| p.get(*f).and_then(Value::as_str) == Some(name))
            || self.m.combos.iter().any(|(a, b, _)| a == name || b == name)
    }

    /// The blackbox key (F10) went down or up: save the last `blackbox::KEY_SECONDS` (15 s) on the press (a held key
    /// repeats). The tester presses it the moment the joystick glitch happens (2026-11-19).
    fn blackbox_key(&mut self, down: bool, now: f64) {
        if down && !self.bb_key_down {
            log::info!(target: "pk32.blackbox", "{} pressed: saving the last {} s", self.s.blackbox_key, blackbox::KEY_SECONDS);
            self.bb().note(now, "blackbox key pressed");
            self.save_blackbox(now, blackbox::KEY_SECONDS, "", None);
        }
        self.bb_key_down = down;
    }

    /// What changed since the last pass, for the black box: mouse look / capture, re-lands, the link's numbers.
    fn note_state(&mut self, now: f64) {
        let m = &self.m;
        let bits = u8::from(m.look_mode)
            | (u8::from(m.captured()) << 1)
            | (u8::from(m.free_hold) << 2)
            | (u8::from(m.active_aim().is_some()) << 3)
            | (u8::from(m.enabled) << 4);
        let relands = m.relands;
        if bits != self.bb_look {
            // Mouse look going off in the middle of play turns the left button into a finger at the phone cursor
            // (a drag on the screen, which the game's stick takes on the left half): the log shows when and why.
            const MODE: u8 = 0b10111; // everything but "a fire button aims"
            if (bits ^ self.bb_look) & MODE != 0 && self.play {
                log::info!(
                    target: "pk32.mode",
                    "mouse look {}{}{} (keys held: {})",
                    if m.captured() { "ON" } else { "OFF" },
                    if m.free_hold { ", free-cursor key held" } else { "" },
                    if !m.look_mode { ", look mode toggled off" } else if !m.enabled { ", mapping disabled" } else { "" },
                    m.pressed.iter().map(String::as_str).collect::<Vec<_>>().join(" + "),
                );
            }
            // v26 glitch watch: the look-mode switch only (bit 1), and only in play
            if (bits ^ self.bb_look) & 1 != 0 {
                if !self.play {
                    self.gw.reset();
                } else {
                    let save = self.gw.look_changed(bits & 1 != 0, now);
                    self.sh.quick_pairs.store(self.gw.pairs, Ordering::Relaxed); // v28: the session report counts them
                    if save && self.s.auto_blackbox {
                        log::info!(target: "pk32.blackbox", "quick look off/on (pair {}): saving the last {} s in {} s",
                            self.gw.pairs, crate::glitchwatch::AUTO_SECONDS, crate::glitchwatch::AFTER_SECONDS);
                    }
                }
            }
            self.bb_look = bits;
            self.bb().look(now, bits);
        }
        if self.gw.due(now) && self.s.auto_blackbox {
            self.bb().note(now, "glitch watch: quick look off/on 1 s ago");
            self.save_blackbox(now, crate::glitchwatch::AUTO_SECONDS, "_auto", Some(crate::glitchwatch::SUBDIR));
        }
        if relands != self.bb_relands {
            let old = std::mem::replace(&mut self.bb_relands, relands);
            let mut b = self.bb();
            for (cause, new, before) in [
                ("wall", relands.wall, old.wall),
                ("landing", relands.landing, old.landing),
                ("rest", relands.rest, old.rest),
                ("recenter", relands.recenter, old.recenter),
                ("territory", relands.territory, old.territory),
            ] {
                if new != before {
                    b.reland(now, cause, new);
                }
            }
        }
        if self.connected && now - self.bb_link_poll >= 0.1 {
            self.bb_link_poll = now;
            let l = (self.link.latency_ms(), self.link.late_events(), self.link.touch_events(), self.link.buffer_ms());
            if l != self.bb_link {
                self.bb_link = l;
                self.bb().link(now, l.0, l.1, l.2, l.3);
            }
        }
    }

    /// What the black box file says about the setup.
    fn blackbox_header(&self) -> Map<String, Value> {
        let mut h = Map::new();
        let p = &self.m.profile;
        h.insert("app".into(), json!(format!("PhoneKey {}", crate::app::VERSION)));
        h.insert(
            "profile".into(),
            json!({
                "name": p.get("name").cloned().unwrap_or(Value::Null),
                "look_toggle_key": p.get("look_toggle_key").cloned().unwrap_or(Value::Null),
                "controls": p.get("controls").cloned().unwrap_or(Value::Null),
            }),
        );
        h.insert("look".into(), self.m.look_data().cloned().unwrap_or(Value::Null));
        h.insert("settings".into(), self.s.settings_json.clone());
        h.insert("screen".into(), json!([self.m.fingers.w, self.m.fingers.h]));
        h.insert(
            "phone".into(),
            json!({"connected": self.connected, "demo": self.link.demo(), "device": self.link.device_info()}),
        );
        let r = self.m.relands;
        h.insert("relands_total".into(), json!({"wall": r.wall, "landing": r.landing, "rest": r.rest, "recenter": r.recenter, "territory": r.territory}));
        h.insert(
            "engine".into(),
            json!({
                "joystick_territory_x": pk_mapper::JOYSTICK_TERRITORY_X,
                "reland_settle_s": pk_mapper::RELAND_SETTLE_SECONDS,
                "catchup_s": pk_mapper::CATCHUP_SECONDS,
                "wait_after_shoot_s": pk_mapper::WAIT_AFTER_SHOOT_SECONDS,
                "reland_dead_zone_px": self.m.reland_dead_zone_px,
                "fire_gain": [self.m.fire_gain.0, self.m.fire_gain.1],
                "look_rate_hz": self.s.look_rate_hz,
                "recenter_ms": self.s.recenter_ms,
                "timing_mode": self.s.timing_mode,
            }),
        );
        h
    }

    /// Copy the last `secs` out of the ring and write them to blackbox\<date>_<time><tag>.json on another thread (the
    /// file is a few MB of text: writing it here would hold the camera up).
    fn save_blackbox(&mut self, now: f64, secs: f64, tag: &'static str, sub: Option<&'static str>) {
        if self.bb_saving.swap(true, Ordering::AcqRel) {
            return; // one file at a time
        }
        let snap = self.bb().snapshot_last(now, secs);
        let mut head = self.blackbox_header();
        let sh = self.sh.clone();
        let saving = self.bb_saving.clone();
        let spawned = std::thread::Builder::new().name("blackbox".into()).spawn(move || {
            let stamp = blackbox::stamp_now();
            let (date, time) = stamp.split_once('_').unwrap_or((&stamp, ""));
            head.insert("saved_at".into(), json!(format!("{date} {}", time.replace('-', ":"))));
            head.insert("trigger".into(), json!(if sub.is_some() { "glitch watch" } else { "key or button" }));
            let path = blackbox::file_path_in(pk_base::paths::root(), sub, &format!("{stamp}{tag}"));
            let text = blackbox::to_json(&snap, head);
            match blackbox::write(&path, &text) {
                Ok(()) => {
                    sh.blackboxes.fetch_add(1, Ordering::Relaxed); // v28: the session report counts them
                    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    log::info!(target: "pk32.blackbox", "saved the last {} s: {} ({} events, {} lost)",
                        snap.secs, path.display(), snap.records.len(), snap.lost);
                    // v26: the analyzer's findings next to the file (<name>.summary.txt) and its headline in the log
                    if let Some(h) = crate::analyze::summarize_file(&path, &text) {
                        log::info!(target: "pk32.blackbox", "analysis: {h}");
                    }
                    if sub.is_some() {
                        if let Some(dir) = path.parent() {
                            crate::glitchwatch::prune(dir, crate::glitchwatch::KEEP_FILES);
                        }
                        sh.post(Out::Toast("Glitch watch saved the last 16 seconds (see Black box)".into(), "info"));
                    } else {
                        sh.post(Out::Toast(format!("Saved the last {} seconds (blackbox\\{name})", snap.secs), "good"));
                    }
                }
                Err(e) => {
                    log::error!(target: "pk32.blackbox", "cannot write {}: {e}", path.display());
                    sh.post(Out::Toast(format!("Could not save the black box: {e}"), "bad"));
                }
            }
            saving.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            self.bb_saving.store(false, Ordering::Release);
        }
    }

    fn stop_test(&mut self) {
        if self.test.take().is_some() {
            self.m.release_all();
            self.m.set_look_mode(false, clock::now());
            self.sh.post(Out::TestDone);
        }
    }

    /// Lift every finger and forget held keys (focus lost, mode change, a dialog opened).
    fn drop_input(&mut self) {
        let now = clock::now();
        self.m.release_all();
        self.m.set_look_mode(false, now);
        self.capture_mod = None;
    }

    fn set_lock(&mut self, on: bool) {
        self.lock = on;
        let key = if self.lock_key.is_empty() { "--".to_string() } else { keys::short(self.lock_key.as_str()) };
        if on {
            self.sh.post(Out::Toast(format!("Mouse locked to PhoneKey ({key} unlocks)"), "info"));
        } else {
            self.sh.post(Out::Toast("Mouse unlocked".into(), "warn"));
        }
    }

    fn set_enabled(&mut self, on: bool) {
        self.m.set_enabled(on);
        self.sh.post(Out::Toast(if on { "Mapping on".into() } else { "Mapping paused (F8)".into() }, if on { "good" } else { "warn" }));
    }

    fn start_recording(&mut self, now: f64) {
        if !self.play {
            self.sh.post(Out::Toast("Macros are recorded in Play mode".into(), "warn"));
            return;
        }
        self.m.start_recording(now, self.s.record_camera);
        self.sh.post(Out::Toast("Recording a macro: play as usual, F9 stops".into(), "bad"));
    }

    fn stop_recording(&mut self, now: f64) {
        let track = self.m.stop_recording(now);
        self.sh.post(Out::Recorded(track));
    }

    // ---- input -----------------------------------------------------------------------------------

    fn phone_point(&self, geom: &Geometry) -> Option<(f64, f64)> {
        let phone = geom.phone?;
        let hwnd = self.sh.hwnd.load(Ordering::Acquire);
        let (sx, sy) = cursor_pos()?;
        let (ox, oy) = client_to_screen(hwnd, 0, 0);
        let (cx, cy) = (sx - ox, sy - oy);
        if !phone.contains(cx, cy) {
            return None;
        }
        Some((
            (f64::from(cx - phone.x) + 0.5) / f64::from(phone.w.max(1)),
            (f64::from(cy - phone.y) + 0.5) / f64::from(phone.h.max(1)),
        ))
    }

    fn event(&mut self, ev: &NativeEvent, now: f64, geom: &Geometry) {
        match *ev {
            NativeEvent::Key { vk, flags, down, t } => {
                let Some(name) = keys::name_from_raw(vk, flags) else { return };
                let t = if t != 0.0 { t } else { now };
                self.bb().key(t, &name, down);
                if self.is_blackbox_key(&name) {
                    self.blackbox_key(down, now);
                    return;
                }
                if self.is_keymap_key(&name) {
                    // v30: show / hide the game controls overlay (the window thread owns the setting)
                    if down && !self.keymap_key_down {
                        self.sh.post(Out::Hotkey("keymap".into()));
                    }
                    self.keymap_key_down = down;
                    return;
                }
                if self.is_hud_key(&name) {
                    // v28: show / hide the phone HUD (the window thread owns the setting)
                    if down && !self.hud_key_down {
                        self.sh.post(Out::Hotkey("hud".into()));
                    }
                    self.hud_key_down = down;
                    return;
                }
                if HOTKEYS.contains(&name.as_str()) {
                    if down {
                        match name.as_str() {
                            "f8" => {
                                let on = !self.m.enabled;
                                self.set_enabled(on);
                            }
                            "f9" => {
                                if self.m.recording.is_some() {
                                    self.stop_recording(now);
                                } else {
                                    self.start_recording(now);
                                }
                            }
                            _ => self.sh.post(Out::Hotkey(name)),
                        }
                    }
                    return;
                }
                if !self.lock_key.is_empty() && name == self.lock_key {
                    if down {
                        let on = !self.lock;
                        self.set_lock(on);
                    }
                    return;
                }
                self.m.key(name.as_str(), down, t);
            }
            NativeEvent::Button { code, down, t } => {
                let Some(name) = keys::from_native_button(code) else { return };
                let t = if t != 0.0 { t } else { now };
                self.bb().key(t, name, down);
                if self.is_blackbox_key(name) {
                    self.blackbox_key(down, now);
                    return;
                }
                if !down && self.release_button(code, name, t) {
                    return;
                }
                if self.m.captured() {
                    self.m.key(name, down, t);
                    return;
                }
                if self.cursor_on {
                    if code == 1 {
                        if down {
                            self.send_cursor(now, true);
                            let (nx, ny) = self.cursor_norm();
                            self.m.direct_down(nx, ny);
                            self.cursor_touch_log(true, nx, ny);
                        }
                    } else if down {
                        self.m.key(name, down, t);
                    }
                    return;
                }
                match self.phone_point(geom) {
                    Some((nx, ny)) => {
                        if code == 1 {
                            if down {
                                self.m.direct_down(nx, ny); // a click on the phone picture touches the phone there
                            }
                        } else {
                            self.m.key(name, down, t);
                        }
                    }
                    None => {
                        if !down && self.m.pressed.contains(name) {
                            self.m.key(name, false, t); // let go after the cursor left the phone
                        }
                    }
                }
            }
            NativeEvent::Wheel { wheel, t } => {
                if wheel == 0 {
                    return;
                }
                let t = if t != 0.0 { t } else { now };
                let name = if wheel > 0 { keys::WHEEL_UP } else { keys::WHEEL_DOWN };
                self.bb().key(t, name, true);
                if self.m.captured() || self.cursor_on || self.phone_point(geom).is_some() {
                    self.m.wheel(name, t);
                }
            }
        }
    }

    /// A mouse button was let go: it lets go of whatever it pressed, whatever the mouse does now. True when it had
    /// pressed something.
    ///
    /// The press and the release can come in different mouse modes. v24 sent the release by the mode at release time,
    /// so Fire pressed with mouse look on and let go after mouse look went off (Left Ctrl, or the free-cursor key held)
    /// went to the phone cursor instead: the fire finger stayed down, the gun kept firing, the mouse then dragged the
    /// fire finger when mouse look came back, and the next click was swallowed (the mapper still had the button
    /// pressed). Seen in phonekey-v24.log on 2026-11-19: mouse look OFF at 01:33:53, then a cursor-finger UP with no
    /// DOWN at 01:33:54.
    fn release_button(&mut self, code: u16, name: &str, t: f64) -> bool {
        let mut used = false;
        if self.m.pressed.contains(name) {
            self.m.key(name, false, t);
            used = true;
        }
        if code == 1 && self.m.direct_pid.is_some() {
            let (nx, ny) = self.cursor_norm();
            self.m.direct_up();
            if self.cursor_on {
                self.cursor_touch_log(false, nx, ny);
            }
            used = true;
        }
        used
    }

    /// A left click that became a finger at the phone cursor (mouse look is off): one log line per press and lift,
    /// in play mode only.
    fn cursor_touch_log(&self, down: bool, nx: f64, ny: f64) {
        if self.play {
            log::info!(
                target: "pk32.mode",
                "cursor finger {} at ({nx:.3}, {ny:.3}){}",
                if down { "DOWN" } else { "UP" },
                if self.m.free_hold { " while the free-cursor key is held" } else { " with mouse look off" },
            );
        }
    }

    fn motion(&mut self, dx: f64, dy: f64, t: f64, listening: bool, geom: &Geometry) {
        if self.m.captured() {
            if listening {
                self.m.mouse_motion(dx, dy, t);
                self.reports += 1;
            }
        } else if self.cursor_on {
            let (w, h) = (self.m.fingers.w, self.m.fingers.h);
            self.cursor.0 = (self.cursor.0 + dx * self.s.cursor_speed).clamp(0.0, w - 1.0);
            self.cursor.1 = (self.cursor.1 + dy * self.s.cursor_speed).clamp(0.0, h - 1.0);
            self.cursor_dirty = true;
            if self.m.direct_pid.is_some() {
                let (nx, ny) = self.cursor_norm();
                self.m.direct_move(nx, ny);
            }
        } else if self.m.direct_pid.is_some() {
            if let Some((nx, ny)) = self.phone_point(geom) {
                self.m.direct_move(nx, ny);
            }
        }
    }

    /// Key binding capture for the editor: reports names exactly as play mode sees them.
    fn capture_events(&mut self, events: &[NativeEvent], geom: &Geometry) {
        for ev in events {
            let name: Option<String> = match *ev {
                NativeEvent::Key { vk, flags, down, .. } => {
                    let Some(n) = keys::name_from_raw(vk, flags) else { continue };
                    if down {
                        match n.as_str() {
                            "escape" => {
                                self.finish_capture(None);
                                return;
                            }
                            "backspace" | "delete" => Some(String::new()),
                            // (the HUD key is not refused: the tester picks it again for `hud_key` by pressing it; a
                            // profile that binds it keeps it, like the black box key)
                            _ if HOTKEYS.contains(&n.as_str()) => {
                                self.sh.post(Out::Toast(format!("{} is a PhoneKey hotkey; pick another key", n.to_uppercase()), "warn"));
                                continue;
                            }
                            _ if keys::is_modifier(&n) => {
                                if self.capture_mod.is_none() {
                                    self.capture_mod = Some(n); // alone (on release) or the first key of a combo
                                }
                                continue;
                            }
                            _ => Some(match &self.capture_mod {
                                Some(first) => keys::combo(first, &n),
                                None => n,
                            }),
                        }
                    } else if self.capture_mod.as_deref() == Some(n.as_str()) {
                        Some(n) // the modifier on its own
                    } else {
                        continue;
                    }
                }
                NativeEvent::Button { code, down: true, .. } => {
                    let Some(n) = keys::from_native_button(code) else { continue };
                    if code == 1 && self.phone_point(geom).is_none() {
                        // a left click outside the phone picture is a click on the UI, not a binding
                        self.finish_capture(None);
                        return;
                    }
                    Some(match &self.capture_mod {
                        Some(first) => keys::combo(first, n),
                        None => n.to_string(),
                    })
                }
                NativeEvent::Wheel { wheel, .. } if wheel != 0 => {
                    Some(if wheel > 0 { keys::WHEEL_UP } else { keys::WHEEL_DOWN }.to_string())
                }
                _ => continue,
            };
            if let Some(n) = name {
                self.finish_capture(Some(n));
                return;
            }
        }
    }

    fn finish_capture(&mut self, name: Option<String>) {
        self.capture = false;
        self.capture_mod = None;
        self.sh.post(Out::Captured(name));
    }

    // ---- the phone link ------------------------------------------------------------------------------

    fn send_timing(&mut self) {
        self.link.timing(self.s.timing_mode, self.s.backdate_ms, self.s.min_gap_ms);
    }

    /// The v8 server's delivery options (what makes v24 feel different, see CHANGES): instant delivery, even turns.
    fn send_delivery(&mut self) {
        self.link.tune(protocol::TUNE_FLUSH, i32::from(self.s.instant_delivery));
        self.link.tune(protocol::TUNE_EVEN, if self.s.even_turns { EVEN_GAP_US } else { 0 });
    }

    /// v27: the profile for the mapper. On the virtual touchscreen the camera may not travel past the screen edge (a
    /// panel has no off-screen; the finger would stop at the edge while the mapper thinks it still moves): the camera
    /// lands again near the edge instead, as with "offscreen" off. The profile file is not changed.
    fn reload_profile(&mut self, now: f64) {
        if self.profile_raw.is_null() {
            return;
        }
        let mut p = self.profile_raw.clone();
        if self.s.touch_engine == 1 {
            no_offscreen(&mut p);
        }
        let look = self.m.look_mode;
        self.m.load(&p);
        self.keymap_dirty = true; // v30: the overlay shows the new controls
        if look && self.play {
            self.m.set_look_mode(true, now); // a profile switch while playing keeps mouse look
        }
    }

    /// v27: asks the phone server for the touch engine the settings want, when it differs from what was asked this
    /// connection. The server answers with a "touch engine: ..." text (see app.rs).
    fn send_engine(&mut self) {
        let mut want = self.s.touch_engine.min(1);
        if want == 1 && self.link.demo() {
            want = 0;
            self.refuse_engine("The demo phone has no virtual touchscreen: touches stay as they are");
        }
        if self.engine_sent == Some(want) || (self.engine_sent.is_none() && want == 0) {
            return;
        }
        self.engine_sent = Some(want);
        log::info!(target: "pk32.engine", "touch engine: asking the phone for {}", if want == 1 { "the virtual touchscreen" } else { "injection" });
        // v29: the app hears the new state before the request leaves, so the phone's answer ("off (injection, as asked)")
        // can never be handled while the app still thinks the virtual touchscreen is on (a false "route changed
        // MID-SESSION" alarm in app.rs)
        self.sh.post(Out::EngineState(if want == 1 { "checking".into() } else { "off (injection)".into() }));
        self.link.tune(TUNE_ENGINE, i32::from(want));
    }

    fn refuse_engine(&mut self, why: &str) {
        if self.engine_refused.as_deref() != Some(why) {
            self.engine_refused = Some(why.to_string());
            log::info!(target: "pk32.engine", "touch engine: {why}");
            self.sh.post(Out::Toast(why.to_string(), "warn"));
            self.sh.post(Out::EngineState(format!("off ({why})")));
        }
    }

    /// The fast display (server v8 keeps the phone at its fast refresh rate). Sent on connect and when that setting
    /// changes, never with the other delivery options: a v24-era server took a second "1" while its boost ran as the
    /// refresh rate itself and set the phone to 1 Hz (v25 fixed the server too).
    fn send_display(&mut self) {
        self.link.tune(protocol::TUNE_DISPLAY, i32::from(self.s.fast_display));
    }

    /// v28: frame statistics (TUNE 8), the adaptive buffer (TUNE 9) and phone health (TUNE 10): each sent on connect
    /// and again when its value changes. Older servers ignore keys they do not know.
    fn send_v28_tunes(&mut self) {
        let want = [
            (contract::TUNE_FRAMES, if self.s.frame_stats { FRAMES_EVERY_MS } else { 0 }),
            (contract::TUNE_AUTO_BUFFER, auto_buffer_bound_us(self.s.auto_buffer, self.s.phone_buffer_ms)),
            (contract::TUNE_PHONE_STATS, PHONE_STATS_EVERY_MS),
        ];
        for (i, (key, value)) in want.into_iter().enumerate() {
            if self.tunes_sent[i] == Some(value) {
                continue;
            }
            let was_auto = key == contract::TUNE_AUTO_BUFFER && self.tunes_sent[i].is_some_and(|v| v > 0);
            self.tunes_sent[i] = Some(value);
            self.link.tune(key, value);
            if was_auto && value == 0 {
                self.link.pacer(self.s.phone_buffer_ms); // auto off: the fixed buffer again, as set
            }
        }
    }

    /// v28: the phone HUD: sent when it is shown / hidden / moved / resized, and with each new PC line while shown.
    /// Nothing is sent while it was never shown this connection (the server starts with it hidden).
    fn sync_hud(&mut self) {
        let new_text = self.sh.hud_text_new.load(Ordering::Acquire) && self.sh.hud_text_new.swap(false, Ordering::AcqRel);
        if new_text {
            let t = self.sh.hud_text.lock().unwrap_or_else(|e| e.into_inner());
            self.hud_text.clear();
            self.hud_text.push_str(&t);
        }
        if !self.connected {
            return;
        }
        let state = (self.s.phone_hud, self.s.hud_corner, self.s.hud_scale_pct);
        let changed = match self.hud_sent {
            None => self.s.phone_hud,
            Some(sent) => sent != state || (new_text && self.s.phone_hud),
        };
        if changed {
            self.hud_sent = Some(state);
            contract::hud(&self.link, state.0, state.1, state.2, &self.hud_text);
        }
    }

    /// v30: the game controls overlay: shown while mapping is on and the setting is on; built from the loaded profile
    /// and sent again when the profile, the phone screen, the connection or the look changes. Nothing is sent while it
    /// was never shown this connection (the server starts with it hidden).
    fn sync_keymap(&mut self) {
        if !self.connected {
            return;
        }
        let visible = self.s.keymap_overlay && self.play && self.m.enabled;
        let state = (visible, self.s.keymap_opacity, self.s.keymap_scale_pct);
        let changed = match self.keymap_sent {
            None => visible,
            Some(sent) => sent != state || (visible && self.keymap_dirty),
        };
        if !changed {
            return;
        }
        let (w, h) = match self.last_display {
            Some((w, h, _)) => (f64::from(w), f64::from(h)),
            None => (2400.0, 1080.0),
        };
        let items = if visible { crate::keymap_overlay::items(&self.m.profile, w, h) } else { Vec::new() };
        self.keymap_sent = Some(state);
        self.keymap_dirty = false;
        self.link.keymap(state.0, state.1, state.2, &items);
    }

    /// v30: the overlay key, unless the profile uses that key for itself.
    fn is_keymap_key(&self, name: &str) -> bool {
        let k = self.s.keymap_key.as_str();
        !k.is_empty() && name == k && !self.profile_uses(name)
    }

    /// v28: the HUD key, unless the profile uses that key for itself (like the black box key).
    fn is_hud_key(&self, name: &str) -> bool {
        let k = self.s.hud_key.as_str();
        !k.is_empty() && name == k && !self.profile_uses(name)
    }

    fn poll_link(&mut self) {
        while let Some(ev) = self.link.events().get_nowait() {
            match &ev {
                LinkEvent::Connected => {
                    self.bb().note(clock::now(), if self.link.demo() { "demo phone connected" } else { "phone connected" });
                    self.connected = true;
                    self.m.release_all();
                    self.link.pacer(self.s.phone_buffer_ms);
                    self.send_timing();
                    self.send_delivery();
                    self.send_display();
                    self.tunes_sent = [None; 3]; // v28: a new server knows nothing yet
                    self.send_v28_tunes();
                    self.hud_sent = None; // and shows no HUD until told (sync_hud)
                    self.keymap_sent = None; // v30: nor the controls overlay (sync_keymap)
                    self.keymap_dirty = true;
                    self.engine_sent = None; // a new server injects until asked otherwise
                    self.send_engine();
                    self.last_display = None;
                    self.cursor_on = false;
                    self.cursor_drawn = false;
                    self.mirror_cursor_on = false;
                    self.mirror_cursor_sent = None;
                    self.crosshair_sent = None;
                    self.style_sent = None;
                }
                // v27: the phone switched touch engine (or fell back): it lifted every finger, so the mapper lets go
                // too; a key still held presses again on its next change instead of staying "down" with no finger
                LinkEvent::Error(text) if text.starts_with("touch engine: ") => {
                    self.bb().note(clock::now(), "touch engine changed on the phone");
                    self.m.release_all();
                    if text.starts_with("touch engine: off (") && !text.starts_with("touch engine: off (injection") {
                        self.engine_sent = Some(0); // it fell back: do not ask again this connection
                    }
                }
                LinkEvent::Disconnected => {
                    self.bb().note(clock::now(), "phone disconnected");
                    self.connected = false;
                    self.engine_sent = None;
                    self.tunes_sent = [None; 3];
                    self.hud_sent = None;
                    self.keymap_sent = None;
                    self.last_display = None;
                    self.m.release_all();
                    self.cursor_on = false;
                    self.cursor_drawn = false;
                    self.mirror_cursor_on = false;
                    self.crosshair_sent = None;
                    self.style_sent = None;
                }
                LinkEvent::Display { width, height, rotation } => {
                    let shown = (*width, *height, *rotation);
                    if self.last_display.is_some_and(|d| d != shown) {
                        // The phone lifted every finger for the new orientation (Server.java, display watcher). A turn
                        // of 180 degrees keeps the size, so set_display alone would not notice: the mapper would go on
                        // moving fingers the phone no longer has (held keys dead until pressed again).
                        self.bb().note(clock::now(), "display turned: fingers lifted");
                        self.m.release_all();
                    }
                    if self.last_display != Some(shown) {
                        self.keymap_dirty = true; // v30: the D-pad radius depends on the screen's shape
                    }
                    self.last_display = Some(shown);
                    self.m.set_display(*width, *height);
                    self.clamp_cursor();
                    self.crosshair_sent = None;
                    self.style_sent = None;
                }
                _ => {}
            }
            self.sh.post(Out::Link(ev));
        }
    }

    // ---- cursor, grab, crosshair ------------------------------------------------------------------

    /// Mouse lock on, mouse look off and no mirror: the mouse moves PhoneKey's cursor drawn on the phone,
    /// and a left click taps there.
    fn cursor_mode(&self, geom: &Geometry) -> bool {
        self.allows() && self.lock && self.connected && self.m.enabled && !self.m.captured() && !geom.mirror
    }

    fn cursor_norm(&self) -> (f64, f64) {
        let (w, h) = (self.m.fingers.w, self.m.fingers.h);
        (self.cursor.0 / (w - 1.0), self.cursor.1 / (h - 1.0))
    }

    fn clamp_cursor(&mut self) {
        let (w, h) = (self.m.fingers.w, self.m.fingers.h);
        self.cursor.0 = self.cursor.0.clamp(0.0, w - 1.0);
        self.cursor.1 = self.cursor.1.clamp(0.0, h - 1.0);
        self.cursor_dirty = true;
    }

    fn sync_cursor_mode(&mut self, now: f64, geom: &Geometry) {
        let want = self.cursor_mode(geom);
        if want == self.cursor_on {
            return;
        }
        self.cursor_on = want;
        if want {
            let (w, h) = (self.m.fingers.w, self.m.fingers.h);
            self.cursor = (CURSOR_START.0 * (w - 1.0), CURSOR_START.1 * (h - 1.0)); // right of the joystick line
            self.cursor_dirty = true;
            self.send_cursor(now, true);
        } else {
            self.m.direct_up();
            self.cursor_drawn = false;
            if self.connected {
                self.link.cursor(false, 0.0, 0.0);
            }
        }
    }

    fn send_cursor(&mut self, now: f64, force: bool) {
        if self.cursor_on && !self.s.phone_cursor {
            // v32: "show the mouse cursor on the phone" is off: clicks still tap where the (hidden) cursor is
            if self.cursor_drawn {
                self.link.cursor(false, 0.0, 0.0);
                self.cursor_drawn = false;
            }
            self.cursor_dirty = false;
            return;
        }
        // the phone redraws its cursor at most ~120 times a second; newer positions win
        if self.cursor_on && (self.cursor_dirty || !self.cursor_drawn) && (force || now - self.cursor_sent >= 1.0 / 120.0) {
            let (nx, ny) = self.cursor_norm();
            self.link.cursor(true, nx, ny);
            self.cursor_drawn = true;
            self.cursor_dirty = false;
            self.cursor_sent = now;
        }
    }

    fn mirror_cursor_wanted(&self, geom: &Geometry) -> bool {
        self.s.phone_cursor && geom.mirror && self.allows() && self.connected && self.m.enabled && !self.m.captured()
    }

    /// With the mirror showing and mouse look off, the yellow cursor is also drawn on the phone where the PC
    /// cursor is over the mirror, so it can be seen on the phone too.
    fn sync_mirror_cursor(&mut self, now: f64, geom: &Geometry, want: bool) {
        if want && !self.mirror_cursor_on {
            if let Some(phone) = geom.phone {
                // it always starts at the same safe spot, right of the joystick line (CURSOR_START)
                let hwnd = self.sh.hwnd.load(Ordering::Acquire);
                let (cx, cy) = (
                    phone.x + (f64::from(phone.w) * CURSOR_START.0) as i32,
                    phone.y + (f64::from(phone.h) * CURSOR_START.1) as i32,
                );
                let (x, y) = client_to_screen(hwnd, cx, cy);
                // SAFETY: plain Win32 call
                unsafe { SetCursorPos(x, y) };
            }
        }
        self.mirror_cursor_on = want;
        let pos = if want { self.phone_point(geom) } else { None };
        match pos {
            Some((nx, ny)) => {
                let key = ((nx * 10000.0).round() as i64, (ny * 10000.0).round() as i64);
                if Some(key) != self.mirror_cursor_sent && now - self.mirror_cursor_time >= 1.0 / 120.0 {
                    self.mirror_cursor_sent = Some(key);
                    self.mirror_cursor_time = now;
                    self.link.cursor(true, nx, ny);
                }
            }
            None => {
                if self.mirror_cursor_sent.take().is_some() && self.connected {
                    self.link.cursor(false, 0.0, 0.0);
                }
            }
        }
    }

    fn sync_grab(&mut self, geom: &Geometry) {
        let want = if !self.allows() {
            Grab::Free
        } else if self.m.captured() || self.cursor_on {
            Grab::Pinned
        } else if self.lock && self.connected && geom.mirror {
            Grab::Phone
        } else if self.lock && self.connected {
            Grab::Confined
        } else {
            Grab::Free
        };
        if want != self.grab {
            self.grab = want;
            self.sh.post(Out::Grab(want));
        }
    }

    /// The crosshair in the middle of the phone screen (v32: any shape, see `protocol::style`) and the cursor's look.
    fn sync_crosshair(&mut self) {
        if !self.connected {
            return;
        }
        let style = (
            self.s.crosshair_shape,
            self.s.crosshair_thickness,
            self.s.crosshair_gap,
            self.s.crosshair_outline,
            self.s.cursor_shape,
            self.s.cursor_scale_pct,
            self.s.cursor_argb,
        );
        if Some(style) != self.style_sent {
            self.style_sent = Some(style);
            self.link.style(style.0, style.1, style.2, style.3, style.4, style.5, style.6);
            self.crosshair_sent = None; // the phone redraws the crosshair with the next C_CROSSHAIR
        }
        let mode = self.s.crosshair.as_str();
        let visible = self.play && self.m.enabled && (mode == "always" || (mode == "look" && self.m.captured()));
        let state = (visible, self.s.crosshair_size, self.s.crosshair_argb, (self.m.fingers.w, self.m.fingers.h));
        if Some(state) != self.crosshair_sent {
            self.crosshair_sent = Some(state);
            self.link.crosshair(visible, self.s.crosshair_size, self.s.crosshair_argb);
        }
    }

    // ---- status ----------------------------------------------------------------------------------

    fn publish(&mut self, now: f64) {
        // cheap fingerprint of what the UI shows; full status at most ~30 times a second
        let sig = {
            let mut h: u64 = 1469598103934665603;
            let mut mix = |v: u64| {
                h ^= v;
                h = h.wrapping_mul(1099511628211);
            };
            mix(u64::from(self.play));
            mix(u64::from(self.m.enabled));
            mix(u64::from(self.m.look_mode));
            mix(u64::from(self.m.captured()));
            mix(u64::from(self.lock));
            mix(u64::from(self.cursor_on));
            mix(self.grab as u64);
            mix(self.m.fingers.pos.len() as u64);
            mix(self.m.held.len() as u64);
            mix(u64::from(self.m.recording.is_some()));
            mix(u64::from(self.test.is_some()));
            mix(u64::from(self.capture));
            for (_, (x, y)) in self.m.fingers.pos.iter() {
                mix((*x as i64 / 4) as u64);
                mix((*y as i64 / 4) as u64);
            }
            h
        };
        if sig == self.status_sig && now - self.last_publish < 0.5 {
            return;
        }
        if now - self.last_publish < 1.0 / 30.0 && sig != self.status_sig {
            // changed, but too soon: the next pass picks it up (the 50 ms wait bounds the delay)
            return;
        }
        self.status_sig = sig;
        self.last_publish = now;
        let (w, h) = (self.m.fingers.w - 1.0, self.m.fingers.h - 1.0);
        let st = Status {
            play: self.play,
            enabled: self.m.enabled,
            look: self.m.look_mode,
            captured: self.m.captured(),
            free_hold: self.m.free_hold,
            lock: self.lock,
            cursor_on: self.cursor_on,
            grab: self.grab.as_str(),
            fingers: self
                .m
                .fingers
                .pos
                .iter()
                .map(|(pid, (x, y))| (x / w, y / h, self.m.fingers.owner.get(pid).cloned().unwrap_or_default()))
                .collect(),
            held: self.m.held.iter().cloned().collect(),
            recording: self.m.recording.is_some(),
            testing: self.test.is_some(),
            capturing: self.capture,
            reports: self.reports,
            native: self.sh.native.available(),
        };
        *self.sh.status.lock().unwrap_or_else(|e| e.into_inner()) = st;
        self.sh.status_rev.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tester's setup in short: camera, an aiming Fire on the left button, the WASD stick, Left Ctrl toggles mouse
    /// look, Left Alt frees the cursor.
    fn profile() -> Value {
        json!({
            "name": "test", "look_toggle_key": "left ctrl", "free_cursor_key": "left alt", "lock_key": "f6",
            "controls": [
                {"type": "look", "label": "Camera", "x": 0.55, "y": 0.62, "range": 1, "offscreen": false,
                 "sens_x": 0.27, "sens_y": 0.4, "style": "phonekey"},
                {"type": "tap", "label": "Fire", "key": "mouse left", "x": 0.8256, "y": 0.721, "mode": "hold",
                 "aim_drag": true},
                {"type": "joystick", "label": "Move", "x": 0.1759, "y": 0.7879, "radius": 0.1618,
                 "up": "w", "left": "a", "down": "s", "right": "d"}
            ]
        })
    }

    /// An engine on a demo link that never starts (touches only fill its buffer), connected and in play.
    fn engine() -> Engine {
        let sh = Arc::new(Shared::new(Arc::new(NativeMouse::new())));
        let link = Arc::new(DeviceLink::new(None, true));
        let mut e = Engine::new(sh, link, EngineSettings::default());
        e.m.load(&profile());
        e.connected = true;
        e
    }

    fn button(e: &mut Engine, down: bool) {
        let t = clock::now();
        e.event(&NativeEvent::Button { code: 1, down, t }, t, &Geometry::default());
    }

    fn fire(e: &Engine) -> usize {
        e.m.aim_taps[0]
    }

    #[test]
    fn fire_let_go_after_mouse_look_went_off_lifts_the_fire_finger() {
        let mut e = engine();
        let t = clock::now();
        e.m.set_look_mode(true, t);
        button(&mut e, true);
        assert!(e.m.tap(fire(&e)).pid().is_some(), "Fire is down");
        // Left Ctrl while Fire is held: mouse look goes off and the phone cursor takes the mouse
        e.m.key("left ctrl", true, t);
        e.m.key("left ctrl", false, t);
        e.sync_cursor_mode(t, &Geometry::default());
        assert!(e.cursor_on, "cursor mode is on");
        button(&mut e, false);
        assert!(e.m.tap(fire(&e)).pid().is_none(), "the fire finger lifted with the button (v24: it stayed down)");
        assert!(!e.m.pressed.contains(keys::MOUSE_LEFT));
        assert!(e.m.direct_pid.is_none(), "and no cursor finger was made");
        // mouse look back on: the next click fires at once (v24 swallowed it)
        e.m.key("left ctrl", true, t);
        e.sync_cursor_mode(t, &Geometry::default());
        button(&mut e, true);
        assert!(e.m.tap(fire(&e)).pid().is_some(), "the next click fires");
        button(&mut e, false);
        assert!(e.m.tap(fire(&e)).pid().is_none());
    }

    #[test]
    fn fire_let_go_while_the_free_cursor_key_is_held_lifts_the_fire_finger() {
        let mut e = engine();
        let t = clock::now();
        e.m.set_look_mode(true, t);
        button(&mut e, true);
        e.m.key("left alt", true, t); // free cursor held
        e.sync_cursor_mode(t, &Geometry::default());
        button(&mut e, false);
        e.m.key("left alt", false, t);
        assert!(e.m.tap(fire(&e)).pid().is_none(), "Fire is up");
        assert!(e.m.active_aim().is_none(), "so the mouse turns the camera again, not a stuck fire finger");
    }

    #[test]
    fn a_cursor_click_still_taps_and_lets_go() {
        let mut e = engine();
        let t = clock::now();
        e.sync_cursor_mode(t, &Geometry::default());
        assert!(e.cursor_on);
        button(&mut e, true);
        assert!(e.m.direct_pid.is_some(), "a click is a finger at the cursor");
        button(&mut e, false);
        assert!(e.m.direct_pid.is_none(), "and lifts with the button");
        assert!(e.m.tap(fire(&e)).pid().is_none(), "Fire was never touched");
    }

    #[test]
    fn the_phone_cursor_appears_right_of_the_joystick_line() {
        let mut e = engine();
        e.sync_cursor_mode(clock::now(), &Geometry::default());
        let (nx, ny) = e.cursor_norm();
        assert!(nx >= pk_mapper::JOYSTICK_TERRITORY_X + 0.1, "x {nx} is clear of the game's stick (v24: 0.500)");
        assert!((ny - CURSOR_START.1).abs() < 0.01);
        // a click without moving lands there, not on the stick
        button(&mut e, true);
        let pid = e.m.direct_pid.expect("a cursor finger");
        let (x, _) = e.m.fingers.pos[pid];
        assert!(x / (e.m.fingers.w - 1.0) >= pk_mapper::JOYSTICK_TERRITORY_X + 0.1);
    }

    #[test]
    fn a_half_turn_of_the_phone_lets_go_of_every_finger() {
        let mut e = engine();
        let t = clock::now();
        e.link.events().put(LinkEvent::Display { width: 2400, height: 1080, rotation: 1 });
        e.poll_link();
        e.m.key("w", true, t);
        let stick = e.m.joysticks[0];
        assert!(e.m.joystick(stick).pid.is_some(), "walking");
        // turned 180 degrees: the same size, the phone lifted every finger
        e.link.events().put(LinkEvent::Display { width: 2400, height: 1080, rotation: 3 });
        e.poll_link();
        assert!(e.m.joystick(stick).pid.is_none(), "the stick finger is gone here too");
        assert!(e.m.fingers.pos.is_empty());
        // pressing W again walks again
        e.m.key("w", true, t);
        assert!(e.m.joystick(stick).pid.is_some());
    }

    #[test]
    fn the_same_display_again_keeps_the_fingers() {
        let mut e = engine();
        let t = clock::now();
        e.link.events().put(LinkEvent::Display { width: 2400, height: 1080, rotation: 3 });
        e.poll_link();
        e.m.key("w", true, t);
        e.link.events().put(LinkEvent::Display { width: 2400, height: 1080, rotation: 3 });
        e.poll_link();
        assert!(e.m.joystick(e.m.joysticks[0]).pid.is_some(), "nothing changed: still walking");
    }

    // ---- v27: the touch engine --------------------------------------------------------------------------------

    #[test]
    fn the_virtual_touchscreen_turns_off_screen_camera_travel_off_but_not_in_the_file() {
        let mut p = profile();
        p["controls"][0]["offscreen"] = json!(true);
        let mut copy = p.clone();
        no_offscreen(&mut copy);
        assert_eq!(copy["controls"][0]["offscreen"], json!(false));
        assert_eq!(p["controls"][0]["offscreen"], json!(true), "the original is untouched");
        assert_eq!(copy["controls"][1], p["controls"][1], "other controls unchanged");

        let mut e = engine();
        e.apply(Cmd::Profile(p.clone()));
        assert_eq!(e.m.look_data().unwrap()["offscreen"], json!(true), "injection: the profile as it is");
        let mut s = EngineSettings::default();
        s.touch_engine = 1;
        e.apply(Cmd::Settings(s.clone()));
        assert_eq!(e.m.look_data().unwrap()["offscreen"], json!(false), "virtual touchscreen: no off-screen travel");
        e.apply(Cmd::Settings(EngineSettings::default()));
        assert_eq!(e.m.look_data().unwrap()["offscreen"], json!(true), "back to injection: as before");
    }

    #[test]
    fn the_demo_and_the_os_link_style_keep_injection() {
        let mut e = engine();
        e.apply(Cmd::Profile(profile()));
        let mut s = EngineSettings::default();
        s.touch_engine = 1;
        e.apply(Cmd::Settings(s.clone()));
        assert_eq!(e.engine_sent, None);
        assert!(e.engine_refused.as_deref().is_some_and(|w| w.contains("demo")));
    }

    // ---- v28 ------------------------------------------------------------------------------------------------------

    /// An engine on a started demo link (the in-process mock phone), connected through `poll_link`.
    fn demo_engine(s: EngineSettings) -> Engine {
        let sh = Arc::new(Shared::new(Arc::new(NativeMouse::new())));
        let link = Arc::new(DeviceLink::new(None, true));
        link.start();
        let mut e = Engine::new(sh, link, s);
        e.m.load(&profile());
        for _ in 0..200 {
            e.poll_link();
            if e.connected {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(e.connected, "the demo phone connects");
        e.link.flush();
        e
    }

    fn mock_state(e: &Engine, ok: impl Fn(&pk_link::MockState) -> bool) -> pk_link::MockState {
        let mock = e.link.mock().expect("demo mock");
        for _ in 0..200 {
            let st = mock.snapshot();
            if ok(&st) {
                return st;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        mock.snapshot()
    }

    #[test]
    fn connecting_asks_for_frames_and_phone_health_and_keeps_the_fixed_buffer_and_no_hud() {
        let e = demo_engine(EngineSettings::default());
        let st = mock_state(&e, |s| s.tune.contains_key(&contract::TUNE_PHONE_STATS));
        assert_eq!(st.tune.get(&contract::TUNE_FRAMES), Some(&FRAMES_EVERY_MS));
        assert_eq!(st.tune.get(&contract::TUNE_PHONE_STATS), Some(&PHONE_STATS_EVERY_MS));
        assert_eq!(st.tune.get(&contract::TUNE_AUTO_BUFFER), Some(&0), "auto buffer off: the old fixed buffer");
        assert_eq!(st.hud_messages, 0, "the HUD is off by default: nothing sent");
        assert_eq!(st.pacer_base_us, Some(2000));
        e.link.stop();
    }

    #[test]
    fn hud_and_auto_buffer_settings_reach_the_phone() {
        let mut e = demo_engine(EngineSettings::default());
        let mut s = EngineSettings::default();
        s.phone_hud = true;
        s.hud_corner = 1;
        s.hud_scale_pct = 150;
        s.auto_buffer = true;
        s.phone_buffer_ms = 3.0;
        s.frame_stats = false;
        e.apply(Cmd::Settings(s.clone()));
        e.sh.set_hud_text("USB 1.3 ms");
        e.sync_hud();
        e.link.flush();
        let st = mock_state(&e, |st| st.hud.as_ref().is_some_and(|h| h.3 == "USB 1.3 ms"));
        assert_eq!(st.hud, Some((1, 1, 150, "USB 1.3 ms".to_string())));
        assert_eq!(st.tune.get(&contract::TUNE_AUTO_BUFFER), Some(&3000));
        assert_eq!(st.tune.get(&contract::TUNE_FRAMES), Some(&0));
        // nothing changed: nothing more is sent
        let n = st.hud_messages;
        e.sync_hud();
        e.link.flush();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(e.link.mock().unwrap().snapshot().hud_messages, n);
        // auto off again: TUNE 9 = 0 and the fixed buffer is set again
        s.auto_buffer = false;
        s.phone_hud = false;
        e.apply(Cmd::Settings(s));
        e.sync_hud();
        e.link.flush();
        let st = mock_state(&e, |st| st.tune.get(&contract::TUNE_AUTO_BUFFER) == Some(&0) && st.hud.as_ref().is_some_and(|h| h.0 == 0));
        assert_eq!(st.tune.get(&contract::TUNE_AUTO_BUFFER), Some(&0));
        assert_eq!(st.pacer_base_us, Some(3000));
        assert_eq!(st.hud.map(|h| h.0), Some(0), "hidden");
        e.link.stop();
    }

    #[test]
    fn the_hud_key_follows_the_setting_and_a_profile_that_uses_it_keeps_it() {
        let mut e = engine();
        let t = clock::now();
        let f3 = NativeEvent::Key { vk: 0x72, flags: 0x3D, down: true, t };
        e.event(&f3, t, &Geometry::default());
        e.event(&f3, t, &Geometry::default()); // a held key repeats: one toggle
        let hud = |e: &Engine| e.sh.take_out().into_iter().filter(|o| matches!(o, Out::Hotkey(k) if k == "hud")).count();
        assert_eq!(hud(&e), 1);
        // another HUD key: F3 is an ordinary key again
        let mut s = EngineSettings::default();
        s.hud_key = "f4".into();
        e.apply(Cmd::Settings(s));
        let up = NativeEvent::Key { vk: 0x72, flags: 0x3D, down: false, t };
        e.event(&up, t, &Geometry::default());
        e.event(&f3, t, &Geometry::default());
        assert_eq!(hud(&e), 0);
        assert!(e.m.pressed.contains("f3") || e.m.held.is_empty(), "F3 went to the mapper");
        // capture accepts the HUD key (the tester picks it again for hud_key by pressing it)
        e.capture = true;
        let f4 = NativeEvent::Key { vk: 0x73, flags: 0x3E, down: true, t };
        e.capture_events(&[f4], &Geometry::default());
        assert!(e.sh.take_out().iter().any(|o| matches!(o, Out::Captured(Some(n)) if n == "f4")));
        assert_eq!(auto_buffer_bound_us(true, 1.0), 2000, "at least 2 ms");
        assert_eq!(auto_buffer_bound_us(true, 3.5), 3500);
        assert_eq!(auto_buffer_bound_us(false, 3.5), 0);
    }

    #[test]
    fn the_pc_stage_is_measured_without_allocating_and_handed_over_whole() {
        let mut e = engine();
        e.last_motion_t = 10.0;
        e.record_pc(10.001, 1, 10.0013);
        e.record_pc(10.003, 2, 10.0032);
        let mut spare = PcSamples::with_capacity(PC_SAMPLES_CAP);
        e.sh.take_pc(&mut spare);
        assert_eq!(spare.ms.len(), 2);
        assert!((spare.ms[0] - 0.3).abs() < 0.01 && (spare.ms[1] - 0.2).abs() < 0.01, "{:?}", spare.ms);
        assert_eq!(spare.reports, 3);
        assert!((spare.span_s - 0.003).abs() < 1e-9);
        e.sh.take_pc(&mut spare);
        assert!(spare.ms.is_empty() && spare.ms.capacity() >= PC_SAMPLES_CAP, "the engine got an empty buffer with room");
    }

    #[test]
    fn with_injection_nothing_new_is_sent_to_the_server() {
        let mut e = engine();
        e.engine_sent = None;
        e.send_engine();
        assert_eq!(e.engine_sent, None, "injection is the server's default: no TUNE 6 on connect");
        assert!(e.engine_refused.is_none());
    }

    #[test]
    fn switching_back_to_injection_posts_the_state_before_asking_the_phone() {
        let mut e = engine();
        e.engine_sent = Some(1); // the virtual touchscreen was on
        e.send_engine(); // the settings want injection (default)
        assert_eq!(e.engine_sent, Some(0));
        let states: Vec<String> =
            e.sh.take_out().into_iter().filter_map(|o| if let Out::EngineState(s) = o { Some(s) } else { None }).collect();
        assert_eq!(states, ["off (injection)"], "the app knows before the phone's answer can come");
    }

    #[test]
    fn camera_options_apply_from_the_start_and_on_change() {
        let sh = Arc::new(Shared::new(Arc::new(NativeMouse::new())));
        let link = Arc::new(DeviceLink::new(None, true));
        let mut s = EngineSettings::default();
        assert!(!s.smooth_mouse && !s.wide_relands, "both opt-in");
        s.smooth_mouse = true;
        s.wide_relands = true;
        let mut e = Engine::new(sh, link, s);
        assert!(e.m.smooth_mouse, "v28 left this off until the next settings change");
        assert!(e.m.wide_relands);
        e.apply(Cmd::Settings(EngineSettings::default()));
        assert!(!e.m.smooth_mouse && !e.m.wide_relands, "off again: the stream as before");
        e.m.load(&profile());
        let mut on = EngineSettings::default();
        on.wide_relands = true;
        e.apply(Cmd::Settings(on));
        assert!(e.m.wide_relands && !e.m.smooth_mouse);
        e.m.load(&profile());
        assert!(e.m.wide_relands, "a profile load keeps it");
    }
}
