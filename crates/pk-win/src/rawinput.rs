//! PhoneKey native mouse input (port of native/pkinput/src/lib.rs and phonekey/nativeinput.py).
//!
//! A dedicated thread owns a hidden message-only window registered for raw mouse and keyboard input
//! (WM_INPUT, RIDEV_INPUTSINK). Every mouse report is added to an accumulator and timestamped
//! with QueryPerformanceCounter (the clock `pk_base::clock::now()` uses), and an event wakes
//! whoever waits in [`NativeMouse::wait`]. Reading the mouse never waits for PhoneKey's drawing or
//! event loop.
//!
//! The raw-input registration belongs to this thread; the main window never registers raw input.
//! Key names are not made here: [`NativeEvent::Key`] carries the virtual key and the flags
//! (make code, `0x8000` if E0-extended) for pk-base's `key_name`.

#![allow(non_snake_case, clippy::upper_case_acronyms)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetEvent, SetThreadPriority, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::{GetRawInputData, RAWINPUTDEVICE, RegisterRawInputDevices};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClipCursor, GetMessageW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer, WNDCLASSEXW,
};

use crate::sys::{Handle, create_timer, wide};

type BOOL = i32;

const WM_INPUT: u32 = 0x00FF;
const WM_CLOSE: u32 = 0x0010;
const WM_DESTROY: u32 = 0x0002;
const WM_TIMER: u32 = 0x0113;
const RID_INPUT: u32 = 0x10000003;
const RIM_TYPEMOUSE: u32 = 0;
const RIM_TYPEKEYBOARD: u32 = 1;
const RI_KEY_BREAK: u16 = 1;
const RI_KEY_E0: u16 = 2;
const RIDEV_INPUTSINK: u32 = 0x00000100;
const RIDEV_REMOVE: u32 = 0x00000001;
const MOUSE_MOVE_ABSOLUTE: u16 = 0x01;
const HWND_MESSAGE: isize = -3;
const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;
const INFINITE: u32 = 0xFFFFFFFF;

#[link(name = "kernel32")]
unsafe extern "system" {
    // not in windows-sys without its Security feature
    fn CreateEventW(attr: *const c_void, manual: BOOL, initial: BOOL, name: *const u16) -> Handle;
}

#[repr(C)]
struct RAWINPUTHEADER {
    dwType: u32,
    dwSize: u32,
    hDevice: isize,
    wParam: usize,
}

#[repr(C)]
struct RAWMOUSE {
    usFlags: u16,
    _pad: u16,
    usButtonFlags: u16,
    usButtonData: u16,
    ulRawButtons: u32,
    lLastX: i32,
    lLastY: i32,
    ulExtraInformation: u32,
}

#[repr(C)]
struct RAWINPUT {
    header: RAWINPUTHEADER,
    mouse: RAWMOUSE,
}

#[repr(C)]
struct RAWKEYBOARD {
    MakeCode: u16,
    Flags: u16,
    Reserved: u16,
    VKey: u16,
    Message: u32,
    ExtraInformation: u32,
}

#[repr(C)]
struct RAWINPUTKB {
    header: RAWINPUTHEADER,
    keyboard: RAWKEYBOARD,
}

/// Movement taken from the accumulator.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct PkState {
    pub dx: i64,
    pub dy: i64,
    pub first_qpc: i64,
    pub last_qpc: i64,
    pub qpc_freq: i64,
    pub reports: i32,
}

/// A queued button / wheel / key event, as the input thread saw it.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PkEvent {
    qpc: i64,
    code: u16,
    flags: u16,
    kind: u8,
    down: u8,
    wheel: i16,
}

static ACC: Mutex<PkState> =
    Mutex::new(PkState { dx: 0, dy: 0, first_qpc: 0, last_qpc: 0, qpc_freq: 0, reports: 0 });
static EVENT: AtomicIsize = AtomicIsize::new(0); // set on movement
static EVENT_Q: AtomicIsize = AtomicIsize::new(0); // set on a button, wheel or key event
static TIMER: AtomicIsize = AtomicIsize::new(0); // high-resolution timer for wait_hold
static WAKE: AtomicBool = AtomicBool::new(false); // wake was called
static LAST_CALL: AtomicI64 = AtomicI64::new(0); // when PhoneKey last waited for input (QPC)
static QUEUE: Mutex<Vec<PkEvent>> = Mutex::new(Vec::new());
static HWND_MAIN: AtomicIsize = AtomicIsize::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

