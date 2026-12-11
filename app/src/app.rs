//! The window thread's controller: settings, profiles, the mirror, health, auto profile, and the bridge between
//! the UI page and the engine thread. Nothing here is on the input path (see `engine.rs`).

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::SystemTime;

use pk_base::{clock, keys, paths, profiles, protocol};
use pk_link::{DeviceLink, LinkEvent, State};
use pk_win::mirror::{Mirror, MirrorOptions, MirrorState};
use serde_json::{Map, Value, json};

use crate::engine::{CURSOR_START, Cmd, EngineSettings, Geometry, Grab, Out, PcSamples, RectI, Shared};
use crate::health::{Context, Health};
use crate::host::{self, Host, HostEvent};
use crate::settings::Settings;
use crate::xray::{self, PcWindow, Xray};
use crate::session;
use crate::store::Store;
use crate::web::{self, SharedDynamic, Web};

pub const VERSION: &str = "32.0";
pub const VERSION_TEXT: &str = "v32";

/// The profiles a fresh install starts with (written to profiles\ when it is empty).
const STARTER_PROFILES: [(&str, &str); 2] = [
    ("shooter", include_str!("../../profiles/shooter.json")),
    ("basic", include_str!("../../profiles/basic.json")),
];

/// Mouse look used this long with one profile while a game is in front: auto profile remembers the pair.
pub const LEARN_LOOK_SECONDS: f64 = 20.0;
/// Changed settings are written this long after the last change (a dragged slider changes one many times a second).
pub const SETTINGS_SAVE_DELAY: f64 = 0.5;
/// A mirror that died is started again after 3 s, then 10 s, then 30 s while it keeps dying within a minute.
pub const MIRROR_RETRY: [f64; 3] = [3.0, 10.0, 30.0];


#[derive(Default)]
struct Backoff {
    retry: f64,
    started: f64,
    fails: usize,
}

impl Backoff {
    fn on_start(&mut self, now: f64) {
        self.fails = if self.started != 0.0 && now - self.started < 60.0 { self.fails + 1 } else { 0 };
        self.started = now;
        self.retry = now + MIRROR_RETRY[self.fails.min(MIRROR_RETRY.len() - 1)];
    }
}

pub struct Options {
    pub demo: bool,
    /// start with the mouse lock off (tests: never clip the cursor of whoever uses the PC)
    pub unlocked: bool,
    pub profile: Option<String>,
}

pub struct App {
    /// v32: the last mouse-rate reading taken from the engine, and a reading above the remembered maximum waiting for
    /// a second one to confirm it (one odd window never raises the maximum)
    mouse_hz: Option<(f64, f64)>,
    mouse_hz_candidate: Option<f64>,
    pub host: Host,
    pub web: Option<Web>,
    dynamic: SharedDynamic,
    pub settings: Settings,
    store: Store,
    link: Arc<DeviceLink>,
    sh: Arc<Shared>,
    engine: Option<JoinHandle<()>>,
    mirror: Mirror,
    backoff: Backoff,
    mirror_stacked: Option<isize>,
    health: Health,
    pub running: bool,

    profile_id: String,
    profile: Value,
    dirty: bool,
    save_due: f64,
    profile_mtime: Option<SystemTime>,
    next_file_check: f64,

    play: bool,
    block: bool,
    /// a popover, dialog or the palette covers the phone picture: the mirror window hides under it
    overlay: bool,
    full_view: bool,
    ready: bool,
    focused: bool,
    phone_css: Option<[f64; 4]>,
    dpr: f64,
    grab: Grab,
    clip_time: f64,
    yellow: Option<isize>,

    fg_pkg: Option<String>,
    learn_key: Option<(String, String)>,
    learn_secs: f64,
    learn_last: f64,

    next_push: f64,
    last_state: String,
    next_health_push: f64,
    last_health: String,
    shot_n: u64,
    /// v27: the touch engine as the phone last reported it ("on (...)", "off (...)", "checking"; "" not known)
    engine_state: String,
    /// a screenshot the user asked for (F5, the button) is due: only that one is written to last_screenshot.png
    shot_wanted_until: f64,
    /// when the changed settings are written (0: not due)
    settings_save_due: f64,
    last_link_state: Option<State>,

    // v28: the X-ray (twice a second), the phone HUD's PC line, session reports
    xray: Xray,
    pc_win: PcWindow,
    pc_spare: PcSamples,
    next_xray: f64,
    last_xray: String,
    next_xray_log: f64,
    hud_line: String,
    sessions: session::Recorder,
    recent_sessions: Option<Vec<Value>>,
}

/// Where the PC cursor goes over the phone picture when mouse look lets it go: the same safe spot as the phone
/// cursor (engine::CURSOR_START), right of the game's joystick line, not the middle (a click there could grab the
/// stick).
fn cursor_start(p: RectI) -> (i32, i32) {
    (p.x + (f64::from(p.w) * CURSOR_START.0) as i32, p.y + (f64::from(p.h) * CURSOR_START.1) as i32)
}

fn pretty_pkg(pkg: &str) -> String {
    match pkg {
        "com.example.shooter" => "the test game".into(),
        "com.example.shooter.game" => "The game".into(),
        "com.pubg.imobile" => "BGMI".into(),
        "com.activision.callofduty.shooter" => "Call of Duty".into(),
        "com.roblox.client" => "Roblox".into(),
        "com.mojang.minecraftpe" => "Minecraft".into(),
        _ => pkg.to_string(),
    }
}

/// v32: `argb` with its alpha set from an opacity in percent (10..=100).
fn with_opacity(argb: u32, opacity_pct: f64) -> u32 {
    let a = (opacity_pct.clamp(10.0, 100.0) / 100.0 * 255.0).round() as u32;
    (a << 24) | (argb & 0x00FF_FFFF)
}

fn argb_of(color: &str) -> u32 {
    let digits: String = color.trim_start_matches('#').chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
    u32::from_str_radix(&digits, 16).map(|v| 0xFF00_0000 | v).unwrap_or(0xFF07_FF18)
}

impl App {
    pub fn new(host: Host, settings: Settings, link: Arc<DeviceLink>, sh: Arc<Shared>, web: Web, dynamic: SharedDynamic, profiles_dir: Option<PathBuf>) -> App {
        let store = Store::new(profiles_dir.unwrap_or_else(paths::profile_dir));
        App {
            mouse_hz: None,
            mouse_hz_candidate: None,
            host,
            web: Some(web),
            dynamic,
            settings,
            store,
            link,
            sh,
            engine: None,
            mirror: Mirror::new(paths::root()),
            backoff: Backoff::default(),
            mirror_stacked: None,
            health: Health::default(),
            running: true,
            profile_id: String::new(),
            profile: json!({"controls": []}),
            dirty: false,
            save_due: 0.0,
            profile_mtime: None,
            next_file_check: 0.0,
            play: true,
            block: false,
            overlay: false,
            full_view: false,
            ready: false,
            focused: true,
            phone_css: None,
            dpr: 1.0,
            grab: Grab::Free,
            clip_time: 0.0,
            yellow: None,
            fg_pkg: None,
            learn_key: None,
            learn_secs: 0.0,
            learn_last: 0.0,
            next_push: 0.0,
            last_state: String::new(),
            next_health_push: 0.0,
            last_health: String::new(),
            shot_n: 0,
            engine_state: String::new(),
            shot_wanted_until: 0.0,
            settings_save_due: 0.0,
            last_link_state: None,
            xray: Xray::default(),
            pc_win: PcWindow::default(),
            pc_spare: PcSamples::with_capacity(4096),
            next_xray: 0.0,
            last_xray: String::new(),
            next_xray_log: 0.0,
            hud_line: String::new(),
            sessions: session::Recorder::default(),
            recent_sessions: None,
        }
    }

