//! DPI awareness (port of `_enable_dpi_awareness` in app.py).

use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, SetProcessDpiAwareness};
use windows_sys::Win32::UI::WindowsAndMessaging::SetProcessDPIAware;

/// Make the process per-monitor DPI aware (the window then gets real pixels, no bitmap scaling)
/// and return the UI scale of the system DPI: 1.0 at 96 dpi, 1.5 at 144 dpi. Safe to call again.
pub fn enable_dpi_awareness() -> f64 {
    // PROCESS_PER_MONITOR_DPI_AWARE = 2. The result is not checked: when the awareness was already
    // set (an exe manifest, or an earlier call) Windows says "access denied", which is fine.
    let hr = unsafe { SetProcessDpiAwareness(2) };
    if hr < 0 && hr != 0x8007_0005u32 as i32 {
        // shcore refused for another reason: the old system-wide switch
        unsafe { SetProcessDPIAware() };
    }
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 { 1.0 } else { (dpi as f64 / 96.0).max(1.0) }
}

/// The UI scale of the system DPI without changing anything.
pub fn system_scale() -> f64 {
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 { 1.0 } else { (dpi as f64 / 96.0).max(1.0) }
}
