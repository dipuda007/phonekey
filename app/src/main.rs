//! PhoneKey 32: play Android games with the PC keyboard and mouse.
//!
//! PhoneKey [--demo] [--serial SERIAL] [--profile ID] [--debug] [--devtools] [--ui-dir DIR] [--version]
//! PhoneKey --analyze BLACKBOX.json [OUT.json]   (v26: the black box analysis as text; OUT gets the viewer's JSON)
//!
//! Layout of the program:
//! - `engine.rs`: the input thread (raw input -> touch mapper -> phone). The only thing on the input path.
//! - `blackbox.rs`: the flight recorder of the last 30 s ("that felt wrong" key, F10).
//! - `glitchwatch.rs` (v26): saves it by itself on the tester's quick look off/on gesture; `analyze.rs` (v26): reads a
//!   saved file and says what it shows (the black box viewer, `<file>.summary.txt`, `--analyze`).
//! - `app.rs`: the window thread's controller (settings, profiles, mirror, health, auto profile).
//! - `host.rs`: the Win32 window; `web.rs`: the WebView2 UI (files in `ui\`).
//! - `store.rs`, `settings.rs`, `health.rs`: files and checks.
//! The touch logic, the phone link and server, the mirror and the importers are the proven v16-v22 crates in
//! `rust\crates` (pk-mapper, pk-link, pk-win, pk-import, pk-base), used as libraries.

#![cfg_attr(not(test), windows_subsystem = "windows")]
// the settings defaults are one big json! (v28 added keys past the default macro recursion limit)
#![recursion_limit = "256"]

mod app;
mod blackbox;
mod contract;
mod engine;
mod glitchwatch;
mod analyze;
mod health;
mod host;
mod keymap_overlay;
mod session;
mod settings;
mod store;
mod web;
mod xray;

use std::sync::Arc;
use std::time::Instant;

use pk_base::paths;
use pk_link::DeviceLink;
use pk_win::rawinput::NativeMouse;
use serde_json::Value;

const USAGE: &str = "usage: PhoneKey [--demo] [--serial SERIAL] [--profile ID] [--debug] [--devtools] [--ui-dir DIR] [--version] | --analyze BLACKBOX.json [OUT.json]";

struct Args {
    demo: bool,
    serial: Option<String>,
    profile: Option<String>,
    debug: bool,
    devtools: bool,
    ui_dir: Option<std::path::PathBuf>,
    unlocked: bool,
    profiles: Option<std::path::PathBuf>,
}

fn parse_args() -> Result<Args, (String, i32)> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut a = Args { demo: false, serial: None, profile: None, debug: false, devtools: false, ui_dir: None, unlocked: false, profiles: None };
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        let mut value = |what: &str| -> Result<String, (String, i32)> {
            i += 1;
            argv.get(i).cloned().ok_or_else(|| (format!("{USAGE}\nPhoneKey: {what} needs a value"), 2))
        };
        match arg {
            "-h" | "--help" => return Err((USAGE.to_string(), 0)),
            "--version" => return Err((format!("PhoneKey {}", app::VERSION), 0)),
            // v26: analyze a black box file without the window (text summary to stdout, or the viewer's JSON to a file)
            "--analyze" => {
                let file = value("--analyze")?;
                let json_out = argv.get(i + 1).filter(|a| !a.starts_with("--")).cloned();
                let text = std::fs::read_to_string(&file).map_err(|e| (format!("PhoneKey: cannot read {file}: {e}"), 1))?;
                let a = analyze::analyze_text(&text).map_err(|e| (format!("PhoneKey: {file}: {e}"), 1))?;
                if let Some(out) = json_out {
                    std::fs::write(&out, a.json.to_string()).map_err(|e| (format!("PhoneKey: cannot write {out}: {e}"), 1))?;
                }
                return Err((a.text, 0));
            }
            "--demo" => a.demo = true,
            "--debug" => a.debug = true,
            "--devtools" => a.devtools = true,
            "--unlocked" => a.unlocked = true,
            "--profiles" => a.profiles = Some(value("--profiles")?.into()),
            "--serial" => a.serial = Some(value("--serial")?),
            "--profile" => a.profile = Some(value("--profile")?),
            "--ui-dir" => a.ui_dir = Some(value("--ui-dir")?.into()),
            other => return Err((format!("{USAGE}\nPhoneKey: unknown argument {other}"), 2)),
        }
        i += 1;
    }
    Ok(a)
}

fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: plain Win32 call
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

fn dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext;
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
    // SAFETY: plain Win32 call; failure (already set) is fine
    unsafe { SetProcessDpiAwarenessContext(-4isize as _) };
}

fn bring_running_to_front() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};
    let class = host::wide(host::CLASS_NAME);
    // SAFETY: plain Win32 calls with a NUL-terminated class name
    unsafe {
        let h = FindWindowW(class.as_ptr(), std::ptr::null());
        if !h.is_null() {
            if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            SetForegroundWindow(h);
        }
    }
}

fn window_size(scale: f64) -> (i32, i32) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    let mut work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
    // SAFETY: valid out pointer
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0) };
    let (dw, dh) = (work.right - work.left, work.bottom - work.top);
    let w = ((f64::from(dw) * 0.82) as i32).clamp((1000.0 * scale) as i32, (1760.0 * scale) as i32).min(dw);
    let h = ((f64::from(dh) * 0.84) as i32).clamp((640.0 * scale) as i32, (1000.0 * scale) as i32).min(dh);
    (w, h)
}

fn main() {
    let t0 = Instant::now();
    let args = match parse_args() {
        Ok(a) => a,
        Err((text, code)) => {
            attach_console();
            if code == 0 { println!("{text}") } else { eprintln!("{text}") }
            std::process::exit(code);
        }
    };

    // one PhoneKey 32 at a time: a second start brings the running one to the front
    let _instance = match pk_sys::instance::claim(if args.demo { "PhoneKey32.Demo" } else { "PhoneKey32.Instance" }) {
        pk_sys::instance::Claim::First(g) => g,
        pk_sys::instance::Claim::Second => {
            bring_running_to_front();
            return;
        }
    };

    let root = paths::root().to_path_buf();
    let log_path = root.join("phonekey-v32.log");
    keep_previous_log(&log_path);
    pk_base::logging::init(&log_path, args.debug);
    std::panic::set_hook(Box::new(|info| log::error!(target: "pk32", "panic: {info}")));
    let tuned = pk_sys::winutil::tune_process();
    log::info!(target: "pk32", "PhoneKey {} starting in {} (power throttling off: {}, above-normal priority: {})",
        app::VERSION, root.display(), tuned.power_throttling_off, tuned.above_normal);
    dpi_awareness();

    let settings = settings::Settings::load(&root);
    let serial = args.serial.clone().filter(|s| !s.is_empty()).or_else(|| {
        settings.get("serial").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
    });

    // the window: where it was last time, or 82% of the screen in the middle
    let scale = pk_win::dpi::system_scale();
    let saved = settings.get("window").cloned();
    let (size, pos, maximized) = match saved.as_ref().and_then(Value::as_object) {
        Some(w) => {
            let g = |k: &str| w.get(k).and_then(Value::as_i64).map(|v| v as i32);
            match (g("x"), g("y"), g("w"), g("h")) {
                (Some(x), Some(y), Some(cw), Some(ch)) if cw > 300 && ch > 200 => {
                    ((cw, ch), Some((x, y)), w.get("max").and_then(Value::as_bool).unwrap_or(false))
                }
                _ => (window_size(scale), None, false),
            }
        }
        None => (window_size(scale), None, false),
    };
    let host = match host::Host::create("PhoneKey 32", size, pos, maximized) {
        Ok(h) => h,
        Err(e) => {
            log::error!(target: "pk32", "cannot open the window: {e}");
            std::process::exit(1);
        }
    };
    let hwnd = host.hwnd as isize;

    let dynamic = app::new_dynamic();
    let web = match web::Web::new(hwnd, dynamic.clone(), web::WebOptions { devtools: args.devtools, ui_dir: args.ui_dir.clone() }) {
        Ok(w) => w,
        Err(e) => {
            log::error!(target: "pk32", "{e}");
            show_error(&format!("{e}\n\nPhoneKey 32 needs the Microsoft Edge WebView2 Runtime (it comes with Windows 11)."));
            std::process::exit(1);
        }
    };

    let native = Arc::new(NativeMouse::new());
    if !native.start() {
        log::error!(target: "pk32", "raw input could not start: mouse look will not work");
    }
    let sh = Arc::new(engine::Shared::new(native.clone()));
    sh.hwnd.store(hwnd, std::sync::atomic::Ordering::Release);
    let link = Arc::new(DeviceLink::new(serial, args.demo));
    // v28 (link agent): PhoneKey's adb processes at high priority, power throttling off (default on); burst mode is
    // experimental and only applies to an adb server PhoneKey starts itself (before link.start())
    link.set_adb_boost(settings.bool("adb_boost", true));
    link.set_adb_burst_mode(settings.bool("adb_burst_mode", false));

    let mut app = app::App::new(host, settings, link.clone(), sh.clone(), web, dynamic, args.profiles.clone());
    let eng = engine::Engine::new(sh.clone(), link, app.engine_settings());
    match std::thread::Builder::new().name("engine".into()).spawn(move || eng.run()) {
        Ok(h) => app.set_engine(h),
        Err(e) => log::error!(target: "pk32", "cannot start the engine thread: {e}"),
    }
    app.startup(&app::Options { demo: args.demo, profile: args.profile.clone(), unlocked: args.unlocked });
    app.host.show(maximized);
    log::info!(target: "pk32", "window up after {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);

    let mut wait = 16;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        while app.running {
            if !host::pump(wait) {
                break;
            }
            wait = app.tick();
        }
    }));
    if result.is_err() {
        log::error!(target: "pk32", "the window thread failed (see the panic above)");
    }
    app.shutdown();
    native.stop();
    app.host.destroy();
    while host::pump(0) {
        if host::take_events().is_empty() {
            break;
        }
    }
    log::info!(target: "pk32", "PhoneKey 32 closed");
}

