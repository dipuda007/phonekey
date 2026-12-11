//! The WebView2 page: serves the UI files from inside the exe (or from a folder while developing), carries
//! messages both ways, and keeps the browser's own shortcuts (F5 reload, Ctrl+F, zoom ...) out of the game.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroIsize;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use wry::http::{Request, Response, header::CONTENT_TYPE};
use wry::raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows};

/// The page's address (wry serves the custom protocol "pk" there on Windows).
pub const URL: &str = "http://pk.localhost/index.html";

static ASSETS: &[(&str, &str, &[u8])] = &[
    ("index.html", "text/html; charset=utf-8", include_bytes!("../../ui/index.html")),
    ("app.css", "text/css; charset=utf-8", include_bytes!("../../ui/app.css")),
    ("app.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/app.js")),
    ("editor.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/editor.js")),
    ("icons.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/icons.js")),
    ("ui.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/ui.js")),
    ("blackbox.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/blackbox.js")),
    ("xray.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/xray.js")),
    ("sessions.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/sessions.js")),
    ("aim.js", "text/javascript; charset=utf-8", include_bytes!("../../ui/aim.js")),
    ("icon.png", "image/png", include_bytes!("../../ui/icon.png")),
];

fn mime_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// Files the page can load that change at run time (the phone screenshot).
#[derive(Default)]
pub struct Dynamic {
    pub screenshot: Option<Arc<Vec<u8>>>,
}

pub type SharedDynamic = Arc<Mutex<Dynamic>>;

struct Handle(isize);

impl HasWindowHandle for Handle {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let h = Win32WindowHandle::new(NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?);
        // SAFETY: the window outlives the WebView (the app drops the WebView before destroying the window)
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(h)) })
    }
}

pub type Inbox = Rc<RefCell<VecDeque<String>>>;

pub struct Web {
    pub view: WebView,
    pub inbox: Inbox,
    _context: Box<wry::WebContext>,
}

pub struct WebOptions {
    pub devtools: bool,
    /// serve the UI from this folder instead of the embedded copy (development)
    pub ui_dir: Option<PathBuf>,
}

impl Web {
    pub fn new(hwnd: isize, dynamic: SharedDynamic, opts: WebOptions) -> Result<Web, String> {
        let inbox: Inbox = Rc::new(RefCell::new(VecDeque::new()));
        let ib = inbox.clone();
        let ib2 = inbox.clone();
        let ui_dir = opts.ui_dir.clone();
        // the browser profile lives in %LOCALAPPDATA%\PhoneKey, not next to the exe in the project folder
        let data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("PhoneKey")
            .join("WebView2-v28");
        let mut context = Box::new(wry::WebContext::new(Some(data)));
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(URL)
            .with_background_color((13, 14, 18, 255))
            .with_devtools(opts.devtools)
            .with_hotkeys_zoom(false)
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(opts.devtools)
            .with_clipboard(true)
            .with_ipc_handler(move |req: Request<String>| {
                ib.borrow_mut().push_back(req.into_body());
            })
            .with_drag_drop_handler(move |e| {
                // a key map file dropped on the window is imported
                if let wry::DragDropEvent::Drop { paths, .. } = e {
                    let list: Vec<String> = paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
                    ib2.borrow_mut().push_back(serde_json::json!({"op": "drop", "paths": list}).to_string());
                }
                true
            })
            .with_navigation_handler(|url: String| url.starts_with("http://pk.localhost/") || url == "about:blank")
            .with_new_window_req_handler(|url: String, _features| {
                // links (help, docs) open in the real browser
                if url.starts_with("http") && !url.starts_with("http://pk.localhost") {
                    open_in_shell(&url);
                }
                wry::NewWindowResponse::Deny
            })
            .with_custom_protocol("pk".into(), move |_id, req: Request<Vec<u8>>| {
                let path = req.uri().path().trim_start_matches('/').to_string();
                let path = if path.is_empty() { "index.html".to_string() } else { path };
                serve(&path, &dynamic, ui_dir.as_deref())
            });
        let view = builder.build(&Handle(hwnd)).map_err(|e| format!("WebView2 failed to start: {e}"))?;
        Ok(Web { view, inbox, _context: context })
    }

