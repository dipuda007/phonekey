//! Phone screen mirroring: scrcpy's video window, embedded inside the PhoneKey window.
//!
//! scrcpy (tools/scrcpy, <https://github.com/Genymobile/scrcpy>) decodes and draws the phone screen
//! with the GPU. PhoneKey starts it with keyboard and mouse control disabled, then makes its window
//! a disabled child of the PhoneKey window. Disabled means Windows sends every click and key to
//! PhoneKey, so the key mapping keeps working and a click on the mirrored screen becomes a touch
//! at that spot.
//!
//! (Port of phonekey/mirror.py.)

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, MonitorFromPoint, ScreenToClient};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, GetExitCodeProcess, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CreateWindowExW, DestroyWindow, FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible, MoveWindow,
    SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SetForegroundWindow, SetParent,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

use crate::canvas::Rect;
use crate::sys::{int_to_hwnd, wide};

const LOG: &str = "phonekey.mirror";

/// Title of scrcpy's window (also how we find it).
pub const TITLE: &str = "PhoneKey Mirror";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// (name, longest side) of the video sizes; 0 = the phone's own size.
pub const SIZES: [(&str, u32); 3] = [("720p", 1280), ("1080p", 1920), ("native", 0)];
/// (name, video bit rate) for each size.
pub const BIT_RATES: [(&str, &str); 3] = [("720p", "8M"), ("1080p", "16M"), ("native", "24M")];

fn size_of(size: &str) -> u32 {
    SIZES.iter().find(|(n, _)| *n == size).map(|(_, v)| *v).unwrap_or(0)
}

fn bit_rate_of(size: &str) -> &'static str {
    BIT_RATES.iter().find(|(n, _)| *n == size).map(|(_, v)| *v).unwrap_or("16M")
}

/// `tools/scrcpy/scrcpy.exe` under the project root `root`, else `scrcpy` from PATH.
pub fn find_scrcpy(root: &Path) -> Option<PathBuf> {
    let exe = root.join("tools").join("scrcpy").join("scrcpy.exe");
    if exe.exists() {
        return Some(exe);
    }
    which("scrcpy")
}

/// Like shutil.which on Windows: the current directory, then PATH, trying the PATHEXT endings.
fn which(name: &str) -> Option<PathBuf> {
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .filter(|e| !e.is_empty())
        .map(|e| e.to_string())
        .collect();
    let mut dirs: Vec<PathBuf> = vec![PathBuf::from(".")];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for d in dirs {
        for e in &exts {
            let p = d.join(format!("{name}{e}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// (5, 0) for "scrcpy 5.0 <https://...>"; empty when it cannot be told. Remembered per executable.
pub fn scrcpy_version(exe: &Path) -> Vec<u32> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Vec<u32>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().ok().and_then(|c| c.get(exe).cloned()) {
        return v;
    }
    let v = run_version(exe);
    if let Ok(mut c) = cache.lock() {
        c.insert(exe.to_path_buf(), v.clone());
    }
    v
}

fn run_version(exe: &Path) -> Vec<u32> {
    let child = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let Ok(mut child) = child else { return Vec::new() };
    let Some(mut stdout) = child.stdout.take() else { return Vec::new() };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut buf);
        let _ = tx.send(buf);
    });
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(buf) => {
            let _ = child.wait();
            parse_version(&String::from_utf8_lossy(&buf))
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Vec::new()
        }
    }
}

/// The first "scrcpy <major>.<minor>" in `text`.
fn parse_version(text: &str) -> Vec<u32> {
    let mut rest = text;
    while let Some(i) = rest.find("scrcpy ") {
        let after = &rest[i + "scrcpy ".len()..];
        let major: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !major.is_empty()
            && let Some(minor_part) = after[major.len()..].strip_prefix('.')
        {
            let minor: String = minor_part.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !minor.is_empty()
                && let (Ok(a), Ok(b)) = (major.parse(), minor.parse())
            {
                return vec![a, b];
            }
        }
        rest = after;
    }
    Vec::new()
}

/// `--hwdec` value: scrcpy 5.0 added hardware decoding on the PC (d3d11va on Windows, ~half the
/// CPU of software decoding, measured 2026-10-06). None for older scrcpy, which has no option.
pub fn hwdec_mode(version: &[u32], gpu: bool, gpu_failed: bool) -> Option<&'static str> {
    if version < [5, 0].as_slice() {
        return None;
    }
    Some(if gpu && !gpu_failed { "auto" } else { "disabled" })
}

