//! Settings: `settings_v32.json` in the PhoneKey folder.
//!
//! Every version keeps its own file so two versions never fight over one. On the first start v25 copies everything
//! v24 had (`settings_v24.json`), or else v23's, or else the shared values of the older `settings.json`, so it
//! starts set up the way the user left it.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const FILE_NAME: &str = "settings_v32.json";
/// The files of the versions before, newest first: v25's first start takes everything the first one found holds.
const OLDER_FILES: [&str; 9] = ["settings_v31.json", "settings_v30.json", "settings_v29.json", "settings_v28.json", "settings_v27.json", "settings_v26.json", "settings_v25.json", "settings_v24.json", "settings_v23.json"];

/// Keys copied from the older `settings.json` on first start.
const SHARED_KEYS: [&str; 22] = [
    "last_profile",
    "serial",
    "look_rate_hz",
    "look_recenter_ms",
    "cursor_speed",
    "crosshair",
    "crosshair_size",
    "crosshair_color",
    "mirror",
    "mirror_size",
    "mirror_fps",
    "mirror_audio",
    "mirror_screen_off",
    "mirror_gpu",
    "phone_buffer_ms",
    "touch_timing",
    "touch_backdate_ms",
    "touch_min_gap_ms",
    "key_smoothing",
    "phone_cursor",
    "auto_profile",
    "package_profiles",
];