    pub fn engine_settings(&self) -> EngineSettings {
        let s = &self.settings;
        let frame = s.str("touch_timing", "frame") != "classic";
        let timing_mode = if !frame {
            protocol::TIMING_CLASSIC
        } else if s.bool("key_smoothing", true) {
            protocol::TIMING_FRAME_SMOOTH
        } else {
            protocol::TIMING_FRAME
        };
        EngineSettings {
            cursor_speed: s.f64("cursor_speed", 1.4),
            phone_cursor: s.bool("phone_cursor", true),
            crosshair: s.str("crosshair", "look"),
            crosshair_size: s.f64("crosshair_size", 14.0) as i32,
            crosshair_argb: with_opacity(argb_of(&s.str("crosshair_color", "#07ff18")), s.f64("crosshair_opacity", 100.0)),
            crosshair_shape: protocol::crosshair_shape_byte(&s.str("crosshair_style", "dot")),
            crosshair_thickness: s.f64("crosshair_thickness", 2.0).round() as i32,
            crosshair_gap: s.f64("crosshair_gap", 4.0).round() as i32,
            crosshair_outline: s.bool("crosshair_outline", true),
            cursor_shape: protocol::cursor_shape_byte(&s.str("cursor_style", "arrow")),
            cursor_scale_pct: s.f64("cursor_scale", 100.0).round() as i32,
            cursor_argb: argb_of(&s.str("cursor_color", "#ffd21f")),
            phone_buffer_ms: s.f64("phone_buffer_ms", 2.0),
            timing_mode,
            backdate_ms: s.f64("touch_backdate_ms", 5.0),
            min_gap_ms: s.f64("touch_min_gap_ms", 2.0),
            look_rate_hz: s.f64("look_rate_hz", 500.0),
            recenter_ms: s.f64("look_recenter_ms", 90.0),
            record_camera: s.bool("record_camera", false),
            instant_delivery: s.bool("instant_delivery", true),
            fast_display: s.bool("fast_display", true),
            even_turns: s.bool("even_turns", false),
            blackbox_key: s.str("blackbox_key", "f10").trim().to_lowercase(),
            auto_blackbox: s.bool("auto_blackbox", true),
            touch_engine: u8::from(s.str("touch_engine", "inject") == "virtual"),
            phone_hud: s.bool("phone_hud", false),
            hud_corner: crate::settings::hud_corner_byte(&s.str("hud_corner", "top-center")),
            hud_scale_pct: (s.f64("hud_scale", 1.0).clamp(0.5, 2.0) * 100.0).round() as u8,
            hud_key: s.str("hud_key", "f3").trim().to_lowercase(),
            keymap_overlay: s.bool("keymap_overlay", true),
            keymap_opacity: s.f64("keymap_opacity", 60.0).clamp(0.0, 100.0).round() as u8,
            keymap_scale_pct: (s.f64("keymap_scale", 1.0).clamp(0.5, 2.5) * 100.0).round() as u16,
            keymap_key: s.str("keymap_key", "f4").trim().to_lowercase(),
            frame_stats: s.bool("frame_stats", true),
            auto_buffer: s.bool("auto_buffer", false),
            smooth_mouse: s.bool("smooth_mouse", false),
            wide_relands: s.bool("wide_relands", false),
            steady_sens: s.bool("steady_sens", true),
            // for the black box file: everything but the window place and the learned game list
            settings_json: Value::Object(
                s.map.iter().filter(|(k, _)| !["window", "package_profiles"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
            ),
        }
    }

    pub fn set_engine(&mut self, h: JoinHandle<()>) {
        self.engine = Some(h);
    }

    pub fn startup(&mut self, opts: &Options) {
        self.yellow = host::make_yellow_cursor(self.host.scale());
        let want = opts.profile.clone().or_else(|| self.settings.get("last_profile").and_then(Value::as_str).map(str::to_string));
        let mut list = self.store.list();
        if list.is_empty() {
            // a fresh install: the starter profiles carried in the exe (profiles\ of the source tree)
            for (id, text) in STARTER_PROFILES {
                match serde_json::from_str::<Value>(text) {
                    Ok(p) => match self.store.save(id, &p) {
                        Ok(()) => log::info!(target: "pk32.app", "no profiles yet: wrote the starter profile '{id}'"),
                        Err(e) => log::warn!(target: "pk32.app", "cannot write the starter profile '{id}': {e}"),
                    },
                    Err(e) => log::error!(target: "pk32.app", "starter profile '{id}' does not parse: {e}"),
                }
            }
            list = self.store.list();
            if list.is_empty() {
                if let Ok(id) = self.store.create("My game") {
                    log::info!(target: "pk32.app", "no profiles yet: made '{id}'");
                }
                list = self.store.list();
            }
        }
        let id = want
            .filter(|w| list.iter().any(|p| &p.id == w))
            .or_else(|| list.first().map(|p| p.id.clone()))
            .unwrap_or_default();
        self.open_profile(&id, false);
        // the last screenshot (F5, or the one taken on connect) so the editor has the game to place controls on
        let cached = std::fs::read(shot_cache_path()).or_else(|_| std::fs::read(paths::root().join("last_screenshot.png")));
        if let Ok(png) = cached {
            if png.starts_with(b"\x89PNG") {
                if let Ok(mut d) = self.dynamic.lock() {
                    d.screenshot = Some(Arc::new(png));
                }
                self.shot_n = 1;
            }
        }
        self.health.start();
        if let Some(other) = host::other_phonekey_window() {
            log::warn!(target: "pk32.app", "{other} is still running");
            self.toast(&format!("{other} is still open: close it, or both drive the phone at once"), "bad");
        }
        self.link.start();
        self.update_geometry();
        if opts.unlocked {
            self.sh.send(Cmd::Lock(Some(false)));
        }
        let _ = opts.demo;
    }

    pub fn shutdown(&mut self) {
        self.host.clip(None);
        host::set_cursor_hidden(false);
        self.sh.running.store(false, Ordering::Release);
        self.sh.wake();
        if let Some(t) = self.engine.take() {
            let _ = t.join();
        }
        self.mirror.stop();
        if let Some(s) = self.sessions.finish() {
            self.session_ended(s);
        }
        if self.dirty {
            self.save_profile();
        }
        if let Some((x, y, w, h)) = self.host.placement() {
            self.settings.set("window", json!({"x": x, "y": y, "w": w, "h": h, "max": self.host.is_maximized() && !self.full_view}));
        }
        self.settings.save();
        self.health.stop();
        self.link.stop();
        self.web = None; // the WebView goes before the window
    }

    // ---- the loop ----------------------------------------------------------------------------------

    /// One pass after the window's messages: returns how long the loop may sleep (ms).
    pub fn tick(&mut self) -> u32 {
        for e in host::take_events() {
            self.host_event(e);
        }
        let inbox = self.web.as_ref().map(Web::take_inbox).unwrap_or_default();
        for msg in inbox {
            match serde_json::from_str::<Value>(&msg) {
                Ok(v) => self.ipc(&v),
                Err(e) => log::warn!(target: "pk32.app", "bad message from the page: {e}"),
            }
        }
        for o in self.sh.take_out() {
            self.engine_out(o);
        }
        let now = clock::now();
        self.sync_mirror(now);
        self.reclip(now);
        let ctx = Context {
            playing: self.play,
            mirror_on: self.settings.bool("mirror", true) && self.mirror.state() == MirrorState::On,
            mirror_fps: self.mirror.fps(),
            mirror_decoder: self.mirror.decoder(),
            mirror_quality: &self.settings.str("mirror_size", "720p"),
            no_buffer: self.settings.f64("phone_buffer_ms", 2.0) <= 0.0 && !self.settings.bool("auto_buffer", false),
        };
        for text in self.health.tick(now, &self.link, &ctx) {
            self.toast(&text, "warn");
        }
        self.xray_tick(now);
        if self.dirty && self.save_due != 0.0 && now >= self.save_due {
            self.save_profile();
        }
        if now >= self.next_file_check {
            self.next_file_check = now + 1.0;
            self.reload_if_changed();
        }
        self.learn_profile(now);
        self.track_mouse_rate();
        self.push_state(now);
        if self.settings.dirty {
            // a slider being dragged changes a setting many times a second: write the file once it rests
            if self.settings_save_due == 0.0 {
                self.settings_save_due = now + SETTINGS_SAVE_DELAY;
            } else if now >= self.settings_save_due {
                self.settings.save();
                self.settings_save_due = 0.0;
            }
        }
        let link_state = self.link.state();
        if Some(link_state) != self.last_link_state {
            self.last_link_state = Some(link_state);
            self.next_push = 0.0;
        }
        if self.grab == Grab::Pinned { 100 } else { 33 }
    }

    fn host_event(&mut self, e: HostEvent) {
        match e {
            HostEvent::Close => self.running = false,
            HostEvent::Focus(active) => {
                self.focused = active;
                self.sh.focused.store(active, Ordering::Release);
                self.sh.wake();
                if active {
                    if let Some(w) = &self.web {
                        w.focus();
                    }
                } else {
                    self.apply_grab(Grab::Free);
                }
            }
            HostEvent::Resized | HostEvent::Dpi => {
                self.update_geometry();
                self.clip_time = 0.0;
            }
            HostEvent::Moved => self.clip_time = 0.0,
            HostEvent::Engine => {}
        }
    }

    // ---- page -> app ------------------------------------------------------------------------------

    fn ipc(&mut self, v: &Value) {
        let op = v.get("op").and_then(Value::as_str).unwrap_or("");
        let b = |k: &str| v.get(k).and_then(Value::as_bool);
        match op {
            "ready" => {
                self.ready = true;
                self.send_init();
            }
            "geometry" => {
                self.dpr = v.get("dpr").and_then(Value::as_f64).unwrap_or(1.0);
                self.phone_css = v.get("phone").and_then(Value::as_array).and_then(|a| {
                    let f: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                    (f.len() == 4).then(|| [f[0], f[1], f[2], f[3]])
                });
                self.update_geometry();
            }
            "set" => {
                let key = v.get("key").and_then(Value::as_str).unwrap_or("");
                let value = v.get("value").cloned().unwrap_or(Value::Null);
                self.set_setting(key, value);
            }
            "mode" => self.set_play(b("play").unwrap_or(true)),
            "block" => {
                let on = b("on").unwrap_or(false);
                if on != self.block {
                    self.block = on;
                    self.sh.send(Cmd::Block(on));
                }
                let overlay = b("overlay").unwrap_or(on);
                if overlay != self.overlay {
                    self.overlay = overlay;
                    self.update_geometry();
                }
            }
            "look" => self.sh.send(Cmd::Look(b("on"))),
            "lock" => self.sh.send(Cmd::Lock(b("on"))),
            "enabled" => self.sh.send(Cmd::Enabled(b("on"))),
            "capture" => self.sh.send(Cmd::Capture(b("on").unwrap_or(false))),
            "record" => self.sh.send(Cmd::Record(b("on"))),
            "testMacro" => {
                if let (Some(p), Some(i)) = (v.get("profile"), v.get("index").and_then(Value::as_u64)) {
                    self.sh.send(Cmd::TestMacro(profiles::normalize(p), i as usize));
                }
            }
            "stopTest" => self.sh.send(Cmd::StopTest),
            "blackbox" => self.sh.send(Cmd::SaveBlackBox),
            // v26: the black box viewer
            "bb.list" => {
                let files: Vec<Value> = crate::analyze::list_files(paths::root())
                    .into_iter()
                    .map(|(name, size, auto)| json!({"name": name, "size": size, "auto": auto}))
                    .collect();
                if let Some(w) = &self.web {
                    w.send(&json!({"t": "bbList", "files": files}));
                }
            }
            "bb.open" => {
                let name = v.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let reply = match crate::analyze::resolve(paths::root(), &name) {
                    None => json!({"t": "bbAnalysis", "name": name, "error": "not a black box file name"}),
                    Some(path) => match std::fs::read_to_string(&path) {
                        Err(e) => json!({"t": "bbAnalysis", "name": name, "error": format!("cannot read it: {e}")}),
                        Ok(text) => match crate::analyze::analyze_text(&text) {
                            Ok(a) => json!({"t": "bbAnalysis", "name": name, "data": a.json}),
                            Err(e) => json!({"t": "bbAnalysis", "name": name, "error": e}),
                        },
                    },
                };
                if let Some(w) = &self.web {
                    w.send(&reply);
                }
            }
            "bb.folder" => {
                let dir = paths::root().join("blackbox");
                let _ = std::fs::create_dir_all(&dir);
                web::open_in_shell(&dir.to_string_lossy());
            }
            "screenshot" => {
                self.shot_wanted_until = clock::now() + 15.0;
                if !self.link.request_screenshot() {
                    self.toast("A screenshot needs a connected phone", "warn");
                }
            }
            "fullView" => self.set_full_view(b("on").unwrap_or(!self.full_view)),
            "mirrorRestart" => self.restart_mirror(),
            "stopOtherAdb" => {
                self.link.stop_other_adb();
                self.toast("Stopped the other adb; reconnecting", "info");
            }
            "performancePlan" => match self.health.use_performance_plan() {
                Ok(name) => self.toast(&format!("Power plan: {name}"), "good"),
                Err(e) => self.toast(&e, "warn"),
            },
            "openLog" => web::open_in_shell(&paths::root().join("phonekey-v32.log").to_string_lossy()),
            // v28: the session reports' folder
            "restoreDefault" => self.restore_default(),
            "saveDefault" => self.save_default(),
            "openSessions" => {
                let dir = paths::root().join("sessions");
                let _ = std::fs::create_dir_all(&dir);
                web::open_in_shell(&dir.to_string_lossy());
            }
            "openFolder" => web::open_in_shell(&self.store.dir.to_string_lossy()),
            "openUrl" => {
                if let Some(u) = v.get("url").and_then(Value::as_str) {
                    if u.starts_with("https://") {
                        web::open_in_shell(u);
                    }
                }
            }
            "profile.open" => {
                let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                self.open_profile(&id, true);
            }
            "profile.new" => {
                let name = v.get("name").and_then(Value::as_str).unwrap_or("My game").to_string();
                match self.store.create(&name) {
                    Ok(id) => {
                        self.open_profile(&id, true);
                        self.toast(&format!("New profile '{name}'"), "good");
                    }
                    Err(e) => self.toast(&e, "bad"),
                }
            }
            "profile.duplicate" => {
                if self.dirty {
                    self.save_profile();
                }
                match self.store.duplicate(&self.profile_id) {
                    Ok(id) => {
                        self.open_profile(&id, true);
                        self.toast("Profile duplicated", "good");
                    }
                    Err(e) => self.toast(&e, "bad"),
                }
            }
            "profile.rename" => {
                let name = v.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
                if name.is_empty() {
                    self.toast("A profile needs a name", "warn");
                } else {
                    if let Some(m) = self.profile.as_object_mut() {
                        m.insert("name".into(), json!(name));
                    }
                    self.save_profile();
                    self.send_profiles();
                    self.send_profile();
                }
            }
            "profile.delete" => {
                let id = self.profile_id.clone();
                let name = self.profile_name();
                match self.store.trash(&id) {
                    Ok(_) => {
                        self.dirty = false;
                        let next = self.store.list().first().map(|p| p.id.clone());
                        match next {
                            Some(n) => self.open_profile(&n, true),
                            None => {
                                if let Ok(n) = self.store.create("My game") {
                                    self.open_profile(&n, true);
                                }
                            }
                        }
                        self.toast(&format!("Moved '{name}' to profiles\\.trash"), "info");
                    }
                    Err(e) => self.toast(&e, "bad"),
                }
            }
            "profile.import" => self.import_dialog(),
            "drop" => {
                let paths: Vec<PathBuf> = v
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).collect())
                    .unwrap_or_default();
                for p in paths {
                    self.import_path(&p);
                }
            }
            "profile.save" => {
                if let Some(p) = v.get("profile") {
                    self.profile = profiles::normalize(p);
                    self.save_profile();
                    if self.play {
                        self.sh.send(Cmd::Profile(self.profile.clone()));
                    }
                    self.send_profiles();
                }
            }
            "profile.look" => {
                if let Some(patch) = v.get("patch").and_then(Value::as_object) {
                    self.patch_look(patch.clone());
                }
            }
            "profile.keys" => {
                // the profile's own hotkeys (mouse look toggle, free cursor, lock)
                if let Some(patch) = v.get("patch").and_then(Value::as_object) {
                    if let Some(m) = self.profile.as_object_mut() {
                        for (k, val) in patch {
                            if ["look_toggle_key", "free_cursor_key", "lock_key"].contains(&k.as_str()) {
                                m.insert(k.clone(), val.clone());
                            }
                        }
                    }
                    self.save_profile();
                    self.sh.send(Cmd::Profile(self.profile.clone()));
                    self.send_profile();
                }
            }
            "log" => {
                let text = v.get("text").and_then(Value::as_str).unwrap_or("");
                log::warn!(target: "pk32.page", "{}", text.chars().take(600).collect::<String>());
            }
            "reload" => {
                if let Some(w) = &self.web {
                    w.reload();
                }
            }
            "quit" => self.running = false,
            other => log::warn!(target: "pk32.app", "unknown message '{other}'"),
        }
    }

