//! The `log` backend: writes the same lines as the Python app's log file.
//!
//! ```text
//! 2026-10-06 16:02:35,792 INFO    phonekey.link: message
//! ```
//!
//! Python's format is `%(asctime)s %(levelname)-7s %(name)s: %(message)s`: local time, milliseconds after
//! a comma, the level name padded to 7 and a space. The target of a record is the Python logger name
//! (`log::info!(target: "phonekey.link", "...")`). The file is truncated at start (Python: `filemode="w"`),
//! lines end in CR LF (Python writes the log in text mode on Windows), every line is written with one
//! call and flushed, and the logger can be used from any thread.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

/// Install the logger: lines go to `path` (created or truncated). INFO and above, or DEBUG and above
/// when `debug` is set (`--debug`). Does nothing if a logger is already installed or the file cannot be
/// created (the app runs on without a log, as it would not be able to tell anyone anyway).
pub fn init(path: &Path, debug: bool) {
    let file = match File::create(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("cannot write the log {}: {e}", path.display());
            return;
        }
    };
    let level = if debug { LevelFilter::Debug } else { LevelFilter::Info };
    // (the `log` crate here has no `std` feature, so no set_boxed_logger: the logger lives forever anyway)
    let logger: &'static FileLogger = Box::leak(Box::new(FileLogger { file: Mutex::new(file), level }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
}

struct FileLogger {
    file: Mutex<File>,
    level: LevelFilter,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_line(&local_time(), record.level(), record.target(), &record.args().to_string());
        let line = line.replace('\n', "\r\n");
        // A poisoned lock only means another thread panicked while logging; keep logging.
        let mut file = match self.file.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }

    fn flush(&self) {
        let mut file = match self.file.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let _ = file.flush();
    }
}

/// Python's level names (`logging.getLevelName`): Rust's WARN is WARNING, TRACE has no Python twin.
fn level_name(level: Level) -> &'static str {
    match level {
        Level::Error => "ERROR",
        Level::Warn => "WARNING",
        Level::Info => "INFO",
        Level::Debug | Level::Trace => "DEBUG",
    }
}

fn local_time() -> SYSTEMTIME {
    // SAFETY: SYSTEMTIME is plain integers, all zero is a valid value, and GetLocalTime fills it in.
    unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    }
}

fn format_line(t: &SYSTEMTIME, level: Level, name: &str, message: &str) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02},{:03} {:<7} {}: {}\n",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        level_name(level),
        name,
        message
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp() -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: 2026,
            wMonth: 10,
            wDay: 6,
            wHour: 16,
            wMinute: 2,
            wSecond: 35,
            wDayOfWeek: 2,
            wMilliseconds: 792,
        }
    }

    #[test]
    fn line_matches_the_python_format() {
        // From a real phonekey.log written by the Python app.
        assert_eq!(
            format_line(&stamp(), Level::Info, "phonekey.link", "message"),
            "2026-10-06 16:02:35,792 INFO    phonekey.link: message\n"
        );
        assert_eq!(
            format_line(&stamp(), Level::Warn, "phonekey.settings", "x"),
            "2026-10-06 16:02:35,792 WARNING phonekey.settings: x\n"
        );
        assert_eq!(
            format_line(&stamp(), Level::Debug, "phonekey.mapper", "x"),
            "2026-10-06 16:02:35,792 DEBUG   phonekey.mapper: x\n"
        );
        assert_eq!(
            format_line(&stamp(), Level::Error, "phonekey.app", "x"),
            "2026-10-06 16:02:35,792 ERROR   phonekey.app: x\n"
        );
    }

    #[test]
    fn milliseconds_are_zero_padded() {
        let mut t = stamp();
        t.wMilliseconds = 5;
        t.wMonth = 1;
        assert!(format_line(&t, Level::Info, "n", "m").starts_with("2026-01-06 16:02:35,005 INFO    n: m"));
    }

    #[test]
    fn existing_python_log_lines_have_the_same_shape() {
        let line = format_line(&local_time(), Level::Info, "phonekey.link", "hello");
        // yyyy-mm-dd hh:mm:ss,mmm LEVEL(7) name: message
        let b = line.as_bytes();
        assert_eq!(b[4], b'-');
        assert_eq!(b[7], b'-');
        assert_eq!(b[10], b' ');
        assert_eq!(b[13], b':');
        assert_eq!(b[16], b':');
        assert_eq!(b[19], b',');
        assert_eq!(&line[23..24], " ");
        assert!(line.ends_with("phonekey.link: hello\n"));
    }

    #[test]
    fn init_writes_lines_that_other_threads_log_too() {
        let path = std::env::temp_dir().join(format!("pk-base-log-test-{}.log", std::process::id()));
        init(&path, true);
        log::info!(target: "phonekey.test", "first");
        log::debug!(target: "phonekey.test", "second");
        let handles: Vec<_> = (0..4)
            .map(|i| std::thread::spawn(move || log::info!(target: "phonekey.test", "thread {i}")))
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(text.contains(" INFO    phonekey.test: first\r\n"));
        assert!(text.contains(" DEBUG   phonekey.test: second\r\n"));
        // other tests of this crate may log too (the logger is global), so count only our own lines
        assert_eq!(text.lines().filter(|l| l.contains(" phonekey.test: ")).count(), 6);
        assert!(text.lines().filter(|l| l.contains("phonekey.test: thread ")).count() == 4);
    }
}