fn ev(a: &AtomicIsize) -> Handle {
    a.load(Ordering::Acquire) as Handle
}

fn push(e: PkEvent) {
    if let Ok(mut q) = QUEUE.lock()
        && q.len() < 4096
    {
        q.push(e);
    }
    for h in [ev(&EVENT), ev(&EVENT_Q)] {
        if !h.is_null() {
            unsafe { SetEvent(h) };
        }
    }
}

fn qpc() -> i64 {
    let mut c = 0i64;
    unsafe { QueryPerformanceCounter(&mut c) };
    c
}

fn qpc_freq() -> i64 {
    let mut f = 0i64;
    unsafe { QueryPerformanceFrequency(&mut f) };
    f
}

/// One raw input report (mouse or keyboard) at `p`. Returns true if the mouse moved.
unsafe fn on_raw(p: *const u8, t: i64) -> bool {
    let header = unsafe { &*(p as *const RAWINPUTHEADER) };
    if header.dwType == RIM_TYPEMOUSE {
        let raw = unsafe { &*(p as *const RAWINPUT) };
        return on_mouse(&raw.mouse, t);
    }
    if header.dwType == RIM_TYPEKEYBOARD {
        let raw = unsafe { &*(p as *const RAWINPUTKB) };
        let kb = &raw.keyboard;
        if kb.VKey != 0 && kb.VKey != 0xFF {
            push(PkEvent {
                qpc: t,
                code: kb.VKey,
                flags: (kb.MakeCode & 0x7FFF) | if kb.Flags & RI_KEY_E0 != 0 { 0x8000 } else { 0 },
                kind: 3,
                down: if kb.Flags & RI_KEY_BREAK != 0 { 0 } else { 1 },
                wheel: 0,
            });
        }
    }
    false
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_INPUT {
        let t = qpc();
        let hsize = std::mem::size_of::<RAWINPUTHEADER>() as u32;
        let mut buf = [0u64; 8]; // 64 bytes: enough for a mouse or keyboard RAWINPUT
        let mut size = std::mem::size_of_val(&buf) as u32;
        let got = unsafe { GetRawInputData(l as _, RID_INPUT, buf.as_mut_ptr() as *mut c_void, &mut size, hsize) };
        if got != u32::MAX && unsafe { on_raw(buf.as_ptr() as *const u8, t) } {
            let e = ev(&EVENT);
            if !e.is_null() {
                unsafe { SetEvent(e) };
            }
        }
        return unsafe { DefWindowProcW(h, m, w, l) };
    }
    if m == WM_TIMER {
        watchdog();
        return 0;
    }
    if m == WM_CLOSE {
        let devs = [
            RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_REMOVE, hwndTarget: null_mut() },
            RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_REMOVE, hwndTarget: null_mut() },
        ];
        unsafe {
            RegisterRawInputDevices(devs.as_ptr(), 2, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
            DestroyWindow(h);
        }
        return 0;
    }
    if m == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// Returns true if the mouse moved (the caller then wakes the waiter).
fn on_mouse(mouse: &RAWMOUSE, t: i64) -> bool {
    let mut moved = false;
    if mouse.usFlags & MOUSE_MOVE_ABSOLUTE == 0 && (mouse.lLastX != 0 || mouse.lLastY != 0) {
        if let Ok(mut a) = ACC.lock() {
            if a.reports == 0 {
                a.first_qpc = t;
            }
            a.dx += mouse.lLastX as i64;
            a.dy += mouse.lLastY as i64;
            a.last_qpc = t;
            a.reports += 1;
        }
        moved = true;
    }
    let b = mouse.usButtonFlags;
    if b == 0 {
        return moved;
    }
    // (down bit, up bit, button number)
    for (dn, up, code) in [(0x1u16, 0x2u16, 1u16), (0x4, 0x8, 2), (0x10, 0x20, 3), (0x40, 0x80, 4), (0x100, 0x200, 5)] {
        if b & dn != 0 {
            push(PkEvent { qpc: t, code, flags: 0, kind: 1, down: 1, wheel: 0 });
        }
        if b & up != 0 {
            push(PkEvent { qpc: t, code, flags: 0, kind: 1, down: 0, wheel: 0 });
        }
    }
    if b & 0x400 != 0 {
        push(PkEvent { qpc: t, code: 0, flags: 0, kind: 2, down: 0, wheel: mouse.usButtonData as i16 });
    }
    moved
}