    fn set_setting(&mut self, key: &str, value: Value) {
        let value = match crate::settings::check(key, value) {
            Ok(v) => v,
            Err(why) => {
                log::warn!(target: "pk32.app", "the page tried to set {why}");
                if key == "hud_key" {
                    self.toast(&why, "warn");
                }
                self.send_settings(); // the page shows the value that stays
                return;
            }
        };
        if !self.settings.set(key, value) {
            return;
        }
        if key.starts_with("mirror_") {
            self.restart_mirror();
        }
        let ui_only = key.starts_with("dock_")
            || ["seen_intro", "seen_v28", "seen_v29", "session_reports", "adb_boost", "adb_burst_mode"].contains(&key);
        match key {
            "adb_boost" => self.link.set_adb_boost(self.settings.bool("adb_boost", true)),
            // takes effect when PhoneKey next starts the adb server
            "adb_burst_mode" => self.link.set_adb_burst_mode(self.settings.bool("adb_burst_mode", false)),
            _ => {}
        }
        if !ui_only {
            self.sh.send(Cmd::Settings(self.engine_settings()));
        }
        if key == "phone_hud" {
            self.next_xray = 0.0; // the PC line at once
        }
        self.send_settings();
    }

    fn set_play(&mut self, play: bool) {
        if play == self.play {
            return;
        }
        self.play = play;
        if play {
            // the editor saves before switching; play with the saved profile
            self.sh.send(Cmd::Profile(self.profile.clone()));
        } else if self.link.connected() {
            self.link.request_screenshot(); // place controls on a fresh picture of the game
        }
        self.sh.send(Cmd::Play(play));
        self.update_geometry();
        if let Some(w) = &self.web {
            w.send(&json!({"t": "mode", "play": play}));
        }
    }

