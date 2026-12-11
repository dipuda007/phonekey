//! Profiles: one JSON file per game in `profiles\`.
//!
//! Port of `phonekey/profiles.py`. A profile is a `serde_json::Value` (an object) exactly like the
//! Python dict, so fields this version does not know survive a load and save, and the Python and Rust
//! versions read each other's files. Files are written the way Python writes them
//! (see [`crate::pyjson::dumps_file`]).
//!
//! Positions (x, y) are fractions of the phone screen (0..1, landscape as the game shows it).
//! Sizes (size, radius, range) are fractions of the screen's short side, so circles stay round
//! on any aspect ratio.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::{paths, pyjson};

/// The control types, in the order of Python's `CONTROL_DEFAULTS`.
pub const CONTROL_KINDS: [&str; 5] = ["tap", "joystick", "look", "android_key", "macro"];

/// Python `CONTROL_TITLES`: the name of each control type in the UI.
pub const CONTROL_TITLES: [(&str, &str); 5] = [
    ("tap", "Tap"),
    ("joystick", "Joystick"),
    ("look", "Mouse look"),
    ("android_key", "Android key"),
    ("macro", "Macro"),
];

/// Python `TAP_MODES`.
pub const TAP_MODES: [&str; 4] = ["hold", "tap", "toggle", "repeat"];

/// The UI title of a control type (`CONTROL_TITLES[kind]`).
pub fn control_title(kind: &str) -> Option<&'static str> {
    CONTROL_TITLES.iter().find(|(k, _)| *k == kind).map(|(_, t)| *t)
}

fn object(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Python `CONTROL_DEFAULTS[kind]`: the fields (and their order) of a new control of this type, without
/// the `"type"` field. `None` for an unknown type.
pub fn control_defaults(kind: &str) -> Option<Map<String, Value>> {
    let v = match kind {
        "tap" => json!({
            "key": null, "x": 0.5, "y": 0.5, "mode": "hold", "size": 0.05, "label": "",
            "rate": 15, "repeat_count": 0, "aim_drag": false, "recenter_camera": false}),
        "joystick" => json!({
            "x": 0.15, "y": 0.72, "radius": 0.13, "up": "w", "left": "a", "down": "s", "right": "d",
            "modifier_key": null, "modifier_scale": 0.5, "label": "Move"}),
        "look" => json!({
            "x": 0.62, "y": 0.42, "range": 1.0, "offscreen": true, "sens_x": 1.0, "sens_y": 1.0,
            "invert_y": false, "far_damping": 0.0, "far_curve": null, "start_kick": 0.0, "style": "phonekey",
            "label": "Camera"}),
        "android_key" => json!({
            "key": null, "x": 0.05, "y": 0.08, "android_key": "BACK", "label": ""}),
        "macro" => json!({
            "key": null, "x": 0.5, "y": 0.15, "steps": [], "release_steps": [], "label": "",
            "recenter_camera": false, "play": "once"}),
        _ => return None,
    };
    Some(object(v))
}

/// Python `PROFILE_DEFAULTS`: the fields of an empty profile, in order.
pub fn profile_defaults() -> Map<String, Value> {
    object(json!({
        "name": "Untitled",
        "look_toggle_key": "`",
        "free_cursor_key": "left alt",
        "lock_key": "f6",
        "aspect": [2400, 1080],
        "controls": [],
    }))
}

/// A new control of type `kind` with the defaults, at (x, y) when given. (An unknown type gives just
/// `{"type": kind}`; Python would raise a KeyError.)
pub fn new_control(kind: &str, x: Option<f64>, y: Option<f64>) -> Value {
    let mut c = Map::new();
    c.insert("type".to_string(), json!(kind));
    for (k, v) in control_defaults(kind).unwrap_or_default() {
        c.insert(k, v);
    }
    if let Some(x) = x {
        c.insert("x".to_string(), json!(x));
    }
    if let Some(y) = y {
        c.insert("y".to_string(), json!(y));
    }
    Value::Object(c)
}

/// Fill a loaded profile with the defaults: missing profile fields and missing control fields get their
/// default, fields this version does not know are kept, controls of an unknown type are dropped.
pub fn normalize(data: &Value) -> Value {
    let mut p = profile_defaults();
    if let Some(m) = data.as_object() {
        for (k, v) in m {
            p.insert(k.clone(), v.clone());
        }
    }
    let mut controls = Vec::new();
    if let Some(Value::Array(items)) = p.get("controls") {
        for c in items {
            let Some(cm) = c.as_object() else { continue };
            let Some(kind) = cm.get("type").and_then(Value::as_str) else { continue };
            let Some(defaults) = control_defaults(kind) else { continue };
            let mut merged = Map::new();
            merged.insert("type".to_string(), json!(kind));
            for (k, v) in defaults {
                merged.insert(k, v);
            }
            for (k, v) in cm {
                merged.insert(k.clone(), v.clone());
            }
            controls.push(Value::Object(merged));
        }
    }
    p.insert("controls".to_string(), Value::Array(controls));
    Value::Object(p)
}

/// A new profile called `name` with a joystick and a mouse look control.
pub fn new_profile(name: &str) -> Value {
    let mut p = normalize(&json!({"name": name}));
    if let Some(m) = p.as_object_mut() {
        m.insert("controls".to_string(), json!([new_control("joystick", None, None), new_control("look", None, None)]));
    }
    p
}

/// The Android package of the game a profile is made for (it opens by itself when that game is in front on
/// the phone): the profile's optional "package" field, else None.
pub fn profile_package(profile: &Value) -> Option<String> {
    match profile.as_object()?.get("package") {
        Some(Value::String(package)) if !package.trim().is_empty() => Some(package.trim().to_string()),
        _ => None,
    }
}

/// [`profile_package`] of a profile file, read as it is (None if it cannot be read).
pub fn file_package(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    profile_package(&v)
}

/// The profile files in `profiles\` (the folder is created if missing), sorted by name without case.
pub fn list_profiles() -> Vec<PathBuf> {
    list_profiles_in(&paths::profile_dir())
}

/// [`list_profiles`] for another folder.
pub fn list_profiles_in(dir: &Path) -> Vec<PathBuf> {
    let _ = std::fs::create_dir_all(dir);
    let mut found: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
            .collect(),
        Err(_) => Vec::new(),
    };
    let key = |p: &PathBuf| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    found.sort_by_key(key);
    found
}