/// PhoneKey holds the hidden cursor on one pixel while it reads the mouse here. If PhoneKey stops
/// asking for input (hung), let the cursor go, so the PC stays usable.
fn watchdog() {
    let last = LAST_CALL.load(Ordering::Relaxed);
    if last == 0 {
        return;
    }
    if qpc() - last < 2 * qpc_freq() {
        return;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetClipCursor(&mut r) } != 0 && r.right - r.left <= 2 && r.bottom - r.top <= 2 {
        unsafe { ClipCursor(null()) };
    }
}

fn run_thread(ready: std::sync::mpsc::Sender<bool>) {
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let inst = GetModuleHandleW(null());
        let class = wide("PhoneKeyRawInput");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc); // already registered after a restart: fine
        let name = wide("PhoneKey raw input");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE as HWND,
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(false);
            return;
        }
        let devs = [
            RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
            RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
        ];
        if RegisterRawInputDevices(devs.as_ptr(), 2, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
            DestroyWindow(hwnd);
            let _ = ready.send(false);
            return;
        }
        HWND_MAIN.store(hwnd as isize, Ordering::Release);
        SetTimer(hwnd, 1, 500, None); // watchdog
        let _ = ready.send(true);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
        HWND_MAIN.store(0, Ordering::Release);
        RUNNING.store(false, Ordering::Release);
    }
}

/// pk_start: 1 = running (or already running), 0 = failed.
fn start_thread() -> bool {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return true;
    }
    if EVENT.load(Ordering::Acquire) == 0 {
        let e = unsafe { CreateEventW(null(), 0, 0, null()) };
        EVENT.store(e as isize, Ordering::Release);
    }
    if EVENT_Q.load(Ordering::Acquire) == 0 {
        let e = unsafe { CreateEventW(null(), 0, 0, null()) };
        EVENT_Q.store(e as isize, Ordering::Release);
    }
    if TIMER.load(Ordering::Acquire) == 0 {
        // High resolution: waits end within ~0.5 ms without raising the system timer rate.
        // Older Windows (before 10 1803) lacks it; a normal timer still works, just coarser.
        TIMER.store(create_timer() as isize, Ordering::Release);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    match std::thread::Builder::new().name("pk-raw-input".into()).spawn(move || run_thread(tx)) {
        Ok(h) => {
            if let Ok(mut t) = THREAD.lock() {
                *t = Some(h);
            }
        }
        Err(_) => {
            RUNNING.store(false, Ordering::Release);
            return false;
        }
    }
    match rx.recv() {
        Ok(true) => true,
        _ => {
            RUNNING.store(false, Ordering::Release);
            false
        }
    }
}

/// pk_stop: returns once the input thread has ended.
fn stop_thread() {
    let h = HWND_MAIN.load(Ordering::Acquire);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) };
    }
    // Wait for the thread to end, so a start right after this starts a fresh one.
    let t = THREAD.lock().ok().and_then(|mut t| t.take());
    if let Some(t) = t {
        let _ = t.join();
    }
    RUNNING.store(false, Ordering::Release);
}

/// pk_take: take what has built up, without waiting.
fn take_state() -> PkState {
    let freq = qpc_freq();
    let s = match ACC.lock() {
        Ok(mut a) => {
            let s = *a;
            *a = PkState::default();
            s
        }
        Err(_) => PkState::default(),
    };
    PkState { qpc_freq: freq, ..s }
}

/// pk_wait: wait up to `ms` for movement, take it.
fn wait_plain(ms: u32) -> PkState {
    LAST_CALL.store(qpc(), Ordering::Relaxed);
    let e = ev(&EVENT);
    if !e.is_null() {
        let pending = ACC.lock().map(|a| a.reports).unwrap_or(0) + QUEUE.lock().map(|q| q.len() as i32).unwrap_or(0);
        if pending == 0 {
            unsafe { WaitForSingleObject(e, ms) };
        }
    }
    take_state()
}

