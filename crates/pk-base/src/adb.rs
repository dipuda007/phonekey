//! Thin wrapper around the adb command-line tool (port of `phonekey/adb.py`).
//!
//! Every child process runs with CREATE_NO_WINDOW, so no console window flashes up on Windows.

use std::ffi::OsString;
use std::io::{PipeReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetPriorityClass, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    ProcessPowerThrottling, QueryFullProcessImageNameW, SetPriorityClass, SetProcessInformation, WaitForSingleObject,
};

/// Hide the console window adb would otherwise flash on Windows.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The default timeout of [`Adb::run`], in seconds (Python: `timeout=15`).
pub const DEFAULT_TIMEOUT: f64 = 15.0;

/// Something adb did (or did not do): the message is meant for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbError(pub String);

impl std::fmt::Display for AdbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AdbError {}

impl From<AdbError> for String {
    fn from(e: AdbError) -> String {
        e.0
    }
}

/// One line of `adb devices -l`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    /// "device", "unauthorized", "offline", ...
    pub state: String,
    pub model: String,
}

impl Device {
    /// "Model (serial)", or "Android device (serial)" when the model is unknown.
    pub fn label(&self) -> String {
        let model = if self.model.is_empty() { "Android device" } else { &self.model };
        format!("{model} ({})", self.serial)
    }
}

/// The adb to use: the one in `tools\platform-tools`, in the Android SDK (ANDROID_HOME, ANDROID_SDK_ROOT,
/// `%LOCALAPPDATA%\Android\Sdk`), or the first on the PATH.
pub fn find_adb() -> Option<String> {
    let exe = "adb.exe";
    let mut candidates: Vec<PathBuf> = vec![crate::paths::tools_dir().join("platform-tools").join(exe)];
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(v).join("platform-tools").join(exe));
        }
    }
    if let Some(v) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(v).join("Android").join("Sdk").join("platform-tools").join(exe));
    }
    if let Some(c) = candidates.iter().find(|c| c.exists()) {
        return Some(c.to_string_lossy().into_owned());
    }
    which("adb", std::env::var_os("PATH").as_deref(), std::env::var_os("PATHEXT").as_deref())
}

