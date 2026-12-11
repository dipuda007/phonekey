//! Reading control settings the way the Python mapper reads its dicts: `d.get(key, default)`,
//! `float(..)`, `bool(..)` and `x or default`. Controls are `serde_json::Value` objects.

use serde_json::Value;

/// Python truthiness of a JSON value.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `float(v)`: numbers, booleans and numeric strings (None for anything else).
pub(crate) fn to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `float(d.get(key, default))` (a missing or unreadable value gives `default`; Python would raise).
pub(crate) fn float(d: &Value, key: &str, default: f64) -> f64 {
    d.get(key).and_then(to_f64).unwrap_or(default)
}

/// `float(d.get(key, default) or default)`: a zero, empty or null value also gives `default`.
pub(crate) fn float_or(d: &Value, key: &str, default: f64) -> f64 {
    match d.get(key) {
        Some(v) if truthy(v) => to_f64(v).unwrap_or(default),
        _ => default,
    }
}

/// `int(d.get(key, default) or default)` (floats cut towards zero like Python's `int()`).
pub(crate) fn int_or(d: &Value, key: &str, default: i64) -> i64 {
    match d.get(key) {
        Some(v) if truthy(v) => to_f64(v).map_or(default, |f| f as i64),
        _ => default,
    }
}

/// `bool(d.get(key, default))`.
pub(crate) fn boolean(d: &Value, key: &str, default: bool) -> bool {
    d.get(key).map_or(default, truthy)
}

/// `d.get(key, default)` for a value that is compared with strings: a missing key gives `default`,
/// a value that is not a string compares unequal to every string (so it gives "").
pub(crate) fn string<'a>(d: &'a Value, key: &str, default: &'a str) -> &'a str {
    match d.get(key) {
        None => default,
        Some(Value::String(s)) => s,
        Some(_) => "",
    }
}

/// `d.get(key)` when it is a non-empty string (a key name): the `if self.d.get("key")` test of the bound keys.
pub(crate) fn key_name(d: &Value, key: &str) -> Option<String> {
    match d.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Python `round(x, 4)` (the correctly rounded decimal, ties to even like Python).
pub(crate) fn round4(x: f64) -> f64 {
    format!("{x:.4}").parse().unwrap_or(x)
}

/// `d.get("label") or d["type"]`: the name of a control (owner of its fingers, shown in the UI).
pub(crate) fn control_name(d: &Value) -> String {
    match d.get("label") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(v) if truthy(v) => match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        },
        _ => match d.get("type") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn python_truthiness() {
        assert!(!truthy(&json!(null)));
        assert!(!truthy(&json!(0)));
        assert!(!truthy(&json!(0.0)));
        assert!(!truthy(&json!("")));
        assert!(!truthy(&json!([])));
        assert!(truthy(&json!(0.5)));
        assert!(truthy(&json!("a")));
        assert!(truthy(&json!([0])));
    }

    #[test]
    fn float_and_or() {
        let d = json!({"a": 2, "b": null, "c": 0, "d": "1.5"});
        assert_eq!(float(&d, "a", 9.0), 2.0);
        assert_eq!(float(&d, "b", 9.0), 9.0);
        assert_eq!(float(&d, "c", 9.0), 0.0);
        assert_eq!(float(&d, "d", 9.0), 1.5);
        assert_eq!(float(&d, "missing", 9.0), 9.0);
        assert_eq!(float_or(&d, "c", 9.0), 9.0);
        assert_eq!(float_or(&d, "a", 9.0), 2.0);
        assert_eq!(int_or(&json!({"n": 3.9}), "n", 0), 3);
        assert_eq!(int_or(&json!({"n": -1.5}), "n", 0), -1);
    }

    #[test]
    fn round4_is_pythons_round() {
        assert_eq!(round4(0.123456), 0.1235);
        assert_eq!(round4(2.0), 2.0);
        assert_eq!(round4(0.00005), 0.0001); // 0.00005 is a hair above its decimal: Python gives 0.0001
        assert_eq!(round4(-0.00001), -0.0);
        assert_eq!(round4(1.00005), 1.0001);
    }

    #[test]
    fn names() {
        assert_eq!(control_name(&json!({"type": "tap", "label": ""})), "tap");
        assert_eq!(control_name(&json!({"type": "tap", "label": "Fire"})), "Fire");
        assert_eq!(control_name(&json!({"type": "look"})), "look");
    }
}
