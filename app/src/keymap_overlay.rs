//! Key hints: which PC key presses each on-screen button, drawn on the phone as small keycaps (the phone server's
//! `KeymapModel` / `KeymapPainter`).
//!
//! A tap, macro, swipe or wheel control shows its key at its spot; a joystick shows its four keys on a ring around the
//! stick; the camera area shows nothing (its Fire button already shows the mouse button). Labels are short so the
//! keycaps stay small: "LMB", "Shift", "Ctrl", "Space", "↑" ...

use pk_base::protocol::{KeymapItem, KEYMAP_DPAD, KEYMAP_KEY};
use serde_json::Value;

/// A PhoneKey key name as a keycap label (`None`: not shown).
pub fn label(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some((a, b)) = name.split_once(" + ") {
        return Some(format!("{}+{}", label(a)?, label(b)?));
    }
    let fixed = match name {
        "mouse left" => "LMB",
        "mouse right" => "RMB",
        "mouse middle" => "MMB",
        "mouse 4" => "M4",
        "mouse 5" => "M5",
        "wheel up" => "Wh\u{2191}",
        "wheel down" => "Wh\u{2193}",
        "space" => "Space",
        "up" => "\u{2191}",
        "down" => "\u{2193}",
        "left" => "\u{2190}",
        "right" => "\u{2192}",
        "left ctrl" | "right ctrl" => "Ctrl",
        "left alt" | "right alt" => "Alt",
        "left shift" | "right shift" => "Shift",
        "tab" => "Tab",
        "caps lock" => "Caps",
        "return" => "Enter",
        "escape" => "Esc",
        "backspace" => "Bksp",
        "delete" => "Del",
        "insert" => "Ins",
        "home" => "Home",
        "end" => "End",
        "page up" => "PgUp",
        "page down" => "PgDn",
        _ => "",
    };
    if !fixed.is_empty() {
        return Some(fixed.to_string());
    }
    // keypad digits: PhoneKey "[1]" -> "N1"
    if let Some(d) = name.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        return Some(format!("N{d}"));
    }
    // F keys
    let b = name.as_bytes();
    if b.len() >= 2 && b.len() <= 3 && b[0] == b'f' && b[1..].iter().all(u8::is_ascii_digit) {
        return Some(name.to_uppercase());
    }
    if name.chars().count() == 1 {
        return Some(name.to_uppercase());
    }
    Some(name.to_string())
}

fn f(c: &Value, k: &str) -> Option<f64> {
    c.get(k).and_then(Value::as_f64)
}

fn s<'a>(c: &'a Value, k: &str) -> &'a str {
    c.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The overlay's controls for a PhoneKey profile, on a screen `w` x `h` pixels (any rotation; positions are
/// fractions of the screen as in the profile). Hidden controls (`"overlay": false`) are left out.
pub fn items(profile: &Value, w: f64, h: f64) -> Vec<KeymapItem> {
    let mut out = Vec::new();
    let Some(controls) = profile.get("controls").and_then(Value::as_array) else { return out };
    let (w, h) = if w > 0.0 && h > 0.0 { (w, h) } else { (2400.0, 1080.0) };
    for c in controls {
        if c.get("overlay").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let (Some(x), Some(y)) = (f(c, "x"), f(c, "y")) else { continue };
        match s(c, "type") {
            "tap" | "macro" | "swipe" | "wheel" => {
                if let Some(l) = label(s(c, "key")) {
                    out.push(KeymapItem { kind: KEYMAP_KEY, x, y, r: 0.0, labels: vec![l] });
                }
            }
            "joystick" => {
                // PhoneKey's joystick radius is a fraction of the screen height (short side); the hint ring's radius is
                // sent as a fraction of the width
                let r = f(c, "radius").unwrap_or(0.13) * w.min(h) / w.max(1.0);
                let labels: Vec<String> = ["up", "left", "right", "down"]
                    .iter()
                    .map(|k| label(s(c, k)).unwrap_or_default())
                    .collect();
                if labels.iter().any(|l| !l.is_empty()) {
                    out.push(KeymapItem { kind: KEYMAP_DPAD, x, y, r, labels });
                }
            }
            // the camera area shows nothing (its Fire button shows the mouse button above)
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn labels_are_short_keycap_names() {
        assert_eq!(label("mouse left").as_deref(), Some("LMB"));
        assert_eq!(label("mouse 5").as_deref(), Some("M5"));
        assert_eq!(label("space").as_deref(), Some("Space"));
        assert_eq!(label("left ctrl").as_deref(), Some("Ctrl"));
        assert_eq!(label("caps lock").as_deref(), Some("Caps"));
        assert_eq!(label("up").as_deref(), Some("\u{2191}"));
        assert_eq!(label("q").as_deref(), Some("Q"));
        assert_eq!(label("`").as_deref(), Some("`"));
        assert_eq!(label("[1]").as_deref(), Some("N1"));
        assert_eq!(label("f12").as_deref(), Some("F12"));
        assert_eq!(label("left ctrl + 1").as_deref(), Some("Ctrl+1"));
        assert_eq!(label(""), None);
    }

    #[test]
    fn items_from_a_profile() {
        let p = json!({"controls": [
            {"type": "look", "x": 0.55, "y": 0.62},
            {"type": "tap", "key": "mouse left", "x": 0.8256, "y": 0.721},
            {"type": "tap", "key": "f", "x": 0.7, "y": 0.58},
            {"type": "tap", "key": "g", "x": 0.6, "y": 0.5, "overlay": false},
            {"type": "macro", "key": "mouse 5", "x": 0.59, "y": 0.61},
            {"type": "joystick", "x": 0.1759, "y": 0.7879, "radius": 0.1618, "up": "w", "left": "a", "down": "s", "right": "d"}
        ]});
        let it = items(&p, 2400.0, 1080.0);
        assert_eq!(it.len(), 4, "camera and hidden control left out");
        assert_eq!(it[0].labels, vec!["LMB"]);
        assert_eq!(it[1].labels, vec!["F"]);
        assert_eq!(it[2].labels, vec!["M5"]);
        assert_eq!(it[3].kind, KEYMAP_DPAD);
        assert_eq!(it[3].labels, vec!["W", "A", "D", "S"]);
        assert!((it[3].r - 0.1618 * 1080.0 / 2400.0).abs() < 1e-9);
    }
}
