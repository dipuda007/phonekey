//! A JSON writer that prints exactly what Python's `json.dumps` prints.
//!
//! The Python and the Rust PhoneKey share `settings.json` and the profile files, so Rust must write them
//! in Python's style (and Python's `ensure_ascii=True` and float spelling) or every save would rewrite the
//! whole file for a diff nobody wants:
//!
//! - `indent=2` layout (empty `[]` and `{}` stay on one line), or the one-line `", "` / `": "` layout;
//! - non-ASCII characters (and DEL and control characters) as `\uXXXX`, surrogate pairs above U+FFFF;
//! - floats as Python's `repr`: `1.0`, `0.43`, `1e-05`, `1e+16` (serde_json spells the last two `1e-5`
//!   and `1e16`); integers stay integers.

use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
}

const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

/// `json.dumps(value, indent=indent)`. `None` is Python's default one-line layout.
pub fn dumps(value: &Value, indent: Option<usize>) -> String {
    let mut out = String::new();
    write_value(&mut out, value, indent, 0);
    out
}

/// The text of a file the Python app saves with `json.dump(value, f, indent=2); f.write("\n")`.
/// Python opens those files in text mode, which on Windows ends every line with CR LF, so does this:
/// a profile saved by Rust is then byte for byte what the Python version would have saved.
pub fn dumps_file(value: &Value) -> String {
    let mut s = dumps(value, Some(2));
    s.push('\n');
    s.replace('\n', "\r\n")
}

/// `<file name>.tmp` next to `path`: where [`write_atomic`] writes first.
pub fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Write `data` to `path` so that a crash (or a power cut) leaves either the old file or the new one, never
/// half of one: the bytes go to `<path>.tmp`, are flushed to disk, and the temp file is moved over `path`
/// in one step (`MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`). The content is
/// exactly `data`. On an error the temp file is removed again and `path` is untouched.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = tmp_path(path);
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(std::iter::once(0)).collect() };
    let (from, to) = (wide(&tmp), wide(path));
    // SAFETY: both strings are NUL-terminated UTF-16 and outlive the call.
    let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } != 0;
    if ok {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    let _ = std::fs::remove_file(&tmp);
    Err(err)
}

/// Python's `repr(float)`: the shortest digits that read back as the same number, in fixed notation for
/// exponents -4..15 and in `d.ddde+XX` notation outside it. Non-finite values (which JSON cannot hold)
/// are spelled like Python's `json` does.
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    // Rust's `{:e}` prints the shortest round-trip digits: "-1.2345e-5".
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').expect("exponent form");
    let exp: i32 = exp.parse().expect("exponent digits");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let n = digits.len() as i32;
    let decpt = exp + 1; // the decimal point sits after `decpt` digits
    let mut s = String::from(sign);
    if !(-3..=16).contains(&decpt) {
        // exponent notation: d[.ddd]e+XX
        s.push_str(&digits[..1]);
        if n > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push('e');
        s.push(if exp < 0 { '-' } else { '+' });
        s.push_str(&format!("{:02}", exp.abs()));
    } else if decpt <= 0 {
        s.push_str("0.");
        for _ in 0..(-decpt) {
            s.push('0');
        }
        s.push_str(&digits);
    } else if decpt >= n {
        s.push_str(&digits);
        for _ in 0..(decpt - n) {
            s.push('0');
        }
        s.push_str(".0");
    } else {
        s.push_str(&digits[..decpt as usize]);
        s.push('.');
        s.push_str(&digits[decpt as usize..]);
    }
    s
}

/// A string literal the way `json.dumps(..., ensure_ascii=True)` writes it.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    write_str(&mut out, s);
    out
}

fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn newline(out: &mut String, indent: usize, level: usize) {
    out.push('\n');
    for _ in 0..indent * level {
        out.push(' ');
    }
}