    fn set_full_view(&mut self, on: bool) {
        self.full_view = on;
        self.host.maximize(on);
        if let Some(w) = &self.web {
            w.send(&json!({"t": "fullView", "on": on}));
        }
    }

    // ---- engine -> app ----------------------------------------------------------------------------

    fn engine_out(&mut self, o: Out) {
        match o {
            Out::Hotkey(k) => match k.as_str() {
                "f2" => {
                    let to = !self.play;
                    self.set_play(to);
                }
                "f5" => {
                    self.shot_wanted_until = clock::now() + 15.0;
                    if !self.link.request_screenshot() {
                        self.toast("A screenshot needs a connected phone", "warn");
                    }
                }
                "f7" => {
                    let on = !self.settings.bool("mirror", true);
                    self.settings.set("mirror", json!(on));
                    self.restart_mirror();
                    self.send_settings();
                    self.toast(if on { "Mirror on" } else { "Mirror off" }, if on { "good" } else { "warn" });
                }
                "f11" => {
                    let on = !self.full_view;
                    self.set_full_view(on);
                }
                // the overlay key (F4) shows / hides the key hints on the phone
                "keymap" => {
                    let on = !self.settings.bool("keymap_overlay", true);
                    self.settings.set("keymap_overlay", json!(on));
                    self.sh.send(Cmd::Settings(self.engine_settings()));
                    self.send_settings();
                    let what = if self.link.connected() { "" } else { " (shows when a phone is connected)" };
                    self.toast(&format!("Key hints {}{what}", if on { "on" } else { "off" }), "info");
                }
                // v28: the HUD key (F3) shows / hides the phone HUD
                "hud" => {
                    let on = !self.settings.bool("phone_hud", false);
                    self.settings.set("phone_hud", json!(on));
                    self.sh.send(Cmd::Settings(self.engine_settings()));
                    self.send_settings();
                    self.next_xray = 0.0;
                    let what = if self.link.connected() { "" } else { " (shows when a phone is connected)" };
                    self.toast(&format!("Phone HUD {}{what}", if on { "on" } else { "off" }), "info");
                }
                _ => {
                    if let Some(w) = &self.web {
                        w.send(&json!({"t": "hotkey", "key": k}));
                    }
                }
            },
            Out::Grab(g) => self.apply_grab(g),
            Out::Captured(name) => {
                if let Some(w) = &self.web {
                    let label = name.as_deref().filter(|n| !n.is_empty()).map(keys::short);
                    w.send(&json!({"t": "captured", "name": name, "label": label}));
                }
            }
            Out::Recorded(track) => self.add_recorded_macro(track),
            Out::Toast(text, kind) => self.toast(&text, kind),
            Out::EngineState(text) => {
                self.engine_state = text;
                self.next_push = 0.0;
            }
            Out::Link(ev) => self.link_event(ev),
            Out::TestDone => {
                if let Some(w) = &self.web {
                    w.send(&json!({"t": "testDone"}));
                }
            }
        }
    }

    fn link_event(&mut self, ev: LinkEvent) {
        match ev {
            LinkEvent::Connected => {
                let demo = self.link.demo();
                self.toast(if demo { "Demo phone connected" } else { "Phone connected" }, "good");
                // A screenshot costs the phone a moment (a 2400x1080 PNG while the game runs): only when the editor
                // has no picture at all. Edit mode (F2) and F5 still take a fresh one.
                if self.shot_n == 0 {
                    self.link.request_screenshot();
                }
                self.backoff = Backoff::default();
            }
            LinkEvent::Disconnected => {
                self.fg_pkg = None;
                self.engine_state.clear();
                self.toast("Phone disconnected", "warn");
            }
            LinkEvent::Display { .. } => self.next_push = 0.0,
            // v27: the phone server's answer about the touch engine comes as a text starting "touch engine:"
            LinkEvent::Error(text) if text.starts_with("touch engine: ") => {
                let state = text["touch engine: ".len()..].to_string();
                log::info!(target: "pk32.engine", "phone: {text}");
                // v29: the route changed while the virtual touchscreen was already on (tester's v28 log, 23:36:52: it
                // re-ran its self-check mid-game, the tester's own finger answered, and it fell back to injection). The
                // camera can feel different from then on: say so loudly, not like the answer right after connecting.
                let was_on = self.engine_state.starts_with("on");
                // "off (injection, as asked)" answers PhoneKey's own request (the tester picked Injection): never an alarm,
                // even if it were handled before the engine's own "off (injection)" state (engine.rs `send_engine`)
                let asked = state.starts_with("off (injection");
                if was_on && !asked && !state.starts_with("on") {
                    let short: String = state.chars().take(200).collect();
                    log::warn!(target: "pk32.engine", "touch route changed MID-SESSION: virtual touchscreen -> {short}");
                    self.toast(&format!("Touch route changed mid-game: virtual touchscreen is OFF, the phone injects touches now (every finger was lifted). {short}"), "bad");
                } else if state.starts_with("on") {
                    self.toast("Virtual touchscreen is on: the phone sees PhoneKey as a real touchscreen", "good");
                } else if !asked {
                    let short: String = state.chars().take(220).collect();
                    self.toast(&format!("Virtual touchscreen not used: {short}"), "warn");
                }
                self.engine_state = state;
                self.next_push = 0.0;
            }
            LinkEvent::Error(text) => {
                let short: String = text.chars().take(140).collect();
                self.toast(&short, "bad");
            }
            LinkEvent::Toast(text) => self.toast(&text, "warn"),
            LinkEvent::Foreground(pkg) => self.on_foreground(&pkg),
            LinkEvent::Screenshot(png) => {
                if !self.link.demo() {
                    // every picture of the phone is cached for the editor's next start; only one you asked for
                    // (F5) replaces last_screenshot.png ("the screenshot I took with F5")
                    let _ = std::fs::write(shot_cache_path(), &png);
                    if clock::now() < self.shot_wanted_until {
                        self.shot_wanted_until = 0.0;
                        let _ = std::fs::write(paths::root().join("last_screenshot.png"), &png);
                        self.toast("Screenshot saved as last_screenshot.png", "good");
                    }
                }
                if let Ok(mut d) = self.dynamic.lock() {
                    d.screenshot = Some(Arc::new(png));
                }
                self.shot_n += 1;
                if let Some(w) = &self.web {
                    w.send(&json!({"t": "shot", "n": self.shot_n}));
                }
            }
            LinkEvent::Cursor(state) => {
                if state == protocol::CURSOR_FAILED {
                    self.toast("The phone could not draw PhoneKey's cursor", "warn");
                }
            }
            LinkEvent::Info(_) => {}
        }
    }