/// Windows crash codes (NTSTATUS) a process can exit with.
fn crash_name(code: u32) -> Option<&'static str> {
    match code {
        0xC0000005 => Some("access violation"),
        0xC0000094 => Some("integer divide by zero"),
        0xC00000FD => Some("stack overflow"),
        0xC0000409 => Some("stack buffer overrun"),
        0xC000013A => Some("closed with Ctrl+C"),
        0xC0000135 => Some("a DLL is missing"),
        _ => None,
    }
}

/// "exit code 1", or "crash 0xC0000094, integer divide by zero" for Windows crash codes.
/// The code is what Python's subprocess reports: unsigned (3221225620) or signed (-1073741819).
pub fn exit_text(code: Option<i64>) -> String {
    let Some(code) = code else { return "still running".into() };
    let u = (code as u64 & 0xFFFF_FFFF) as u32;
    if u >= 0xC000_0000 {
        let name = crash_name(u).map(|n| format!(", {n}")).unwrap_or_default();
        return format!("crash 0x{u:08X}{name}");
    }
    format!("exit code {code}")
}

// ---- windows -----------------------------------------------------------------------------------

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

/// (hwnd, owner) of the invisible clip anchor window.
static ANCHOR: Mutex<(isize, isize)> = Mutex::new((0, 0));

/// Keep an invisible window of ours exactly over the clip rectangle.
///
/// Cursor tools that free a "stuck" cursor (the user's cursor_guard.pyw) keep a clip only when it
/// matches a window of the program in front: its outline, its client area, a small box in its
/// middle, or another top-level window of the same program. The mirrored phone screen is none of
/// those, so the F6 lock to the phone screen was released within 0.6 s (cursor_guard.log,
/// 2026-10-01). This window is never shown and never gets input; it only gives the clip a matching
/// window. It is owned by PhoneKey's window and made on the UI thread, which pumps its messages.
fn clip_anchor(owner: isize, r: &RECT) {
    let Ok(mut a) = ANCHOR.lock() else { return };
    let mut hwnd = a.0;
    if hwnd != 0 && (a.1 != owner || unsafe { IsWindow(int_to_hwnd(hwnd)) } == 0) {
        unsafe { DestroyWindow(int_to_hwnd(hwnd)) };
        hwnd = 0;
    }
    if hwnd == 0 {
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        let class = wide("STATIC");
        let title = wide("PhoneKey clip");
        let h = unsafe {
            CreateWindowExW(
                ex,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                int_to_hwnd(owner),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        hwnd = h as isize;
        *a = (hwnd, owner);
        if hwnd == 0 {
            return;
        }
    }
    unsafe {
        SetWindowPos(
            int_to_hwnd(hwnd),
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
}

/// Keep the PC cursor inside `rect` (client coordinates of `parent`), or release it
/// (`parent` or `rect` None).
pub fn clip_cursor(parent: Option<isize>, rect: Option<Rect>) {
    let (Some(parent), Some(rect)) = (parent, rect) else {
        unsafe { ClipCursor(null()) };
        return;
    };
    let hp = int_to_hwnd(parent);
    let mut tl = POINT { x: rect.x, y: rect.y };
    let mut br = POINT { x: rect.x + rect.w, y: rect.y + rect.h };
    unsafe {
        ClientToScreen(hp, &mut tl);
        ClientToScreen(hp, &mut br);
    }
    let r = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
    if rect.w > 1 && rect.h > 1 {
        // a 1x1 pin in the window's middle needs no anchor; without it the clip still works,
        // just not next to cursor tools
        clip_anchor(parent, &r);
    }
    unsafe { ClipCursor(&r) };
}

/// Release any cursor clip (`clip_cursor(None, None)`).
pub fn release_clip() {
    clip_cursor(None, None);
}

/// True if client point (x, y) of `parent` is on a monitor (a window can be dragged half off).
pub fn point_on_screen(parent: Option<isize>, x: i32, y: i32) -> bool {
    let Some(parent) = parent else { return true };
    let mut pt = POINT { x, y };
    unsafe {
        ClientToScreen(int_to_hwnd(parent), &mut pt);
        !MonitorFromPoint(pt, 0).is_null() // MONITOR_DEFAULTTONULL
    }
}

/// Give keyboard focus back to PhoneKey after scrcpy's window popped up.
pub fn bring_to_front(hwnd: isize) {
    let h = int_to_hwnd(hwnd);
    unsafe {
        let fg = GetForegroundWindow();
        if fg == h {
            return;
        }
        let a = if fg.is_null() { 0 } else { GetWindowThreadProcessId(fg, null_mut()) };
        let b = GetCurrentThreadId();
        if a != 0 && a != b {
            AttachThreadInput(a, b, 1);
        }
        SetForegroundWindow(h);
        if a != 0 && a != b {
            AttachThreadInput(a, b, 0);
        }
    }
}

// ---- process ----------------------------------------------------------------------------------

/// A running scrcpy. Its handle stays valid as long as this lives, so threads can poll it freely.
struct Proc {
    id: u64,
    pid: u32,
    child: Child,
}

impl Proc {
    fn handle(&self) -> HANDLE {
        self.child.as_raw_handle() as HANDLE
    }

    /// The exit code once it ended (unsigned, like Python's subprocess), None while it runs.
    fn poll(&self) -> Option<i64> {
        if unsafe { WaitForSingleObject(self.handle(), 0) } == 0x102 {
            return None; // WAIT_TIMEOUT
        }
        Some(self.exit_code())
    }

    fn exit_code(&self) -> i64 {
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.handle(), &mut code) };
        code as i64
    }

    fn wait(&self) -> i64 {
        unsafe { WaitForSingleObject(self.handle(), 0xFFFF_FFFF) };
        self.exit_code()
    }

    fn wait_timeout(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.handle(), ms) != 0x102 }
    }

    fn terminate(&self) {
        unsafe { TerminateProcess(self.handle(), 1) };
    }
}