/// `shutil.which`: the first `name` on the search path, trying the PATHEXT extensions.
fn which(name: &str, path: Option<&std::ffi::OsStr>, pathext: Option<&std::ffi::OsStr>) -> Option<String> {
    let pathext = pathext.map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty());
    let exts: Vec<String> = pathext
        .as_deref()
        .unwrap_or(".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WS;.MSC")
        .split(';')
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .collect();
    let lower = name.to_lowercase();
    let files: Vec<String> = if exts.iter().any(|e| lower.ends_with(&e.to_lowercase())) {
        vec![name.to_string()]
    } else {
        exts.iter().map(|e| format!("{name}{e}")).collect()
    };
    for dir in std::env::split_paths(path?) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for file in &files {
            let candidate = dir.join(file);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Windows file names compare without case and with either slash; relative paths are made absolute.
fn normcase_abspath(p: &str) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
    abs.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// (pid, full path or "" when it cannot be read) of every running process called `exe_name` (no case).
fn processes_named(exe_name: &str) -> Vec<(u32, String)> {
    let mut found = Vec::new();
    // SAFETY: plain Win32 calls; the snapshot handle is closed, the entry struct is initialised with its size.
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
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case(exe_name) {
                found.push((entry.th32ProcessID, process_path(entry.th32ProcessID)));
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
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

/// (pid, path) of adb servers from other installs. Two adb versions fight over the phone (each restarts
/// the other) and the phone never shows up. `ours` is the adb PhoneKey uses (its path). Processes whose
/// path cannot be read are left out.
pub fn other_adb_processes(ours: Option<&str>) -> Vec<(u32, String)> {
    let mine = ours.filter(|o| !o.is_empty()).map(normcase_abspath).unwrap_or_default();
    processes_named("adb.exe")
        .into_iter()
        .filter(|(_, path)| !path.is_empty() && normcase_abspath(path) != mine)
        .collect()
}

/// Pids of the running adb.exe processes that are PhoneKey's own adb (`ours`, its path): its server and any
/// adb client PhoneKey is running at the moment.
pub fn our_adb_processes(ours: &str) -> Vec<u32> {
    if ours.is_empty() {
        return Vec::new();
    }
    let mine = normcase_abspath(ours);
    processes_named("adb.exe")
        .into_iter()
        .filter(|(_, path)| !path.is_empty() && normcase_abspath(path) == mine)
        .map(|(pid, _)| pid)
        .collect()
}

/// `adb_boost` (v28): `on` puts the process at HIGH priority and tells Windows never to power-throttle it (EcoQoS:
/// execution speed and timer resolution); off puts back NORMAL priority and lets Windows decide again. Measured
/// 2026-11-28 (v28\research\link.md, echo test through the adb server with the PC's CPU at ~100 %): the adb
/// server at HIGH priority cut the round trip's p99 from 9-15 ms to 8-9 ms and the >10 ms stalls per minute by
/// about half. Err says why (e.g. the process is gone or belongs to another user).
pub fn boost_process(pid: u32, on: bool) -> Result<(), String> {
    // SAFETY: the handle is checked and closed; the struct is passed with its own size.
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return Err(format!("cannot open process {pid}"));
        }
        let class = if on { HIGH_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS };
        let prio_ok = SetPriorityClass(h, class) != 0;
        let control = if on {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
        } else {
            0 // the system decides again
        };
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: control,
            StateMask: 0, // (controlled bits at 0 = not throttled)
        };
        let throttle_ok = SetProcessInformation(
            h,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0;
        CloseHandle(h);
        match (prio_ok, throttle_ok) {
            (true, true) => Ok(()),
            (false, _) => Err(format!("cannot set the priority of process {pid}")),
            (true, false) => Err(format!("cannot set the power throttling of process {pid}")),
        }
    }
}

/// The priority class of a process (HIGH_PRIORITY_CLASS = 0x80, NORMAL_PRIORITY_CLASS = 0x20), None if it cannot
/// be read.
pub fn priority_class(pid: u32) -> Option<u32> {
    // SAFETY: the handle is checked and closed.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let class = GetPriorityClass(h);
        CloseHandle(h);
        (class != 0).then_some(class)
    }
}

/// Kill processes (`taskkill /PID n /F`); failures are ignored.
pub fn stop_processes(pids: &[u32]) {
    for pid in pids {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}

// ---- running a program and collecting what it prints ----------------------------------------------

/// A thread that reads a pipe to its end into a shared buffer.
struct Collector {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Collector {
    fn spawn<R: Read + Send + 'static>(mut pipe: R) -> Collector {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let (tx, done) = mpsc::channel();
        let shared = Arc::clone(&buf);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut b) = shared.lock() {
                            b.extend_from_slice(&chunk[..n]);
                        }
                    }
                }
            }
            let _ = tx.send(());
        });
        Collector { buf, done }
    }

    /// What was read. After the process has ended the pipe closes and the reader finishes at once; a child
    /// that handed the pipe on to a daemon (adb starting its server) must not hold us up, so wait only briefly.
    fn finish(self) -> Vec<u8> {
        let _ = self.done.recv_timeout(Duration::from_millis(1500));
        match self.buf.lock() {
            Ok(mut b) => std::mem::take(&mut *b),
            Err(p) => std::mem::take(&mut *p.into_inner()),
        }
    }
}

/// Wait for a process to end, at most `timeout` seconds; true if it ended.
fn wait_for_exit(child: &Child, timeout: f64) -> bool {
    let ms = (timeout.max(0.0) * 1000.0).ceil().min(f64::from(u32::MAX - 1)) as u32;
    // SAFETY: the handle belongs to `child`, which outlives the call.
    unsafe { WaitForSingleObject(child.as_raw_handle() as HANDLE, ms) == WAIT_OBJECT_0 }
}