    fn add_recorded_macro(&mut self, track: Vec<Value>) {
        if track.is_empty() {
            self.toast("Nothing was recorded (no touches)", "warn");
            return;
        }
        let n = 1 + self
            .controls()
            .iter()
            .filter(|c| {
                c.get("type").and_then(Value::as_str) == Some("macro")
                    && c.get("label").and_then(Value::as_str).unwrap_or("").starts_with("Recorded")
            })
            .count();
        let touches = track.iter().filter(|e| e.get(1).and_then(Value::as_str) == Some("d")).count();
        let secs = track.last().and_then(|e| e.get(0)).and_then(Value::as_f64).unwrap_or(0.0);
        let mut c = profiles::new_control("macro", Some(0.5), Some(0.1));
        if let Some(obj) = c.as_object_mut() {
            obj.insert("label".into(), json!(format!("Recorded {n}")));
            obj.insert("steps".into(), json!([{"track": track}]));
        }
        if let Some(list) = self.profile.get_mut("controls").and_then(Value::as_array_mut) {
            list.push(c);
        }
        self.save_profile();
        self.sh.send(Cmd::Profile(self.profile.clone()));
        self.send_profile();
        self.toast(&format!("Saved macro 'Recorded {n}': {touches} touches, {secs:.1} s. Give it a key in Edit (F2)."), "good");
    }

    // ---- cursor -------------------------------------------------------------------------------------

    fn phone_px(&self) -> Option<RectI> {
        let [x, y, w, h] = self.phone_css?;
        let d = self.dpr;
        let r = RectI {
            x: (x * d).round() as i32,
            y: (y * d).round() as i32,
            w: (w * d).round() as i32,
            h: (h * d).round() as i32,
        };
        (r.w > 4 && r.h > 4).then_some(r)
    }

    fn update_geometry(&mut self) {
        let (cw, ch) = self.host.client_size();
        let phone = self.phone_px();
        let mirror = self.mirror.showing() && self.play && !self.overlay;
        *self.sh.geom.lock().unwrap_or_else(|e| e.into_inner()) = Geometry { client_w: cw, client_h: ch, phone, mirror };
        self.sh.wake();
        let yellow = if self.settings.bool("phone_cursor", true) && self.play {
            match (self.yellow, phone) {
                (Some(c), Some(p)) => Some((c, (p.x, p.y, p.w, p.h))),
                _ => None,
            }
        } else {
            None
        };
        host::set_phone_cursor(yellow);
    }

    fn apply_grab(&mut self, g: Grab) {
        let prev = self.grab;
        self.grab = g;
        let (cw, ch) = self.host.client_size();
        match g {
            Grab::Pinned => {
                host::set_cursor_hidden(true);
                self.host.set_cursor_pos_client(cw / 2, ch / 2);
                self.host.clip(Some((cw / 2, ch / 2, 1, 1)));
            }
            Grab::Phone => {
                host::set_cursor_hidden(false);
                let r = self.phone_px();
                if prev == Grab::Pinned {
                    if let Some(p) = r {
                        let (x, y) = cursor_start(p);
                        self.host.set_cursor_pos_client(x, y);
                    }
                }
                self.host.clip(r.map(|p| (p.x, p.y, p.w, p.h)));
            }
            Grab::Confined => {
                host::set_cursor_hidden(false);
                if prev == Grab::Pinned {
                    if let Some(p) = self.phone_px() {
                        let (x, y) = cursor_start(p);
                        self.host.set_cursor_pos_client(x, y);
                    }
                }
                self.host.clip(Some((0, 0, cw, ch)));
            }
            Grab::Free => {
                host::set_cursor_hidden(false);
                self.host.clip(None);
                if prev == Grab::Pinned {
                    if let Some(p) = self.phone_px() {
                        let (x, y) = cursor_start(p);
                        self.host.set_cursor_pos_client(x, y);
                    }
                }
            }
        }
        self.clip_time = clock::now();
        self.host.refresh_cursor();
        if let Some(w) = &self.web {
            w.send(&json!({"t": "grab", "grab": g.as_str()}));
        }
    }

    /// Windows drops a clip now and then (lock screen, other programs, the window moving): clip again.
    fn reclip(&mut self, now: f64) {
        if self.grab == Grab::Free || now - self.clip_time < 0.5 || !self.focused {
            return;
        }
        self.clip_time = now;
        let (cw, ch) = self.host.client_size();
        match self.grab {
            Grab::Pinned => self.host.clip(Some((cw / 2, ch / 2, 1, 1))),
            Grab::Phone => {
                let r = self.phone_px();
                self.host.clip(r.map(|p| (p.x, p.y, p.w, p.h)));
            }
            Grab::Confined => self.host.clip(Some((0, 0, cw, ch))),
            Grab::Free => {}
        }
    }

    // ---- mirror -------------------------------------------------------------------------------------


    fn restart_mirror(&mut self) {
        self.mirror.stop();
        self.mirror_stacked = None;
        self.backoff = Backoff::default();
        self.mirror.set_gpu_failed(false);
        self.update_geometry();
    }

    fn sync_mirror(&mut self, now: f64) {
        let adb = self.link.adb();
        let serial = self.link.serial();
        let phone = self.phone_px();
        let want = self.settings.bool("mirror", true)
            && self.link.connected()
            && !self.link.demo()
            && adb.is_some()
            && serial.as_deref().is_some_and(|s| !s.is_empty())
            && phone.is_some();
        let running = self.mirror.running();
        if want && !running && self.mirror.state() != MirrorState::Missing && now >= self.backoff.retry {
            self.backoff.on_start(now);
            let opts = MirrorOptions {
                size: self.settings.str("mirror_size", "720p"),
                fps: self.settings.f64("mirror_fps", 60.0) as i32,
                audio: self.settings.bool("mirror_audio", false),
                screen_off: self.settings.bool("mirror_screen_off", false),
                gpu: self.settings.bool("mirror_gpu", true),
                ..MirrorOptions::default()
            };
            if let (Some(adb), Some(serial), Some(p)) = (adb, serial, phone) {
                let rect = pk_win::canvas::Rect::new(p.x, p.y, p.w, p.h);
                self.mirror.start(&adb.path, &serial, self.host.hwnd as isize, rect, &opts);
                self.mirror_stacked = None;
            }
        } else if !want && running {
            self.mirror.stop();
            self.mirror_stacked = None;
            self.update_geometry();
        }
        if self.mirror.running() {
            if let Some(p) = phone {
                let visible = self.play && !self.overlay;
                self.mirror.place(pk_win::canvas::Rect::new(p.x, p.y, p.w, p.h), visible);
            }
            if let Some(child) = self.mirror.child() {
                if self.mirror_stacked != Some(child) {
                    self.mirror_stacked = Some(child);
                    self.host.stack_child_on_top(child);
                    self.update_geometry();
                    // scrcpy's window popping up can take the focus: take it back
                    pk_win::mirror::bring_to_front(self.host.hwnd as isize);
                }
            }
        }
        let showing = self.mirror.showing() && self.play && !self.overlay;
        let geom_mirror = self.sh.geom.lock().map(|g| g.mirror).unwrap_or(false);
        if showing != geom_mirror {
            self.update_geometry();
        }
    }

    // ---- profiles -----------------------------------------------------------------------------------

    fn controls(&self) -> &[Value] {
        self.profile.get("controls").and_then(Value::as_array).map_or(&[][..], Vec::as_slice)
    }

    fn profile_name(&self) -> String {
        self.profile.get("name").and_then(Value::as_str).unwrap_or(&self.profile_id).to_string()
    }

    fn open_profile(&mut self, id: &str, announce: bool) {
        if id.is_empty() {
            return;
        }
        if self.dirty && id != self.profile_id {
            self.save_profile();
        }
        match self.store.load(id) {
            Ok(p) => {
                self.profile_id = id.to_string();
                self.profile = p;
                self.dirty = false;
                self.profile_mtime = std::fs::metadata(self.store.path_of(id)).and_then(|m| m.modified()).ok();
                self.settings.set("last_profile", json!(id));
                self.sh.send(Cmd::Profile(self.profile.clone()));
                self.host.set_title(&format!("PhoneKey 32 \u{2014} {}", self.profile_name()));
                self.send_profile();
                self.send_profiles();
                if announce {
                    self.toast(&format!("Profile: {}", self.profile_name()), "info");
                }
            }
            Err(e) => {
                log::error!(target: "pk32.app", "cannot open profile {id}: {e}");
                self.toast(&format!("Cannot open that profile: {e}"), "bad");
            }
        }
    }