// ---- Mirror -------------------------------------------------------------------------------------

/// off | starting | on | error | missing
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirrorState {
    Off,
    Starting,
    On,
    Error,
    Missing,
}

impl MirrorState {
    pub fn as_str(&self) -> &'static str {
        match self {
            MirrorState::Off => "off",
            MirrorState::Starting => "starting",
            MirrorState::On => "on",
            MirrorState::Error => "error",
            MirrorState::Missing => "missing",
        }
    }
}

/// A flag threads can wait on (threading.Event).
#[derive(Default)]
pub struct Flag {
    set: Mutex<bool>,
    cv: Condvar,
}

impl Flag {
    pub fn is_set(&self) -> bool {
        *self.set.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn set(&self) {
        *self.set.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }
    pub fn clear(&self) {
        *self.set.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }
    /// Wait until set; true if it is, false on timeout.
    pub fn wait(&self, timeout: Duration) -> bool {
        let g = self.set.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _) = self.cv.wait_timeout_while(g, timeout, |s| !*s).unwrap_or_else(|e| e.into_inner());
        *g
    }
}

/// Options of `Mirror::start` (the keyword arguments of the Python `start`).
#[derive(Clone, Debug)]
pub struct MirrorOptions {
    /// "720p", "1080p" or "native"
    pub size: String,
    pub fps: i32,
    pub audio: bool,
    pub screen_off: bool,
    pub renderer: String,
    /// GPU video decoding (scrcpy 5+)
    pub gpu: bool,
}

impl Default for MirrorOptions {
    fn default() -> Self {
        MirrorOptions {
            size: "720p".into(),
            fps: 60,
            audio: true,
            screen_off: false,
            renderer: "direct3d11".into(),
            gpu: true,
        }
    }
}

struct Data {
    proc: Option<Arc<Proc>>,
    /// id of the process being tracked (None: none; the tests set it without a real process)
    proc_id: Option<u64>,
    next_id: u64,
    child: Option<isize>,
    parent: Option<isize>,
    state: MirrorState,
    error: String,
    fps: Option<i32>,
    decoder: String,
    gpu_failed: bool,
    hwdec: Option<String>,
    output: VecDeque<String>,
    rect: Option<Rect>,
    visible: bool,
}

struct Inner {
    root: PathBuf,
    data: Mutex<Data>,
    stop: AtomicBool,
    embedded: Flag,
}

/// The scrcpy mirror. Cheap to share: methods take `&self`, and it is `Send + Sync`.
pub struct Mirror {
    inner: Arc<Inner>,
}

