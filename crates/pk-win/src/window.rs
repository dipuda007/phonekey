//! The application window and its events: what pygame/SDL gave the Python version.
//!
//! One thread creates the [`Window`] and pumps it ([`Window::wait_events`] / [`Window::poll_events`]);
//! all window methods must be called from that thread. Events come out as a `Vec<Event>` the way
//! `pygame.event.wait()` + `pygame.event.get()` delivered them.
//!
//! Notes for whoever ports app.py on top of this:
//! * Key events carry what Windows says (virtual key, scan code, E0 flag); naming keys is pk-base's job.
//!   Shift / Ctrl / Alt come with the generic virtual key (0x10 / 0x11 / 0x12): the scan code and the
//!   `extended` flag say left or right (like raw input does).
//! * Key repeat is off (pygame's default): a held key gives one KeyDown. `set_key_repeat(true)` turns
//!   the repeats on (`repeat: true`).
//! * Alt and F10 arrive as ordinary keys and never open the window menu. Alt+F4 still closes.
//! * Mouse wheel events are fractional notches (high-resolution wheels); +y is away from the user.
//! * `mouse_pos()` asks Windows right now (no event needed), in client pixels.
//! * Relative mode is SDL's "warp" mode: the cursor is hidden, confined to the window and put back in
//!   the middle after every move; each MouseMotion carries how far Windows moved it (pointer speed and
//!   acceleration apply). The native raw-input thread owns the raw-input registration, not this window.
//! * `present()` copies a [`Canvas`] to the window; the window repaints the last frame by itself when
//!   Windows asks (uncovered, resized), so nothing flickers.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BeginPaint, BitBlt, ClientToScreen, CreateBitmap, CreateCompatibleDC,
    CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, FillRect, GetDC,
    HBITMAP, HBRUSH, HDC, HGDIOBJ, PAINTSTRUCT, ReleaseDC, SRCCOPY, ScreenToClient, SelectObject,
};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::SetWaitableTimer;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, EnableNonClientDpiScaling, GetDpiForSystem};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CAPITAL,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_NUMLOCK, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ClipCursor, CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW,
    GetClientRect, GetCursorPos, GetWindowLongPtrW, HCURSOR, HICON, ICONINFO, IDC_ARROW, IDI_APPLICATION, LoadCursorW,
    LoadIconW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW,
    QS_ALLINPUT, RegisterClassExW, SC_KEYMENU, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_MAXIMIZE, SW_RESTORE,
    SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor, SetCursorPos, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage, WM_APP, WM_CAPTURECHANGED,
    WM_CHAR, WM_CLOSE, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_MOVE, WM_NCCREATE, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETFOCUS, WM_SIZE, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
    WNDCLASSEXW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, GWLP_USERDATA,
    CREATESTRUCTW, GetSystemMetrics,
};

use crate::canvas::Canvas;
use crate::sys::{Handle, create_timer, hwnd_to_int, int_to_hwnd, wide, ImmAssociateContext, ImmAssociateContextEx};

// ---- public types ---------------------------------------------------------------------------

/// Modifier keys held, with pygame's KMOD_* values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(pub u16);

impl Mods {
    pub const LSHIFT: u16 = 0x0001;
    pub const RSHIFT: u16 = 0x0002;
    pub const LCTRL: u16 = 0x0040;
    pub const RCTRL: u16 = 0x0080;
    pub const LALT: u16 = 0x0100;
    pub const RALT: u16 = 0x0200;
    pub const LGUI: u16 = 0x0400;
    pub const RGUI: u16 = 0x0800;
    pub const NUM: u16 = 0x1000;
    pub const CAPS: u16 = 0x2000;
    pub const SHIFT: u16 = Self::LSHIFT | Self::RSHIFT;
    pub const CTRL: u16 = Self::LCTRL | Self::RCTRL;
    pub const ALT: u16 = Self::LALT | Self::RALT;

    /// True if any of the bits in `mask` is set (`mods & KMOD_CTRL` in pygame).
    pub fn any(self, mask: u16) -> bool {
        self.0 & mask != 0
    }
    pub fn shift(self) -> bool {
        self.any(Self::SHIFT)
    }
    pub fn ctrl(self) -> bool {
        self.any(Self::CTRL)
    }
    pub fn alt(self) -> bool {
        self.any(Self::ALT)
    }
}

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_PRINTCLIENT: u32 = 0x0318;

/// pygame button numbers: 1 left, 2 middle, 3 right, 6 X1 (back), 7 X2 (forward).
pub type MouseButton = u8;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The window was asked to close.
    Quit,
    /// `vk`: Windows virtual key; `scan`: scan code; `extended`: the E0 flag; `repeat`: auto-repeat
    /// (only delivered after `set_key_repeat(true)`).
    KeyDown { vk: u16, scan: u16, extended: bool, repeat: bool, mods: Mods },
    KeyUp { vk: u16, scan: u16, extended: bool, repeat: bool, mods: Mods },
    /// Typed text; only while `start_text_input()` is on.
    TextInput(String),
    /// Client position and how far the mouse moved since the last motion event.
    MouseMotion { x: i32, y: i32, dx: i32, dy: i32 },
    MouseButtonDown { x: i32, y: i32, button: MouseButton },
    MouseButtonUp { x: i32, y: i32, button: MouseButton },
    /// Wheel notches (+y: away from the user, +x: right).
    MouseWheel { x: f32, y: f32 },
    FocusGained,
    FocusLost,
    /// New client size in pixels.
    Resized { w: i32, h: i32 },
    Moved,
    DropFile(PathBuf),
}

/// A mouse cursor image. Cheap to clone; destroyed when the last clone goes.
#[derive(Clone)]
pub struct Cursor {
    h: Arc<CursorHandle>,
}

struct CursorHandle(isize);

impl Drop for CursorHandle {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0 as HICON) };
    }
}