fn show_error(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let t = host::wide(text);
    let c = host::wide("PhoneKey 32");
    // SAFETY: NUL-terminated strings
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// Every start empties the log file, so the log of the run before is kept first: `phonekey-v32.log` becomes
/// `phonekey-v32.log.1` (an older `.1` is replaced). An empty or missing log is left alone, so a start that wrote
/// nothing never pushes out the last real log. Failing to rename (file open elsewhere) is not an error.
fn keep_previous_log(log: &std::path::Path) {
    pk_sys::instance::rotate_log(log, 0);
}

#[cfg(test)]
mod tests {
    use super::keep_previous_log;

    #[test]
    fn the_previous_log_is_kept_as_dot_one_and_an_older_one_is_replaced() {
        let dir = std::env::temp_dir().join(format!("pk32-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("phonekey-v32.log");
        let one = dir.join("phonekey-v32.log.1");

        keep_previous_log(&log); // no log yet: nothing happens
        assert!(!one.exists());

        std::fs::write(&log, "run A").unwrap();
        keep_previous_log(&log);
        assert!(!log.exists(), "the log moved");
        assert_eq!(std::fs::read_to_string(&one).unwrap(), "run A");

        std::fs::write(&log, "run B").unwrap();
        keep_previous_log(&log);
        assert_eq!(std::fs::read_to_string(&one).unwrap(), "run B", "the older .1 is replaced");

        std::fs::write(&log, "").unwrap(); // a run that wrote nothing must not push out the last real log
        keep_previous_log(&log);
        assert_eq!(std::fs::read_to_string(&one).unwrap(), "run B");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
