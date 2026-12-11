//! The Win32 window that hosts the WebView2 UI and the scrcpy mirror.
//!
//! The window procedure never calls into the app: it only records what happened ([`HostEvent`]) for the main
//! loop, which handles it outside of any message dispatch. That keeps WebView2 / COM re-entrancy away from the
//! app state. The few messages that need an answer on the spot (the cursor shape, the Alt-key menu, the minimum
//! size) are answered from thread-local cells.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, ScreenToClient};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS_NAME: &str = "PhoneKey32Window";

/// What the window procedure saw.
#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    Resized,
    Focus(bool),
    Moved,
    Close,
    Engine,
    Dpi,
}

thread_local! {
    static EVENTS: RefCell<VecDeque<HostEvent>> = const { RefCell::new(VecDeque::new()) };
    /// hide the cursor over the window (mouse look / phone cursor)
    static HIDE_CURSOR: Cell<bool> = const { Cell::new(false) };
    /// the yellow arrow over the phone picture (client rect), when set
    static PHONE_CURSOR: Cell<Option<(isize, RECT)>> = const { Cell::new(None) };
    static MIN_SIZE: Cell<(i32, i32)> = const { Cell::new((960, 600)) };
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The window of another PhoneKey version that is open now (its name), if any: two versions would both start a server
/// on the phone and both inject touches.
pub fn other_phonekey_window() -> Option<&'static str> {
    const OTHERS: [(&str, &str); 5] = [("PhoneKey27Window", "PhoneKey 27"), ("PhoneKey26Window", "PhoneKey 26"), ("PhoneKey25Window", "PhoneKey 25"), ("PhoneKey24Window", "PhoneKey 24"), ("PhoneKey23Window", "PhoneKey 23")];
    OTHERS.iter().find_map(|(class, name)| {
        let c = wide(class);
        // SAFETY: NUL-terminated class name, no window name
        let h = unsafe { FindWindowW(c.as_ptr(), null()) };
        (!h.is_null()).then_some(*name)
    })
}

pub fn take_events() -> Vec<HostEvent> {
    EVENTS.with(|q| q.borrow_mut().drain(..).collect())
}

fn push(e: HostEvent) {
    EVENTS.with(|q| {
        let mut q = q.borrow_mut();
        // a burst of resizes or moves needs handling once
        if matches!(e, HostEvent::Resized | HostEvent::Moved | HostEvent::Engine) && q.back() == Some(&e) {
            return;
        }
        q.push_back(e);
    });
}

pub fn set_cursor_hidden(hidden: bool) {
    HIDE_CURSOR.with(|c| c.set(hidden));
}