impl Cursor {
    /// A colour cursor from straight (not premultiplied) RGBA bytes, `w * h * 4` of them, with its
    /// hot spot at (`hot_x`, `hot_y`).
    pub fn from_rgba(w: i32, h: i32, hot_x: i32, hot_y: i32, rgba: &[u8]) -> Result<Cursor, String> {
        if w <= 0 || h <= 0 || rgba.len() != (w * h * 4) as usize {
            return Err("cursor: bad size or data".into());
        }
        unsafe {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bits: *mut c_void = null_mut();
            let color: HBITMAP = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if color.is_null() || bits.is_null() {
                return Err("cursor: CreateDIBSection failed".into());
            }
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            for (d, s) in dst.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
                d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
            }
            let mask = CreateBitmap(w, h, 1, 1, null());
            if mask.is_null() {
                DeleteObject(color as HGDIOBJ);
                return Err("cursor: CreateBitmap failed".into());
            }
            let info = ICONINFO {
                fIcon: 0,
                xHotspot: hot_x.max(0) as u32,
                yHotspot: hot_y.max(0) as u32,
                hbmMask: mask,
                hbmColor: color,
            };
            let icon = CreateIconIndirect(&info);
            DeleteObject(mask as HGDIOBJ);
            DeleteObject(color as HGDIOBJ);
            if icon.is_null() {
                return Err("cursor: CreateIconIndirect failed".into());
            }
            Ok(Cursor { h: Arc::new(CursorHandle(icon as isize)) })
        }
    }

    /// A cursor from what was drawn on `canvas` (its alpha is the shape), hot spot at (`hot_x`, `hot_y`).
    pub fn from_canvas(canvas: &Canvas, hot_x: i32, hot_y: i32) -> Result<Cursor, String> {
        Cursor::from_rgba(canvas.width(), canvas.height(), hot_x, hot_y, &canvas.to_rgba())
    }

    fn handle(&self) -> HCURSOR {
        self.h.0 as HCURSOR
    }
}

/// Wakes a `wait_events` call from another thread (it then returns, maybe with no events).
#[derive(Clone)]
pub struct Waker {
    hwnd: Arc<AtomicIsize>,
    woken: Arc<AtomicBool>,
}

impl Waker {
    pub fn wake(&self) {
        self.woken.store(true, Ordering::Release);
        let h = self.hwnd.load(Ordering::Acquire);
        if h != 0 {
            unsafe { PostMessageW(int_to_hwnd(h), WM_APP, 0, 0) };
        }
    }
}

/// Size of the primary monitor in pixels (pygame `display.get_desktop_sizes()[0]`).
pub fn desktop_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// Does Windows play animations ("Show animations in Windows", SPI_GETCLIENTAREAANIMATION)? False means the
/// user asked for reduced motion; true when Windows cannot say.
pub fn animations_enabled() -> bool {
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    let mut on: i32 = 1;
    // SAFETY: the call writes one BOOL (4 bytes) into `on`
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut c_void, 0) };
    ok == 0 || on != 0
}

// ---- backbuffer ---------------------------------------------------------------------------

struct Back {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Back {
    fn new(w: i32, h: i32) -> Option<Back> {
        unsafe {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                return None;
            }
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                DeleteObject(bmp as HGDIOBJ);
                return None;
            }
            let old = SelectObject(dc, bmp as HGDIOBJ);
            Some(Back { dc, bmp, old, bits: bits as *mut u8, w, h })
        }
    }

    /// Premultiplied RGBA (opaque) to the DIB's BGRA.
    fn load(&mut self, rgba: &[u8]) {
        let n = (self.w * self.h) as usize;
        debug_assert!(rgba.len() >= n * 4);
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, n * 4) };
        rgba_to_bgra(dst, &rgba[..n * 4]);
    }
}

/// RGBA -> BGRA with alpha forced to 255 (the window shows opaque pictures). Two pixels at a time:
/// this loop is the main cost of `present`.
fn rgba_to_bgra(dst: &mut [u8], src: &[u8]) {
    let main = src.len() / 8 * 8;
    let (dm, dr) = dst.split_at_mut(main);
    let (sm, sr) = src.split_at(main);
    for (d, s) in dm.chunks_exact_mut(8).zip(sm.chunks_exact(8)) {
        let v = u64::from_le_bytes(s.try_into().unwrap());
        let out = 0xFF00_0000_FF00_0000
            | ((v & 0x0000_00FF_0000_00FF) << 16)
            | (v & 0x0000_FF00_0000_FF00)
            | ((v >> 16) & 0x0000_00FF_0000_00FF);
        d.copy_from_slice(&out.to_le_bytes());
    }
    for (d, s) in dr.chunks_exact_mut(4).zip(sr.chunks_exact(4)) {
        d.copy_from_slice(&[s[2], s[1], s[0], 255]);
    }
}

impl Drop for Back {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteDC(self.dc);
            DeleteObject(self.bmp as HGDIOBJ);
        }
    }
}

// ---- window state -----------------------------------------------------------------------------

struct Inner {
    hwnd: Cell<isize>,
    events: RefCell<VecDeque<Event>>,
    motion_blocked: Cell<bool>,
    text_input: Cell<bool>,
    high_surrogate: Cell<u16>,
    key_repeat: Cell<bool>,
    focused: Cell<bool>,
    relative: Cell<bool>,
    grab: Cell<bool>,
    clipping: Cell<bool>,
    cursor_visible: Cell<bool>,
    cursor: RefCell<Option<Cursor>>,
    arrow: HCURSOR,
    last_pos: Cell<(i32, i32)>,
    rel: Cell<(i32, i32)>,
    mouse_inside: Cell<bool>,
    buttons: Cell<u32>,
    size: Cell<(i32, i32)>,
    back: RefCell<Option<Back>>,
    bg: Cell<(u8, u8, u8)>,
    bg_brush: Cell<isize>,
    woken: Arc<AtomicBool>,
    waker_hwnd: Arc<AtomicIsize>,
    /// false: never move or confine the real cursor (tests of the relative-mode logic)
    warp: Cell<bool>,
}

fn class_name() -> &'static [u16] {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| wide("PhoneKeyWindow"))
}

/// Left / right button mask bits (for mouse capture).
fn button_bit(button: u8) -> u32 {
    1 << (button as u32 & 31)
}

impl Inner {
    fn hwnd(&self) -> HWND {
        int_to_hwnd(self.hwnd.get())
    }

    fn push(&self, e: Event) {
        self.events.borrow_mut().push_back(e);
    }