    /// "Restore my setup": every setting of the saved setup (presets\my_setup.json) through the normal checks, and
    /// its copy of the profile written back (the current file is kept in backups\ first) and opened again.
    fn restore_default(&mut self) {
        use crate::settings::{PRESET_NAME, PRESET_SKIP, read_preset};
        let root = paths::root().to_path_buf();
        let Some(preset) = read_preset(&root) else {
            self.toast(&format!("No default setup '{PRESET_NAME}' saved yet"), "warn");
            return;
        };
        if let Some(Value::Object(settings)) = preset.get("settings") {
            for (k, v) in settings {
                if !PRESET_SKIP.contains(&k.as_str()) && k != "last_profile" {
                    self.set_setting(k, v.clone());
                }
            }
        }
        let id = preset.get("profile_id").and_then(Value::as_str).unwrap_or("").to_string();
        if let (false, Some(profile)) = (id.is_empty(), preset.get("profile")) {
            let path = self.store.path_of(&id);
            let new_text = serde_json::to_string_pretty(profile).unwrap_or_default();
            let old_text = std::fs::read_to_string(&path).unwrap_or_default();
            let same = serde_json::from_str::<Value>(&old_text).ok().as_ref() == Some(profile);
            if !same && !new_text.is_empty() {
                let backups = root.join("backups");
                let _ = std::fs::create_dir_all(&backups);
                let stamp = crate::blackbox::stamp_now();
                if !old_text.is_empty() {
                    let _ = std::fs::write(backups.join(format!("{id}_before_restoring_{PRESET_NAME}_{stamp}.json")), &old_text);
                }
                if let Err(e) = crate::settings::write_atomic(&path, new_text.as_bytes()) {
                    log::error!(target: "pk32.app", "cannot restore profile {id}: {e}");
                }
            }
            self.dirty = false;
            self.open_profile(&id, false);
        }
        self.send_settings();
        log::info!(target: "pk32.app", "default setup '{PRESET_NAME}' restored");
        self.toast(&format!("Restored your default setup '{PRESET_NAME}'"), "good");
    }

    /// "Save as my setup": the settings (not window/UI ones) and the current profile into presets\my_setup.json.
    fn save_default(&mut self) {
        use crate::settings::{PRESET_FILE, PRESET_NAME, PRESET_SKIP};
        if self.dirty {
            self.save_profile();
        }
        let settings: serde_json::Map<String, Value> =
            self.settings.map.iter().filter(|(k, _)| !PRESET_SKIP.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        let preset = json!({
            "name": PRESET_NAME,
            "saved": crate::blackbox::stamp_now(),
            "note": "Your saved setup (PhoneKey settings + a copy of the profile)",
            "profile_id": self.profile_id,
            "settings": settings,
            "profile": self.profile,
        });
        let path = paths::root().join(PRESET_FILE);
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(paths::root()));
        match crate::settings::write_atomic(&path, serde_json::to_string_pretty(&preset).unwrap_or_default().as_bytes()) {
            Ok(()) => {
                log::info!(target: "pk32.app", "default setup '{PRESET_NAME}' saved");
                self.toast(&format!("Saved the current setup as your default '{PRESET_NAME}'"), "good");
            }
            Err(e) => self.toast(&format!("Cannot save the default setup: {e}"), "bad"),
        }
    }

    fn save_profile(&mut self) {
        if self.profile_id.is_empty() {
            return;
        }
        match self.store.save(&self.profile_id, &self.profile) {
            Ok(()) => {
                self.dirty = false;
                self.save_due = 0.0;
                self.profile_mtime =
                    std::fs::metadata(self.store.path_of(&self.profile_id)).and_then(|m| m.modified()).ok();
                self.host.set_title(&format!("PhoneKey 32 \u{2014} {}", self.profile_name()));
            }
            Err(e) => {
                log::error!(target: "pk32.app", "cannot save profile: {e}");
                self.toast(&format!("Could not save the profile: {e}"), "bad");
            }
        }
    }

    /// Another program (or an older PhoneKey) changed the open profile on disk: load it again, unless there
    /// are unsaved changes here.
    ///
    /// Loading a profile lifts every finger (the mapper starts over). v24 reloaded on any new file time, so another
    /// version saving the same profile (they share the profiles folder) let go of the stick, Fire and the camera in the
    /// middle of a fight. Now a file with the same controls is only noted, and a real change waits until no finger is
    /// down in play mode (looked at again every second).
    fn reload_if_changed(&mut self) {
        if self.dirty || self.profile_id.is_empty() {
            return;
        }
        let m = std::fs::metadata(self.store.path_of(&self.profile_id)).and_then(|m| m.modified()).ok();
        if m.is_none() || m == self.profile_mtime {
            return;
        }
        match self.store.load(&self.profile_id) {
            Ok(p) if p == self.profile => {
                self.profile_mtime = m; // saved again, nothing changed
                return;
            }
            Ok(_) => {}
            Err(e) => {
                log::warn!(target: "pk32.app", "profile {} changed on disk but cannot be read now: {e}", self.profile_id);
                return; // half written? look again next second
            }
        }
        let fingers_down = self.sh.status.lock().map(|s| !s.fingers.is_empty()).unwrap_or(false);
        if self.play && fingers_down {
            return; // in the middle of play: when the fingers are up
        }
        log::info!(target: "pk32.app", "profile {} changed on disk: reloading", self.profile_id);
        let id = self.profile_id.clone();
        self.open_profile(&id, false);
    }

    /// Live camera changes (sensitivity, style, curve ...): the engine applies them at once; the file is saved a
    /// second after the last change.
    fn patch_look(&mut self, patch: Map<String, Value>) {
        const ALLOWED: [&str; 12] = [
            "sens_x", "sens_y", "far_curve", "far_damping", "start_kick", "invert_y", "offscreen", "range",
            "measured_damping", "fire_sens_x", "fire_sens_y", "style",
        ];
        let patch: Map<String, Value> = patch.into_iter().filter(|(k, _)| ALLOWED.contains(&k.as_str())).collect();
        if patch.is_empty() {
            return;
        }
        let Some(look) = self
            .profile
            .get_mut("controls")
            .and_then(Value::as_array_mut)
            .and_then(|l| l.iter_mut().find(|c| c.get("type").and_then(Value::as_str) == Some("look")))
        else {
            self.toast("This profile has no camera control (add one in Edit)", "warn");
            return;
        };
        if let Some(obj) = look.as_object_mut() {
            for (k, v) in &patch {
                obj.insert(k.clone(), v.clone());
            }
        }
        self.sh.send(Cmd::LookPatch(patch));
        self.dirty = true;
        self.save_due = clock::now() + 1.0;
        self.send_profile();
    }

    fn import_dialog(&mut self) {
        self.sh.send(Cmd::Block(true));
        let picked = self.host.open_file_dialog("Import a PhoneKey profile", "");
        self.sh.send(Cmd::Block(self.block));
        if let Some(p) = picked {
            self.import_path(&p);
        }
    }

    fn import_path(&mut self, path: &std::path::Path) {
        // the phone's real shape, so imported positions land on the right buttons
        let (mut aspect, mut inset) = (2400.0 / 1080.0, 0.0);
        if let Some((w, h, _)) = self.link.display() {
            let (l, s) = (w.max(h) as f64, w.min(h).max(1) as f64);
            aspect = l / s;
        }
        if self.link.connected() && !self.link.demo() {
            if let (Some(adb), Some(serial)) = (self.link.adb(), self.link.serial()) {
                if let Ok((long_side, short_side, cut)) = adb.screen_geometry(&serial) {
                    aspect = f64::from(long_side) / f64::from(short_side.max(1));
                    inset = f64::from(cut) / f64::from(short_side.max(1));
                }
            }
        }
        match self.store.import(path, aspect, inset) {
            Ok((ids, msg)) => {
                self.toast(&msg, "good");
                if let Some(id) = ids.first() {
                    self.open_profile(id, false);
                } else {
                    self.send_profiles();
                }
            }
            Err(e) => self.toast(&format!("Import failed: {e}"), "bad"),
        }
    }

    // ---- auto profile -------------------------------------------------------------------------------