impl Inner {
    fn d(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Put the video window over the rectangle (caller holds the data lock or passes its values).
    fn apply(child: isize, rect: Rect, visible: bool) {
        let h = int_to_hwnd(child);
        unsafe {
            if visible {
                MoveWindow(h, rect.x, rect.y, rect.w.max(1), rect.h.max(1), 1);
                ShowWindow(h, SW_SHOWNA);
            } else {
                ShowWindow(h, SW_HIDE);
            }
        }
    }

    /// Read scrcpy's output, line by line, until it ends; then say how it ended.
    /// (`lines` are the raw lines; `wait` blocks until the process is over and gives its exit code.)
    fn read_output(&self, id: u64, lines: impl Iterator<Item = Vec<u8>>, wait: impl FnOnce() -> i64) {
        for raw in lines {
            let text = String::from_utf8_lossy(&raw);
            let line = text.trim_end();
            if line.is_empty() {
                continue;
            }
            let mut d = self.d();
            if d.output.len() >= 30 {
                d.output.pop_front();
            }
            d.output.push_back(line.to_string());
            if let Some(fps) = parse_fps(line) {
                d.fps = Some(fps);
            } else {
                log::info!(target: LOG, "scrcpy: {line}");
                if let Some(dec) = parse_decoder(line) {
                    d.decoder = dec;
                }
            }
            if line.starts_with("ERROR") {
                let e = line[6.min(line.len())..].trim();
                d.error = if e.is_empty() { line.to_string() } else { e.to_string() };
            }
        }
        let code = wait();
        let mut d = self.d();
        if d.proc_id == Some(id) || d.proc_id.is_none() {
            if !self.stop.load(Ordering::Acquire) {
                d.state = MirrorState::Error;
                if d.error.is_empty() {
                    d.error = format!("scrcpy stopped ({})", exit_text(Some(code)));
                }
                log::warn!(target: LOG, "scrcpy exited: {}", d.error);
                if d.hwdec.as_deref() == Some("auto") && !self.embedded.is_set() {
                    // died before showing a picture with GPU decoding: retry on the CPU (as 4.1 did)
                    d.gpu_failed = true;
                    log::warn!(target: LOG, "scrcpy: GPU video decoding failed, using CPU decoding from now on");
                }
            }
            d.child = None;
        }
    }

    /// scrcpy creates its window hidden and shows it on the first video frame, once it knows the
    /// video size (until then its size is 0x0 inside scrcpy). On 2026-09-30 a start died with exit
    /// code 0xC0000094 (integer divide by zero) before its first frame, right after PhoneKey had
    /// embedded and shown the still-hidden window. So only take our own scrcpy's window once
    /// scrcpy has shown it itself. It opens where it will end up, so nothing flashes elsewhere.
    fn attach(&self, proc: Arc<Proc>) {
        let title = wide(TITLE);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut found: Option<HWND> = None;
        while Instant::now() < deadline && !self.stop.load(Ordering::Acquire) && proc.poll().is_none() {
            let h = unsafe { FindWindowW(null(), title.as_ptr()) };
            if !h.is_null() && window_pid(h) == proc.pid && unsafe { IsWindowVisible(h) } != 0 {
                found = Some(h);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let Some(hwnd) = found.filter(|_| !self.stop.load(Ordering::Acquire)) else {
            if proc.poll().is_none() && !self.stop.load(Ordering::Acquire) {
                let mut d = self.d();
                d.state = MirrorState::Error;
                d.error = "scrcpy window did not appear".into();
            }
            return;
        };
        let Some(parent) = self.d().parent else { return };
        let hp = int_to_hwnd(parent);
        unsafe {
            let mut style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            style = (style & !((WS_POPUP | WS_CAPTION | WS_THICKFRAME) as isize)) | WS_CHILD as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex & !(WS_EX_APPWINDOW as isize)) | WS_EX_TOOLWINDOW as isize);
            // PhoneKey must not paint over the video window.
            let pstyle = GetWindowLongPtrW(hp, GWL_STYLE);
            SetWindowLongPtrW(hp, GWL_STYLE, pstyle | WS_CLIPCHILDREN as isize);
            SetParent(hwnd, hp);
            EnableWindow(hwnd, 0); // every click and key goes to PhoneKey
        }
        {
            let mut d = self.d();
            d.child = Some(hwnd as isize);
            if let Some(r) = d.rect {
                Inner::apply(hwnd as isize, r, d.visible);
            }
        }
        bring_to_front(parent);
        self.d().state = MirrorState::On;
        self.embedded.set();
        log::info!(target: LOG, "mirror window embedded");
        // scrcpy resizes its window when the phone rotates: keep putting it back.
        while !self.stop.load(Ordering::Acquire) && proc.poll().is_none() {
            std::thread::sleep(Duration::from_millis(250));
            let d = self.d();
            if d.child != Some(hwnd as isize) || unsafe { IsWindow(hwnd) } == 0 {
                return;
            }
            if d.visible {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                unsafe { GetWindowRect(hwnd, &mut r) };
                let mut tl = POINT { x: r.left, y: r.top };
                unsafe { ScreenToClient(hp, &mut tl) };
                let now = Rect::new(tl.x, tl.y, r.right - r.left, r.bottom - r.top);
                if let Some(want) = d.rect
                    && now != want
                {
                    Inner::apply(hwnd as isize, want, d.visible);
                }
            }
        }
    }
}

/// `(\d+) fps` anywhere in the line: the number before the first " fps" that follows a digit.
fn parse_fps(line: &str) -> Option<i32> {
    let mut from = 0;
    while let Some(i) = line[from..].find(" fps") {
        let end = from + i;
        let digits: String = line[..end].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let n: String = digits.chars().rev().collect();
            if let Ok(v) = n.parse() {
                return Some(v);
            }
        }
        from = end + 1;
    }
    None
}