/// The yellow phone cursor over `rect` (client pixels), or none.
pub fn set_phone_cursor(cursor: Option<(isize, (i32, i32, i32, i32))>) {
    PHONE_CURSOR.with(|c| {
        c.set(cursor.map(|(h, (x, y, w, hh))| (h, RECT { left: x, top: y, right: x + w, bottom: y + hh })))
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: called by Windows with valid arguments for this window
    unsafe {
        match msg {
            WM_SIZE => {
                push(HostEvent::Resized);
            }
            WM_MOVE => push(HostEvent::Moved),
            WM_ACTIVATE => {
                let active = (wp & 0xFFFF) != 0; // WA_INACTIVE = 0
                push(HostEvent::Focus(active));
            }
            WM_SETCURSOR => {
                if (lp & 0xFFFF) as u32 == HTCLIENT {
                    if HIDE_CURSOR.with(Cell::get) {
                        SetCursor(null_mut());
                        return 1;
                    }
                    if let Some((cur, r)) = PHONE_CURSOR.with(Cell::get) {
                        let mut p = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut p);
                        ScreenToClient(hwnd, &mut p);
                        if p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom {
                            SetCursor(cur as HCURSOR);
                            return 1;
                        }
                    }
                }
            }
            WM_SYSCOMMAND => {
                // Alt pressed and let go alone opens the (invisible) window menu, which then eats the next keys.
                // Alt is a game key here (free cursor), so never enter that menu from the keyboard.
                if (wp & 0xFFF0) as u32 == SC_KEYMENU && lp == 0 {
                    return 0;
                }
            }
            WM_GETMINMAXINFO => {
                let info = lp as *mut MINMAXINFO;
                let (w, h) = MIN_SIZE.with(Cell::get);
                let scale = GetDpiForWindow(hwnd).max(96) as f64 / 96.0;
                (*info).ptMinTrackSize = POINT { x: (w as f64 * scale) as i32, y: (h as f64 * scale) as i32 };
                return 0;
            }
            WM_DPICHANGED => {
                let r = &*(lp as *const RECT);
                SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                push(HostEvent::Dpi);
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_CLOSE => {
                push(HostEvent::Close);
                return 0;
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return 0;
            }
            m if m == crate::engine::WM_ENGINE => {
                push(HostEvent::Engine);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// Window colours: the title bar blends into the app's header.
const BG_RGB: (u8, u8, u8) = (10, 14, 22);

fn colorref(r: u8, g: u8, b: u8) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

pub struct Host {
    pub hwnd: HWND,
}

impl Host {
    /// Create the window (hidden until [`Host::show`]). `placement`: client (x, y, w, h) to restore.
    pub fn create(title: &str, size: (i32, i32), pos: Option<(i32, i32)>, maximized: bool) -> Result<Host, String> {
        // SAFETY: standard window class registration and creation
        unsafe {
            let inst = GetModuleHandleW(null());
            let class = wide(CLASS_NAME);
            let icon = load_app_icon(inst);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: inst,
                hIcon: icon,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: CreateSolidBrush(colorref(BG_RGB.0, BG_RGB.1, BG_RGB.2)),
                lpszMenuName: null(),
                lpszClassName: class.as_ptr(),
                hIconSm: icon,
            };
            RegisterClassExW(&wc);
            let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
            let mut r = RECT { left: 0, top: 0, right: size.0, bottom: size.1 };
            AdjustWindowRectEx(&mut r, style, 0, 0);
            let (x, y) = match pos {
                Some(p) => p,
                None => (CW_USEDEFAULT, CW_USEDEFAULT),
            };
            let t = wide(title);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                t.as_ptr(),
                style,
                x,
                y,
                r.right - r.left,
                r.bottom - r.top,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            if hwnd.is_null() {
                return Err("CreateWindowExW failed".into());
            }
            let host = Host { hwnd };
            host.dark_title_bar();
            if pos.is_none() {
                host.center();
            }
            let _ = maximized;
            Ok(host)
        }
    }

    pub fn show(&self, maximized: bool) {
        // SAFETY: valid window
        unsafe {
            ShowWindow(self.hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW });
            SetForegroundWindow(self.hwnd);
        }
    }

    fn dark_title_bar(&self) {
        // DWMWA_USE_IMMERSIVE_DARK_MODE = 20, DWMWA_BORDER_COLOR = 34, DWMWA_CAPTION_COLOR = 35, DWMWA_TEXT_COLOR = 36
        let on: i32 = 1;
        let caption = colorref(BG_RGB.0, BG_RGB.1, BG_RGB.2);
        let border = colorref(38, 41, 52);
        let text = colorref(200, 205, 216);
        // SAFETY: attribute values are plain 4-byte values; failures (older Windows) are ignored
        unsafe {
            DwmSetWindowAttribute(self.hwnd, 20, &on as *const _ as *const _, 4);
            DwmSetWindowAttribute(self.hwnd, 35, &caption as *const _ as *const _, 4);
            DwmSetWindowAttribute(self.hwnd, 34, &border as *const _ as *const _, 4);
            DwmSetWindowAttribute(self.hwnd, 36, &text as *const _ as *const _, 4);
        }
    }

    fn center(&self) {
        // SAFETY: plain Win32 calls on our window
        unsafe {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(self.hwnd, &mut r);
            let mut work = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let x = work.left + ((work.right - work.left) - w).max(0) / 2;
            let y = work.top + ((work.bottom - work.top) - h).max(0) / 2;
            SetWindowPos(self.hwnd, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    pub fn client_size(&self) -> (i32, i32) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window, valid out pointer
        unsafe { GetClientRect(self.hwnd, &mut r) };
        (r.right - r.left, r.bottom - r.top)
    }

    pub fn scale(&self) -> f64 {
        // SAFETY: valid window
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
    }

    pub fn set_title(&self, title: &str) {
        let t = wide(title);
        // SAFETY: valid window, NUL-terminated string
        unsafe { SetWindowTextW(self.hwnd, t.as_ptr()) };
    }

    pub fn is_maximized(&self) -> bool {
        // SAFETY: valid window
        unsafe { IsZoomed(self.hwnd) != 0 }
    }

    pub fn is_minimized(&self) -> bool {
        // SAFETY: valid window
        unsafe { IsIconic(self.hwnd) != 0 }
    }

    /// The restored (not maximized) outer position and client size, to save.
    pub fn placement(&self) -> Option<(i32, i32, i32, i32)> {
        // SAFETY: valid window, sized struct
        unsafe {
            let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
            wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(self.hwnd, &mut wp) == 0 {
                return None;
            }
            let r = wp.rcNormalPosition;
            let mut adj = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            AdjustWindowRectEx(&mut adj, WS_OVERLAPPEDWINDOW, 0, 0);
            let cw = (r.right - r.left) - (adj.right - adj.left);
            let ch = (r.bottom - r.top) - (adj.bottom - adj.top);
            Some((r.left, r.top, cw, ch))
        }
    }

    /// Full view: maximize (true) or restore.
    pub fn maximize(&self, on: bool) {
        // SAFETY: valid window
        unsafe { ShowWindow(self.hwnd, if on { SW_MAXIMIZE } else { SW_RESTORE }) };
    }

    pub fn destroy(&self) {
        // SAFETY: valid window
        unsafe { DestroyWindow(self.hwnd) };
    }

    /// Our window is the one in front.
    pub fn is_foreground(&self) -> bool {
        // SAFETY: plain Win32 call
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    pub fn bring_to_front(&self) {
        // SAFETY: valid window
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_RESTORE);
            }
            SetForegroundWindow(self.hwnd);
        }
    }

    /// Give every direct child WS_CLIPSIBLINGS and put `top` above the others, so the mirror is never painted
    /// over by the WebView beneath it.
    pub fn stack_child_on_top(&self, top: isize) {
        // SAFETY: walking our own window's children
        unsafe {
            let mut child = GetWindow(self.hwnd, GW_CHILD);
            while !child.is_null() {
                let style = GetWindowLongPtrW(child, GWL_STYLE);
                if style & WS_CLIPSIBLINGS as isize == 0 {
                    SetWindowLongPtrW(child, GWL_STYLE, style | WS_CLIPSIBLINGS as isize);
                }
                child = GetWindow(child, GW_HWNDNEXT);
            }
            SetWindowPos(top as HWND, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// Hold the cursor on the window's middle pixel (mouse look), in the phone picture, the window, or free it.
    pub fn clip(&self, rect: Option<(i32, i32, i32, i32)>) {
        let r = rect.map(|(x, y, w, h)| pk_win::canvas::Rect::new(x, y, w, h));
        pk_win::mirror::clip_cursor(if r.is_some() { Some(self.hwnd as isize) } else { None }, r);
    }

    pub fn set_cursor_pos_client(&self, x: i32, y: i32) {
        let mut p = POINT { x, y };
        // SAFETY: plain Win32 calls
        unsafe {
            windows_sys::Win32::Graphics::Gdi::ClientToScreen(self.hwnd, &mut p);
            SetCursorPos(p.x, p.y);
        }
    }

    /// Re-send WM_SETCURSOR so a new cursor shape shows without waiting for the mouse to move.
    pub fn refresh_cursor(&self) {
        // SAFETY: plain Win32 calls
        unsafe {
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            SetCursorPos(p.x, p.y);
        }
    }

    /// Ask Windows for a key map file to import. Returns the chosen path.
    pub fn open_file_dialog(&self, title: &str, initial_dir: &str) -> Option<std::path::PathBuf> {
        let types = [("PhoneKey profiles", "*.json"), ("All files", "*.*")];
        pk_win::winfile::ask_open_file(Some(self.hwnd as isize), title, initial_dir, &types).map(std::path::PathBuf::from)
    }
}

/// PhoneKey's yellow arrow (the same shape and colour the phone cursor has), as a cursor for `scale`.
pub fn make_yellow_cursor(scale: f64) -> Option<isize> {
    use windows_sys::Win32::Graphics::Gdi::*;
    const ARROW: [(f64, f64); 7] = [(0.0, 0.0), (0.0, 17.0), (4.0, 13.5), (7.0, 20.0), (9.8, 18.8), (7.0, 12.4), (12.2, 12.4)];
    let k = 0.9 * scale;
    let (w, h) = ((13.0 * k) as i32 + 4, (21.0 * k) as i32 + 4);
    let pts: Vec<(f64, f64)> = ARROW.iter().map(|&(x, y)| (1.5 + x * k, 1.5 + y * k)).collect();
    let inside = |px: f64, py: f64| -> bool {
        let mut c = false;
        let n = pts.len();
        for i in 0..n {
            let (xi, yi) = pts[i];
            let (xj, yj) = pts[(i + n - 1) % n];
            if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                c = !c;
            }
        }
        c
    };
    let dist_edge = |px: f64, py: f64| -> f64 {
        let n = pts.len();
        let mut best = f64::MAX;
        for i in 0..n {
            let (ax, ay) = pts[i];
            let (bx, by) = pts[(i + 1) % n];
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            let (qx, qy) = (ax + t * dx, ay + t * dy);
            best = best.min((px - qx).hypot(py - qy));
        }
        best
    };
    let outline = scale.max(1.0);
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            // 4x4 supersampling for smooth edges
            let (mut fill, mut line) = (0.0, 0.0);
            for sy in 0..4 {
                for sx in 0..4 {
                    let (px, py) = (f64::from(x) + (f64::from(sx) + 0.5) / 4.0, f64::from(y) + (f64::from(sy) + 0.5) / 4.0);
                    let d = dist_edge(px, py);
                    if d <= outline * 0.6 {
                        line += 1.0;
                    } else if inside(px, py) {
                        fill += 1.0;
                    }
                }
            }
            let a = (fill + line) / 16.0;
            if a <= 0.0 {
                continue;
            }
            let mixf = if fill + line > 0.0 { fill / (fill + line) } else { 0.0 };
            let (yr, yg, yb) = (255.0, 210.0, 31.0); // PhoneKey yellow
            let (or, og, ob) = (26.0, 26.0, 26.0);
            let r = yr * mixf + or * (1.0 - mixf);
            let g = yg * mixf + og * (1.0 - mixf);
            let b = yb * mixf + ob * (1.0 - mixf);
            let i = ((y * w + x) * 4) as usize;
            // premultiplied BGRA for a 32-bit cursor with alpha
            bgra[i] = (b * a) as u8;
            bgra[i + 1] = (g * a) as u8;
            bgra[i + 2] = (r * a) as u8;
            bgra[i + 3] = (a * 255.0) as u8;
        }
    }
    // SAFETY: standard DIB section + icon creation; every handle is checked
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut std::ffi::c_void = null_mut();
        let color = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());
        let mask = CreateBitmap(w, h, 1, 1, null());
        let info = ICONINFO { fIcon: 0, xHotspot: 1, yHotspot: 1, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(mask as HGDIOBJ);
        DeleteObject(color as HGDIOBJ);
        if icon.is_null() { None } else { Some(icon as isize) }
    }
}

/// The app icon: embedded .ico bytes turned into an icon handle.
unsafe fn load_app_icon(_inst: windows_sys::Win32::Foundation::HINSTANCE) -> HICON {
    static ICO: &[u8] = include_bytes!("../res/phonekey32.ico");
    // SAFETY: the bytes are a valid .ico; LookupIconIdFromDirectoryEx finds the best image in it
    unsafe {
        let offset = LookupIconIdFromDirectoryEx(ICO.as_ptr(), 1, 32, 32, LR_DEFAULTCOLOR);
        if offset <= 0 || offset as usize >= ICO.len() {
            return LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let data = &ICO[offset as usize..];
        let h = CreateIconFromResourceEx(data.as_ptr(), data.len() as u32, 1, 0x0003_0000, 32, 32, LR_DEFAULTCOLOR);
        if h.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { h }
    }
}

/// Run the message loop until there is nothing more to do or `timeout_ms` passed. Returns false on WM_QUIT.
pub fn pump(timeout_ms: u32) -> bool {
    // SAFETY: standard message loop
    unsafe {
        MsgWaitForMultipleObjectsEx(0, null(), timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}