    fn on_foreground(&mut self, pkg: &str) {
        self.fg_pkg = if pkg.is_empty() { None } else { Some(pkg.to_string()) };
        self.next_push = 0.0;
        if pkg.is_empty() || !self.settings.bool("auto_profile", true) || pk_sys::games::not_a_game(pkg) {
            return;
        }
        let remembered = self
            .settings
            .get("package_profiles")
            .and_then(|m| m.get(pkg))
            .and_then(Value::as_str)
            .filter(|id| self.store.exists(id))
            .map(str::to_string);
        let target = remembered.or_else(|| {
            self.store.list().into_iter().find(|p| p.package.as_deref() == Some(pkg)).map(|p| p.id)
        });
        if let Some(id) = target {
            if id != self.profile_id {
                self.open_profile(&id, false);
                let name = self.profile_name();
                self.toast(&format!("{} is open: switched to '{name}'", pretty_pkg(pkg)), "info");
            }
        }
    }

    /// Mouse look used 20 s with one profile while a game is in front: remember that pair for auto profile.
    fn learn_profile(&mut self, now: f64) {
        let looking = self.sh.status.lock().map(|s| s.captured).unwrap_or(false);
        let Some(pkg) = self.fg_pkg.clone() else { return };
        if !looking || !self.play || !self.settings.bool("auto_profile", true) || pk_sys::games::not_a_game(&pkg) {
            self.learn_last = 0.0;
            return;
        }
        let key = (pkg.clone(), self.profile_id.clone());
        if self.learn_key.as_ref() != Some(&key) {
            self.learn_key = Some(key);
            self.learn_secs = 0.0;
        }
        if self.learn_last != 0.0 {
            self.learn_secs += (now - self.learn_last).min(0.5);
        }
        self.learn_last = now;
        if self.learn_secs < LEARN_LOOK_SECONDS {
            return;
        }
        let current = self.settings.get("package_profiles").and_then(|m| m.get(&pkg)).and_then(Value::as_str);
        if current == Some(self.profile_id.as_str()) {
            return;
        }
        let mut map = self.settings.get("package_profiles").and_then(Value::as_object).cloned().unwrap_or_default();
        map.insert(pkg.clone(), json!(self.profile_id));
        self.settings.set("package_profiles", Value::Object(map));
        let name = self.profile_name();
        self.toast(&format!("Auto profile: '{name}' will open for {}", pretty_pkg(&pkg)), "info");
        self.send_settings();
    }

    // ---- app -> page ---------------------------------------------------------------------------------

    pub fn toast(&mut self, text: &str, kind: &str) {
        log::info!(target: "pk32.app", "toast [{kind}] {text}");
        if let Some(w) = &self.web {
            w.send(&json!({"t": "toast", "text": text, "kind": kind}));
        }
    }

    fn send_init(&mut self) {
        let hotkeys = json!({
            "help": "F1", "mode": "F2", "screenshot": "F5", "mirror": "F7", "pause": "F8", "record": "F9", "full": "F11",
            "blackbox": keys::short(self.settings.str("blackbox_key", "f10").as_str()),
            "hud": keys::short(self.settings.str("hud_key", "f3").as_str()),
        });
        let msg = json!({
            "t": "init",
            "version": VERSION,
            "versionText": VERSION_TEXT,
            "settings": Value::Object(self.settings.map.clone()),
            "play": self.play,
            "hotkeys": hotkeys,
            "androidKeys": keys::ANDROID_KEYS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            "root": paths::root().to_string_lossy(),
        });
        if let Some(w) = &self.web {
            w.send(&msg);
        }
        self.send_profiles();
        self.send_profile();
        if self.shot_n > 0 {
            if let Some(w) = &self.web {
                w.send(&json!({"t": "shot", "n": self.shot_n}));
            }
        }
        if let Some(w) = &self.web {
            w.send(&json!({"t": "grab", "grab": self.grab.as_str()}));
        }
        self.last_state.clear();
        self.last_health.clear();
        self.next_push = 0.0;
        self.next_health_push = 0.0;
        self.last_xray.clear();
        self.next_xray = 0.0;
        self.send_sessions();
    }

    /// v32: takes the engine's newest mouse-rate reading. The highest steady rate (two readings in a row that snap to
    /// the same standard rate, `settings::snap_mouse_hz`) is remembered in `mouse_hz_max`: the mouse-rate control offers
    /// 250 Hz up to it.
    fn track_mouse_rate(&mut self) {
        let reading = *self.sh.mouse_rate.lock().unwrap_or_else(|e| e.into_inner());
        let Some((hz, at)) = reading else { return };
        if self.mouse_hz.is_some_and(|(_, t)| t == at) {
            return;
        }
        self.mouse_hz = Some((hz, at));
        let snapped = crate::settings::snap_mouse_hz(hz).min(crate::settings::MOUSE_RATE_MAX);
        let max = self.settings.f64("mouse_hz_max", 0.0);
        if snapped <= max {
            self.mouse_hz_candidate = None;
            return;
        }
        if self.mouse_hz_candidate == Some(snapped) {
            self.mouse_hz_candidate = None;
            log::info!(target: "pk32.app", "mouse report rate: {snapped:.0} Hz (was {max:.0})");
            self.settings.set("mouse_hz_max", json!(snapped));
            self.send_settings();
        } else {
            self.mouse_hz_candidate = Some(snapped);
        }
    }

    fn send_settings(&mut self) {
        if let Some(w) = &self.web {
            w.send(&json!({"t": "settings", "settings": Value::Object(self.settings.map.clone())}));
        }
    }

    fn send_profiles(&mut self) {
        let list: Vec<Value> = self.store.list().iter().map(|p| p.to_json()).collect();
        if let Some(w) = &self.web {
            w.send(&json!({"t": "profiles", "list": list, "current": self.profile_id}));
        }
    }

    fn send_profile(&mut self) {
        // key labels for every bound key, so the page shows "LCTRL", "M4" ... exactly as PhoneKey names them
        let mut labels = Map::new();
        let mut add = |k: &str| {
            if !k.is_empty() && !labels.contains_key(k) {
                labels.insert(k.to_string(), json!(keys::short(k)));
            }
        };
        for key in ["look_toggle_key", "free_cursor_key", "lock_key"] {
            if let Some(k) = self.profile.get(key).and_then(Value::as_str) {
                add(k);
            }
        }
        for c in self.controls() {
            for f in ["key", "up", "down", "left", "right", "modifier_key"] {
                if let Some(k) = c.get(f).and_then(Value::as_str) {
                    add(k);
                }
            }
            for list in ["steps", "release_steps"] {
                if let Some(steps) = c.get(list).and_then(Value::as_array) {
                    for s in steps {
                        if let Some(k) = s.get("key").and_then(Value::as_str) {
                            add(k);
                        }
                    }
                }
            }
        }
        if let Some(w) = &self.web {
            w.send(&json!({
                "t": "profile",
                "id": self.profile_id,
                "data": self.profile,
                "dirty": self.dirty,
                "labels": labels,
                "package": profiles::profile_package(&self.profile),
            }));
        }
    }

    // ---- v28: X-ray, phone HUD line, sessions ---------------------------------------------------------------