/// Read a profile file and [`normalize`] it.
pub fn load(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if !v.is_object() {
        return Err(format!("{}: a profile must be a JSON object", path.display()));
    }
    Ok(normalize(&v))
}

/// Write a profile file (to `<file>.tmp` first, then moved over the old one, so a crash never leaves half
/// a profile; see [`pyjson::write_atomic`]). The text is what Python's `json.dump(profile, f, indent=2)` writes.
pub fn save(profile: &Value, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    pyjson::write_atomic(path, pyjson::dumps_file(profile).as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// A file name stem for a profile name: lowercase letters and digits, runs of anything else become one
/// underscore, none at the ends ("profile" if nothing is left).
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut pending = false; // a run of other characters waits to become an underscore
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending && !slug.is_empty() {
                slug.push('_');
            }
            pending = false;
            slug.push(c);
        } else {
            pending = true;
        }
    }
    if slug.is_empty() { "profile".to_string() } else { slug }
}

/// A file path for a profile called `name` that does not clash with another profile.
pub fn path_for(name: &str, current: Option<&Path>) -> PathBuf {
    path_for_in(&paths::profile_dir(), name, current)
}

/// [`path_for`] in another folder.
pub fn path_for_in(dir: &Path, name: &str, current: Option<&Path>) -> PathBuf {
    let base = slugify(name);
    let mut candidate = dir.join(format!("{base}.json"));
    let mut n = 2;
    while candidate.exists() && !current.is_some_and(|c| same_path(c, &candidate)) {
        candidate = dir.join(format!("{base}_{n}.json"));
        n += 1;
    }
    candidate
}