fn queued() -> bool {
    QUEUE.lock().map(|q| !q.is_empty()).unwrap_or(false)
}

/// pk_wait_hold: like pk_wait, for a caller that may send movement only every so often. Movement that
/// arrives in the first `hold_us` does not end the wait; movement arriving after it does, at once;
/// movement still waiting at `due_us` ends it then. Buttons and keys always end it at once. A fast
/// mouse (1000-8000 reports a second) then wakes the caller about once per send instead of once per
/// report, and never later than waking on every report would.
fn wait_hold(timeout_us: u32, hold_us: u32, due_us: u32) -> PkState {
    LAST_CALL.store(qpc(), Ordering::Relaxed);
    let (ev_, evq, timer) = (ev(&EVENT), ev(&EVENT_Q), ev(&TIMER));
    if ev_.is_null() || evq.is_null() || timer.is_null() {
        return wait_plain(timeout_us.div_ceil(1000));
    }
    let freq = qpc_freq();
    let start = qpc();
    let at = |us: u32| start + us as i64 * freq / 1_000_000;
    let (end, hold_end) = (at(timeout_us), at(hold_us));
    let due_end = at(due_us.max(hold_us));
    loop {
        if queued() || WAKE.swap(false, Ordering::AcqRel) {
            break;
        }
        let now = qpc();
        if now >= end {
            break;
        }
        let last = ACC.lock().map(|a| if a.reports > 0 { Some(a.last_qpc) } else { None }).unwrap_or(None);
        if let Some(last) = last
            && (last >= hold_end || now >= due_end)
        {
            break; // movement after the hold, or held movement that is due
        }
        // Before the hold ends, movement does not wake us (only buttons, keys and the timer do).
        // After it, a new report wakes us at once; held movement waits at most until due_end.
        let (until, handles) = if now < hold_end {
            (hold_end.min(end), 2)
        } else if last.is_some() {
            (due_end.min(end), 3)
        } else {
            (end, 3)
        };
        let due = -((until - now) * 10_000_000 / freq).max(1); // relative, in 100 ns units
        unsafe { SetWaitableTimer(timer, &due, 0, None, null(), 0) };
        let hs = [evq, timer, ev_];
        unsafe { WaitForMultipleObjects(handles, hs.as_ptr(), 0, INFINITE) };
    }
    take_state()
}

/// pk_wake: end a wait_hold now (the caller's state changed).
fn wake_waiter() {
    WAKE.store(true, Ordering::Release);
    for h in [ev(&EVENT), ev(&EVENT_Q)] {
        if !h.is_null() {
            unsafe { SetEvent(h) };
        }
    }
}

/// pk_events: take queued button/wheel/key events (oldest first).
fn drain_events(max: usize) -> Vec<PkEvent> {
    let mut q = match QUEUE.lock() {
        Ok(q) => q,
        Err(_) => return Vec::new(),
    };
    let n = q.len().min(max);
    q.drain(..n).collect()
}

// ---- the safe API ---------------------------------------------------------------------------------

/// One queued event. `t` is in seconds on the QueryPerformanceCounter clock (the same as
/// `pk_base::clock::now()`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NativeEvent {
    /// `code`: 1 left, 2 right, 3 middle, 4 X1, 5 X2 (see [`button_name`]).
    Button { code: u16, down: bool, t: f64 },
    /// `wheel`: +/- notches * 120.
    Wheel { wheel: i16, t: f64 },
    /// `vk`: virtual key; `flags`: make code, `0x8000` if E0-extended.
    Key { vk: u16, flags: u16, down: bool, t: f64 },
}

impl NativeEvent {
    pub fn t(&self) -> f64 {
        match *self {
            NativeEvent::Button { t, .. } | NativeEvent::Wheel { t, .. } | NativeEvent::Key { t, .. } => t,
        }
    }
}

/// PhoneKey's name of a raw mouse button code (`BUTTON_NAMES` in nativeinput.py).
pub fn button_name(code: u16) -> Option<&'static str> {
    match code {
        1 => Some("mouse left"),
        2 => Some("mouse right"),
        3 => Some("mouse middle"),
        4 => Some("mouse 4"),
        5 => Some("mouse 5"),
        _ => None,
    }
}

