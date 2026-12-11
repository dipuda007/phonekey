//! App-wide settings stored in `settings.json` next to the app (created on first run).
//!
//! Port of `phonekey/settings.py`. Settings are a JSON object (`serde_json::Map`) exactly like the
//! Python dict: keys missing from the file are filled from [`defaults`], unknown keys are kept, and
//! [`save`] writes the same text Python's `json.dump(data, f, indent=2)` writes, so the Python and the
//! Rust version can share the file.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::{paths, pyjson};

const LOG: &str = "phonekey.settings";

/// The settings of a fresh install (Python `DEFAULTS`), in the Python order.
pub fn defaults() -> Map<String, Value> {
    let v = json!({
        "last_profile": "shooter",
        "serial": null,           // pin a device serial when several phones are attached
        "look_rate_hz": 500,      // max camera move messages per second
        "look_recenter_ms": 90,   // mouse resting this long: a wandered camera finger lands on its anchor again
        "seen_help": false,
        "mouse_input": "raw",     // raw: 1:1 mouse counts, no acceleration (what games expect); windows: Windows speed
        "cursor_speed": 1.5,      // phone pixels per mouse count for the phone cursor
        "crosshair": "look",      // green dot in the middle of the phone: off | look (during mouse look) | always
        "crosshair_size": 14,     // diameter in phone pixels
        "crosshair_color": "#07ff18",
        "mirror": false,          // show the phone screen inside PhoneKey (scrcpy); off: play on the phone
        "mirror_size": "720p",    // 720p | 1080p | native (720p: ~20 ms less delay)
        "mirror_fps": 120,        // capture limit; the test game itself renders 60 fps on the test phone
        "mirror_audio": false,    // play the game's sound on the PC
        "mirror_screen_off": false,  // turn the phone's own screen off while mirroring
        "mirror_gpu": true,       // scrcpy 5+: decode the mirror video on the PC's GPU (about half the CPU)
        "phone_buffer_ms": 2.0,   // least time the phone holds touches to smooth USB jitter (0.5-4)
        "touch_timing": "frame",  // frame: phone stamps touches to suit the game's per-frame resampling; classic: its clock at injection
        "touch_backdate_ms": 5.0,  // frame: stamp touches this much earlier (the game's resampling delay)
        "touch_min_gap_ms": 2.0,  // frame: least time between the stamps of two moves (the game skips its resampling under 2 ms)
        "record_camera": false,   // macro recorder (F9): also record the mouse-look camera finger
        "phone_cursor": true,     // small yellow cursor on the phone (and over the mirror)
        "auto_profile": true,     // open the profile of the game that comes to the front on the phone
        "package_profiles": {},   // phone app package -> profile file name (no .json), learned from what you play with
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}


/// Load `settings.json`: the defaults, updated with what the file says (a missing or unreadable file
/// gives the defaults, an unreadable one with a warning in the log).
pub fn load() -> Map<String, Value> {
    load_from(&paths::settings_file())
}

/// Write `settings.json` (a failure is only logged).
pub fn save(data: &Map<String, Value>) {
    save_to(&paths::settings_file(), data);
}

/// [`load`] from another file.
pub fn load_from(path: &Path) -> Map<String, Value> {
    let mut data = defaults();
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(file)) => {
                for (k, v) in file {
                    data.insert(k, v); // an existing key keeps its place, a new one goes last (dict.update)
                }
            }
            Ok(_) => log::warn!(target: LOG, "ignoring bad settings.json: not a JSON object"),
            Err(e) => log::warn!(target: LOG, "ignoring bad settings.json: {e}"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!(target: LOG, "ignoring bad settings.json: {e}"),
    }
    for stale in ["mouse_lock", "pointer_speed"] {
        // keys from older versions
        data.shift_remove(stale);
    }
    let learned = match data.get("package_profiles") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(), // DEFAULTS' own map stays empty
    };
    data.insert("package_profiles".to_string(), Value::Object(learned));
    data
}

