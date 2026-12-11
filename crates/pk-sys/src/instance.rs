//! One PhoneKey at a time, and a tidy log.
//!
//! - A named mutex (`Local\PhoneKeyRust`): a second launch finds it taken, brings the running window to the
//!   front and exits. (A demo run has its own mutex, so trying `--demo` never takes the real one.)
//! - The Python PhoneKey is also called `PhoneKey.exe`; both versions fight over the phone, so the app
//!   looks for a `PhoneKey.exe` that is not this exe and says so.
//! - [`rotate_log`]: a log over 5 MB is kept as `phonekey-rust.log.1` and a fresh one started.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LPARAM,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsIconic, SW_RESTORE, ShowWindow};

// (windows-sys hides CreateMutexW without its Win32_Security feature: declared here)
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> HANDLE;
}

/// The mutex of a real run.
pub const MUTEX_NAME: &str = "Local\\PhoneKeyRust";
/// The mutex of a `--demo` run.
pub const DEMO_MUTEX_NAME: &str = "Local\\PhoneKeyRustDemo";
/// pk-win's window class (`PhoneKeyWindow`): how a second launch finds the first one's window.
pub const WINDOW_CLASS: &str = "PhoneKeyWindow";
/// What the Python version's exe is called (and this one's, when built as `PhoneKey`).
pub const PHONEKEY_EXE: &str = "PhoneKey.exe";
/// The log is moved aside above this size.
pub const LOG_LIMIT_BYTES: u64 = 5 * 1024 * 1024;

pub fn mutex_name(demo: bool) -> &'static str {
    if demo { DEMO_MUTEX_NAME } else { MUTEX_NAME }
}

/// Holds the mutex while it lives (the whole run); Windows frees it when the process ends.
pub struct InstanceGuard(HANDLE);

// SAFETY: a mutex handle is only closed, from whichever thread drops the guard.
unsafe impl Send for InstanceGuard {}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if self.0.is_null() || self.0 == INVALID_HANDLE_VALUE {
            return; // no mutex could be made: nothing to close
        }
        // SAFETY: the handle came from CreateMutexW and is closed once.
        unsafe { CloseHandle(self.0) };
    }
}

pub enum Claim {
    /// Nobody else runs: keep the guard until exit.
    First(InstanceGuard),
    /// Another PhoneKey holds the mutex.
    Second,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Take the mutex `name`. If it cannot be created at all, the run goes on as the first (a missing mutex must
/// never keep PhoneKey from starting), except for "access denied": another PhoneKey of a higher privilege owns it.
pub fn claim(name: &str) -> Claim {
    let n = wide(name);
    // SAFETY: the name is NUL-terminated and outlives the call.
    unsafe {
        let h = CreateMutexW(null(), 0, n.as_ptr());
        let err = GetLastError();
        if h.is_null() {
            return if err == ERROR_ACCESS_DENIED { Claim::Second } else { Claim::First(InstanceGuard(INVALID_HANDLE_VALUE)) };
        }
        if err == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return Claim::Second;
        }
        Claim::First(InstanceGuard(h))
    }
}

/// Windows file names compare without case and with either slash; a `\\?\` prefix means nothing.
pub fn normalize_path(p: &str) -> String {
    let p = p.replace('/', "\\");
    p.strip_prefix("\\\\?\\").unwrap_or(&p).to_lowercase()
}

/// The path of a process's exe ("" if it cannot be opened, e.g. a process of another user).
fn process_path(pid: u32) -> String {
    // SAFETY: the handle is closed again; the buffer and its length are passed together.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return String::new();
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }
}