struct Captured {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Run `cmd` with its output captured; `Ok(None)` if it did not end within `timeout` seconds (it is killed).
fn capture(mut cmd: Command, timeout: f64) -> std::io::Result<Option<Captured>> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn()?;
    let out = child.stdout.take().map(Collector::spawn);
    let err = child.stderr.take().map(Collector::spawn);
    let ended = wait_for_exit(&child, timeout);
    if !ended {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stdout = out.map(Collector::finish).unwrap_or_default();
    let stderr = err.map(Collector::finish).unwrap_or_default();
    if !ended {
        return Ok(None);
    }
    Ok(Some(Captured { code: status.code(), stdout, stderr }))
}

/// A running `adb shell` command (Python: the `subprocess.Popen` of `shell_popen`). Its stdout and stderr
/// arrive merged in [`ShellProc::take_output`]. All methods take `&self`, so the process can be shared
/// between the thread that reads its output and the one that stops it.
pub struct ShellProc {
    child: Mutex<Child>,
    output: Mutex<Option<PipeReader>>,
}

impl ShellProc {
    fn child(&self) -> std::sync::MutexGuard<'_, Child> {
        match self.child.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// The process's output (stdout and stderr in one stream), once: hand it to a thread that reads lines.
    /// The stream ends when the process does.
    pub fn take_output(&self) -> Option<PipeReader> {
        match self.output.lock() {
            Ok(mut o) => o.take(),
            Err(p) => p.into_inner().take(),
        }
    }

    /// The process id.
    pub fn id(&self) -> u32 {
        self.child().id()
    }

    /// `Popen.poll()`: the exit code if the process has ended, None while it runs.
    pub fn poll(&self) -> Option<i32> {
        match self.child().try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
            _ => None,
        }
    }

    /// `Popen.returncode`: same as [`ShellProc::poll`].
    pub fn returncode(&self) -> Option<i32> {
        self.poll()
    }

    /// `Popen.terminate()` (on Windows the same as kill).
    pub fn terminate(&self) {
        let _ = self.child().kill();
    }

    /// `Popen.kill()`.
    pub fn kill(&self) {
        let _ = self.child().kill();
    }

    /// `Popen.wait(timeout)`: the exit code, or None if the process is still running after `timeout` seconds.
    pub fn wait_timeout(&self, timeout: f64) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
        loop {
            if let Some(code) = self.poll() {
                return Some(code);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// `Popen.wait()`: wait for the process to end.
    pub fn wait(&self) -> i32 {
        loop {
            if let Some(code) = self.wait_timeout(3600.0) {
                return code;
            }
        }
    }
}

/// Start `cmd` with stdin closed and stdout and stderr merged into one pipe.
fn spawn_merged(mut cmd: Command) -> std::io::Result<ShellProc> {
    let (reader, writer) = std::io::pipe()?;
    cmd.stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .creation_flags(CREATE_NO_WINDOW);
    let child = cmd.spawn()?;
    drop(cmd); // the command still holds the write end: the reader sees the end only once all copies are gone
    Ok(ShellProc { child: Mutex::new(child), output: Mutex::new(Some(reader)) })
}

// ---- parsing what adb prints --------------------------------------------------------------------

/// The lines of `adb devices -l` after the header.
fn parse_devices(out: &str) -> Vec<Device> {
    let mut devices = Vec::new();
    for line in out.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let mut model = String::new();
        for p in &parts[2..] {
            if let Some(m) = p.strip_prefix("model:") {
                model = m.replace('_', " ");
            }
        }
        devices.push(Device { serial: parts[0].to_string(), state: parts[1].to_string(), model });
    }
    devices
}

/// Every `(\d+)x(\d+)` in `text` (Python `re.findall`).
fn find_sizes(text: &str) -> Vec<(String, String)> {
    let b = text.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let a_end = (i..b.len()).find(|&j| !b[j].is_ascii_digit()).unwrap_or(b.len());
        if a_end + 1 < b.len() && b[a_end] == b'x' && b[a_end + 1].is_ascii_digit() {
            let h_start = a_end + 1;
            let h_end = (h_start..b.len()).find(|&j| !b[j].is_ascii_digit()).unwrap_or(b.len());
            found.push((text[i..a_end].to_string(), text[h_start..h_end].to_string()));
            i = h_end;
        } else {
            i = a_end;
        }
    }
    found
}

/// The inset of `DisplayCutout{insets=Rect(l, t - r, b)` in `dumpsys display`: the biggest of the four numbers.
fn parse_cutout_inset(dump: &str) -> Option<i32> {
    const PREFIX: &str = "DisplayCutout{insets=Rect(";
    let mut from = 0;
    while let Some(at) = dump[from..].find(PREFIX) {
        let rest = &dump[from + at + PREFIX.len()..];
        if let Some(values) = parse_rect(rest) {
            return values.into_iter().max();
        }
        from += at + PREFIX.len();
    }
    None
}