/// Raw mouse input from the native thread. There is one input thread per process; every
/// `NativeMouse` talks to it. `Send + Sync`: share it with an `Arc`.
pub struct NativeMouse {
    available: AtomicBool,
}

impl Default for NativeMouse {
    fn default() -> Self {
        NativeMouse::new()
    }
}

impl NativeMouse {
    pub fn new() -> NativeMouse {
        NativeMouse { available: AtomicBool::new(false) }
    }

    /// Start the input thread. True when it runs (also when it already did).
    pub fn start(&self) -> bool {
        let ok = start_thread();
        self.available.store(ok, Ordering::Release);
        if !ok {
            log::warn!(target: "phonekey.nativeinput", "native mouse input failed to start; using the window's input");
        }
        ok
    }

    /// Stop the input thread (returns once it has ended) and clear `available`.
    pub fn stop(&self) {
        if self.available.swap(false, Ordering::AcqRel) {
            stop_thread();
        }
    }

    /// True while the input thread runs.
    pub fn available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    /// `(dx, dy, time of the last report in seconds, reports)`, waiting up to `timeout_ms` for movement.
    /// The time is on the QueryPerformanceCounter clock; it is 0.0 when there were no reports.
    ///
    /// `hold_s` / `due_s`: movement arriving in the first `hold_s` does not end the wait (the caller
    /// could not send it yet anyway); held movement ends it at `due_s`. Buttons, wheel and keys always
    /// end it at once. Without a started input thread this returns at once with nothing.
    pub fn wait(&self, timeout_ms: u32, hold_s: f64, due_s: f64) -> (i64, i64, f64, i32) {
        // rounded up: waking a microsecond early would find the camera not ready yet
        let us = |s: f64| (s * 1e6).ceil().clamp(0.0, u32::MAX as f64) as u32;
        let st = wait_hold(timeout_ms.saturating_mul(1000), us(hold_s), us(due_s));
        let t = if st.reports != 0 && st.qpc_freq != 0 { st.last_qpc as f64 / st.qpc_freq as f64 } else { 0.0 };
        (st.dx, st.dy, t, st.reports)
    }

    /// End the current wait at once (the thread should look at PhoneKey's state again).
    pub fn wake(&self) {
        wake_waiter();
    }

    /// Drop whatever movement has built up (e.g. while mouse look was off).
    pub fn take(&self) {
        take_state();
    }