/// `Video decoding: (\S+)`
fn parse_decoder(line: &str) -> Option<String> {
    let i = line.find("Video decoding: ")?;
    let rest = &line[i + "Video decoding: ".len()..];
    let word: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
    if word.is_empty() { None } else { Some(word) }
}

impl Mirror {
    /// `root`: the project root (scrcpy is looked for in `root/tools/scrcpy`, then on PATH).
    pub fn new(root: impl Into<PathBuf>) -> Mirror {
        Mirror {
            inner: Arc::new(Inner {
                root: root.into(),
                data: Mutex::new(Data {
                    proc: None,
                    proc_id: None,
                    next_id: 1,
                    child: None,
                    parent: None,
                    state: MirrorState::Off,
                    error: String::new(),
                    fps: None,
                    decoder: String::new(),
                    gpu_failed: false,
                    hwdec: None,
                    output: VecDeque::new(),
                    rect: None,
                    visible: true,
                }),
                stop: AtomicBool::new(false),
                embedded: Flag::default(),
            }),
        }
    }

    /// scrcpy is running (started and not ended).
    pub fn running(&self) -> bool {
        self.inner.d().proc.as_ref().map(|p| p.poll().is_none()).unwrap_or(false)
    }

    /// scrcpy runs, its window sits in ours, and it is shown.
    pub fn showing(&self) -> bool {
        let running = self.running();
        let d = self.inner.d();
        running && d.child.is_some() && d.visible
    }

    pub fn state(&self) -> MirrorState {
        self.inner.d().state
    }
    pub fn error(&self) -> String {
        self.inner.d().error.clone()
    }
    pub fn fps(&self) -> Option<i32> {
        self.inner.d().fps
    }
    /// What scrcpy 5+ reports: "d3d11va" (GPU) or "software" (CPU); empty if not known.
    pub fn decoder(&self) -> String {
        self.inner.d().decoder.clone()
    }
    /// A GPU-decoding start died early: use CPU decoding from now on.
    pub fn gpu_failed(&self) -> bool {
        self.inner.d().gpu_failed
    }
    pub fn set_gpu_failed(&self, v: bool) {
        self.inner.d().gpu_failed = v;
    }
    /// The `--hwdec` value of the last start.
    pub fn hwdec(&self) -> Option<String> {
        self.inner.d().hwdec.clone()
    }
    /// The last 30 lines scrcpy printed.
    pub fn output(&self) -> Vec<String> {
        self.inner.d().output.iter().cloned().collect()
    }
    /// The embedded video window, once it sits inside ours.
    pub fn child(&self) -> Option<isize> {
        self.inner.d().child
    }
    /// Set when the video window sits inside PhoneKey.
    pub fn embedded_event(&self) -> &Flag {
        &self.inner.embedded
    }