/// [`save`] to another file.
pub fn save_to(path: &Path, data: &Map<String, Value>) {
    let text = pyjson::dumps_file(&Value::Object(data.clone()));
    // a temp file moved over the old one: a crash never leaves half a settings.json
    if let Err(e) = pyjson::write_atomic(path, text.as_bytes()) {
        log::warn!(target: LOG, "cannot save settings: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pk-base-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // Python 3.12: json.dumps(DEFAULTS, indent=2) + "\n"
    const DEFAULTS_JSON: &str = include_str!("../testdata/settings_defaults.json");


    #[test]
    fn defaults_are_the_python_defaults() {
        assert_eq!(pyjson::dumps_file(&Value::Object(defaults())), DEFAULTS_JSON);

    }

    #[test]
    fn missing_file_gives_the_defaults() {
        let dir = scratch("missing");
        let data = load_from(&dir.join("nope.json"));
        assert_eq!(data, defaults());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_values_win_missing_keys_are_filled_unknown_keys_are_kept() {
        let dir = scratch("merge");
        let p = dir.join("settings.json");
        std::fs::write(&p, r#"{"cursor_speed": 2.5, "my_new_key": [1, 2], "last_profile": "x"}"#).unwrap();
        let data = load_from(&p);
        assert_eq!(data["cursor_speed"], json!(2.5));
        assert_eq!(data["last_profile"], json!("x"));
        assert_eq!(data["mirror_fps"], json!(120));
        assert_eq!(data["my_new_key"], json!([1, 2]));
        // defaults keep their order, the unknown key goes last
        let keys: Vec<&String> = data.keys().collect();
        assert_eq!(keys[0], "last_profile");
        assert_eq!(keys.last().unwrap().as_str(), "my_new_key");
        assert_eq!(keys.len(), defaults().len() + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_keys_go_and_package_profiles_is_always_a_map() {
        let dir = scratch("stale");
        let p = dir.join("settings.json");
        std::fs::write(&p, r#"{"mouse_lock": true, "pointer_speed": 3, "package_profiles": "oops"}"#).unwrap();
        let data = load_from(&p);
        assert!(!data.contains_key("mouse_lock"));
        assert!(!data.contains_key("pointer_speed"));
        assert_eq!(data["package_profiles"], json!({}));
        std::fs::write(&p, r#"{"package_profiles": {"com.a": "a"}}"#).unwrap();
        assert_eq!(load_from(&p)["package_profiles"], json!({"com.a": "a"}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_files_are_ignored() {
        let dir = scratch("bad");
        let p = dir.join("settings.json");
        for text in ["{not json", "[1, 2]", "", "\"x\""] {
            std::fs::write(&p, text).unwrap();
            assert_eq!(load_from(&p), defaults(), "{text:?}");
        }
        std::fs::write(&p, [0xff, 0xfe, 0x00]).unwrap(); // not UTF-8
        assert_eq!(load_from(&p), defaults());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_writes_python_text_and_round_trips() {
        let dir = scratch("save");
        let p = dir.join("settings.json");
        let mut data = defaults();
        data.insert("serial".into(), json!("ABC123"));
        data.insert("cursor_speed".into(), json!(1.4));
        data.insert("package_profiles".into(), json!({"com.x": "x"}));
        data.insert("note".into(), json!("caf\u{e9}"));
        save_to(&p, &data);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.ends_with("}\r\n")); // text mode on Windows, like Python's file
        let text = text.replace("\r\n", "\n");
        assert!(text.contains("  \"serial\": \"ABC123\",\n"));
        assert!(text.contains("  \"cursor_speed\": 1.4,\n"));
        assert!(text.contains("  \"phone_buffer_ms\": 2.0,\n"));
        assert!(text.contains("  \"note\": \"caf\\u00e9\"\n"));
        assert!(text.contains("  \"package_profiles\": {\n    \"com.x\": \"x\"\n  },\n"));
        assert_eq!(load_from(&p), data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_goes_through_a_temp_file_and_replaces_the_old_text() {
        let dir = scratch("atomic");
        let p = dir.join("settings.json");
        let mut data = defaults();
        save_to(&p, &data);
        let first = std::fs::read(&p).unwrap();
        assert_eq!(first, pyjson::dumps_file(&Value::Object(data.clone())).as_bytes()); // same bytes as a plain write
        data.insert("cursor_speed".into(), json!(1.4));
        save_to(&p, &data);
        assert_ne!(std::fs::read(&p).unwrap(), first);
        assert_eq!(load_from(&p), data);
        assert!(!pyjson::tmp_path(&p).exists(), "the temp file is gone");
        // a stale temp file (a crash while writing) does not matter
        std::fs::write(pyjson::tmp_path(&p), "{half").unwrap();
        save_to(&p, &defaults());
        assert_eq!(load_from(&p), defaults());
        assert!(!pyjson::tmp_path(&p).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_projects_own_settings_file_round_trips_byte_for_byte() {
        // settings.json was written by the Python app: reading and writing it again changes nothing
        let p = paths::settings_file();
        let Ok(text) = std::fs::read_to_string(&p) else { return };
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(pyjson::dumps_file(&v), text);
    }
}