/// (pid, path) of every running process called `exe_name` (no case); the path is "" when it cannot be read.
fn processes_named(exe_name: &str) -> Vec<(u32, String)> {
    let mut found = Vec::new();
    // SAFETY: plain ToolHelp calls; the snapshot handle is closed, the entry struct has its size set.
    unsafe {
        let snap: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe_name) {
                found.push((entry.th32ProcessID, process_path(entry.th32ProcessID)));
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

/// Of the `PhoneKey.exe` processes found: those that are not this exe (another pid and another path).
/// A process whose path cannot be read is left out: it cannot be told from ours.
pub fn others(own_exe: &str, own_pid: u32, found: &[(u32, String)]) -> Vec<(u32, String)> {
    let own = normalize_path(own_exe);
    found
        .iter()
        .filter(|(pid, path)| *pid != own_pid && !path.is_empty() && normalize_path(path) != own)
        .cloned()
        .collect()
}

/// (pid, path) of running `PhoneKey.exe` processes that are not this exe: the Python PhoneKey.
pub fn other_phonekey_processes(own_exe: &Path) -> Vec<(u32, String)> {
    // SAFETY: plain call
    let own_pid = unsafe { GetCurrentProcessId() };
    others(&own_exe.to_string_lossy(), own_pid, &processes_named(PHONEKEY_EXE))
}

/// The warning toast text for the Python version running next to this one.
pub const PYTHON_RUNNING_TEXT: &str = "The Python PhoneKey is running too: close one (both use the phone)";

// ---- the other window ---------------------------------------------------------------------------

struct Found {
    class: Vec<u16>,
    windows: Vec<(isize, u32)>,
}

unsafe extern "system" fn collect_window(hwnd: *mut c_void, lparam: LPARAM) -> i32 {
    // SAFETY: lparam is the `&mut Found` that `windows_of_class` passed to EnumWindows, alive during the call.
    let found = unsafe { &mut *(lparam as *mut Found) };
    let mut buf = [0u16; 128];
    // SAFETY: the buffer and its length are passed together.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n > 0 && buf[..n as usize] == found.class[..] {
        let mut pid = 0u32;
        // SAFETY: plain call
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        found.windows.push((hwnd as isize, pid));
    }
    1
}

/// (window handle, process id) of the top-level windows of a class.
pub fn windows_of_class(class: &str) -> Vec<(isize, u32)> {
    let mut found = Found { class: class.encode_utf16().collect(), windows: Vec::new() };
    // SAFETY: the callback only uses the pointer during this call.
    unsafe { EnumWindows(Some(collect_window), (&mut found as *mut Found) as LPARAM) };
    found.windows
}

/// The window of the PhoneKey that is running (not this process): one of this exe's path first, else any.
pub fn find_other_window(class: &str, own_exe: &Path) -> Option<isize> {
    // SAFETY: plain call
    let own_pid = unsafe { GetCurrentProcessId() };
    let own = normalize_path(&own_exe.to_string_lossy());
    let windows: Vec<(isize, u32)> = windows_of_class(class).into_iter().filter(|(_, pid)| *pid != own_pid).collect();
    windows
        .iter()
        .find(|(_, pid)| normalize_path(&process_path(*pid)) == own)
        .or_else(|| windows.first())
        .map(|(h, _)| *h)
}

/// Bring the running PhoneKey's window to the front (restored first when it is minimized). True: found one.
pub fn bring_running_to_front() -> bool {
    let own = std::env::current_exe().unwrap_or_default();
    let Some(hwnd) = find_other_window(WINDOW_CLASS, &own) else { return false };
    // SAFETY: plain calls on a window handle that may have gone away (then they do nothing).
    unsafe {
        if IsIconic(hwnd as *mut c_void) != 0 {
            ShowWindow(hwnd as *mut c_void, SW_RESTORE);
        }
    }
    pk_win::mirror::bring_to_front(hwnd);
    true
}

// ---- the log -----------------------------------------------------------------------------------------

/// `<log>.1`
pub fn rotated_path(log: &Path) -> std::path::PathBuf {
    let mut name = log.as_os_str().to_owned();
    name.push(".1");
    std::path::PathBuf::from(name)
}

/// A log bigger than `limit` bytes becomes `<log>.1` (the old `.1` is replaced), so the next start writes a
/// fresh one. Returns the old size when it was moved. A failure (say the file is open elsewhere) is not
/// an error: the log is then simply written to as before.
pub fn rotate_log(log: &Path, limit: u64) -> Option<u64> {
    let size = std::fs::metadata(log).ok()?.len();
    if size <= limit {
        return None;
    }
    let old = rotated_path(log);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(log, &old).ok()?;
    Some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pk-instance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_second_claim_of_a_mutex_is_refused_until_the_first_is_dropped() {
        let name = format!("Local\\PhoneKeyRustTest{}", std::process::id());
        let first = claim(&name);
        assert!(matches!(first, Claim::First(_)));
        assert!(matches!(claim(&name), Claim::Second), "the mutex is taken");
        assert!(matches!(claim(&name), Claim::Second));
        drop(first);
        assert!(matches!(claim(&name), Claim::First(_)), "free again after the first one ended");
    }

    #[test]
    fn demo_and_real_runs_use_different_mutexes() {
        assert_ne!(mutex_name(true), mutex_name(false));
        assert_eq!(mutex_name(false), "Local\\PhoneKeyRust");
        let real = claim(&format!("{}Test{}", mutex_name(false), std::process::id()));
        let demo = claim(&format!("{}Test{}", mutex_name(true), std::process::id()));
        assert!(matches!(real, Claim::First(_)) && matches!(demo, Claim::First(_)));
    }

    #[test]
    fn paths_compare_without_case_slashes_and_the_long_path_prefix() {
        assert_eq!(normalize_path("C:/Projects/PhoneKey.exe"), normalize_path("c:\\projects\\phonekey.EXE"));
        assert_eq!(normalize_path("\\\\?\\C:\\a\\b.exe"), "c:\\a\\b.exe");
        assert_ne!(normalize_path("C:\\a\\PhoneKey.exe"), normalize_path("C:\\b\\PhoneKey.exe"));
    }

    #[test]
    fn only_a_phonekey_exe_that_is_not_ours_counts() {
        let own = "C:\\app\\rust\\PhoneKey.exe";
        let found = vec![
            (10, "c:/app/rust/phonekey.exe".to_string()),   // this exe (another process of it, say a demo)
            (11, "C:\\app\\PhoneKey.exe".to_string()),      // the Python one
            (12, String::new()),                            // path unreadable: cannot tell, left out
            (99, "C:\\elsewhere\\PhoneKey.exe".to_string()), // our own pid, whatever the path says
        ];
        assert_eq!(others(own, 99, &found), vec![(11, "C:\\app\\PhoneKey.exe".to_string())]);
        assert!(others(own, 1, &[]).is_empty());
        // a PyInstaller exe starts a second process of the same file: both count
        let two = vec![(20, "C:\\py\\PhoneKey.exe".to_string()), (21, "C:\\py\\PhoneKey.exe".to_string())];
        assert_eq!(others(own, 99, &two).len(), 2);
    }

    #[test]
    fn no_window_of_an_unknown_class_is_found() {
        assert!(windows_of_class("PhoneKeyNoSuchWindowClass").is_empty());
        assert!(find_other_window("PhoneKeyNoSuchWindowClass", Path::new("C:\\x.exe")).is_none());
    }

    #[test]
    fn this_pc_lists_processes_without_trouble() {
        // (whatever is running: only that it works and never reports this very process)
        let own = std::env::current_exe().unwrap();
        let _ = other_phonekey_processes(&own);
        assert!(processes_named("definitely-not-a-process.exe").is_empty());
    }

    #[test]
    fn a_big_log_is_moved_to_dot_one_and_the_old_dot_one_is_replaced() {
        let dir = scratch("rotate");
        let log = dir.join("phonekey-rust.log");
        // small: left alone
        std::fs::write(&log, vec![b'x'; 1000]).unwrap();
        assert_eq!(rotate_log(&log, 5000), None);
        assert!(log.exists() && !rotated_path(&log).exists());
        // exactly the limit: left alone
        assert_eq!(rotate_log(&log, 1000), None);
        // over the limit: moved, and the first .1 is replaced by the second
        std::fs::write(rotated_path(&log), b"older").unwrap();
        std::fs::write(&log, vec![b'y'; 6000]).unwrap();
        assert_eq!(rotate_log(&log, 5000), Some(6000));
        assert!(!log.exists());
        assert_eq!(std::fs::read(rotated_path(&log)).unwrap().len(), 6000);
        assert_eq!(rotated_path(&log).file_name().unwrap(), "phonekey-rust.log.1");
        // no log at all
        assert_eq!(rotate_log(&log, 5000), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_limit_is_five_megabytes() {
        assert_eq!(LOG_LIMIT_BYTES, 5_242_880);
    }
}