    fn client_rect_screen(&self) -> Option<RECT> {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            if GetClientRect(self.hwnd(), &mut r) == 0 {
                return None;
            }
            let mut tl = POINT { x: r.left, y: r.top };
            let mut br = POINT { x: r.right, y: r.bottom };
            ClientToScreen(self.hwnd(), &mut tl);
            ClientToScreen(self.hwnd(), &mut br);
            Some(RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y })
        }
    }

    fn center(&self) -> (i32, i32) {
        let (w, h) = self.size.get();
        (w / 2, h / 2)
    }

    fn warp_to_center(&self) {
        if !self.warp.get() {
            return;
        }
        let (cx, cy) = self.center();
        let mut p = POINT { x: cx, y: cy };
        unsafe {
            ClientToScreen(self.hwnd(), &mut p);
            SetCursorPos(p.x, p.y);
        }
    }

    /// Confine the cursor to the client area while grabbed / relative and focused; give it back after.
    fn update_clip(&self) {
        let want = (self.grab.get() || self.relative.get()) && self.focused.get() && self.warp.get();
        if want {
            if let Some(r) = self.client_rect_screen() {
                unsafe { ClipCursor(&r) };
                self.clipping.set(true);
            }
        } else if self.clipping.get() {
            unsafe { ClipCursor(null()) };
            self.clipping.set(false);
        }
    }

    fn cursor_hidden(&self) -> bool {
        !self.cursor_visible.get() || self.relative.get()
    }

    /// Put the right cursor image (or none) on screen now.
    fn apply_cursor(&self) {
        unsafe {
            if self.cursor_hidden() {
                SetCursor(null_mut());
            } else {
                let h = self.cursor.borrow().as_ref().map(|c| c.handle()).unwrap_or(self.arrow);
                SetCursor(h);
            }
        }
    }

    fn mods(&self) -> Mods {
        let down = |vk: u16| unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 };
        let toggled = |vk: u16| unsafe { GetKeyState(vk as i32) as u16 & 1 != 0 };
        let mut m = 0u16;
        if down(VK_LSHIFT) {
            m |= Mods::LSHIFT;
        }
        if down(VK_RSHIFT) {
            m |= Mods::RSHIFT;
        }
        if down(VK_LCONTROL) {
            m |= Mods::LCTRL;
        }
        if down(VK_RCONTROL) {
            m |= Mods::RCTRL;
        }
        if down(VK_LMENU) {
            m |= Mods::LALT;
        }
        if down(VK_RMENU) {
            m |= Mods::RALT;
        }
        if down(VK_LWIN) {
            m |= Mods::LGUI;
        }
        if down(VK_RWIN) {
            m |= Mods::RGUI;
        }
        if toggled(VK_NUMLOCK) {
            m |= Mods::NUM;
        }
        if toggled(VK_CAPITAL) {
            m |= Mods::CAPS;
        }
        Mods(m)
    }

    fn on_key(&self, wparam: WPARAM, lparam: LPARAM, down: bool) {
        let vk = wparam as u16;
        let scan = ((lparam >> 16) & 0xFF) as u16;
        let extended = (lparam >> 24) & 1 == 1;
        let repeat = down && (lparam >> 30) & 1 == 1;
        if repeat && !self.key_repeat.get() {
            return;
        }
        let mods = self.mods();
        self.push(if down {
            Event::KeyDown { vk, scan, extended, repeat, mods }
        } else {
            Event::KeyUp { vk, scan, extended, repeat: false, mods }
        });
    }

    fn on_char(&self, wparam: WPARAM) {
        if !self.text_input.get() {
            return;
        }
        let u = wparam as u16;
        let ch = if (0xD800..0xDC00).contains(&u) {
            self.high_surrogate.set(u);
            return;
        } else if (0xDC00..0xE000).contains(&u) {
            let hi = self.high_surrogate.replace(0);
            if hi == 0 {
                return;
            }
            char::decode_utf16([hi, u]).next().and_then(|r| r.ok())
        } else {
            self.high_surrogate.set(0);
            char::from_u32(u as u32)
        };
        if let Some(c) = ch
            && !c.is_control()
        {
            self.push(Event::TextInput(c.to_string()));
        }
    }

    fn on_mouse_move(&self, x: i32, y: i32) {
        if !self.mouse_inside.get() {
            self.mouse_inside.set(true);
            unsafe {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd(),
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut t);
            }
        }
        if self.relative.get() {
            let (cx, cy) = self.center();
            if x == cx && y == cy {
                self.last_pos.set((cx, cy)); // the warp itself
                return;
            }
            let (dx, dy) = (x - cx, y - cy);
            self.add_rel(dx, dy);
            self.last_pos.set((cx, cy));
            if !self.motion_blocked.get() {
                self.push(Event::MouseMotion { x: cx, y: cy, dx, dy });
            }
            self.warp_to_center();
        } else {
            let (lx, ly) = self.last_pos.get();
            let (dx, dy) = (x - lx, y - ly);
            if dx == 0 && dy == 0 {
                return;
            }
            self.last_pos.set((x, y));
            self.add_rel(dx, dy);
            if !self.motion_blocked.get() {
                self.push(Event::MouseMotion { x, y, dx, dy });
            }
        }
    }

    fn add_rel(&self, dx: i32, dy: i32) {
        let (rx, ry) = self.rel.get();
        self.rel.set((rx + dx, ry + dy));
    }

    fn on_button(&self, button: u8, down: bool, lparam: LPARAM) {
        let (x, y) = if self.relative.get() { self.center() } else { (get_x(lparam), get_y(lparam)) };
        let bit = button_bit(button);
        if down {
            if self.buttons.get() == 0 {
                unsafe { SetCapture(self.hwnd()) };
            }
            self.buttons.set(self.buttons.get() | bit);
            self.push(Event::MouseButtonDown { x, y, button });
        } else {
            self.buttons.set(self.buttons.get() & !bit);
            if self.buttons.get() == 0 {
                unsafe { ReleaseCapture() };
            }
            self.push(Event::MouseButtonUp { x, y, button });
        }
    }

    fn on_drop(&self, wparam: WPARAM) {
        let hdrop = wparam as HDROP;
        unsafe {
            let n = DragQueryFileW(hdrop, 0xFFFF_FFFF, null_mut(), 0);
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, null_mut(), 0) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32) as usize;
                buf.truncate(got);
                use std::os::windows::ffi::OsStringExt;
                self.push(Event::DropFile(PathBuf::from(std::ffi::OsString::from_wide(&buf))));
            }
            DragFinish(hdrop);
        }
    }

    fn paint(&self) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(self.hwnd(), &mut ps);
            if !dc.is_null() {
                self.draw_last_frame(dc);
            }
            EndPaint(self.hwnd(), &ps);
        }
    }

    /// The last presented frame at the top-left, background colour around it.
    fn draw_last_frame(&self, dc: HDC) {
        unsafe {
            let (cw, ch) = self.size.get();
            let back = self.back.borrow();
            let (bw, bh) = back.as_ref().map(|b| (b.w, b.h)).unwrap_or((0, 0));
            if let Some(b) = back.as_ref() {
                BitBlt(dc, 0, 0, bw, bh, b.dc, 0, 0, SRCCOPY);
            }
            let brush = self.bg_brush.get() as HBRUSH;
            if cw > bw {
                let r = RECT { left: bw, top: 0, right: cw, bottom: ch.max(bh) };
                FillRect(dc, &r, brush);
            }
            if ch > bh {
                let r = RECT { left: 0, top: bh, right: bw.min(cw).max(0), bottom: ch };
                FillRect(dc, &r, brush);
            }
        }
    }
}