/// Windows paths compare without case and with either slash.
fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pk-base-profiles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const NOTES: &str = "A shooter layout for com.example.shooter on a 20:9 phone. Check positions with F2 + F5.";

    // ---- the package a profile is made for ----

    #[test]
    fn explicit_field() {
        assert_eq!(profile_package(&json!({"package": "org.example.game"})).as_deref(), Some("org.example.game"));
        assert_eq!(profile_package(&json!({"package": " org.example.game "})).as_deref(), Some("org.example.game"));
        // the field wins over what the notes say
        assert_eq!(
            profile_package(&json!({"package": "org.example.game", "notes": NOTES})).as_deref(),
            Some("org.example.game")
        );
    }

    #[test]
    fn no_package() {
        for profile in [
            json!({}),
            json!({"name": "x"}),
            json!({"notes": ""}),
            json!({"notes": null}),
            json!({"package": ""}),
            json!({"package": 5}),
            json!({"notes": NOTES}), // notes never name the package
            json!({"notes": "Use Minecraft's joystick + 'split controls' touch option."}),
        ] {
            assert_eq!(profile_package(&profile), None, "{profile}");
        }
        for broken in [json!(null), json!([]), json!("com.example.shooter")] {
            assert_eq!(profile_package(&broken), None);
        }
    }

    #[test]
    fn loading_a_profile_never_adds_a_package_field() {
        // saving after a load must not write "package" into a profile that had none (the user's own files)
        assert!(normalize(&json!({"name": "x", "notes": NOTES})).get("package").is_none());
        assert!(new_profile("x").get("package").is_none());
        assert_eq!(profile_package(&normalize(&json!({"name": "x", "notes": NOTES}))), None);
    }

    #[test]
    fn file_package_reads_files() {
        let folder = scratch("filepackage");
        let w = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
        w("notes.json", &serde_json::to_string(&json!({"name": "n", "notes": NOTES})).unwrap());
        w("field.json", &serde_json::to_string(&json!({"name": "f", "package": "a.b"})).unwrap());
        w("none.json", &serde_json::to_string(&json!({"name": "x"})).unwrap());
        w("broken.json", "{not json");
        w("list.json", "[1, 2]");
        assert_eq!(file_package(&folder.join("field.json")).as_deref(), Some("a.b"));
        for name in ["notes.json", "none.json", "broken.json", "list.json", "missing.json"] {
            assert_eq!(file_package(&folder.join(name)), None, "{name}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    // ---- profiles.py itself ----

    #[test]
    fn new_control_has_the_defaults_and_the_position() {
        let c = new_control("tap", Some(0.1), Some(0.2));
        let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["type", "key", "x", "y", "mode", "size", "label", "rate", "repeat_count", "aim_drag", "recenter_camera"]
        );
        assert_eq!(c["x"], json!(0.1));
        assert_eq!(c["y"], json!(0.2));
        assert_eq!(c["type"], json!("tap"));
        assert_eq!(c["rate"], json!(15));
        let c = new_control("look", None, None);
        assert_eq!(c["x"], json!(0.62));
        assert_eq!(c["style"], json!("phonekey"));
        assert_eq!(c["range"], json!(1.0));
        for kind in CONTROL_KINDS {
            let c = new_control(kind, None, None);
            assert_eq!(c["type"], json!(kind));
            assert!(control_title(kind).is_some());
        }
        assert_eq!(control_title("look"), Some("Mouse look"));
        assert_eq!(control_title("nope"), None);
    }

    #[test]
    fn normalize_fills_defaults_keeps_unknown_fields_and_drops_unknown_controls() {
        let p = normalize(&json!({
            "name": "Game", "extra": {"a": 1}, "notes": "n",
            "controls": [
                {"type": "tap", "key": "space", "x": 0.3, "custom": true},
                {"type": "bogus", "x": 1},
                {"x": 0.9},
                "not a control",
                {"type": "joystick"},
            ]
        }));
        assert_eq!(p["name"], json!("Game"));
        assert_eq!(p["lock_key"], json!("f6"));
        assert_eq!(p["aspect"], json!([2400, 1080]));
        assert_eq!(p["extra"], json!({"a": 1}));
        let controls = p["controls"].as_array().unwrap();
        assert_eq!(controls.len(), 2);
        assert_eq!(controls[0]["key"], json!("space"));
        assert_eq!(controls[0]["x"], json!(0.3));
        assert_eq!(controls[0]["y"], json!(0.5));
        assert_eq!(controls[0]["custom"], json!(true));
        assert_eq!(controls[1]["radius"], json!(0.13));
        // key order: profile defaults first, then what the file adds
        let keys: Vec<&str> = p.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["name", "look_toggle_key", "free_cursor_key", "lock_key", "aspect", "controls", "extra", "notes"]);
        // control keys: type, the defaults, then extras
        let keys: Vec<&str> = controls[0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys[0], "type");
        assert_eq!(*keys.last().unwrap(), "custom");
    }

    #[test]
    fn normalize_is_idempotent() {
        let p = normalize(&json!({"name": "G", "controls": [{"type": "look"}, {"type": "macro", "steps": [1]}]}));
        assert_eq!(normalize(&p), p);
    }

    #[test]
    fn new_profile_has_a_joystick_and_a_look() {
        let p = new_profile("My Game");
        assert_eq!(p["name"], json!("My Game"));
        let kinds: Vec<&str> = p["controls"].as_array().unwrap().iter().map(|c| c["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["joystick", "look"]);
    }

    #[test]
    fn slugify_and_path_for() {
        assert_eq!(slugify("Space Shooter X!"), "space_shooter_x");
        assert_eq!(slugify("  --Hello__World--  "), "hello_world");
        assert_eq!(slugify("!!!"), "profile");
        assert_eq!(slugify(""), "profile");
        assert_eq!(slugify("COD: Mobile (2024)"), "cod_mobile_2024");
        assert_eq!(slugify("\u{e9}t\u{e9}"), "t");
        let dir = scratch("pathfor");
        assert_eq!(path_for_in(&dir, "My Game", None), dir.join("my_game.json"));
        std::fs::write(dir.join("my_game.json"), "{}").unwrap();
        assert_eq!(path_for_in(&dir, "My Game", None), dir.join("my_game_2.json"));
        std::fs::write(dir.join("my_game_2.json"), "{}").unwrap();
        assert_eq!(path_for_in(&dir, "My Game", None), dir.join("my_game_3.json"));
        // renaming a profile onto itself keeps its own file
        assert_eq!(path_for_in(&dir, "My Game", Some(&dir.join("my_game.json"))), dir.join("my_game.json"));
        assert_eq!(path_for_in(&dir, "My Game", Some(&dir.join("MY_GAME.JSON"))), dir.join("my_game.json"));
        assert_eq!(path_for_in(&dir, "My Game", Some(&dir.join("other.json"))), dir.join("my_game_3.json"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_sorts_by_stem_without_case_and_creates_the_folder() {
        let dir = scratch("list").join("profiles");
        assert!(list_profiles_in(&dir).is_empty());
        assert!(dir.is_dir());
        for name in ["b.json", "A.json", "c_2.json", "c.json", "notes.txt", "d.tmp"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        let names: Vec<String> =
            list_profiles_in(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["A.json", "b.json", "c.json", "c_2.json"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = scratch("saveload");
        let path = dir.join("sub").join("g.json");
        let mut p = new_profile("G\u{e9}");
        p["controls"][0]["x"] = json!(0.25);
        p["notes"] = json!("line\nbreak");
        save(&p, &path).unwrap();
        assert!(!path.with_extension("tmp").exists());
        assert!(!pyjson::tmp_path(&path).exists(), "the temp file is moved over the profile, not left behind");
        assert_eq!(std::fs::read(&path).unwrap(), pyjson::dumps_file(&p).as_bytes(), "same bytes as before");
        assert_eq!(load(&path).unwrap(), normalize(&p));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("{\r\n  \"name\": \"G\\u00e9\",\r\n"), "{text}");
        assert!(text.ends_with("}\r\n"));
        assert!(text.contains("\"notes\": \"line\\nbreak\""));
        // saving over an existing file replaces it
        p["name"] = json!("Second");
        save(&p, &path).unwrap();
        assert_eq!(load(&path).unwrap()["name"], json!("Second"));
        // bad files are an error, not a crash
        std::fs::write(dir.join("bad.json"), "{nope").unwrap();
        assert!(load(&dir.join("bad.json")).is_err());
        std::fs::write(dir.join("list.json"), "[1]").unwrap();
        assert!(load(&dir.join("list.json")).is_err());
        assert!(load(&dir.join("missing.json")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_projects_own_profiles_round_trip_byte_for_byte() {
        // The profiles in the project folder were written by the Python app: loading and saving them again
        // must give the same bytes (indent, escapes, float spelling, key order).
        let mut checked = 0;
        for path in list_profiles_in(&paths::profile_dir()) {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(pyjson::dumps_file(&v), text, "{}", path.display());
            // and through normalize, which only adds missing fields: those files already have them all
            let loaded = load(&path).unwrap();
            let again = serde_json::from_str::<Value>(&pyjson::dumps_file(&loaded)).unwrap();
            assert_eq!(normalize(&again), loaded);
            checked += 1;
        }
        assert!(checked > 0, "no profiles found in {}", paths::profile_dir().display());
    }
}