    /// Queued button / wheel / key events, oldest first (at most 256 per call, like nativeinput.py).
    pub fn events(&self) -> Vec<NativeEvent> {
        let freq = qpc_freq() as f64;
        drain_events(256)
            .into_iter()
            .filter_map(|e| {
                let t = e.qpc as f64 / freq;
                match e.kind {
                    1 => Some(NativeEvent::Button { code: e.code, down: e.down != 0, t }),
                    2 => Some(NativeEvent::Wheel { wheel: e.wheel, t }),
                    3 => Some(NativeEvent::Key { vk: e.code, flags: e.flags, down: e.down != 0, t }),
                    _ => None,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The input state is process-wide: tests that touch it run one at a time.
    static LOCK: Mutex<()> = Mutex::new(());

    fn mouse(x: i32, y: i32, buttons: u16, data: u16) -> RAWMOUSE {
        RAWMOUSE {
            usFlags: 0,
            _pad: 0,
            usButtonFlags: buttons,
            usButtonData: data,
            ulRawButtons: 0,
            lLastX: x,
            lLastY: y,
            ulExtraInformation: 0,
        }
    }

    #[test]
    fn mouse_reports_accumulate_and_buttons_queue() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        take_state();
        drain_events(10_000);
        assert!(on_mouse(&mouse(3, -2, 0, 0), 100));
        assert!(on_mouse(&mouse(4, 5, 0x1, 0), 200)); // left down
        assert!(!on_mouse(&mouse(0, 0, 0x2 | 0x20, 0), 300)); // left up, middle up
        assert!(!on_mouse(&mouse(0, 0, 0x400, (-120i16) as u16), 400)); // wheel down one notch
        let mut abs = mouse(500, 500, 0, 0);
        abs.usFlags = MOUSE_MOVE_ABSOLUTE; // absolute devices (pens, remote desktop) are not movement
        assert!(!on_mouse(&abs, 500));
        let s = take_state();
        assert_eq!((s.dx, s.dy, s.reports), (7, 3, 2));
        assert_eq!((s.first_qpc, s.last_qpc), (100, 200));
        assert!(s.qpc_freq > 0);
        assert_eq!(take_state().reports, 0);
        let evs = drain_events(100);
        assert_eq!(evs.len(), 4);
        assert_eq!((evs[0].kind, evs[0].code, evs[0].down), (1, 1, 1));
        assert_eq!((evs[1].kind, evs[1].code, evs[1].down), (1, 1, 0));
        assert_eq!((evs[2].kind, evs[2].code, evs[2].down), (1, 3, 0));
        assert_eq!((evs[3].kind, evs[3].wheel), (2, -120));
    }

    #[test]
    fn keyboard_reports_carry_vk_and_flags() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        drain_events(10_000);
        let make = |vk: u16, make_code: u16, flags: u16| RAWINPUTKB {
            header: RAWINPUTHEADER { dwType: RIM_TYPEKEYBOARD, dwSize: 0, hDevice: 0, wParam: 0 },
            keyboard: RAWKEYBOARD { MakeCode: make_code, Flags: flags, Reserved: 0, VKey: vk, Message: 0, ExtraInformation: 0 },
        };
        let k = make(0xA5, 0x38, RI_KEY_E0); // right alt down
        assert!(!unsafe { on_raw(&k as *const RAWINPUTKB as *const u8, 77) });
        let k = make(0x57, 0x11, RI_KEY_BREAK); // W up
        unsafe { on_raw(&k as *const RAWINPUTKB as *const u8, 88) };
        let k = make(0xFF, 0, 0); // overrun marker: ignored
        unsafe { on_raw(&k as *const RAWINPUTKB as *const u8, 99) };
        let evs = drain_events(100);
        assert_eq!(evs.len(), 2);
        assert_eq!((evs[0].kind, evs[0].code, evs[0].flags, evs[0].down), (3, 0xA5, 0x8038, 1));
        assert_eq!((evs[1].kind, evs[1].code, evs[1].flags, evs[1].down), (3, 0x57, 0x11, 0));
    }

    #[test]
    fn events_api_converts_to_seconds() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        drain_events(10_000);
        let freq = qpc_freq();
        push(PkEvent { qpc: freq * 2, code: 2, flags: 0, kind: 1, down: 1, wheel: 0 });
        push(PkEvent { qpc: freq * 3, code: 0, flags: 0, kind: 2, down: 0, wheel: 120 });
        let nm = NativeMouse::new();
        let evs = nm.events();
        assert_eq!(evs[0], NativeEvent::Button { code: 2, down: true, t: 2.0 });
        assert_eq!(evs[1], NativeEvent::Wheel { wheel: 120, t: 3.0 });
        assert_eq!(button_name(2), Some("mouse right"));
        assert_eq!(button_name(9), None);
        assert!(nm.events().is_empty());
    }

    #[test]
    fn thread_starts_waits_wakes_and_stops() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let nm = NativeMouse::new();
        assert!(!nm.available());
        assert!(nm.start(), "the raw input thread should start");
        assert!(nm.available());
        assert!(nm.start()); // already running
        // nothing to read: the wait ends at the timeout
        let t0 = std::time::Instant::now();
        let (_dx, _dy, _t, _n) = nm.wait(30, 1.0, 1.0); // hold the whole time: only the timeout ends it
        let el = t0.elapsed().as_millis();
        assert!((25..500).contains(&el), "waited {el} ms");
        // wake ends a long wait at once
        let nm2 = std::sync::Arc::new(NativeMouse::new());
        let waker = nm2.clone();
        let h = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            waker.wake();
        });
        let t0 = std::time::Instant::now();
        nm.wait(5000, 4.0, 4.0);
        assert!(t0.elapsed().as_millis() < 1000, "wake did not end the wait");
        h.join().unwrap();
        nm.take();
        nm.stop();
        assert!(!nm.available());
        // and again: a fresh thread
        assert!(nm.start());
        nm.stop();
    }
}