fn get_x(l: LPARAM) -> i32 {
    (l & 0xFFFF) as u16 as i16 as i32
}
fn get_y(l: LPARAM) -> i32 {
    ((l >> 16) & 0xFFFF) as u16 as i16 as i32
}
fn hiword(w: WPARAM) -> u16 {
    ((w >> 16) & 0xFFFF) as u16
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = lparam as *const CREATESTRUCTW;
            let param = (*cs).lpCreateParams as *const Inner;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, param as isize);
            if !param.is_null() {
                (*param).hwnd.set(hwnd_to_int(hwnd));
            }
            EnableNonClientDpiScaling(hwnd); // the title bar follows the monitor's DPI (per-monitor v1)
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Inner;
        if p.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let inner = &*p;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(inner, hwnd, msg, wparam, lparam)));
        match r {
            Ok(Some(v)) => v,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Handle a message; None: let Windows do its default.
fn handle(w: &Inner, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_CLOSE => {
            w.push(Event::Quit);
            Some(0)
        }
        WM_ERASEBKGND => Some(1),
        WM_PAINT => {
            w.paint();
            Some(0)
        }
        WM_PRINTCLIENT => {
            // PrintWindow / screen capture tools ask for the picture into their own DC
            w.draw_last_frame(wparam as HDC);
            Some(0)
        }
        WM_SIZE => {
            if wparam != 1 {
                // not SIZE_MINIMIZED
                let size = ((lparam & 0xFFFF) as i32, ((lparam >> 16) & 0xFFFF) as i32);
                if size != w.size.get() {
                    w.size.set(size);
                    w.push(Event::Resized { w: size.0, h: size.1 });
                    if w.relative.get() {
                        w.last_pos.set(w.center());
                    }
                }
                w.update_clip();
            }
            Some(0)
        }
        WM_MOVE => {
            w.push(Event::Moved);
            w.update_clip();
            None
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lparam as *const RECT) };
            unsafe {
                SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            Some(0)
        }
        WM_SETFOCUS => {
            w.focused.set(true);
            w.update_clip();
            w.push(Event::FocusGained);
            Some(0)
        }
        WM_KILLFOCUS => {
            w.focused.set(false);
            w.update_clip();
            w.buttons.set(0);
            w.push(Event::FocusLost);
            Some(0)
        }
        WM_CAPTURECHANGED => {
            // capture taken away (focus change, another window): buttons are no longer ours
            w.buttons.set(0);
            None
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == 1 {
                // HTCLIENT
                w.apply_cursor();
                Some(1)
            } else {
                None
            }
        }
        WM_MOUSELEAVE => {
            w.mouse_inside.set(false);
            Some(0)
        }
        WM_MOUSEMOVE => {
            w.on_mouse_move(get_x(lparam), get_y(lparam));
            Some(0)
        }
        WM_LBUTTONDOWN => {
            w.on_button(1, true, lparam);
            Some(0)
        }
        WM_LBUTTONUP => {
            w.on_button(1, false, lparam);
            Some(0)
        }
        WM_MBUTTONDOWN => {
            w.on_button(2, true, lparam);
            Some(0)
        }
        WM_MBUTTONUP => {
            w.on_button(2, false, lparam);
            Some(0)
        }
        WM_RBUTTONDOWN => {
            w.on_button(3, true, lparam);
            Some(0)
        }
        WM_RBUTTONUP => {
            w.on_button(3, false, lparam);
            Some(0)
        }
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let button = if hiword(wparam) == 1 { 6 } else { 7 };
            w.on_button(button, msg == WM_XBUTTONDOWN, lparam);
            Some(1)
        }
        WM_MOUSEWHEEL => {
            let delta = hiword(wparam) as i16 as f32 / 120.0;
            w.push(Event::MouseWheel { x: 0.0, y: delta });
            Some(0)
        }
        WM_MOUSEHWHEEL => {
            let delta = hiword(wparam) as i16 as f32 / 120.0;
            w.push(Event::MouseWheel { x: delta, y: 0.0 });
            Some(0)
        }
        WM_KEYDOWN => {
            w.on_key(wparam, lparam, true);
            Some(0)
        }
        WM_KEYUP => {
            w.on_key(wparam, lparam, false);
            Some(0)
        }
        // Alt and F10 are game keys: report them and never let Windows open the window menu.
        WM_SYSKEYDOWN => {
            w.on_key(wparam, lparam, true);
            if wparam as u16 == 0x73 && (lparam >> 29) & 1 == 1 {
                None // Alt+F4 still closes
            } else {
                Some(0)
            }
        }
        WM_SYSKEYUP => {
            w.on_key(wparam, lparam, false);
            Some(0)
        }
        WM_SYSCHAR => Some(0),
        WM_SYSCOMMAND => {
            if (wparam & 0xFFF0) as u32 == SC_KEYMENU { Some(0) } else { None }
        }
        WM_CHAR => {
            w.on_char(wparam);
            Some(0)
        }
        WM_DROPFILES => {
            w.on_drop(wparam);
            Some(0)
        }
        WM_APP => {
            w.woken.store(true, Ordering::Release);
            Some(0)
        }
        _ => None,
    }
}

// ---- Window ---------------------------------------------------------------------------------------

pub struct Window {
    inner: Box<Inner>,
    timer: Handle,
    _not_send: PhantomData<*const ()>,
}

