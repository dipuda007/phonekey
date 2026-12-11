//! Where PhoneKey keeps its files (port of `phonekey/paths.py`).
//!
//! The project folder ("root") is the folder of the running exe: `profiles\`, `settings.json`, `tools\`
//! (adb, scrcpy) live there, shared with the Python version. When the exe sits deeper (`cargo run` and
//! `cargo test` run from `rust\target\...`) the folder is searched upwards for the one that has a
//! `profiles` subfolder. The Rust log is `phonekey-rust.log`: `phonekey.log` belongs to the Python app.
//!
//! The phone server jar is not read from `bin\` but carried inside the exe (the server speaks one
//! protocol version, so each exe brings the server it was built with). `server_jar()` writes it to
//! `%LOCALAPPDATA%\PhoneKey\` once, so adb can push it from a real file.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The phone server, embedded at build time (`bin\phonekey-server.jar` in the project root).
static SERVER_JAR_BYTES: &[u8] = include_bytes!("../../../bin/phonekey-server.jar");

/// The project folder (see the module docs). Computed once.
pub fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        // (no canonicalize(): on Windows it adds a `\\?\` prefix that adb and the log would show)
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        find_root(&exe_dir)
    })
}

/// `start` itself if it has a `profiles` subfolder, else the nearest parent that has one, else `start`.
fn find_root(start: &Path) -> PathBuf {
    start
        .ancestors()
        .find(|dir| dir.join("profiles").is_dir())
        .unwrap_or(start)
        .to_path_buf()
}

/// `profiles\`: one JSON file per game.
pub fn profile_dir() -> PathBuf {
    root().join("profiles")
}

/// `settings.json` (shared with the Python version).
pub fn settings_file() -> PathBuf {
    root().join("settings.json")
}

/// `phonekey-rust.log`.
pub fn log_file() -> PathBuf {
    root().join("phonekey-rust.log")
}

/// `tools\`: `platform-tools\adb.exe`, scrcpy.
pub fn tools_dir() -> PathBuf {
    root().join("tools")
}

/// The phone server jar as a real file: `%LOCALAPPDATA%\PhoneKey\phonekey-server-<size>-<hash>.jar`,
/// written from the embedded copy when missing or of a different size. The name carries size and hash,
/// so different builds (different protocol versions) keep their own file and run side by side.
pub fn server_jar() -> Result<PathBuf, String> {
    let dir = match std::env::var_os("LOCALAPPDATA") {
        Some(base) if !base.is_empty() => PathBuf::from(base).join("PhoneKey"),
        _ => std::env::temp_dir().join("PhoneKey"),
    };
    write_server_jar(&dir, SERVER_JAR_BYTES)
}

/// A simple, stable hash of the jar (FNV-1a, 64 bit) for the file name.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn write_server_jar(dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let name = format!("phonekey-server-{}-{:016x}.jar", bytes.len(), fnv1a(bytes));
    let path = dir.join(name);
    if std::fs::metadata(&path).map(|m| m.len() == bytes.len() as u64).unwrap_or(false) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // Write beside it and rename, so a second PhoneKey starting at the same time never sees half a jar.
    let tmp = dir.join(format!("{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        // Another instance may have put the same jar there and have it open: that is fine.
        if !std::fs::metadata(&path).map(|m| m.len() == bytes.len() as u64).unwrap_or(false) {
            return Err(format!("cannot write {}: {e}", path.display()));
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pk-base-paths-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn root_is_the_project_folder_when_run_from_cargo() {
        // cargo test runs from target\debug\deps: the root is found by its profiles folder
        assert!(root().join("profiles").is_dir(), "root = {}", root().display());
        assert_eq!(profile_dir(), root().join("profiles"));
        assert_eq!(settings_file(), root().join("settings.json"));
        assert_eq!(tools_dir(), root().join("tools"));
        assert!(root().join("server").is_dir(), "the phone helper source lives in the root");
    }

    #[test]
    fn log_file_is_not_the_python_log() {
        assert_eq!(log_file().file_name().unwrap(), "phonekey-rust.log");
    }

    #[test]
    fn find_root_walks_up_to_profiles_and_falls_back() {
        let top = scratch("root");
        std::fs::create_dir_all(top.join("profiles")).unwrap();
        let deep = top.join("rust").join("target").join("debug");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(find_root(&deep), top);
        assert_eq!(find_root(&top), top);
        // nothing above has a profiles folder: the start folder itself
        let lonely = scratch("lonely");
        let inner = lonely.join("a");
        std::fs::create_dir_all(&inner).unwrap();
        if !lonely.ancestors().any(|d| d.join("profiles").is_dir()) {
            assert_eq!(find_root(&inner), inner);
        }
        // a nearer profiles folder wins over a farther one
        std::fs::create_dir_all(deep.join("profiles")).unwrap();
        assert_eq!(find_root(&deep), deep);
        let _ = std::fs::remove_dir_all(&top);
        let _ = std::fs::remove_dir_all(&lonely);
    }

    #[test]
    fn jar_is_embedded_and_written_once() {
        assert!(SERVER_JAR_BYTES.starts_with(b"PK"), "a zip/jar file");
        let dir = scratch("jar");
        let p = write_server_jar(&dir, SERVER_JAR_BYTES).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with(&format!("phonekey-server-{}-", SERVER_JAR_BYTES.len())));
        assert!(name.ends_with(".jar"));
        assert_eq!(std::fs::read(&p).unwrap(), SERVER_JAR_BYTES);
        // second call: same path, the file is left alone
        let before = std::fs::metadata(&p).unwrap().modified().unwrap();
        let again = write_server_jar(&dir, SERVER_JAR_BYTES).unwrap();
        assert_eq!(p, again);
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), before);
        // a damaged (different size) file is rewritten
        std::fs::write(&p, b"broken").unwrap();
        write_server_jar(&dir, SERVER_JAR_BYTES).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), SERVER_JAR_BYTES);
        // no leftovers
        let tmps = std::fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "tmp")).count();
        assert_eq!(tmps, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn server_jar_path_is_real() {
        let p = server_jar().expect("server jar");
        assert!(p.is_file());
        assert_eq!(std::fs::metadata(&p).unwrap().len(), SERVER_JAR_BYTES.len() as u64);
        assert_eq!(server_jar().unwrap(), p);
    }

    #[test]
    fn hash_is_stable() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
