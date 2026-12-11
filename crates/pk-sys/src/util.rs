//! Small helpers that make Rust behave like the Python the app was written in: `round()` goes to the
//! even number on a tie, `{:g}` formatting, `==` on JSON numbers (1 == 1.0), and `dict.get` on `serde_json` values.

use serde_json::{Map, Value};

/// Python `round(x)` for a float: nearest integer, ties to even.
pub fn round_i(x: f64) -> i32 {
    x.round_ties_even() as i32
}

/// Python `round(x, ndigits)` for a float: the correctly rounded decimal, read back as a float.
pub fn py_round(x: f64, ndigits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.ndigits$}").parse::<f64>().unwrap_or(x)
}

/// `lo if v < lo else hi if v > hi else v`
pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Python `format(x, "g")` (six significant digits, no trailing zeros).
pub fn fmt_g(x: f64) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if !x.is_finite() {
        return if x.is_nan() { "nan".into() } else if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sci = format!("{x:.5e}"); // d.ddddde<exp>
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..6).contains(&exp) {
        let decimals = (5 - exp).max(0) as usize;
        strip_zeros(&format!("{x:.decimals$}"))
    } else {
        let mant = strip_zeros(mant);
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mant}e{sign}{:02}", exp.abs())
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() }
}

/// What `fmt.format(value)` gave in Python for the formats the sidebar uses: "{:.2f}", "{:.0f} px", or plain
/// text ("off", "unlimited").
pub fn format_value(fmt: &str, v: f64) -> String {
    if let Some(start) = fmt.find("{:.") {
        let rest = &fmt[start + 3..];
        if let Some(end) = rest.find("f}") {
            if let Ok(p) = rest[..end].parse::<usize>() {
                return format!("{}{v:.p$}{}", &fmt[..start], &rest[end + 2..]);
            }
        }
    }
    fmt.to_string()
}

// ---- JSON like a Python dict ----------------------------------------------------------------

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `float(d.get(key, default))`: numbers, numeric strings and booleans count; anything else is the default.
pub fn jf(d: &Value, key: &str, default: f64) -> f64 {
    d.get(key).and_then(to_f64).unwrap_or(default)
}

pub fn to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `bool(d.get(key, default))`
pub fn jb(d: &Value, key: &str, default: bool) -> bool {
    d.get(key).map_or(default, truthy)
}

/// `d.get(key)` as a string (None when missing, null or not a string).
pub fn js<'a>(d: &'a Value, key: &str) -> Option<&'a str> {
    d.get(key).and_then(Value::as_str)
}

/// `str(d.get(key) or "")`
pub fn js_or_empty(d: &Value, key: &str) -> String {
    match d.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(v) if truthy(v) => match v {
            Value::Number(n) => n.to_string(),
            other => other.to_string(),
        },
        _ => String::new(),
    }
}

/// `settings.get(key, default)` for a map.
pub fn mf(m: &Map<String, Value>, key: &str, default: f64) -> f64 {
    m.get(key).and_then(to_f64).unwrap_or(default)
}

pub fn mb(m: &Map<String, Value>, key: &str, default: bool) -> bool {
    m.get(key).map_or(default, truthy)
}

pub fn ms<'a>(m: &'a Map<String, Value>, key: &str, default: &'a str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or(default)
}

/// Python `a == b` for JSON values: 1 equals 1.0, objects ignore key order.
pub fn py_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => x == y,
        },
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        (Value::Bool(x), Value::Number(y)) | (Value::Number(y), Value::Bool(x)) => {
            y.as_f64() == Some(if *x { 1.0 } else { 0.0 })
        }
        _ => a == b,
    }
}

/// A JSON number the way Python would hold the float.
pub fn num(x: f64) -> Value {
    serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rounds_like_python() {
        assert_eq!(round_i(2.5), 2);
        assert_eq!(round_i(3.5), 4);
        assert_eq!(round_i(-0.5), 0);
        assert_eq!(py_round(0.1 + 0.2, 4), 0.3);
        assert_eq!(py_round(0.35, 1), 0.3); // 0.35 is below the tie in binary
        assert_eq!(py_round(2.675, 2), 2.67);
        assert_eq!(py_round(1.23456, 4), 1.2346);
    }

    #[test]
    fn g_format() {
        assert_eq!(fmt_g(1.0), "1");
        assert_eq!(fmt_g(0.43), "0.43");
        assert_eq!(fmt_g(1.5), "1.5");
        assert_eq!(fmt_g(10.0), "10");
        assert_eq!(fmt_g(2.0), "2");
        assert_eq!(fmt_g(0.0), "0");
        assert_eq!(fmt_g(123456.0), "123456");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(0.0001), "0.0001");
        assert_eq!(fmt_g(0.00001), "1e-05");
        assert_eq!(fmt_g(0.123456789), "0.123457");
    }

    #[test]
    fn value_formats() {
        assert_eq!(format_value("{:.2f}", 1.0), "1.00");
        assert_eq!(format_value("{:.0f} px", 20.0), "20 px");
        assert_eq!(format_value("off", 3.0), "off");
        assert_eq!(format_value("{:.3f}", 0.05), "0.050");
    }

    #[test]
    fn json_equality_is_numeric() {
        assert!(py_eq(&json!({"a": 1, "b": [1, 2.0]}), &json!({"b": [1.0, 2], "a": 1.0})));
        assert!(!py_eq(&json!({"a": 1}), &json!({"a": 2})));
        assert!(!py_eq(&json!("1"), &json!(1)));
    }
}