pub fn defaults() -> Map<String, Value> {
    // v32: the defaults a new user starts with (an existing install carries its own settings over from the version
    // before, see `Settings::load`). The tuned values are the ones that played best in testing: buffer 1 ms, even
    // turns, steady sensitivity, injection.
    let v = json!({
        "last_profile": "shooter",
        "serial": null,
        "look_rate_hz": 500,
        "look_recenter_ms": 90,
        "cursor_speed": 1.4,
        "crosshair": "look",
        "crosshair_size": 14,
        "crosshair_color": "#07ff18",
        // v32: crosshair designer and cursor look (server C_STYLE)
        "crosshair_style": "dot",
        "crosshair_thickness": 2,
        "crosshair_gap": 4,
        "crosshair_outline": true,
        "crosshair_opacity": 100,
        "cursor_style": "arrow",
        "cursor_color": "#ffd21f",
        "cursor_scale": 100,
        // v32: the highest report rate measured from this PC's mouse (Hz, null until seen); the mouse-rate control
        // offers 250 Hz up to it. Written by the app, not by the page.
        "mouse_hz_max": null,
        "seen_v32": false,
        "mirror": false,
        "mirror_size": "720p",
        "mirror_fps": 120,
        "mirror_audio": false,
        "mirror_screen_off": false,
        "mirror_gpu": true,
        "phone_buffer_ms": 1,
        "touch_timing": "classic",
        "touch_backdate_ms": 5.0,
        "touch_min_gap_ms": 2.0,
        "key_smoothing": true,
        "record_camera": false,
        "instant_delivery": true,
        "fast_display": true,
        "even_turns": true,
        "blackbox_key": "f10",
        "auto_blackbox": false,
        "touch_engine": "inject",
        "phone_cursor": true,
        "auto_profile": true,
        "package_profiles": {},
        // v28 (PLAN section 3): the phone HUD (F3), frame statistics, the adaptive buffer, session reports, adb boost
        "phone_hud": false,
        "hud_key": "f3",
        "hud_corner": "top-center",
        "hud_scale": 0.5,
        "frame_stats": true,
        "auto_buffer": false,
        "session_reports": false,
        "adb_boost": true,
        // link agent (experimental, opt-in): adb delayed_ack when PhoneKey starts the adb server (ADB_BURST_MODE=1)
        "adb_burst_mode": false,
        "seen_v28": false,
        // v29: the UI's "New in PhoneKey 29" card was dismissed
        "seen_v29": false,
        // feel agent (opt-in): smooth a slow (125-250 Hz) mouse into even camera moves
        "smooth_mouse": false,
        // v29 (opt-in): long turns re-land the camera finger on the far side (pk_mapper::Mapper::wide_relands)
        "wide_relands": false,
        // key hints on the phone (keymap_overlay.rs, server KeymapPainter): opacity 0..100, size a multiple of 1x
        // v30.3: steady sensitivity (a fresh camera finger at short rests, exact damping): the fix for "inconsistent
        // sensitivity after fast moves, only Ctrl helps"
        "steady_sens": true,
        "keymap_overlay": true,
        "keymap_opacity": 60,
        "keymap_scale": 1.0,
        "keymap_key": "f4",
        "seen_v30": false,
        "dock_tab": "touch",
        "dock_open": true,
        "seen_intro": false,
        "window": null,
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Settings the UI may change, and what kind of value each takes. The page can set nothing else (`check`).
pub const UI_KEYS: [(&str, Kind); 58] = [
    // v32: 0 = "Max": every report of the mouse goes to the phone at once (capped at MOUSE_RATE_MAX)
    ("look_rate_hz", Kind::Range(0.0, MOUSE_RATE_MAX)),
    ("look_recenter_ms", Kind::Num),
    ("cursor_speed", Kind::Num),
    ("crosshair", Kind::Str),
    ("crosshair_size", Kind::Num),
    ("crosshair_color", Kind::Str),
    // v32
    ("crosshair_style", Kind::OneOf(&pk_base::protocol::CROSSHAIR_SHAPES)),
    ("crosshair_thickness", Kind::Range(1.0, 12.0)),
    ("crosshair_gap", Kind::Range(0.0, 30.0)),
    ("crosshair_outline", Kind::Bool),
    ("crosshair_opacity", Kind::Range(10.0, 100.0)),
    ("cursor_style", Kind::OneOf(&pk_base::protocol::CURSOR_SHAPES)),
    ("cursor_color", Kind::Str),
    ("cursor_scale", Kind::Range(50.0, 250.0)),
    ("seen_v32", Kind::Bool),
    ("mirror", Kind::Bool),
    ("mirror_size", Kind::Str),
    ("mirror_fps", Kind::Num),
    ("mirror_audio", Kind::Bool),
    ("mirror_screen_off", Kind::Bool),
    ("mirror_gpu", Kind::Bool),
    ("phone_buffer_ms", Kind::Num),
    ("touch_timing", Kind::Str),
    ("touch_backdate_ms", Kind::Num),
    ("touch_min_gap_ms", Kind::Num),
    ("key_smoothing", Kind::Bool),
    ("record_camera", Kind::Bool),
    ("instant_delivery", Kind::Bool),
    ("fast_display", Kind::Bool),
    ("even_turns", Kind::Bool),
    ("blackbox_key", Kind::Str),
    ("auto_blackbox", Kind::Bool),
    ("touch_engine", Kind::Str),
    ("phone_cursor", Kind::Bool),
    ("auto_profile", Kind::Bool),
    ("package_profiles", Kind::Obj),
    ("dock_tab", Kind::Str),
    ("dock_open", Kind::Bool),
    ("seen_intro", Kind::Bool),
    // v28
    ("phone_hud", Kind::Bool),
    ("hud_key", Kind::Key),
    ("hud_corner", Kind::OneOf(&HUD_CORNERS)),
    ("hud_scale", Kind::Range(HUD_SCALE_MIN, HUD_SCALE_MAX)),
    ("frame_stats", Kind::Bool),
    ("auto_buffer", Kind::Bool),
    ("session_reports", Kind::Bool),
    ("adb_boost", Kind::Bool),
    ("adb_burst_mode", Kind::Bool),
    // the UI's "What's new in v28" card was dismissed (a UI flag like seen_intro)
    ("seen_v28", Kind::Bool),
    ("smooth_mouse", Kind::Bool),
    // v29
    ("seen_v29", Kind::Bool),
    ("wide_relands", Kind::Bool),
    // v30
    ("keymap_overlay", Kind::Bool),
    ("steady_sens", Kind::Bool),
    ("keymap_opacity", Kind::Range(0.0, 100.0)),
    ("keymap_scale", Kind::Range(KEYMAP_SCALE_MIN, KEYMAP_SCALE_MAX)),
    ("keymap_key", Kind::Key),
    ("seen_v30", Kind::Bool),
];

/// v32: the highest mouse rate PhoneKey forwards (Hz); "Max" (0) means every report, up to this.
pub const MOUSE_RATE_MAX: f64 = 8000.0;
/// v32: the camera step interval for a `look_rate_hz` setting (0 = Max: as fast as the mouse reports).
pub fn move_interval(look_rate_hz: f64) -> f64 {
    if look_rate_hz <= 0.0 { 1.0 / MOUSE_RATE_MAX } else { 1.0 / look_rate_hz.clamp(30.0, MOUSE_RATE_MAX) }
}

/// v32: a measured report rate snapped to the rate a mouse is set to (125 ... 8000 Hz) when it is within 20 % of it.
pub fn snap_mouse_hz(hz: f64) -> f64 {
    const RATES: [f64; 7] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
    RATES.iter().copied().find(|r| (hz - r).abs() <= r * 0.2).unwrap_or(hz.round())
}

/// The key hints' size range (1.0 = the standard size for the game picture).
pub const KEYMAP_SCALE_MIN: f64 = 0.5;
pub const KEYMAP_SCALE_MAX: f64 = 2.5;

/// The HUD corners as the settings name them, in the order of the C_HUD corner byte (0 top-left ... 4 top-center).
pub const HUD_CORNERS: [&str; 5] = ["top-left", "top-right", "bottom-left", "bottom-right", "top-center"];
pub const HUD_SCALE_MIN: f64 = 0.5;
pub const HUD_SCALE_MAX: f64 = 2.0;
/// Keys PhoneKey keeps for its fixed hotkeys (engine::HOTKEYS): the HUD key cannot be one of them.
const FIXED_HOTKEYS: [&str; 7] = ["f1", "f2", "f5", "f7", "f8", "f9", "f11"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Num,
    Str,
    Bool,
    Obj,
    /// a key name as PhoneKey writes it ("f3", "left ctrl"), or "" for none; stored trimmed and lowercase
    Key,
    /// one of these strings
    OneOf(&'static [&'static str]),
    /// a number, clamped into [min, max]
    Range(f64, f64),
}

/// The value to store for `key`, or why the page may not set it. Unknown keys are refused (the page must not
/// grow the settings file with keys no version reads).
pub fn check(key: &str, value: Value) -> Result<Value, String> {
    let Some((_, kind)) = UI_KEYS.iter().find(|(k, _)| *k == key) else {
        return Err(format!("unknown setting '{key}'"));
    };
    let bad = || Err(format!("bad value for '{key}': {value}"));
    match *kind {
        Kind::Num if value.as_f64().is_some_and(f64::is_finite) => Ok(value),
        Kind::Str if value.is_string() => Ok(value),
        Kind::Bool if value.is_boolean() => Ok(value),
        Kind::Obj if value.is_object() => Ok(value),
        Kind::Key => {
            let Some(name) = value.as_str().map(|s| s.trim().to_lowercase()) else { return bad() };
            if name.is_empty() {
                return Ok(Value::String(name));
            }
            if FIXED_HOTKEYS.contains(&name.as_str()) {
                return Err(format!("{} is already a PhoneKey hotkey", name.to_uppercase()));
            }
            if pk_base::keys::is_native_key_name(&name) { Ok(Value::String(name)) } else { bad() }
        }
        Kind::OneOf(names) => match value.as_str() {
            Some(s) if names.contains(&s) => Ok(value),
            _ => bad(),
        },
        Kind::Range(lo, hi) => match value.as_f64().filter(|v| v.is_finite()) {
            Some(v) => Ok(json!((v.clamp(lo, hi) * 100.0).round() / 100.0)),
            None => bad(),
        },
        _ => bad(),
    }
}

/// The C_HUD corner byte of a `hud_corner` setting (unknown: top-center, the default).
pub fn hud_corner_byte(name: &str) -> u8 {
    HUD_CORNERS.iter().position(|c| *c == name).map_or(4, |i| i as u8)
}

pub struct Settings {
    pub map: Map<String, Value>,
    path: PathBuf,
    /// changed since the last save
    pub dirty: bool,
    /// bumped on every change (the UI gets the settings again when it moves)
    pub rev: u64,
}

impl Settings {
    pub fn load(root: &Path) -> Settings {
        let path = root.join(FILE_NAME);
        let mut map = defaults();
        let mut first = true;
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) {
                first = false;
                for (k, v) in saved {
                    map.insert(k, v);
                }
            } else {
                log::warn!(target: "pk32.settings", "{} is not valid JSON; using defaults", path.display());
            }
        }
        let mut from_older = false;
        // v29: the previous version's settings come first, so the user's latest choices carry over (applying the saved
        // setup first silently dropped the current one)
        if first {
            for name in OLDER_FILES {
                let Ok(text) = std::fs::read_to_string(root.join(name)) else { continue };
                if let Ok(Value::Object(old)) = serde_json::from_str::<Value>(&text) {
                    for (k, v) in old {
                        map.insert(k, v);
                    }
                    from_older = true;
                    log::info!(target: "pk32.settings", "first start: copied the settings in {name}");
                    break;
                }
            }
        }
        if first && !from_older {
            // no older version's settings: the saved setup (presets/my_setup.json)
            if let Some(Value::Object(saved)) = read_preset(root).and_then(|p| p.get("settings").cloned()) {
                for (k, v) in saved {
                    map.insert(k, v);
                }
                from_older = true;
                log::info!(target: "pk32.settings", "first start: used the default setup '{PRESET_NAME}'");
            }
        }
        if first && !from_older {
            // seed from the older versions' settings
            if let Ok(text) = std::fs::read_to_string(root.join("settings.json")) {
                if let Ok(Value::Object(old)) = serde_json::from_str::<Value>(&text) {
                    let mut n = 0;
                    for k in SHARED_KEYS {
                        if let Some(v) = old.get(k) {
                            map.insert(k.to_string(), v.clone());
                            n += 1;
                        }
                    }
                    log::info!(target: "pk32.settings", "first start: copied {n} values from settings.json");
                }
            }
        }
        let mut s = Settings { map, path, dirty: first, rev: 1 };
        if first {
            s.save();
        }
        s
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    pub fn f64(&self, key: &str, default: f64) -> f64 {
        self.map.get(key).and_then(Value::as_f64).unwrap_or(default)
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        match self.map.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
            _ => default,
        }
    }

    pub fn str(&self, key: &str, default: &str) -> String {
        self.map.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
    }

    pub fn set(&mut self, key: &str, value: Value) -> bool {
        if self.map.get(key) == Some(&value) {
            return false;
        }
        self.map.insert(key.to_string(), value);
        self.dirty = true;
        self.rev += 1;
        true
    }

    /// Write the file if something changed (atomically: a crash never leaves half a file).
    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let text = match serde_json::to_string_pretty(&Value::Object(self.map.clone())) {
            Ok(t) => t,
            Err(e) => {
                log::error!(target: "pk32.settings", "cannot encode settings: {e}");
                return;
            }
        };
        match write_atomic(&self.path, text.as_bytes()) {
            Ok(()) => self.dirty = false,
            Err(e) => log::error!(target: "pk32.settings", "cannot save {}: {e}", self.path.display()),
        }
    }
}