    /// Twice a second: the X-ray message (when it changed), the PC's line for the phone HUD, the session recorder.
    fn xray_tick(&mut self, now: f64) {
        if now < self.next_xray {
            return;
        }
        self.next_xray = now + 0.5;
        self.sh.take_pc(&mut self.pc_spare);
        self.pc_win.add(&self.pc_spare);
        let link = &self.link;
        let connected = link.connected();
        let s = &self.settings;
        let inp = xray::Inputs {
            connected,
            why: if connected { String::new() } else { link.status() },
            pc: self.pc_win.stage(),
            mouse_hz: self.pc_win.mouse_hz(),
            look_rate_hz: s.f64("look_rate_hz", 500.0),
            link: self.health.link_stats(),
            buffer_ms: link.buffer_ms(),
            buffer_setting_ms: s.f64("phone_buffer_ms", 2.0),
            auto_buffer: s.bool("auto_buffer", false),
            instant_delivery: s.bool("instant_delivery", true),
            fast_display: s.bool("fast_display", true),
            frame_stats: s.bool("frame_stats", true),
            frames: if connected { crate::contract::frames(link) } else { None },
            phone: if connected { self.health.phone() } else { None },
            camera: if connected { *self.sh.camera.lock().unwrap_or_else(|e| e.into_inner()) } else { None },
            smooth_mouse: s.bool("smooth_mouse", false),
        };
        let msg = self.xray.build(&inp);
        if connected && now >= self.next_xray_log {
            // the whole chain in the log once a minute (every 10 s with --debug)
            self.next_xray_log = now + if log::log_enabled!(target: "pk32.xray", log::Level::Debug) { 10.0 } else { 60.0 };
            if self.xray.total.is_some() {
                log::info!(target: "pk32.xray", "{} | passes {}", xray::log_line(&msg), self.sh.passes.load(Ordering::Relaxed));
            }
        }
        if !connected {
            self.pc_win.clear();
        }
        // the phone HUD's second line
        if connected && self.settings.bool("phone_hud", false) {
            let line = xray::hud_text(inp.link.rtt_median, inp.link.late_pct, self.xray.total);
            if line != self.hud_line {
                self.sh.set_hud_text(&line);
                self.hud_line = line;
            }
        }
        if self.ready {
            let text = msg.to_string();
            if text != self.last_xray {
                if let Some(w) = &self.web {
                    w.send(&msg);
                }
                self.last_xray = text;
            }
        }
        // the session report
        if self.settings.bool("session_reports", true) {
            let looking = self.sh.status.lock().map(|st| st.captured).unwrap_or(false);
            let sample = session::Sample {
                now,
                connected,
                touches_sent: self.sh.touches.load(Ordering::Relaxed),
                frames: inp.frames.clone(),
                rtt_ms: if connected { self.link.latency_ms() } else { None },
                late: i64::from(self.link.late_events()),
                phone_touches: i64::from(self.link.touch_events()),
                e2e_ms: self.xray.total,
                phone: inp.phone,
                quick_pairs: self.sh.quick_pairs.load(Ordering::Relaxed),
                blackboxes: self.sh.blackboxes.load(Ordering::Relaxed),
                looking,
                auto_buffer: inp.auto_buffer,
                // v29: the same test as the Health section's (`Context::no_buffer` in `tick`)
                no_buffer: inp.buffer_setting_ms <= 0.0 && !inp.auto_buffer,
                profile: self.profile_id.clone(),
                game: self.fg_pkg.clone().filter(|p| !pk_sys::games::not_a_game(p)),
                demo: self.link.demo(),
                mouse_hz: inp.mouse_hz,
            };
            if let Some(done) = self.sessions.observe(&sample, &session::wall_now) {
                self.session_ended(done);
            }
        } else if self.sessions.running() {
            let _ = self.sessions.finish(); // switched off: forget the running one
        }
    }

    /// A session worth keeping ended: its file, the log line, the UI's card.
    fn session_ended(&mut self, mut s: Value) {
        let dir = paths::root().join("sessions");
        match session::save(&dir, &mut s) {
            Ok(path) => log::info!(target: "pk32.session", "{} ({})", session::log_line(&s), path.display()),
            Err(e) => log::error!(target: "pk32.session", "cannot write the session report in {}: {e}", dir.display()),
        }
        let recent = self.recent_sessions.get_or_insert_with(|| session::recent(&dir, session::RECENT));
        if !recent.first().is_some_and(|f| f.get("file") == s.get("file")) {
            recent.insert(0, s);
            recent.truncate(session::RECENT);
        }
        self.send_sessions();
    }

    /// `{"t":"session","last":...,"recent":[...]}` (with init and when a session ends).
    fn send_sessions(&mut self) {
        if !self.ready {
            return;
        }
        let recent = self
            .recent_sessions
            .get_or_insert_with(|| session::recent(&paths::root().join("sessions"), session::RECENT))
            .clone();
        if let Some(w) = &self.web {
            w.send(&json!({"t": "session", "last": recent.first().cloned(), "recent": recent}));
        }
    }

    fn push_state(&mut self, now: f64) {
        if !self.ready || now < self.next_push {
            return;
        }
        let pinned = self.grab == Grab::Pinned;
        self.next_push = now + if pinned { 0.25 } else { 0.05 };
        let st = self.sh.status.lock().map(|s| s.clone()).unwrap_or_default();
        let link = &self.link;
        let display = link.display().map(|(w, h, r)| json!([w, h, r]));
        let mirror_state = self.mirror.state();
        let state = json!({
            "t": "state",
            "play": self.play,
            "fullView": self.full_view,
            "focused": self.focused,
            "link": {
                "state": link.state().as_str(),
                "status": link.status(),
                "device": link.device_info(),
                "display": display,
                "rtt": link.latency_ms(),
                "buffer": link.buffer_ms(),
                "bufferMax": link.buffer_max_ms(),
                "late": link.late_events(),
                "touches": link.touch_events(),
                "demo": link.demo(),
                "otherAdb": link.other_adb().iter().map(|(pid, name)| json!({"pid": pid, "name": name})).collect::<Vec<_>>(),
                "cursorFailed": link.cursor_failed(),
                "touchEngine": self.engine_state,
            },
            "engine": {
                "enabled": st.enabled,
                "look": st.look,
                "captured": st.captured,
                "freeHold": st.free_hold,
                "lock": st.lock,
                "cursorOn": st.cursor_on,
                "grab": st.grab,
                "fingers": st.fingers.iter().map(|(x, y, o)| json!([(x * 10000.0).round() / 10000.0, (y * 10000.0).round() / 10000.0, o])).collect::<Vec<_>>(),
                "held": st.held,
                "recording": st.recording,
                "testing": st.testing,
                "capturing": st.capturing,
                "native": st.native,
            },
            "mirror": {
                "state": mirror_state.as_str(),
                "fps": self.mirror.fps(),
                "decoder": self.mirror.decoder(),
                "error": self.mirror.error(),
                "showing": self.mirror.showing() && self.play && !self.overlay,
                "hwdec": self.mirror.hwdec(),
            },
            "fg": self.fg_pkg,
            "fgName": self.fg_pkg.as_deref().map(pretty_pkg),
            // v32: the mouse's report rate now (a reading of the last 2 s) and the highest seen
            "mouse": {
                "hz": self.mouse_hz.filter(|(_, t)| now - t < 2.0).map(|(hz, _)| hz.round()),
                "max": self.settings.get("mouse_hz_max").cloned().unwrap_or(Value::Null),
            },
            "dirty": self.dirty,
        });
        let text = state.to_string();
        if text != self.last_state {
            if let Some(w) = &self.web {
                w.send(&state);
            }
            self.last_state = text;
        }
        if now >= self.next_health_push {
            self.next_health_push = now + 1.0;
            let h = json!({"t": "health", "health": self.health.to_json()});
            let text = h.to_string();
            if text != self.last_health {
                if let Some(w) = &self.web {
                    w.send(&h);
                }
                self.last_health = text;
            }
        }
    }
}

/// Where the last automatic picture of the phone is kept (not in the project folder: that has the tester's own
/// last_screenshot.png).
fn shot_cache_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("PhoneKey");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("v28_last_screen.png")
}

/// Shared screenshot store for the page's custom protocol.
pub fn new_dynamic() -> SharedDynamic {
    Arc::new(Mutex::new(web::Dynamic::default()))
}

#[cfg(test)]
mod starter_tests {
    use super::STARTER_PROFILES;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    #[test]
    fn starter_profiles_load_and_play() {
        for (id, text) in STARTER_PROFILES {
            let raw: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{id}: {e}"));
            let p = pk_base::profiles::normalize(&raw);
            let kinds: Vec<&str> =
                p["controls"].as_array().unwrap().iter().filter_map(|c| c["type"].as_str()).collect();
            assert!(kinds.contains(&"look") && kinds.contains(&"joystick"), "{id}: {kinds:?}");
            let touches = Arc::new(Mutex::new(Vec::new()));
            let t = Arc::clone(&touches);
            let mut m = pk_mapper::Mapper::new(
                Box::new(move |action, pid, x, y| t.lock().unwrap().push((action, pid, x, y))),
                Box::new(|_, _| {}),
                500.0,
                90.0,
            );
            m.load(&p);
            m.key("w", true, 0.0);
            m.key("space", true, 0.05);
            m.key("space", false, 0.1);
            m.key("w", false, 0.2);
            let downs = touches.lock().unwrap().iter().filter(|e| e.0 == pk_base::protocol::DOWN).count();
            assert!(downs >= 2, "{id}: W and Space press the phone ({downs} presses)");
        }
    }
}