fn write_value(out: &mut String, v: &Value, indent: Option<usize>, level: usize) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            if n.is_f64() {
                out.push_str(&float_repr(n.as_f64().unwrap_or(0.0)));
            } else {
                out.push_str(&n.to_string());
            }
        }
        Value::String(s) => write_str(out, s),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                    if indent.is_none() {
                        out.push(' ');
                    }
                }
                if let Some(n) = indent {
                    newline(out, n, level + 1);
                }
                write_value(out, item, indent, level + 1);
            }
            if let Some(n) = indent {
                newline(out, n, level);
            }
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                    if indent.is_none() {
                        out.push(' ');
                    }
                }
                if let Some(n) = indent {
                    newline(out, n, level + 1);
                }
                write_str(out, k);
                out.push_str(": ");
                write_value(out, item, indent, level + 1);
            }
            if let Some(n) = indent {
                newline(out, n, level);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pk-base-pyjson-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_atomic_creates_and_replaces_without_leaving_the_temp_file() {
        let dir = scratch("atomic");
        let p = dir.join("settings.json");
        write_atomic(&p, b"first\r\n").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"first\r\n");
        write_atomic(&p, b"second, longer than the first").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second, longer than the first");
        write_atomic(&p, b"3").unwrap(); // shorter: nothing of the old text is left
        assert_eq!(std::fs::read(&p).unwrap(), b"3");
        assert!(!tmp_path(&p).exists());
        assert_eq!(tmp_path(&p).file_name().unwrap(), "settings.json.tmp");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_temp_file_from_a_crash_is_overwritten() {
        let dir = scratch("stale");
        let p = dir.join("a.json");
        std::fs::write(&p, b"old").unwrap();
        std::fs::write(tmp_path(&p), b"half of a wri").unwrap(); // a crash left this
        write_atomic(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        assert!(!tmp_path(&p).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_replace_keeps_the_old_file_and_removes_the_temp_file() {
        let dir = scratch("fail");
        let p = dir.join("a.json");
        std::fs::write(&p, b"old").unwrap();
        // read-only: MoveFileEx cannot replace it
        let mut perm = std::fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&p, perm.clone()).unwrap();
        assert!(write_atomic(&p, b"new").is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"old");
        assert!(!tmp_path(&p).exists());
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&p, perm).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_folder_is_an_error_not_a_panic() {
        let dir = scratch("nofolder");
        assert!(write_atomic(&dir.join("nope").join("a.json"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Expected strings below come from Python 3.12: repr(x) / json.dumps(..., indent=2).
    #[test]
    fn floats_are_spelled_like_python() {
        let cases: &[(f64, &str)] = &[
            (1.0, "1.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (0.5, "0.5"),
            (0.43, "0.43"),
            (1.5, "1.5"),
            (20.0, "20.0"),
            (0.37, "0.37"),
            (123456789.123, "123456789.123"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (0.000123, "0.000123"),
            (0.0000123, "1.23e-05"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.5e16, "1.5e+16"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (1e22, "1e+22"),
            (1e-7, "1e-07"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (0.1, "0.1"),
            (0.30000000000000004, "0.30000000000000004"),
            (2.0 / 3.0, "0.6666666666666666"),
            (-2.5, "-2.5"),
            (-1e-10, "-1e-10"),
            (100.0, "100.0"),
            (65535.0, "65535.0"),
            (1e100, "1e+100"),
            (4.35, "4.35"),
            (9007199254740993.0, "9007199254740992.0"),
        ];
        for (f, want) in cases {
            assert_eq!(float_repr(*f), *want, "repr({f:e})");
        }
    }

    #[test]
    fn strings_are_ascii_escaped() {
        assert_eq!(quote("plain"), "\"plain\"");
        assert_eq!(quote("a\"b\\c\n\r\t\u{8}\u{c}"), "\"a\\\"b\\\\c\\n\\r\\t\\b\\f\"");
        assert_eq!(quote("\u{1}\u{1f}\u{7f}"), "\"\\u0001\\u001f\\u007f\"");
        assert_eq!(quote("caf\u{e9} \u{2191}"), "\"caf\\u00e9 \\u2191\"");
        assert_eq!(quote("\u{1F600}"), "\"\\ud83d\\ude00\"");
        assert_eq!(quote("/ ~"), "\"/ ~\"");
    }

    #[test]
    fn indent_two_layout() {
        let v = json!({"a": 1, "b": [1, 2.0, "x"], "c": [], "d": {}, "e": {"f": null, "g": true}, "h": [[1], {"i": 2}]});
        let want = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2.0,\n    \"x\"\n  ],\n  \"c\": [],\n  \"d\": {},\n  \"e\": {\n    \"f\": null,\n    \"g\": true\n  },\n  \"h\": [\n    [\n      1\n    ],\n    {\n      \"i\": 2\n    }\n  ]\n}";
        assert_eq!(dumps(&v, Some(2)), want);
        // saved files are written in text mode: CR LF on Windows, like the ones Python saves
        assert_eq!(dumps_file(&v), format!("{}\r\n", want.replace('\n', "\r\n")));
    }

    #[test]
    fn one_line_layout() {
        let v = json!({"a": 1, "b": [1, 2.5, "x"], "c": [], "d": {}});
        assert_eq!(dumps(&v, None), "{\"a\": 1, \"b\": [1, 2.5, \"x\"], \"c\": [], \"d\": {}}");
        assert_eq!(dumps(&json!([]), Some(2)), "[]");
        assert_eq!(dumps(&json!(null), None), "null");
    }

    #[test]
    fn integers_stay_integers_and_floats_stay_floats() {
        let v: Value = serde_json::from_str("{\"i\": 15, \"f\": 15.0, \"n\": -3, \"e\": 1e-05, \"big\": 18446744073709551615}").unwrap();
        assert_eq!(dumps(&v, None), "{\"i\": 15, \"f\": 15.0, \"n\": -3, \"e\": 1e-05, \"big\": 18446744073709551615}");
    }
}