    /// Start scrcpy for phone `serial` and embed its window into `parent` (an HWND) over `rect`
    /// (client coordinates). False when it could not be started (see `state()` / `error()`).
    pub fn start(&self, adb_path: &str, serial: &str, parent: isize, rect: Rect, opts: &MirrorOptions) -> bool {
        self.stop();
        let inner = &self.inner;
        let Some(exe) = find_scrcpy(&inner.root) else {
            let mut d = inner.d();
            d.state = MirrorState::Missing;
            d.error = "scrcpy not found. Run setup.bat once (it downloads scrcpy into tools\\scrcpy).".into();
            return false;
        };
        {
            let mut d = inner.d();
            d.parent = Some(parent);
            d.rect = Some(rect);
            d.fps = None;
            d.decoder.clear();
            d.error.clear();
            d.output.clear();
        }
        inner.stop.store(false, Ordering::Release);
        inner.embedded.clear();
        // Open the window where it will end up (screen coordinates), so nothing flashes elsewhere.
        let mut tl = POINT { x: rect.x, y: rect.y };
        unsafe { ClientToScreen(int_to_hwnd(parent), &mut tl) };
        let mut args: Vec<String> = vec![
            "-s".into(),
            serial.into(),
            "--window-title".into(),
            TITLE.into(),
            "--window-borderless".into(),
            "--keyboard=disabled".into(),
            "--mouse=disabled".into(),
            "--print-fps".into(),
            "--disable-screensaver".into(),
            // Measured on the Redmi Note 12 Pro with the game running: real-time encoder priority
            // is harmless; 720p instead of 1080p cuts ~20 ms. (OpenGL was no faster when embedded.)
            "--video-codec-options=priority:int=0,latency:int=0".into(),
            format!("--render-driver={}", opts.renderer),
            format!("--max-fps={}", opts.fps),
            format!("--video-bit-rate={}", bit_rate_of(&opts.size)),
            format!("--window-x={}", tl.x),
            format!("--window-y={}", tl.y),
            format!("--window-width={}", rect.w.max(64)),
            format!("--window-height={}", rect.h.max(64)),
        ];
        let max_size = size_of(&opts.size);
        if max_size != 0 {
            args.push(format!("--max-size={max_size}"));
        }
        if !opts.audio {
            args.push("--no-audio".into());
        }
        if opts.screen_off {
            args.push("--turn-screen-off".into());
        }
        let hwdec = hwdec_mode(&scrcpy_version(&exe), opts.gpu, inner.d().gpu_failed);
        inner.d().hwdec = hwdec.map(|s| s.to_string());
        if let Some(h) = hwdec {
            args.push(format!("--hwdec={h}"));
        }
        log::info!(target: LOG, "starting scrcpy: {}", args.join(" "));

        let spawned = std::io::pipe().and_then(|(reader, writer)| {
            let mut cmd = Command::new(&exe);
            cmd.args(&args)
                .env("ADB", adb_path) // share PhoneKey's adb server (no version fights)
                .stdin(Stdio::null())
                .stdout(writer.try_clone()?)
                .stderr(writer)
                .creation_flags(CREATE_NO_WINDOW);
            let child = cmd.spawn()?;
            drop(cmd); // closes our copies of the pipe's write end
            Ok((reader, child))
        });
        let (reader, child) = match spawned {
            Ok(v) => v,
            Err(e) => {
                let mut d = inner.d();
                d.state = MirrorState::Error;
                d.error = format!("cannot start scrcpy: {e}");
                return false;
            }
        };
        let proc = {
            let mut d = inner.d();
            let id = d.next_id;
            d.next_id += 1;
            let proc = Arc::new(Proc { id, pid: child.id(), child });
            d.proc = Some(proc.clone());
            d.proc_id = Some(id);
            d.state = MirrorState::Starting;
            proc
        };
        // One thread reads the pipe; another handles the lines and notices the process ending even
        // when the pipe never closes (scrcpy may start an adb server that keeps a copy of it open).
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("mirror-pipe".into())
            .spawn(move || {
                let mut r = BufReader::new(reader);
                loop {
                    let mut buf = Vec::new();
                    match r.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if tx.send(buf).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .ok();
        let (a, p1) = (inner.clone(), proc.clone());
        std::thread::Builder::new()
            .name("mirror-output".into())
            .spawn(move || {
                let p = p1.clone();
                let mut ended: Option<Instant> = None;
                let lines = std::iter::from_fn(move || {
                    loop {
                        match rx.recv_timeout(Duration::from_millis(50)) {
                            Ok(buf) => return Some(buf),
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                if p.poll().is_some() {
                                    // over: give the last lines a moment to arrive
                                    let t = *ended.get_or_insert_with(Instant::now);
                                    if t.elapsed() > Duration::from_millis(200) {
                                        return None;
                                    }
                                }
                            }
                        }
                    }
                });
                let id = p1.id;
                a.read_output(id, lines, move || p1.wait());
            })
            .ok();
        let (a, p2) = (inner.clone(), proc);
        std::thread::Builder::new().name("mirror-attach".into()).spawn(move || a.attach(p2)).ok();
        true
    }

    /// Stop scrcpy (if running).
    pub fn stop(&self) {
        let inner = &self.inner;
        inner.stop.store(true, Ordering::Release);
        let proc = {
            let mut d = inner.d();
            d.proc_id = None;
            d.child = None;
            d.proc.take()
        };
        if let Some(p) = proc
            && p.poll().is_none()
        {
            p.terminate();
            if !p.wait_timeout(3000) {
                p.terminate(); // kill
            }
        }
        let mut d = inner.d();
        if matches!(d.state, MirrorState::On | MirrorState::Starting) {
            d.state = MirrorState::Off;
        }
    }

    /// Keep the video window over `rect` (PhoneKey client coordinates); cheap to call often.
    pub fn place(&self, rect: Rect, visible: bool) {
        let (changed, child) = {
            let mut d = self.inner.d();
            let changed = d.rect != Some(rect) || d.visible != visible;
            d.rect = Some(rect);
            d.visible = visible;
            (changed, d.child)
        };
        if changed && let Some(c) = child {
            Inner::apply(c, rect, visible);
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_exit_codes() {
        assert_eq!(exit_text(Some(0)), "exit code 0");
        assert_eq!(exit_text(Some(2)), "exit code 2");
        assert_eq!(exit_text(None), "still running");
    }

    #[test]
    fn windows_crash_codes() {
        // subprocess reports NTSTATUS crash codes as large positive numbers on Windows
        assert_eq!(exit_text(Some(3221225620)), "crash 0xC0000094, integer divide by zero");
        assert_eq!(exit_text(Some(-1073741819)), "crash 0xC0000005, access violation");
        assert_eq!(exit_text(Some(0xC0001234)), "crash 0xC0001234");
    }

    #[test]
    fn old_or_unknown_scrcpy_gets_no_option() {
        assert_eq!(hwdec_mode(&[4, 1], true, false), None);
        assert_eq!(hwdec_mode(&[], true, false), None);
    }

    #[test]
    fn gpu_on_off_and_fallback() {
        assert_eq!(hwdec_mode(&[5, 0], true, false), Some("auto"));
        assert_eq!(hwdec_mode(&[6, 2], true, false), Some("auto"));
        assert_eq!(hwdec_mode(&[5, 0], false, false), Some("disabled"));
        assert_eq!(hwdec_mode(&[5, 0], true, true), Some("disabled"));
    }

    /// Feed scrcpy output lines to a Mirror as if a process had printed them and ended with `code`.
    fn run_output(lines: &[&str], code: i64, hwdec: &str, embedded: bool) -> Mirror {
        let m = Mirror::new(".");
        {
            let mut d = m.inner.d();
            d.proc_id = Some(7);
            d.hwdec = Some(hwdec.to_string());
        }
        if embedded {
            m.inner.embedded.set();
        }
        let raw: Vec<Vec<u8>> = lines.iter().map(|l| format!("{l}\n").into_bytes()).collect();
        m.inner.read_output(7, raw.into_iter(), || code);
        m
    }

    #[test]
    fn reads_the_decoder() {
        let m = run_output(&["INFO: Renderer: direct3d11", "INFO: Video decoding: d3d11va", "INFO: 60 fps"], 0, "auto", true);
        assert_eq!(m.decoder(), "d3d11va");
        assert_eq!(m.fps(), Some(60));
        assert_eq!(m.output().len(), 3);
    }

    #[test]
    fn early_death_with_gpu_falls_back_to_cpu() {
        let m = run_output(&["INFO: Video decoding: d3d11va"], 3221225477, "auto", false);
        assert!(m.gpu_failed());
        assert_eq!(m.state(), MirrorState::Error);
        assert_eq!(m.error(), "scrcpy stopped (crash 0xC0000005, access violation)");
    }

    #[test]
    fn death_after_a_picture_or_on_cpu_keeps_the_choice() {
        assert!(!run_output(&[], 1, "auto", true).gpu_failed()); // e.g. phone unplugged mid-game
        assert!(!run_output(&[], 1, "disabled", false).gpu_failed());
    }

    #[test]
    fn error_lines_become_the_error_text() {
        let m = run_output(&["INFO: x", "ERROR: Could not find any ADB device", "WARN: y"], 1, "disabled", false);
        assert_eq!(m.error(), "Could not find any ADB device");
        let m = run_output(&["ERROR"], 1, "disabled", false);
        assert_eq!(m.error(), "ERROR");
    }

    #[test]
    fn a_stopped_mirror_does_not_turn_into_an_error() {
        let m = Mirror::new(".");
        m.inner.d().proc_id = Some(3);
        m.inner.stop.store(true, Ordering::Release);
        m.inner.read_output(3, std::iter::empty(), || 1);
        assert_eq!(m.state(), MirrorState::Off);
        // the output of an older process never touches the state of a newer one
        let m = Mirror::new(".");
        m.inner.d().proc_id = Some(9);
        m.inner.read_output(3, std::iter::empty(), || 1);
        assert_eq!(m.state(), MirrorState::Off);
    }

    #[test]
    fn parsing_helpers() {
        assert_eq!(parse_fps("INFO: 60 fps"), Some(60));
        assert_eq!(parse_fps("a1 23 fps"), Some(23));
        assert_eq!(parse_fps("no frames here"), None);
        assert_eq!(parse_fps("x fps then 30 fps"), Some(30));
        assert_eq!(parse_decoder("INFO: Video decoding: software"), Some("software".into()));
        assert_eq!(parse_decoder("INFO: Video decoding: "), None);
        assert_eq!(parse_version("scrcpy 5.0 <https://github.com/Genymobile/scrcpy>"), vec![5, 0]);
        assert_eq!(parse_version("scrcpy 3.3.4\n"), vec![3, 3]);
        assert_eq!(parse_version("garbage"), Vec::<u32>::new());
        assert_eq!(size_of("720p"), 1280);
        assert_eq!(size_of("native"), 0);
        assert_eq!(bit_rate_of("1080p"), "16M");
        assert_eq!(bit_rate_of("weird"), "16M");
    }

    #[test]
    fn missing_scrcpy_sets_the_state() {
        // a project root without tools/scrcpy; PATH may or may not have scrcpy
        let root = std::env::temp_dir().join("phonekey-no-such-root");
        let m = Mirror::new(&root);
        if find_scrcpy(&root).is_none() {
            assert!(!m.start("adb", "x", 0, Rect::new(0, 0, 100, 100), &MirrorOptions::default()));
            assert_eq!(m.state(), MirrorState::Missing);
            assert!(m.error().starts_with("scrcpy not found"));
        }
        assert!(!m.running() && !m.showing());
    }

    /// Runs the project's real scrcpy against a phone that does not exist: it must be started with the
    /// right arguments, its output read, and its death noticed (and the GPU choice undone).
    /// `cargo test -p pk-win -- --ignored mirror`
    #[test]
    #[ignore = "starts the real scrcpy.exe from tools/scrcpy"]
    fn real_scrcpy_without_a_phone_ends_in_error() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(exe) = find_scrcpy(&root) else {
            eprintln!("no scrcpy found: skipped");
            return;
        };
        assert!(scrcpy_version(&exe) >= vec![4, 0], "{:?}", scrcpy_version(&exe));
        let adb = root.join("tools/platform-tools/adb.exe");
        let win = crate::window::Window::create("mirror test", 400, 300).unwrap();
        let m = Mirror::new(&root);
        let ok = m.start(adb.to_str().unwrap(), "no-such-phone", win.hwnd(), Rect::new(10, 10, 200, 100), &MirrorOptions::default());
        assert!(ok);
        assert!(matches!(m.state(), MirrorState::Starting | MirrorState::Error));
        let t = Instant::now();
        while m.state() != MirrorState::Error && t.elapsed() < Duration::from_secs(40) {
            win.wait_events(20);
        }
        assert_eq!(m.state(), MirrorState::Error, "output: {:?}", m.output());
        assert!(!m.error().is_empty());
        assert!(!m.output().is_empty());
        assert!(!m.running());
        if m.hwdec().as_deref() == Some("auto") {
            assert!(m.gpu_failed()); // it died before a picture: CPU decoding next time
        }
        m.stop();
    }

    #[test]
    fn flag_waits() {
        let f = Flag::default();
        assert!(!f.is_set());
        assert!(!f.wait(Duration::from_millis(5)));
        f.set();
        assert!(f.is_set() && f.wait(Duration::from_millis(5)));
        f.clear();
        assert!(!f.is_set());
    }

    #[test]
    fn point_on_screen_and_clip_release() {
        assert!(point_on_screen(None, 5, 5));
        release_clip(); // harmless without a clip
    }
}