impl Window {
    /// Create a resizable window with a client area of `w` x `h` pixels, centred on the primary
    /// monitor. The process becomes per-monitor DPI aware first (see `dpi::enable_dpi_awareness`).
    pub fn create(title: &str, w: i32, h: i32) -> Result<Window, String> {
        crate::dpi::enable_dpi_awareness();
        unsafe {
            timeBeginPeriod(1); // 1 ms waits, like SDL
            let hinst = GetModuleHandleW(null());
            let arrow = LoadCursorW(null_mut(), IDC_ARROW);
            let icon = {
                let own = LoadIconW(hinst, std::ptr::without_provenance::<u16>(1)); // the exe's icon, if it has one
                if own.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { own }
            };
            let waker_hwnd = Arc::new(AtomicIsize::new(0));
            let woken = Arc::new(AtomicBool::new(false));
            let bg = (15u8, 17u8, 23u8);
            let brush = CreateSolidBrush(bg.0 as u32 | (bg.1 as u32) << 8 | (bg.2 as u32) << 16);
            let inner = Box::new(Inner {
                hwnd: Cell::new(0),
                events: RefCell::new(VecDeque::new()),
                motion_blocked: Cell::new(false),
                text_input: Cell::new(false),
                high_surrogate: Cell::new(0),
                key_repeat: Cell::new(false),
                focused: Cell::new(false),
                relative: Cell::new(false),
                grab: Cell::new(false),
                clipping: Cell::new(false),
                cursor_visible: Cell::new(true),
                cursor: RefCell::new(None),
                arrow,
                last_pos: Cell::new((0, 0)),
                rel: Cell::new((0, 0)),
                mouse_inside: Cell::new(false),
                buttons: Cell::new(0),
                size: Cell::new((w.max(1), h.max(1))),
                back: RefCell::new(None),
                bg: Cell::new(bg),
                bg_brush: Cell::new(brush as isize),
                woken: woken.clone(),
                waker_hwnd: waker_hwnd.clone(),
                warp: Cell::new(true),
            });

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: icon,
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name().as_ptr(),
                hIconSm: icon,
            };
            RegisterClassExW(&wc); // a second window finds the class registered: fine

            let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
            let dpi = GetDpiForSystem().max(96);
            let mut frame = RECT { left: 0, top: 0, right: w.max(1), bottom: h.max(1) };
            AdjustWindowRectExForDpi(&mut frame, style, 0, WS_EX_APPWINDOW, dpi);
            let (ow, oh) = (frame.right - frame.left, frame.bottom - frame.top);
            let mut work: RECT = std::mem::zeroed();
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut c_void, 0) == 0 {
                work = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
            }
            let x = work.left + ((work.right - work.left) - ow).max(0) / 2;
            let y = work.top + ((work.bottom - work.top) - oh).max(0) / 2;
            let title_w = wide(title);
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                class_name().as_ptr(),
                title_w.as_ptr(),
                style,
                x,
                y,
                ow,
                oh,
                null_mut(),
                null_mut(),
                hinst,
                &*inner as *const Inner as *const c_void,
            );
            if hwnd.is_null() {
                DeleteObject(brush as HGDIOBJ);
                timeEndPeriod(1);
                return Err("cannot create the window".into());
            }
            inner.hwnd.set(hwnd_to_int(hwnd));
            waker_hwnd.store(hwnd_to_int(hwnd), Ordering::Release);
            // text input (IME) stays off until it is asked for: it can eat game keys
            ImmAssociateContext(hwnd, 0);
            DragAcceptFiles(hwnd, 1);
            let mut c: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut c);
            inner.size.set((c.right, c.bottom));
            ShowWindow(hwnd, SW_SHOWNORMAL);
            let win = Window { inner, timer: create_timer(), _not_send: PhantomData };
            win.pump();
            win.inner.focused.set(GetFocus() == hwnd);
            let (cx, cy) = win.mouse_pos();
            win.inner.last_pos.set((cx, cy));
            win.inner.events.borrow_mut().clear(); // the creation messages are not news
            Ok(win)
        }
    }

    /// The native window handle as an integer (for scrcpy embedding, file dialogs, clip anchors).
    pub fn hwnd(&self) -> isize {
        self.inner.hwnd.get()
    }

    /// Client area size in pixels (`display.get_surface().get_size()`).
    pub fn size(&self) -> (i32, i32) {
        self.inner.size.get()
    }

    pub fn set_title(&self, title: &str) {
        let t = wide(title);
        unsafe { SetWindowTextW(self.inner.hwnd(), t.as_ptr()) };
    }

    /// Colour around the last frame while the window is larger than it (default: the app's BG).
    pub fn set_background(&self, r: u8, g: u8, b: u8) {
        let brush = unsafe { CreateSolidBrush(r as u32 | (g as u32) << 8 | (b as u32) << 16) };
        let old = self.inner.bg_brush.replace(brush as isize);
        self.inner.bg.set((r, g, b));
        unsafe { DeleteObject(old as HGDIOBJ) };
    }

    /// A handle other threads can use to end a `wait_events` early.
    pub fn waker(&self) -> Waker {
        Waker { hwnd: self.inner.waker_hwnd.clone(), woken: self.inner.woken.clone() }
    }

    // ---- events ----------------------------------------------------------------------------------

    /// Dispatch every queued Windows message (our window procedure turns them into events).
    fn pump(&self) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    self.inner.push(Event::Quit);
                    continue;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn take(&self) -> Vec<Event> {
        self.inner.events.borrow_mut().drain(..).collect()
    }

    /// All events that are waiting, without blocking (`pygame.event.get()`).
    pub fn poll_events(&self) -> Vec<Event> {
        self.pump();
        self.take()
    }

    /// Wait up to `timeout_ms` for something to happen, then return every event that is queued
    /// (`pygame.event.wait(timeout)` followed by `pygame.event.get()`). Returns early when at least one
    /// event is there (or a [`Waker`] fired); an empty Vec means the time ran out. Waits end within
    /// about half a millisecond.
    pub fn wait_events(&self, timeout_ms: u32) -> Vec<Event> {
        self.pump();
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            if !self.inner.events.borrow().is_empty() || self.inner.woken.swap(false, Ordering::AcqRel) {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline - now;
            unsafe {
                if self.timer.is_null() {
                    let ms = remaining.as_millis().min(u32::MAX as u128 - 1) as u32 + 1;
                    MsgWaitForMultipleObjectsEx(0, null(), ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                } else {
                    let due = -((remaining.as_nanos() / 100).max(1) as i64);
                    SetWaitableTimer(self.timer, &due, 0, None, null(), 0);
                    let hs = [self.timer];
                    MsgWaitForMultipleObjectsEx(1, hs.as_ptr(), 0xFFFF_FFFF, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
            self.pump();
        }
        self.take()
    }

    /// Block or allow MouseMotion events (`pygame.event.set_blocked(MOUSEMOTION)`). Blocked motion
    /// still moves the relative-mode cursor and `mouse_rel()`; only the events are not made.
    pub fn set_motion_blocked(&self, blocked: bool) {
        self.inner.motion_blocked.set(blocked);
    }

    /// Deliver (true) or drop (false, the default) auto-repeat KeyDown events.
    pub fn set_key_repeat(&self, on: bool) {
        self.inner.key_repeat.set(on);
    }

    // ---- drawing -------------------------------------------------------------------------------------

    /// Show `canvas` in the window (its top-left at the window's top-left) and remember it for repaints.
    /// The canvas should be as big as `size()`; a smaller one leaves the background colour around it.
    pub fn present(&self, canvas: &Canvas) {
        let (cw, ch) = canvas.size();
        {
            let mut back = self.inner.back.borrow_mut();
            let fits = back.as_ref().map(|b| b.w == cw && b.h == ch).unwrap_or(false);
            if !fits {
                *back = Back::new(cw, ch);
            }
            match back.as_mut() {
                Some(b) => b.load(canvas.data()),
                None => return,
            }
        }
        unsafe {
            let hwnd = self.inner.hwnd();
            let dc = GetDC(hwnd);
            if dc.is_null() {
                return;
            }
            self.inner.draw_last_frame(dc);
            ReleaseDC(hwnd, dc);
        }
    }

    // ---- mouse -----------------------------------------------------------------------------------------

    /// The cursor in client pixels, asked from Windows now (can be outside the window).
    pub fn mouse_pos(&self) -> (i32, i32) {
        self.client_cursor().unwrap_or(self.inner.last_pos.get())
    }

    /// Like `mouse_pos`, but None when Windows cannot say (`_client_cursor` in app.py).
    pub fn client_cursor(&self) -> Option<(i32, i32)> {
        unsafe {
            let mut p = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut p) == 0 || ScreenToClient(self.inner.hwnd(), &mut p) == 0 {
                return None;
            }
            Some((p.x, p.y))
        }
    }

    /// True while the cursor is over the window (`pygame.mouse.get_focused()`).
    pub fn mouse_over(&self) -> bool {
        self.inner.mouse_inside.get()
    }

    /// Move the cursor to client position (x, y). In relative mode this only sets where the
    /// cursor is thought to be, like SDL: relative mode keeps it in the middle of the window.
    pub fn set_mouse_pos(&self, x: i32, y: i32) {
        if self.inner.relative.get() {
            return;
        }
        let mut p = POINT { x, y };
        unsafe {
            ClientToScreen(self.inner.hwnd(), &mut p);
            SetCursorPos(p.x, p.y);
        }
    }

    /// How far the mouse moved since the last call (`pygame.mouse.get_rel()`); also resets it.
    pub fn mouse_rel(&self) -> (i32, i32) {
        self.inner.rel.replace((0, 0))
    }

    pub fn set_cursor_visible(&self, visible: bool) {
        self.inner.cursor_visible.set(visible);
        self.inner.apply_cursor();
    }

    /// Use `cursor` over the window (`pygame.mouse.set_cursor(Cursor)`).
    pub fn set_cursor(&self, cursor: &Cursor) {
        *self.inner.cursor.borrow_mut() = Some(cursor.clone());
        self.inner.apply_cursor();
    }

    /// Back to the system arrow (`pygame.SYSTEM_CURSOR_ARROW`).
    pub fn set_cursor_arrow(&self) {
        *self.inner.cursor.borrow_mut() = None;
        self.inner.apply_cursor();
    }

    /// Keep the cursor inside the window's client area (`pygame.event.set_grab`). Only while the
    /// window has the focus; released when the focus goes. Other `ClipCursor` users (mirror::clip_cursor)
    /// are not touched unless this was on.
    pub fn set_grab(&self, on: bool) {
        self.inner.grab.set(on);
        self.inner.update_clip();
    }

    pub fn grab(&self) -> bool {
        self.inner.grab.get()
    }

    /// SDL "warp" relative mode on/off (`pygame.mouse.set_relative_mode`). On: the cursor is hidden,
    /// confined to the window and moved to the middle; every move afterwards is reported as a
    /// MouseMotion delta and the cursor goes back to the middle. Off: the cursor appears where
    /// it was in the middle (put it with `set_mouse_pos`).
    pub fn set_relative_mode(&self, on: bool) {
        if self.inner.relative.get() == on {
            return;
        }
        self.inner.relative.set(on);
        if on {
            self.inner.last_pos.set(self.inner.center());
            self.inner.update_clip();
            self.inner.warp_to_center();
        } else {
            self.inner.update_clip();
            self.inner.last_pos.set(self.mouse_pos());
        }
        self.inner.apply_cursor();
    }

    pub fn relative_mode(&self) -> bool {
        self.inner.relative.get()
    }

    // ---- keyboard / focus -----------------------------------------------------------------------------

    pub fn focused(&self) -> bool {
        self.inner.focused.get()
    }

    /// Modifier keys held right now (`pygame.key.get_mods()`).
    pub fn key_mods(&self) -> Mods {
        self.inner.mods()
    }

    /// Start delivering TextInput events (and let the IME work).
    pub fn start_text_input(&self) {
        self.inner.text_input.set(true);
        unsafe { ImmAssociateContextEx(self.inner.hwnd(), 0, 0x10) }; // IACE_DEFAULT
    }

    /// Stop TextInput events and switch the IME off (it can eat game keys).
    pub fn stop_text_input(&self) {
        self.inner.text_input.set(false);
        self.inner.high_surrogate.set(0);
        unsafe { ImmAssociateContext(self.inner.hwnd(), 0) };
    }

    // ---- window state ---------------------------------------------------------------------------------

    /// Size of the primary monitor in pixels.
    pub fn desktop_size(&self) -> (i32, i32) {
        desktop_size()
    }

    /// Maximize (true) or restore (false) the window (`ShowWindow` SW_MAXIMIZE / SW_RESTORE).
    pub fn maximize(&self, on: bool) {
        unsafe { ShowWindow(self.inner.hwnd(), if on { SW_MAXIMIZE } else { SW_RESTORE }) };
    }

    /// Accept files dropped onto the window as DropFile events (on by default).
    pub fn accept_files(&self, on: bool) {
        unsafe { DragAcceptFiles(self.inner.hwnd(), on as i32) };
    }

    /// Try to bring the window to the front with the keyboard focus.
    pub fn raise(&self) {
        unsafe { SetForegroundWindow(self.inner.hwnd()) };
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if self.inner.clipping.get() {
                ClipCursor(null());
            }
            let h = self.inner.hwnd();
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            DestroyWindow(h);
            DeleteObject(self.inner.bg_brush.get() as HGDIOBJ);
            if !self.timer.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.timer);
            }
            timeEndPeriod(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::GetPixel;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, SendMessageW, WM_MOUSEHWHEEL};

    /// A window that has settled: Windows sends activation messages shortly after it opens.
    fn new_window(w: i32, h: i32) -> Window {
        let win = Window::create("pk-win test", w, h).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        win.poll_events();
        win
    }

    /// Without the window-state events the test machine may add (focus changes of other windows).
    fn quiet(evs: Vec<Event>) -> Vec<Event> {
        evs.into_iter()
            .filter(|e| !matches!(e, Event::FocusGained | Event::FocusLost | Event::Moved | Event::Resized { .. }))
            .collect()
    }

    fn post(win: &Window, msg: u32, wparam: usize, lparam: isize) {
        unsafe { PostMessageW(win.inner.hwnd(), msg, wparam, lparam) };
    }

    fn key_lparam(scan: u32, extended: bool, repeat: bool, alt: bool) -> isize {
        (1 | scan << 16 | (extended as u32) << 24 | (alt as u32) << 29 | (repeat as u32) << 30) as isize
    }

    fn xy(x: i32, y: i32) -> isize {
        ((y as u32 as isize) << 16) | (x as u32 as isize & 0xFFFF)
    }

    #[test]
    fn swizzle_swaps_red_and_blue() {
        let src: Vec<u8> = (0..5u8).flat_map(|i| [i, i + 10, i + 20, 7]).collect(); // 5 pixels: odd count
        let mut dst = vec![0u8; src.len()];
        rgba_to_bgra(&mut dst, &src);
        for (i, p) in dst.chunks_exact(4).enumerate() {
            let i = i as u8;
            assert_eq!(p, [i + 20, i + 10, i, 255]);
        }
    }

    #[test]
    fn creates_presents_and_repaints_the_last_frame() {
        let win = Window::create("pk-win test", 320, 200).expect("window");
        assert_ne!(win.hwnd(), 0);
        assert_eq!(win.size(), (320, 200));
        win.set_title("pk-win test 2");
        let mut c = Canvas::new(320, 200);
        c.clear((10, 20, 30));
        c.fill_rect(crate::canvas::Rect::new(100, 50, 20, 20), (200, 100, 50));
        win.present(&c);
        // ask the window to draw itself into our own DC (what a repaint or PrintWindow does)
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bmp = windows_sys::Win32::Graphics::Gdi::CreateCompatibleBitmap(screen, 320, 200);
            let old = SelectObject(dc, bmp as HGDIOBJ);
            SendMessageW(win.inner.hwnd(), WM_PRINTCLIENT, dc as usize, 0);
            let rgb = |x, y| {
                let c = GetPixel(dc, x, y);
                (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF)
            };
            assert_eq!(rgb(5, 5), (10, 20, 30));
            assert_eq!(rgb(110, 60), (200, 100, 50));
            SelectObject(dc, old);
            DeleteObject(bmp as HGDIOBJ);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
        // a bigger canvas than the window, a smaller one: no crash
        win.present(&Canvas::new(400, 300));
        win.present(&Canvas::new(100, 100));
        assert!(win.poll_events().iter().all(|e| !matches!(e, Event::Quit)));
    }

    #[test]
    fn alt_and_f10_are_ordinary_keys() {
        let win = new_window(200, 100);
        post(&win, WM_SYSKEYDOWN, 0x12, key_lparam(0x38, false, false, true)); // left Alt
        post(&win, WM_SYSKEYUP, 0x12, key_lparam(0x38, false, false, false));
        post(&win, WM_SYSKEYDOWN, 0x79, key_lparam(0x44, false, false, false)); // F10
        post(&win, WM_KEYDOWN, 0x0D, key_lparam(0x1C, true, false, false)); // keypad Enter
        post(&win, WM_SYSKEYDOWN, 0xA5, key_lparam(0x38, true, false, true)); // right Alt
        let evs = quiet(win.wait_events(500));
        let keys: Vec<_> = evs
            .iter()
            .map(|e| match e {
                Event::KeyDown { vk, scan, extended, repeat, .. } => (true, *vk, *scan, *extended, *repeat),
                Event::KeyUp { vk, scan, extended, .. } => (false, *vk, *scan, *extended, false),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            keys,
            vec![
                (true, 0x12, 0x38, false, false),
                (false, 0x12, 0x38, false, false),
                (true, 0x79, 0x44, false, false),
                (true, 0x0D, 0x1C, true, false),
                (true, 0xA5, 0x38, true, false),
            ]
        );
    }

    #[test]
    fn key_repeat_is_off_unless_asked() {
        let win = new_window(200, 100);
        post(&win, WM_KEYDOWN, 0x57, key_lparam(0x11, false, false, false));
        post(&win, WM_KEYDOWN, 0x57, key_lparam(0x11, false, true, false));
        assert_eq!(quiet(win.wait_events(500)).len(), 1);
        win.set_key_repeat(true);
        post(&win, WM_KEYDOWN, 0x57, key_lparam(0x11, false, true, false));
        let evs = quiet(win.wait_events(500));
        assert!(matches!(evs[..], [Event::KeyDown { vk: 0x57, repeat: true, .. }]), "{evs:?}");
    }

    #[test]
    fn text_input_only_while_on() {
        let win = new_window(200, 100);
        post(&win, WM_CHAR, 'a' as usize, 1);
        assert!(quiet(win.wait_events(50)).is_empty());
        win.start_text_input();
        post(&win, WM_CHAR, 'b' as usize, 1);
        post(&win, WM_CHAR, 0x08, 1); // backspace is a key, not text
        post(&win, WM_CHAR, 0xE9, 1); // e acute
        post(&win, WM_CHAR, 0xD83D, 1); // a smiley as a surrogate pair
        post(&win, WM_CHAR, 0xDE00, 1);
        let evs = quiet(win.wait_events(500));
        assert_eq!(
            evs,
            vec![Event::TextInput("b".into()), Event::TextInput("\u{e9}".into()), Event::TextInput("\u{1F600}".into())]
        );
        win.stop_text_input();
        post(&win, WM_CHAR, 'c' as usize, 1);
        assert!(quiet(win.wait_events(50)).is_empty());
    }

    #[test]
    fn mouse_events_use_pygame_numbers() {
        let win = new_window(200, 100);
        post(&win, WM_MOUSEMOVE, 0, xy(5, 5));
        post(&win, WM_MOUSEMOVE, 0, xy(8, 9));
        post(&win, WM_LBUTTONDOWN, 1, xy(10, 20));
        post(&win, WM_LBUTTONUP, 0, xy(10, 20));
        post(&win, WM_MBUTTONDOWN, 0, xy(1, 2));
        post(&win, WM_MBUTTONUP, 0, xy(1, 2));
        post(&win, WM_RBUTTONDOWN, 0, xy(3, 4));
        post(&win, WM_RBUTTONUP, 0, xy(3, 4));
        post(&win, WM_XBUTTONDOWN, 1 << 16, xy(0, 0)); // X1
        post(&win, WM_XBUTTONUP, 1 << 16, xy(0, 0));
        post(&win, WM_XBUTTONDOWN, 2 << 16, xy(0, 0)); // X2
        post(&win, WM_XBUTTONUP, 2 << 16, xy(0, 0));
        post(&win, WM_MOUSEWHEEL, (-240i16 as u16 as usize) << 16, 0);
        post(&win, WM_MOUSEHWHEEL, (60i16 as u16 as usize) << 16, 0);
        let evs = quiet(win.wait_events(500));
        let motions: Vec<_> = evs.iter().filter(|e| matches!(e, Event::MouseMotion { .. })).collect();
        // the first move is relative to wherever the real cursor was; the second is (3, 4) after it
        assert_eq!(motions.len(), 2, "{evs:?}");
        assert_eq!(motions[1], &Event::MouseMotion { x: 8, y: 9, dx: 3, dy: 4 });
        let rest: Vec<_> = evs.iter().filter(|e| !matches!(e, Event::MouseMotion { .. })).cloned().collect();
        assert_eq!(
            rest,
            vec![
                Event::MouseButtonDown { x: 10, y: 20, button: 1 },
                Event::MouseButtonUp { x: 10, y: 20, button: 1 },
                Event::MouseButtonDown { x: 1, y: 2, button: 2 },
                Event::MouseButtonUp { x: 1, y: 2, button: 2 },
                Event::MouseButtonDown { x: 3, y: 4, button: 3 },
                Event::MouseButtonUp { x: 3, y: 4, button: 3 },
                Event::MouseButtonDown { x: 0, y: 0, button: 6 },
                Event::MouseButtonUp { x: 0, y: 0, button: 6 },
                Event::MouseButtonDown { x: 0, y: 0, button: 7 },
                Event::MouseButtonUp { x: 0, y: 0, button: 7 },
                Event::MouseWheel { x: 0.0, y: -2.0 },
                Event::MouseWheel { x: 0.5, y: 0.0 },
            ]
        );
        // blocked motion makes no event but still counts
        win.mouse_rel();
        win.set_motion_blocked(true);
        post(&win, WM_MOUSEMOVE, 0, xy(10, 10));
        assert!(quiet(win.wait_events(100)).is_empty());
        assert_eq!(win.mouse_rel(), (2, 1));
        assert_eq!(win.mouse_rel(), (0, 0));
        win.set_motion_blocked(false);
        post(&win, WM_MOUSEMOVE, 0, xy(10, 10)); // no change: no event
        assert!(quiet(win.wait_events(100)).is_empty());
    }

    #[test]
    fn close_focus_and_resize_events() {
        let win = new_window(300, 200);
        post(&win, WM_KILLFOCUS, 0, 0);
        assert!(win.wait_events(500).contains(&Event::FocusLost));
        assert!(!win.focused());
        post(&win, WM_SETFOCUS, 0, 0);
        assert!(win.wait_events(500).contains(&Event::FocusGained));
        assert!(win.focused());
        post(&win, WM_CLOSE, 0, 0);
        assert!(win.wait_events(500).contains(&Event::Quit));
        // a real resize
        unsafe { SetWindowPos(win.inner.hwnd(), null_mut(), 0, 0, 500, 400, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
        let evs = win.wait_events(500);
        let (w, h) = win.size();
        assert!(w > 300 && h > 200, "{w}x{h}");
        assert!(evs.contains(&Event::Resized { w, h }), "{evs:?}");
        win.maximize(true);
        win.wait_events(100);
        win.maximize(false);
        win.wait_events(100);
    }

    #[test]
    fn waits_are_accurate_and_wakeable() {
        let win = new_window(200, 100);
        let t = Instant::now();
        assert!(win.wait_events(20).is_empty());
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!((19.0..60.0).contains(&ms), "{ms}");
        let t = Instant::now();
        assert!(win.wait_events(2).is_empty());
        assert!(t.elapsed().as_secs_f64() * 1000.0 < 15.0);
        let waker = win.waker();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            waker.wake();
        });
        let t = Instant::now();
        assert!(win.wait_events(5000).is_empty());
        assert!(t.elapsed().as_millis() < 1000);
        h.join().unwrap();
    }

    #[test]
    fn relative_mode_reports_distance_from_the_middle() {
        let win = new_window(200, 100);
        win.inner.warp.set(false); // do not touch the real cursor in a test
        win.poll_events();
        assert_eq!(win.size(), (200, 100));
        win.set_relative_mode(true);
        assert!(win.relative_mode());
        win.mouse_rel();
        post(&win, WM_MOUSEMOVE, 0, xy(107, 47));
        post(&win, WM_MOUSEMOVE, 0, xy(100, 50)); // the warp back to the middle: not a move
        post(&win, WM_MOUSEMOVE, 0, xy(98, 55));
        let evs = quiet(win.wait_events(500));
        assert_eq!(
            evs,
            vec![
                Event::MouseMotion { x: 100, y: 50, dx: 7, dy: -3 },
                Event::MouseMotion { x: 100, y: 50, dx: -2, dy: 5 },
            ]
        );
        assert_eq!(win.mouse_rel(), (5, 2));
        // clicks report the middle, not a stale position
        post(&win, WM_LBUTTONDOWN, 1, xy(3, 3));
        assert_eq!(quiet(win.wait_events(500)), vec![Event::MouseButtonDown { x: 100, y: 50, button: 1 }]);
        post(&win, WM_LBUTTONUP, 0, xy(3, 3));
        win.wait_events(500);
        // blocked: no events, deltas still counted
        win.set_motion_blocked(true);
        post(&win, WM_MOUSEMOVE, 0, xy(110, 50));
        assert!(quiet(win.wait_events(100)).is_empty());
        assert_eq!(win.mouse_rel(), (10, 0));
        win.set_relative_mode(false);
        assert!(!win.relative_mode());
    }

    #[test]
    fn cursors_and_state_calls() {
        let win = new_window(200, 100);
        let rgba: Vec<u8> = (0..8 * 8).flat_map(|_| [255, 210, 31, 255]).collect();
        let cur = Cursor::from_rgba(8, 8, 1, 1, &rgba).expect("cursor");
        win.set_cursor(&cur);
        win.set_cursor_visible(false);
        win.set_cursor_visible(true);
        win.set_cursor_arrow();
        assert!(Cursor::from_rgba(8, 8, 1, 1, &rgba[..10]).is_err());
        let mut arrow = Canvas::new(12, 18);
        arrow.polygon(&[(1.0, 1.0), (1.0, 15.0), (10.0, 10.0)], (255, 210, 31), 0);
        let cur2 = Cursor::from_canvas(&arrow, 1, 1).expect("cursor from a canvas");
        win.set_cursor(&cur2);
        assert!(!win.relative_mode() && !win.grab());
        win.accept_files(false);
        win.accept_files(true);
        win.set_background(1, 2, 3);
        let (dw, dh) = win.desktop_size();
        assert!(dw >= 640 && dh >= 480);
        let (x, y) = win.mouse_pos();
        assert!(x.abs() < 100_000 && y.abs() < 100_000);
        assert!(win.client_cursor().is_some());
        let m = win.key_mods();
        let _ = (m.shift(), m.ctrl(), m.alt());
    }
}