/// `(\d+), (\d+) - (\d+), (\d+)\)` at the start of `s`.
fn parse_rect(s: &str) -> Option<[i32; 4]> {
    fn number(s: &str) -> Option<(i32, &str)> {
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        if end == 0 {
            return None;
        }
        Some((s[..end].parse().ok()?, &s[end..]))
    }
    let (a, s) = number(s)?;
    let (b, s) = number(s.strip_prefix(", ")?)?;
    let (c, s) = number(s.strip_prefix(" - ")?)?;
    let (d, s) = number(s.strip_prefix(", ")?)?;
    s.strip_prefix(')')?;
    Some([a, b, c, d])
}

// ---- the adb tool ---------------------------------------------------------------------------------

/// The adb command-line tool at `path` (see [`find_adb`]).
#[derive(Debug, Clone)]
pub struct Adb {
    pub path: String,
}

impl Adb {
    pub fn new(path: impl Into<String>) -> Adb {
        Adb { path: path.into() }
    }

    fn command(&self, serial: Option<&str>, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.path);
        if let Some(serial) = serial.filter(|s| !s.is_empty()) {
            cmd.args(["-s", serial]);
        }
        cmd.args(args.iter().map(OsString::from));
        cmd
    }

    /// Run `adb [-s serial] args...` and return what it printed (stdout, decoded as UTF-8 with replacement).
    /// A failing adb (exit code not 0) gives an error with its stderr (or stdout) text; so does a timeout
    /// (seconds; see [`DEFAULT_TIMEOUT`]) or an adb that cannot be started.
    pub fn run(&self, args: &[&str], serial: Option<&str>, timeout: f64) -> Result<String, AdbError> {
        let bytes = self.run_binary(args, serial, timeout)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// [`Adb::run`] returning the raw stdout bytes (for `exec-out screencap -p`).
    pub fn run_binary(&self, args: &[&str], serial: Option<&str>, timeout: f64) -> Result<Vec<u8>, AdbError> {
        let captured = match capture(self.command(serial, args), timeout) {
            Ok(Some(c)) => c,
            Ok(None) => return Err(AdbError(format!("adb {} timed out", args.join(" ")))),
            Err(e) => return Err(AdbError(format!("cannot run adb: {e}"))),
        };
        if captured.code != Some(0) {
            let text = if captured.stderr.is_empty() { &captured.stdout } else { &captured.stderr };
            let err = String::from_utf8_lossy(text);
            let first = args.first().copied().unwrap_or("");
            return Err(AdbError(format!("adb {first} failed: {}", err.trim())));
        }
        Ok(captured.stdout)
    }

    pub fn start_server(&self) -> Result<(), AdbError> {
        self.start_server_burst(false)
    }

    /// `adb start-server`; `burst` starts a new server with `ADB_BURST_MODE=1` (adb's experimental delayed acks:
    /// more than one write in flight per stream; the phone's adbd supports it, the host enables it only with this
    /// variable). It has no effect on a server that is already running.
    pub fn start_server_burst(&self, burst: bool) -> Result<(), AdbError> {
        let mut cmd = self.command(None, &["start-server"]);
        if burst {
            cmd.env("ADB_BURST_MODE", "1");
        }
        let captured = match capture(cmd, 30.0) {
            Ok(Some(c)) => c,
            Ok(None) => return Err(AdbError("adb start-server timed out".to_string())),
            Err(e) => return Err(AdbError(format!("cannot run adb: {e}"))),
        };
        if captured.code != Some(0) {
            let text = if captured.stderr.is_empty() { &captured.stdout } else { &captured.stderr };
            return Err(AdbError(format!("adb start-server failed: {}", String::from_utf8_lossy(text).trim())));
        }
        Ok(())
    }

    /// The attached devices (`adb devices -l`).
    pub fn devices(&self) -> Result<Vec<Device>, AdbError> {
        let out = self.run(&["devices", "-l"], None, DEFAULT_TIMEOUT)?;
        Ok(parse_devices(&out))
    }

    /// `adb push local remote`.
    pub fn push(&self, serial: &str, local: &Path, remote: &str) -> Result<(), AdbError> {
        let local = local.to_string_lossy();
        self.run(&["push", &local, remote], Some(serial), 30.0).map(|_| ())
    }

    /// `adb forward local remote`; returns the local TCP port (for "tcp:0" the one adb picked).
    pub fn forward(&self, serial: &str, local: &str, remote: &str) -> Result<u16, AdbError> {
        let out = self.run(&["forward", local, remote], Some(serial), DEFAULT_TIMEOUT)?;
        let out = out.trim();
        let port = if local == "tcp:0" {
            out.lines().last().unwrap_or("").trim()
        } else {
            local.split(':').nth(1).unwrap_or("")
        };
        port.parse().map_err(|_| AdbError(format!("adb forward gave no port number: {out:?}")))
    }

    /// `adb forward --remove local` (errors are ignored).
    pub fn forward_remove(&self, serial: &str, local: &str) {
        let _ = self.run(&["forward", "--remove", local], Some(serial), 5.0);
    }

    /// Start `adb shell command` and keep it running; its output (stdout and stderr merged) is read from the
    /// returned process.
    pub fn shell_popen(&self, serial: &str, command: &str) -> Result<ShellProc, AdbError> {
        spawn_merged(self.command(Some(serial), &["shell", command])).map_err(|e| AdbError(format!("cannot run adb: {e}")))
    }

    /// (long side px, short side px, display-cutout inset px) of the phone screen.
    pub fn screen_geometry(&self, serial: &str) -> Result<(i32, i32, i32), AdbError> {
        let out = self.run(&["shell", "wm", "size"], Some(serial), DEFAULT_TIMEOUT)?;
        let sizes = find_sizes(&out);
        // "Override size" comes last when set
        let Some((w, h)) = sizes.last() else { return Err(AdbError("wm size returned nothing".to_string())) };
        let bad = || AdbError(format!("wm size returned a strange size: {out:?}"));
        let (w, h): (i32, i32) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
        let inset = match self.run(&["shell", "dumpsys", "display"], Some(serial), DEFAULT_TIMEOUT) {
            Ok(dump) => parse_cutout_inset(&dump).unwrap_or(0),
            Err(_) => 0,
        };
        Ok((w.max(h), w.min(h), inset))
    }

    /// A screenshot of the phone as PNG data.
    pub fn screencap(&self, serial: &str) -> Result<Vec<u8>, AdbError> {
        let data = self.run_binary(&["exec-out", "screencap", "-p"], Some(serial), DEFAULT_TIMEOUT)?;
        if !data.starts_with(b"\x89PNG") {
            return Err(AdbError("screencap returned no PNG data".to_string()));
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boost_raises_and_restores_a_process() {
        // this test process itself (it is ours; priority back to normal at the end)
        let me = std::process::id();
        boost_process(me, true).unwrap();
        assert_eq!(priority_class(me), Some(HIGH_PRIORITY_CLASS));
        boost_process(me, false).unwrap();
        assert_eq!(priority_class(me), Some(NORMAL_PRIORITY_CLASS));
        assert!(boost_process(u32::MAX - 3, true).is_err(), "no such process");
        assert!(our_adb_processes("").is_empty());
        assert!(our_adb_processes("C:/no/such/adb.exe").is_empty());
    }

    /// "adb" for the tests is cmd.exe: `Adb::run(&["/C", ...])` runs a command line.
    fn cmd() -> Adb {
        Adb::new("cmd.exe")
    }

    #[test]
    fn device_label() {
        let d = Device { serial: "ABC".into(), state: "device".into(), model: "Redmi Note 12 Pro".into() };
        assert_eq!(d.label(), "Redmi Note 12 Pro (ABC)");
        let d = Device { serial: "ABC".into(), state: "offline".into(), model: String::new() };
        assert_eq!(d.label(), "Android device (ABC)");
    }

    #[test]
    fn devices_are_parsed_like_python() {
        let out = "List of devices attached\n\
                   R5CT12345X             device usb:1-2 product:dm3qxxx model:SM_S908E device:dm3q transport_id:3\n\
                   emulator-5554          unauthorized\n\
                   broken\n\
                   \n\
                   192.168.1.5:5555       offline model:Pixel_7\n";
        let devices = parse_devices(out);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0], Device { serial: "R5CT12345X".into(), state: "device".into(), model: "SM S908E".into() });
        assert_eq!(devices[1], Device { serial: "emulator-5554".into(), state: "unauthorized".into(), model: String::new() });
        assert_eq!(devices[2].model, "Pixel 7");
        assert!(parse_devices("List of devices attached\n\n").is_empty());
        assert!(parse_devices("").is_empty());
        // CR LF output
        assert_eq!(parse_devices("List of devices attached\r\nabc\tdevice\r\n").len(), 1);
    }

    #[test]
    fn screen_sizes_are_found_like_re_findall() {
        let s = |t: &str| -> Vec<(String, String)> { find_sizes(t) };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(s("Physical size: 1080x2400\nOverride size: 1080x2340\n"), vec![pair("1080", "2400"), pair("1080", "2340")]);
        assert_eq!(s("Physical size: 1080x2400"), vec![pair("1080", "2400")]);
        assert_eq!(s("12ab3x4"), vec![pair("3", "4")]);
        assert_eq!(s("1x2x3"), vec![pair("1", "2")]); // the 3 has no x after it
        assert_eq!(s("no sizes here 12x"), Vec::<(String, String)>::new());
        assert_eq!(s("x5 5x 77"), Vec::<(String, String)>::new());
        assert_eq!(s("2400x1080 and 800x600"), vec![pair("2400", "1080"), pair("800", "600")]);
    }

    #[test]
    fn cutout_inset_is_the_biggest_number() {
        let dump = "mBaseDisplayInfo=DisplayInfo{... cutout DisplayCutout{insets=Rect(0, 84 - 0, 0) boundingRect={Bounds=[...]}} ...";
        assert_eq!(parse_cutout_inset(dump), Some(84));
        assert_eq!(parse_cutout_inset("DisplayCutout{insets=Rect(10, 20 - 300, 40)}"), Some(300));
        assert_eq!(parse_cutout_inset("DisplayCutout{insets=Rect(0, 0 - 0, 0)}"), Some(0));
        assert_eq!(parse_cutout_inset("DisplayCutout{insets=Rect(a, b - c, d)}"), None);
        assert_eq!(parse_cutout_inset("nothing"), None);
        // the first one that parses wins
        assert_eq!(parse_cutout_inset("DisplayCutout{insets=Rect(x) DisplayCutout{insets=Rect(1, 2 - 3, 4)"), Some(4));
    }

    #[test]
    fn run_returns_stdout() {
        let out = cmd().run(&["/C", "echo hello"], None, 10.0).unwrap();
        assert_eq!(out.trim(), "hello");
        let bytes = cmd().run_binary(&["/C", "echo hello"], None, 10.0).unwrap();
        assert!(bytes.starts_with(b"hello"));
    }

    #[test]
    fn run_failure_carries_the_error_text() {
        let e = cmd().run(&["/C", "echo bad thing 1>&2 & exit 3"], None, 10.0).unwrap_err();
        assert_eq!(e.0, "adb /C failed: bad thing");
        // stdout is used when stderr is empty
        let e = cmd().run(&["/C", "echo only out & exit 1"], None, 10.0).unwrap_err();
        assert_eq!(e.0, "adb /C failed: only out");
    }

    #[test]
    fn run_times_out_and_kills_the_process() {
        let started = Instant::now();
        let e = cmd().run(&["/C", "ping -n 20 127.0.0.1 > nul"], None, 0.4).unwrap_err();
        assert_eq!(e.0, "adb /C ping -n 20 127.0.0.1 > nul timed out");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn missing_adb_is_an_error_not_a_panic() {
        let e = Adb::new("C:\\no\\such\\adb.exe").run(&["devices"], None, 5.0).unwrap_err();
        assert!(e.0.starts_with("cannot run adb: "), "{e}");
        assert!(Adb::new("C:\\no\\such\\adb.exe").shell_popen("x", "ls").is_err());
    }

    #[test]
    fn serial_goes_before_the_arguments() {
        // `cmd.exe -s ABC /C echo x`: cmd does not know -s, so ask the command builder instead
        let c = Adb::new("adb").command(Some("ABC"), &["shell", "ls -l"]);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-s", "ABC", "shell", "ls -l"]);
        let c = Adb::new("adb").command(None, &["devices", "-l"]);
        assert_eq!(c.get_args().count(), 2);
        let c = Adb::new("adb").command(Some(""), &["devices"]);
        assert_eq!(c.get_args().count(), 1);
    }

    #[test]
    fn shell_proc_merges_output_and_reports_the_exit() {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", "echo out line & echo err line 1>&2 & exit 7"]);
        let proc = spawn_merged(c).unwrap();
        let mut reader = proc.take_output().unwrap();
        assert!(proc.take_output().is_none());
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap(); // ends with the process
        assert!(text.contains("out line"), "{text:?}");
        assert!(text.contains("err line"), "{text:?}");
        assert_eq!(proc.wait(), 7);
        assert_eq!(proc.poll(), Some(7));
        assert_eq!(proc.returncode(), Some(7));
    }

    #[test]
    fn shell_proc_can_be_terminated_from_another_thread() {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", "ping -n 30 127.0.0.1 > nul"]);
        let proc = Arc::new(spawn_merged(c).unwrap());
        assert!(proc.id() > 0);
        assert_eq!(proc.poll(), None);
        assert_eq!(proc.wait_timeout(0.05), None);
        let p2 = Arc::clone(&proc);
        std::thread::spawn(move || p2.terminate()).join().unwrap();
        assert!(proc.wait_timeout(5.0).is_some());
        assert!(proc.poll().is_some());
    }

    #[test]
    fn processes_are_listed_with_their_paths() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        let found = processes_named(&name.to_uppercase());
        assert!(found.iter().any(|(pid, path)| *pid == std::process::id() && normcase_abspath(path) == normcase_abspath(&exe.to_string_lossy())));
        assert!(processes_named("no-such-process.exe").is_empty());
        // our own "adb" is never one of the others
        let ours = Some("C:\\somewhere\\adb.exe");
        for (_, path) in other_adb_processes(ours) {
            assert!(normcase_abspath(&path) != normcase_abspath("C:\\somewhere\\adb.exe"));
        }
    }

    #[test]
    fn stop_processes_kills() {
        let mut child = Command::new("cmd.exe")
            .args(["/C", "ping -n 30 127.0.0.1 > nul"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        stop_processes(&[child.id()]);
        let status = child.wait().unwrap();
        assert!(!status.success());
        stop_processes(&[]); // nothing to do
    }

    #[test]
    fn normcase_abspath_ignores_case_and_slashes() {
        assert_eq!(normcase_abspath("C:/Tools/ADB.exe"), normcase_abspath("c:\\tools\\adb.EXE"));
        assert_eq!(normcase_abspath("C:\\a\\.\\b\\..\\c.exe"), normcase_abspath("C:\\a\\c.exe"));
    }

    #[test]
    fn which_searches_path_with_pathext() {
        let dir = std::env::temp_dir().join(format!("pk-base-adb-which-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("first");
        let second = dir.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(second.join("adb.exe"), b"x").unwrap();
        std::fs::write(second.join("other.bat"), b"x").unwrap();
        let path = std::env::join_paths([&first, &second]).unwrap();
        let ext = OsString::from(".COM;.EXE;.BAT");
        // (like Python, the extension keeps the spelling of PATHEXT: "adb.EXE"; the file system does not care)
        let same = |got: Option<String>, want: PathBuf| {
            got.map(|g| g.to_lowercase()) == Some(want.to_string_lossy().to_lowercase())
        };
        assert!(same(which("adb", Some(&path), Some(&ext)), second.join("adb.exe")));
        assert!(same(which("adb.exe", Some(&path), Some(&ext)), second.join("adb.exe")));
        assert!(same(which("other", Some(&path), Some(&ext)), second.join("other.bat")));
        assert_eq!(which("nothing", Some(&path), Some(&ext)), None);
        assert_eq!(which("adb", None, Some(&ext)), None);
        std::fs::write(first.join("adb.com"), b"x").unwrap();
        assert!(same(which("adb", Some(&path), Some(&ext)), first.join("adb.com")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_adb_finds_the_one_that_is_there_or_none() {
        if let Some(p) = find_adb() {
            assert!(Path::new(&p).is_file(), "{p}");
        }
    }
}