    /// Hand a message to the page (`window.pk.recv(msg)`).
    pub fn send(&self, msg: &serde_json::Value) {
        let text = msg.to_string();
        let js = format!("window.pk&&window.pk.recv({text})");
        if let Err(e) = self.view.evaluate_script(&js) {
            log::warn!(target: "pk32.web", "cannot reach the page: {e}");
        }
    }

    pub fn take_inbox(&self) -> Vec<String> {
        self.inbox.borrow_mut().drain(..).collect()
    }

    pub fn focus(&self) {
        let _ = self.view.focus();
    }

    pub fn reload(&self) {
        let _ = self.view.load_url(URL);
    }
}

fn serve(path: &str, dynamic: &SharedDynamic, ui_dir: Option<&std::path::Path>) -> Response<Cow<'static, [u8]>> {
    let not_found = || {
        Response::builder()
            .status(404)
            .header(CONTENT_TYPE, "text/plain")
            .body(Cow::Borrowed(&b"not found"[..]))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
    };
    log::debug!(target: "pk32.web", "serve {path}");
    if path.starts_with("shot.png") {
        let shot = dynamic.lock().ok().and_then(|d| d.screenshot.clone());
        return match shot {
            Some(bytes) => Response::builder()
                .header(CONTENT_TYPE, "image/png")
                .header("Cache-Control", "no-store")
                .body(Cow::Owned(bytes.as_ref().clone()))
                .unwrap_or_else(|_| not_found()),
            None => not_found(),
        };
    }
    if path.contains("..") {
        return not_found();
    }
    if let Some(dir) = ui_dir {
        if let Ok(bytes) = std::fs::read(dir.join(path)) {
            return Response::builder()
                .header(CONTENT_TYPE, mime_of(path))
                .header("Cache-Control", "no-store")
                .body(Cow::Owned(bytes))
                .unwrap_or_else(|_| not_found());
        }
    }
    match ASSETS.iter().find(|(name, _, _)| *name == path) {
        Some((_, mime, bytes)) => Response::builder()
            .header(CONTENT_TYPE, *mime)
            .body(Cow::Borrowed(*bytes))
            .unwrap_or_else(|_| not_found()),
        None => not_found(),
    }
}

#[cfg(test)]
mod tests {
    use super::ASSETS;

    /// The first v24 build showed a black page: one unescaped apostrophe in a string of app.js stopped the whole
    /// module from parsing. Every embedded script is parsed as a module with node, when node is installed.
    #[test]
    fn the_ui_scripts_parse() {
        let dir = std::env::temp_dir().join(format!("pk32-ui-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut checked = 0;
        for (name, _, bytes) in ASSETS.iter().filter(|(n, _, _)| n.ends_with(".js")) {
            let path = dir.join(name.replace(".js", ".mjs"));
            std::fs::write(&path, bytes).unwrap();
            let out = match std::process::Command::new("node").arg("--check").arg(&path).output() {
                Ok(o) => o,
                Err(_) => {
                    eprintln!("node is not installed: the UI scripts were not parsed");
                    return;
                }
            };
            assert!(out.status.success(), "{name} does not parse:\n{}", String::from_utf8_lossy(&out.stderr));
            checked += 1;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(checked >= 4);
    }

    #[test]
    fn the_page_has_its_boot_guard_before_the_scripts() {
        let html = std::str::from_utf8(ASSETS[0].2).unwrap();
        let guard = html.find("window.__pkUp").expect("the boot guard");
        assert!(guard < html.find("src=\"app.js\"").unwrap());
        let app = std::str::from_utf8(ASSETS.iter().find(|a| a.0 == "app.js").unwrap().2).unwrap();
        assert!(app.contains("window.__pkUp = true"), "app.js tells the guard it started");
    }
}

/// Open a URL or folder with Windows (the default browser, Explorer).
pub fn open_in_shell(target: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let op = crate::host::wide("open");
    let t = crate::host::wide(target);
    // SAFETY: NUL-terminated strings that outlive the call
    unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), t.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
}