/// Write `bytes` beside `path` and rename over it.
/// The saved setup ("My setup"): its name and file (in the PhoneKey folder, next to `profiles\`). v32 renamed it;
/// (an older version kept it under another name; the v32 package copied it here).
pub const PRESET_NAME: &str = "My setup";
pub const PRESET_FILE: &str = "presets/my_setup.json";

/// `presets/my_setup.json`: {"name", "saved", "profile_id", "settings": {...}, "profile": {...}}. None if missing or bad.
pub fn read_preset(root: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(root.join(PRESET_FILE)).ok()?;
    match serde_json::from_str::<Value>(&text).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// Keys a preset never carries (they belong to this PC's window and the UI, not to how the game plays).
pub const PRESET_SKIP: [&str; 10] = ["window", "serial", "dock_tab", "dock_open", "seen_intro", "seen_v28", "seen_v29", "seen_v30", "seen_v32", "mouse_hz_max"];

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pk32-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn first_start_copies_shared_values_from_settings_json() {
        let dir = scratch("seed");
        std::fs::write(dir.join("settings.json"), r#"{"mirror_fps": 120, "ui_tab_play": "camera", "crosshair": "always"}"#)
            .unwrap();
        let s = Settings::load(&dir);
        assert_eq!(s.f64("mirror_fps", 0.0), 120.0);
        assert_eq!(s.str("crosshair", ""), "always");
        assert!(s.get("ui_tab_play").is_none(), "v22-only keys are not copied");
        assert!(dir.join(FILE_NAME).exists(), "the v23 file is written at once");
        // a second start reads the v23 file, not settings.json
        std::fs::write(dir.join("settings.json"), r#"{"mirror_fps": 30}"#).unwrap();
        let s2 = Settings::load(&dir);
        assert_eq!(s2.f64("mirror_fps", 0.0), 120.0);
    }

    #[test]
    fn the_v28_settings_have_their_planned_defaults() {
        let d = defaults();
        // v32: the phone HUD is opt-in for new users (F3 shows it); half size when on, session reports off
        assert_eq!(d["phone_hud"], json!(false));
        assert_eq!(d["hud_key"], json!("f3"));
        assert_eq!(d["hud_corner"], json!("top-center"));
        assert_eq!(d["hud_scale"], json!(0.5));
        assert_eq!(d["frame_stats"], json!(true));
        assert_eq!(d["auto_buffer"], json!(false), "opt-in: off keeps the old fixed buffer");
        assert_eq!(d["session_reports"], json!(false));
        assert_eq!(d["adb_boost"], json!(true));
        assert_eq!(d["wide_relands"], json!(false), "v29 opt-in: off keeps v28's re-lands");
        assert_eq!(d["seen_v29"], json!(false));
        assert_eq!(check("wide_relands", json!(true)), Ok(json!(true)));
        assert!(check("wide_relands", json!(1)).is_err());
        // every key the page may set has a default (a missing default would read as null in the UI)
        for (k, _) in UI_KEYS {
            assert!(d.contains_key(k), "no default for {k}");
        }
    }

    #[test]
    fn the_page_can_only_set_known_keys_with_sound_values() {
        assert!(check("no_such_key", json!(1)).is_err());
        assert!(check("phone_hud", json!(1)).is_err(), "a bool setting takes a bool");
        assert_eq!(check("phone_hud", json!(true)), Ok(json!(true)));
        assert_eq!(check("hud_corner", json!("bottom-right")), Ok(json!("bottom-right")));
        assert!(check("hud_corner", json!("middle")).is_err());
        assert_eq!(check("hud_scale", json!(5)), Ok(json!(2.0)), "clamped to 0.5..2.0");
        assert_eq!(check("hud_scale", json!(0.1)), Ok(json!(0.5)));
        assert_eq!(check("hud_scale", json!(1.25)), Ok(json!(1.25)));
        assert!(check("hud_scale", json!("big")).is_err());
        assert_eq!(check("hud_key", json!(" F4 ")), Ok(json!("f4")), "stored as PhoneKey names keys");
        assert_eq!(check("hud_key", json!("")), Ok(json!("")), "empty: no HUD key");
        assert!(check("hud_key", json!("f8")).is_err(), "F8 is mapping on/off");
        assert!(check("hud_key", json!("not a key")).is_err());
        assert!(check("look_rate_hz", json!(null)).is_err());
        assert_eq!(check("look_rate_hz", json!(500)), Ok(json!(500.0)), "v32: a range 0 (Max) .. 8000");
        assert_eq!(check("look_rate_hz", json!(20000)), Ok(json!(8000.0)));
        assert!(check("crosshair_style", json!("cross_dot")).is_ok());
        assert!(check("crosshair_style", json!("banana")).is_err());
        assert!(check("cursor_style", json!("ring")).is_ok());
        assert_eq!(check("crosshair_thickness", json!(99)), Ok(json!(12.0)));
        assert_eq!(check("auto_buffer", json!(true)), Ok(json!(true)));
        assert_eq!(hud_corner_byte("top-left"), 0);
        assert_eq!(hud_corner_byte("bottom-right"), 3);
        assert_eq!(hud_corner_byte("top-center"), 4);
        assert_eq!(hud_corner_byte("??"), 4);
    }

    #[test]
    fn set_reports_changes_and_save_round_trips() {
        let dir = scratch("set");
        let mut s = Settings::load(&dir);
        assert!(s.set("cursor_speed", json!(2.0)));
        assert!(!s.set("cursor_speed", json!(2.0)), "same value: no change");
        s.save();
        let s2 = Settings::load(&dir);
        assert_eq!(s2.f64("cursor_speed", 0.0), 2.0);
    }
}
