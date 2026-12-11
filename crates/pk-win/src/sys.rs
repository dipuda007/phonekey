//! Small shared Win32 helpers: wide strings, handle conversions and the few functions whose
//! windows-sys feature the workspace does not enable (declared here by hand).

use std::ffi::c_void;

pub(crate) type Hwnd = windows_sys::Win32::Foundation::HWND;
pub(crate) type Handle = windows_sys::Win32::Foundation::HANDLE;

/// NUL-terminated UTF-16.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A window handle as the plain integer the public API uses.
pub(crate) fn hwnd_to_int(h: Hwnd) -> isize {
    h as isize
}

pub(crate) fn int_to_hwnd(h: isize) -> Hwnd {
    h as Hwnd
}

pub(crate) const HIGH_RESOLUTION_TIMER: u32 = 0x2;
pub(crate) const TIMER_ALL_ACCESS: u32 = 0x1F0003;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn CreateWaitableTimerExW(attr: *const c_void, name: *const u16, flags: u32, access: u32) -> Handle;
}

#[link(name = "imm32")]
unsafe extern "system" {
    pub(crate) fn ImmAssociateContext(hwnd: Hwnd, himc: isize) -> isize;
    pub(crate) fn ImmAssociateContextEx(hwnd: Hwnd, himc: isize, flags: u32) -> i32;
}

/// A high-resolution waitable timer (waits end within about half a millisecond without raising the
/// system timer rate); a normal timer on Windows older than 10 1803. 0 when neither can be made.
pub(crate) fn create_timer() -> Handle {
    unsafe {
        let mut t = CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), HIGH_RESOLUTION_TIMER, TIMER_ALL_ACCESS);
        if t.is_null() {
            t = CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 0, TIMER_ALL_ACCESS);
        }
        t
    }
}
