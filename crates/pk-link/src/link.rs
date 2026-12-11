//! Connection to the phone: finds the device, starts the server, keeps the socket alive (port of
//! `phonekey/link.py`).
//!
//! A background thread runs a reconnect loop, so the app can start before the phone is plugged in and
//! survives cable pulls. The UI thread only calls the non-blocking send methods and drains `events`.
//!
//! `DeviceLink` is shared between the window thread and the raw-input thread (use it as
//! `Arc<DeviceLink>`): every method takes `&self`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pk_base::adb::{
    Adb, AdbError, ShellProc, boost_process, find_adb, other_adb_processes, our_adb_processes, stop_processes,
};
use pk_base::protocol::{self as p, DeviceMessage, FrameStats, PhoneStats};
use pk_base::{clock, paths};

use crate::mock_device::MockDevice;

/// The logger name of Python's `logging.getLogger("phonekey.link")`.
const LOG: &str = "phonekey.link";

pub const REMOTE_JAR: &str = "/data/local/tmp/phonekey-server.jar";
pub const SERVER_CLASS: &str = "com.phonekey.server.Server";

/// The display of the phone: (width, height, rotation).
pub type DisplayInfo = (i32, i32, u8);

/// Longest a write to the phone may take before the link gives up on the socket and reconnects.
/// (Python has no limit: a phone that stops reading would freeze the sender for good.)
const SEND_TIMEOUT: Duration = Duration::from_secs(3);

/// Python's `class State` (the strings are what the log shows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    NoAdb,
    Waiting,
    Unauthorized,
    Connecting,
    Connected,
    Error,
}

impl State {
    /// Python's constant: "no_adb", "waiting", "unauthorized", "connecting", "connected", "error".
    pub fn as_str(self) -> &'static str {
        match self {
            State::NoAdb => "no_adb",
            State::Waiting => "waiting",
            State::Unauthorized => "unauthorized",
            State::Connecting => "connecting",
            State::Connected => "connected",
            State::Error => "error",
        }
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Something went wrong with the link; the message is meant for the user (it becomes the status text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkError(pub String);

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LinkError {}

impl From<AdbError> for LinkError {
    fn from(e: AdbError) -> LinkError {
        LinkError(e.0)
    }
}

/// What the app reads from the link (Python: the tuples put on `events`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent {
    /// `("connected",)`
    Connected,
    /// `("disconnected",)`
    Disconnected,
    /// `("display", w, h, rotation)`
    Display { width: i32, height: i32, rotation: u8 },
    /// `("info", text)`
    Info(String),
    /// `("error", text)`
    Error(String),
    /// `("screenshot", png_bytes)`
    Screenshot(Vec<u8>),
    /// `("toast", text)`
    Toast(String),
    /// `("cursor", state)`: `protocol::CURSOR_SHOWN` or `protocol::CURSOR_FAILED`
    Cursor(u8),
    /// `("foreground", package)`: the app in front on the phone; "" when the phone cannot tell
    Foreground(String),
}

/// Python's `queue.Queue` of events: the link puts, the UI thread gets (without waiting).
#[derive(Debug, Default)]
pub struct EventQueue {
    queue: Mutex<VecDeque<LinkEvent>>,
}

impl EventQueue {
    pub fn put(&self, event: LinkEvent) {
        lock(&self.queue).push_back(event);
    }

    /// `get_nowait()`: the oldest event, `None` when there is none.
    pub fn get_nowait(&self) -> Option<LinkEvent> {
        lock(&self.queue).pop_front()
    }

    /// Everything queued so far, oldest first.
    pub fn drain(&self) -> Vec<LinkEvent> {
        lock(&self.queue).drain(..).collect()
    }

    pub fn empty(&self) -> bool {
        lock(&self.queue).is_empty()
    }

    pub fn len(&self) -> usize {
        lock(&self.queue).len()
    }

    pub fn is_empty(&self) -> bool {
        self.empty()
    }
}

/// A poisoned lock only means another thread panicked: the data is plain state, keep going.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Python's `threading.Event`: a flag that can be waited on.
#[derive(Default)]
struct Event {
    flag: AtomicBool,
    gate: Mutex<()>,
    cv: Condvar,
}

impl Event {
    fn set(&self) {
        self.flag.store(true, Ordering::SeqCst);
        let _gate = lock(&self.gate);
        self.cv.notify_all();
    }

    fn is_set(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Wait for the flag, at most `timeout` seconds; true if it is set.
    fn wait(&self, timeout: f64) -> bool {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
        let mut gate = lock(&self.gate);
        while !self.is_set() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            gate = self.cv.wait_timeout(gate, deadline - now).unwrap_or_else(|p| p.into_inner()).0;
        }
        self.is_set()
    }
}

/// The values the UI reads and the link threads write (Python: plain attributes).
struct Shared {
    state: State,
    status: String,
    device_info: String,
    display: Option<DisplayInfo>,
    /// Package of the app in front on the phone (None: not known).
    foreground: Option<String>,
    latency_ms: Option<f64>,
    /// Phone-side touch buffer (TouchPacer): current and recent-max delay in ms, late/total events.
    buffer_ms: Option<f64>,
    buffer_max_ms: Option<f64>,
    late_events: i32,
    touch_events: i32,
    stats_logged: Option<Instant>,
    /// The latest S_FRAMES / S_PHONE of this connection and when they came (v28).
    frames: Option<(FrameStats, Instant)>,
    phone_stats: Option<(PhoneStats, Instant)>,
    server_log: VecDeque<String>,
    /// The phone cannot draw PhoneKey's cursor (preview only).
    cursor_failed: bool,
    /// adb servers from other installs (they steal the phone).
    other_adb: Vec<(u32, String)>,
    other_adb_checked: Option<Instant>,
    adb: Option<Adb>,
    serial: Option<String>,
}

/// The longest the server log is kept (Python: `deque(maxlen=40)`).
const SERVER_LOG_LINES: usize = 40;

/// `frames()` / `phone_stats()` forget a message this old: the phone sends S_FRAMES every 500 ms and S_PHONE every
/// 5 s (the app's TUNE values), so a few missed ones mean the phone stopped measuring (or the server is older).
pub const FRAMES_FRESH: Duration = Duration::from_secs(3);
pub const PHONE_STATS_FRESH: Duration = Duration::from_secs(15);

struct Inner {
    demo: bool,
    preferred_serial: Option<String>,
    events: EventQueue,
    shared: Mutex<Shared>,
    /// Outgoing messages, buffered until `flush()`. Touches come from the UI thread and the mouse-input thread.
    out: Mutex<Vec<u8>>,
    /// The buffer `flush()` swaps with `out` (so a flush allocates nothing); also keeps flushes in order.
    flush_lock: Mutex<Vec<u8>>,
    send_lock: Mutex<()>,
    teardown_lock: Mutex<()>,
    sock: Mutex<Option<Arc<TcpStream>>>,
    proc: Mutex<Option<Arc<ShellProc>>>,
    forward: Mutex<Option<String>>,
    mock: Mutex<Option<MockDevice>>,
    connected: AtomicBool,
    shot_busy: AtomicBool,
    adb_started: AtomicBool,
    /// v28 `adb_boost`: PhoneKey's adb processes run at HIGH priority without power throttling.
    adb_boost: AtomicBool,
    /// v28 experimental: start the adb server with ADB_BURST_MODE=1 (delayed acks).
    burst_mode: AtomicBool,
    /// The adb processes this link boosted (so turning the boost off restores exactly those).
    boosted: Mutex<Vec<u32>>,
    stop: Event,
}

struct Worker {
    handle: JoinHandle<()>,
    /// Disconnects when the thread ends (the thread owns the sender).
    done: mpsc::Receiver<()>,
}

/// The phone link. Share it as `Arc<DeviceLink>`.
///
/// Outgoing touch/key/mouse messages are buffered and sent together by `flush()`, once per
/// main-loop pass, so a burst of input costs one adb packet instead of many.
pub struct DeviceLink {
    inner: Arc<Inner>,
    worker: Mutex<Option<Worker>>,
}

impl DeviceLink {
    /// `DeviceLink(serial=None, demo=False)`: `serial` picks one phone when several are plugged in; `demo`
    /// talks to the in-process mock device instead of a phone.
    pub fn new(serial: Option<String>, demo: bool) -> DeviceLink {
        let inner = Inner {
            demo,
            preferred_serial: serial,
            events: EventQueue::default(),
            shared: Mutex::new(Shared {
                state: State::Waiting,
                status: "Starting...".to_string(),
                device_info: String::new(),
                display: None,
                foreground: None,
                latency_ms: None,
                buffer_ms: None,
                buffer_max_ms: None,
                late_events: 0,
                touch_events: 0,
                stats_logged: None,
                frames: None,
                phone_stats: None,
                server_log: VecDeque::new(),
                cursor_failed: false,
                other_adb: Vec::new(),
                other_adb_checked: None,
                adb: None,
                serial: None,
            }),
            out: Mutex::new(Vec::new()),
            flush_lock: Mutex::new(Vec::new()),
            send_lock: Mutex::new(()),
            teardown_lock: Mutex::new(()),
            sock: Mutex::new(None),
            proc: Mutex::new(None),
            forward: Mutex::new(None),
            mock: Mutex::new(None),
            connected: AtomicBool::new(false),
            shot_busy: AtomicBool::new(false),
            adb_started: AtomicBool::new(false),
            adb_boost: AtomicBool::new(false),
            burst_mode: AtomicBool::new(false),
            boosted: Mutex::new(Vec::new()),
            stop: Event::default(),
        };
        DeviceLink { inner: Arc::new(inner), worker: Mutex::new(None) }
    }

    // ---- public API (UI thread) ----------------------------------------------

    /// Start the reconnect thread (once; a second call does nothing).
    pub fn start(&self) {
        let mut worker = lock(&self.worker);
        if worker.is_some() {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let (done_tx, done) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new().name("device-link".into()).spawn(move || {
            inner.run();
            drop(done_tx);
        });
        match spawned {
            Ok(handle) => *worker = Some(Worker { handle, done }),
            Err(e) => {
                log::error!(target: LOG, "cannot start the link thread: {e}");
                self.inner.set(State::Error, format!("Unexpected error: {e}"));
            }
        }
    }

    /// Say goodbye to the phone, stop the server and the thread (waits for it 3 s at most).
    pub fn stop(&self) {
        self.inner.stop.set();
        self.inner.teardown();
        let worker = lock(&self.worker).take();
        if let Some(Worker { handle, done }) = worker {
            match done.recv_timeout(Duration::from_secs(3)) {
                Err(RecvTimeoutError::Timeout) => {} // it keeps running on its own, as a daemon thread would
                _ => {
                    let _ = handle.join();
                }
            }
        }
    }

    /// The events the link has put since the app last looked (`link.events`).
    pub fn events(&self) -> &EventQueue {
        &self.inner.events
    }

    pub fn demo(&self) -> bool {
        self.inner.demo
    }

    pub fn preferred_serial(&self) -> Option<String> {
        self.inner.preferred_serial.clone()
    }

    pub fn connected(&self) -> bool {
        self.inner.connected.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> State {
        lock(&self.inner.shared).state
    }

    /// The status text of the sidebar ("Waiting for phone...", "Connected", an error message ...).
    pub fn status(&self) -> String {
        lock(&self.inner.shared).status.clone()
    }

    /// What the phone server says about itself (S_INFO), "" before it did.
    pub fn device_info(&self) -> String {
        lock(&self.inner.shared).device_info.clone()
    }

    /// (width, height, rotation) of the phone display; None while not connected.
    pub fn display(&self) -> Option<DisplayInfo> {
        lock(&self.inner.shared).display
    }

    /// Package of the app in front on the phone (None: not known).
    pub fn foreground(&self) -> Option<String> {
        lock(&self.inner.shared).foreground.clone()
    }

    /// Round trip to the phone server in ms (None until the first pong).
    pub fn latency_ms(&self) -> Option<f64> {
        lock(&self.inner.shared).latency_ms
    }

    /// Phone-side touch buffer: current delay in ms.
    pub fn buffer_ms(&self) -> Option<f64> {
        lock(&self.inner.shared).buffer_ms
    }

    /// Phone-side touch buffer: recent maximum delay in ms.
    pub fn buffer_max_ms(&self) -> Option<f64> {
        lock(&self.inner.shared).buffer_max_ms
    }

    pub fn late_events(&self) -> i32 {
        lock(&self.inner.shared).late_events
    }

    pub fn touch_events(&self) -> i32 {
        lock(&self.inner.shared).touch_events
    }

    /// The latest S_FRAMES of this connection (the game's frame statistics measured on the phone); None if none
    /// came in the last 3 s (FRAMES_FRESH) or the link is not connected.
    pub fn frames(&self) -> Option<FrameStats> {
        let sh = lock(&self.inner.shared);
        sh.frames.as_ref().filter(|(_, at)| at.elapsed() <= FRAMES_FRESH).map(|(s, _)| s.clone())
    }

    /// The latest S_PHONE of this connection (phone health read by the server); None if none came in the last
    /// 15 s (PHONE_STATS_FRESH) or the link is not connected.
    pub fn phone_stats(&self) -> Option<PhoneStats> {
        let sh = lock(&self.inner.shared);
        sh.phone_stats.filter(|(_, at)| at.elapsed() <= PHONE_STATS_FRESH).map(|(s, _)| s)
    }

    /// The last (up to 40) lines the phone server printed.
    pub fn server_log(&self) -> Vec<String> {
        lock(&self.inner.shared).server_log.iter().cloned().collect()
    }

    /// The phone cannot draw PhoneKey's cursor (preview only).
    pub fn cursor_failed(&self) -> bool {
        lock(&self.inner.shared).cursor_failed
    }

    /// adb servers from other installs: (pid, path). They steal the phone; see `stop_other_adb`.
    pub fn other_adb(&self) -> Vec<(u32, String)> {
        lock(&self.inner.shared).other_adb.clone()
    }

    /// The adb in use (None until it was found).
    pub fn adb(&self) -> Option<Adb> {
        lock(&self.inner.shared).adb.clone()
    }

    /// Serial of the phone in use (None until one was found).
    pub fn serial(&self) -> Option<String> {
        lock(&self.inner.shared).serial.clone()
    }

    /// The mock device of a demo link (Python: `link._mock`; the tests look at it). None otherwise, and
    /// between two demo sessions.
    pub fn mock(&self) -> Option<MockDevice> {
        lock(&self.inner.mock).clone()
    }

    /// A touch (`action` is `protocol::DOWN`, `MOVE` or `UP`); `nx`, `ny` are fractions of the screen and may
    /// be < 0 or > 1. Buffered until `flush()`. Stamped with the time of this call.
    pub fn touch(&self, action: u8, pointer: u8, nx: f64, ny: f64) {
        self.inner.push(&p::touch(action, pointer, nx, ny, None));
    }

    /// Like `touch`, stamped with the time the event happened on the PC (`t_us`: microseconds of
    /// `clock::now_us()`; the phone replays touches at that rhythm). Python's `P.touch(..., t_us)`.
    pub fn touch_at(&self, action: u8, pointer: u8, nx: f64, ny: f64, t_us: i64) {
        self.inner.push(&p::touch(action, pointer, nx, ny, Some(t_us)));
    }

    /// An Android key event (Python: `key(action, keycode, meta=0)`).
    pub fn key(&self, action: u8, keycode: i32, meta: i32) {
        self.inner.push(&p::key(action, keycode, meta));
    }

    /// PhoneKey's cursor on the phone (Python: `cursor(visible, nx=0.0, ny=0.0)`).
    pub fn cursor(&self, visible: bool, nx: f64, ny: f64) {
        self.inner.push(&p::cursor(visible, nx, ny));
    }

    /// The dot in the middle of the phone screen (Python defaults: `diameter=8`, `argb=0xFF07FF18`).
    pub fn crosshair(&self, visible: bool, diameter: i32, argb: u32) {
        self.inner.push(&p::crosshair(visible, diameter, argb));
    }

    /// v32: the crosshair's shape and the cursor's look (`protocol::style`). Size, colour and opacity of the crosshair
    /// still go with `crosshair`.
    #[allow(clippy::too_many_arguments)]
    pub fn style(&self, shape: u8, thickness: i32, gap: i32, outline: bool, cursor_shape: u8, cursor_scale_pct: i32, cursor_argb: u32) {
        self.inner.push(&p::style(shape, thickness, gap, outline, cursor_shape, cursor_scale_pct, cursor_argb));
    }

    /// Least time the phone holds touches to smooth USB jitter (lower: less lag, rougher).
    pub fn pacer(&self, base_ms: f64) {
        self.inner.push(&p::pacer(base_ms_to_us(base_ms)));
    }

    /// How the phone stamps touches: `protocol::TIMING_FRAME` (backdated, MOVE stamps `min_gap_ms` apart,
    /// which the game's per-frame resampling needs) or `protocol::TIMING_CLASSIC`.
    pub fn timing(&self, mode: u8, backdate_ms: f64, min_gap_ms: f64) {
        self.inner.push(&p::timing(mode, base_ms_to_us(backdate_ms), base_ms_to_us(min_gap_ms)));
    }

    /// A delivery option of the v8 server (`protocol::TUNE_*`).
    pub fn tune(&self, key: u8, value: i32) {
        self.inner.push(&p::tune(key, value));
    }

    /// The phone HUD (v28): shown or hidden, `corner` (`protocol::HUD_*`), `scale_pct` (50..=200) and the PC's line
    /// (cut to 240 bytes). Buffered until `flush()` like the rest.
    pub fn hud(&self, visible: bool, corner: u8, scale_pct: u8, text: &str) {
        self.inner.push(&p::hud(visible, corner, scale_pct, text));
    }

    /// The key hints overlay, see `protocol::keymap`. Buffered until `flush()`.
    pub fn keymap(&self, visible: bool, opacity_pct: u8, scale_pct: u16, items: &[p::KeymapItem]) {
        self.inner.push(&p::keymap(visible, opacity_pct, scale_pct, items));
    }

    /// Lift every finger on the phone.
    pub fn reset(&self) {
        self.inner.push(&p::reset());
    }

    /// Send everything buffered, in one write.
    pub fn flush(&self) {
        self.inner.flush();
    }

    /// Stop foreign adb servers and restart ours (from the UI thread).
    pub fn stop_other_adb(&self) {
        let pids: Vec<u32> = {
            let mut sh = lock(&self.inner.shared);
            let pids = sh.other_adb.iter().map(|(pid, _)| *pid).collect();
            sh.other_adb.clear();
            sh.other_adb_checked = None;
            pids
        };
        stop_processes(&pids);
        self.inner.adb_started.store(false, Ordering::SeqCst); // start our server again on the next pass
    }

    /// `adb_boost` (v28, the app calls it at start and when the setting changes; off until then): on raises
    /// PhoneKey's adb server (and the adb clients running at that moment) to HIGH priority and turns Windows power
    /// throttling off for it, at once if the server is running and again whenever the link (re)starts adb; off
    /// puts the processes this link boosted back to NORMAL priority right away. Nothing happens in demo mode.
    pub fn set_adb_boost(&self, on: bool) {
        self.inner.adb_boost.store(on, Ordering::SeqCst);
        if on { self.inner.apply_boost() } else { self.inner.unboost() }
    }

    pub fn adb_boost(&self) -> bool {
        self.inner.adb_boost.load(Ordering::SeqCst)
    }

    /// Experimental (v28, off by default, not measured on the phone yet): an adb server PhoneKey starts itself is
    /// started with ADB_BURST_MODE=1, adb's delayed acks (the phone's adbd supports them; without them an adb stream
    /// has one write in flight and the next touch waits for the previous one's A_OKAY). No effect on an adb server
    /// that is already running (stop it, or replug, to try).
    pub fn set_adb_burst_mode(&self, on: bool) {
        self.inner.burst_mode.store(on, Ordering::SeqCst);
    }

    pub fn adb_burst_mode(&self) -> bool {
        self.inner.burst_mode.load(Ordering::SeqCst)
    }

    /// Take a screenshot in the background: the PNG comes as `LinkEvent::Screenshot` (or a `Toast` on
    /// failure). False when there is no phone, a demo, or one is already being taken.
    pub fn request_screenshot(&self) -> bool {
        let inner = &self.inner;
        if inner.demo || !self.connected() {
            return false;
        }
        let (adb, serial) = {
            let sh = lock(&inner.shared);
            (sh.adb.clone(), sh.serial.clone())
        };
        let (Some(adb), Some(serial)) = (adb, serial) else { return false };
        if inner.shot_busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        let worker = Arc::clone(&self.inner);
        let spawned = std::thread::Builder::new()
            .name("screenshot".into())
            .spawn(move || worker.screenshot(&adb, &serial));
        if spawned.is_err() {
            inner.shot_busy.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }
}

impl Drop for DeviceLink {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `round(ms * 1000)` (Python rounds half to even).
fn base_ms_to_us(ms: f64) -> i64 {
    (ms * 1000.0).round_ties_even() as i64
}

impl Inner {
    // ---- sending -------------------------------------------------------------------

    fn push(&self, data: &[u8]) {
        lock(&self.out).extend_from_slice(data);
    }

    fn flush(&self) {
        if lock(&self.out).is_empty() {
            return;
        }
        // Take and send in one go: the UI thread and the mouse-input thread both flush, and one
        // must never overtake the other (the phone would see a finger move before it lands).
        let mut scratch = lock(&self.flush_lock);
        {
            let mut out = lock(&self.out);
            std::mem::swap(&mut *out, &mut *scratch);
        }
        if !scratch.is_empty() {
            self.send(&scratch);
            scratch.clear();
        }
    }

    fn send(&self, data: &[u8]) {
        let Some(sock) = lock(&self.sock).clone() else { return };
        let result = {
            let _send = lock(&self.send_lock);
            let mut w: &TcpStream = &sock;
            w.write_all(data)
        };
        if let Err(e) = result {
            log::warn!(target: LOG, "send failed: {e}");
            self.close_socket(&sock);
        }
    }

    /// Boost PhoneKey's adb processes that are not boosted yet (see `DeviceLink::set_adb_boost`).
    fn apply_boost(&self) {
        if self.demo {
            return;
        }
        let Some(adb) = lock(&self.shared).adb.clone() else { return }; // (applied once the link found adb)
        let mut boosted = lock(&self.boosted);
        let running = our_adb_processes(&adb.path);
        boosted.retain(|pid| running.contains(pid));
        for pid in running {
            if boosted.contains(&pid) || !self.adb_boost.load(Ordering::SeqCst) {
                continue;
            }
            match boost_process(pid, true) {
                Ok(()) => {
                    log::info!(target: LOG, "adb boost: adb process {pid} at high priority, no power throttling");
                    boosted.push(pid);
                }
                Err(e) => log::info!(target: LOG, "adb boost: {e}"),
            }
        }
    }

    /// Put the processes this link boosted back to normal.
    fn unboost(&self) {
        let pids = std::mem::take(&mut *lock(&self.boosted));
        for pid in pids {
            if boost_process(pid, false).is_ok() {
                log::info!(target: LOG, "adb boost off: adb process {pid} back at normal priority");
            }
        }
    }

    fn set(&self, state: State, status: impl Into<String>) {
        let status = status.into();
        let changed = {
            let mut sh = lock(&self.shared);
            let changed = state != sh.state || status != sh.status;
            sh.state = state;
            sh.status = status.clone();
            changed
        };
        if changed {
            log::info!(target: LOG, "[{}] {}", state.as_str(), status);
        }
    }

    // ---- the reconnect loop --------------------------------------------------------

    fn run(self: &Arc<Self>) {
        while !self.stop.is_set() {
            let session = std::panic::catch_unwind(AssertUnwindSafe(|| {
                if self.demo { self.session_demo() } else { self.session_adb() }
            }));
            match session {
                Ok(Ok(())) => {}
                Ok(Err(e)) => self.set(State::Error, e.0),
                Err(panic) => {
                    // keep the reconnect loop alive no matter what
                    let msg = panic_message(panic.as_ref());
                    log::error!(target: LOG, "link session crashed: {msg}");
                    self.set(State::Error, format!("Unexpected error: {msg}"));
                }
            }
            self.teardown();
            let wait = if lock(&self.shared).state == State::Error { 2.0 } else { 1.0 };
            self.stop.wait(wait);
        }
    }

    fn session_demo(self: &Arc<Self>) -> Result<(), LinkError> {
        self.set(State::Connecting, "Starting demo device...");
        let mock = MockDevice::new().map_err(LinkError)?;
        let port = mock.port();
        *lock(&self.mock) = Some(mock);
        let (sock, hello) = self.open(port, None, 8.0)?;
        self.serve(sock, hello);
        Ok(())
    }

    fn session_adb(self: &Arc<Self>) -> Result<(), LinkError> {
        let existing = lock(&self.shared).adb.clone();
        let adb = match existing {
            Some(adb) => adb,
            None => {
                let Some(path) = find_adb() else {
                    self.set(State::NoAdb, "adb not found. Run setup.bat to download Android platform-tools.");
                    return Ok(());
                };
                let adb = Adb::new(path);
                lock(&self.shared).adb = Some(adb.clone());
                adb
            }
        };
        if !self.adb_started.load(Ordering::SeqCst) {
            self.set(State::Waiting, "Starting adb...");
            adb.start_server_burst(self.burst_mode.load(Ordering::SeqCst))?;
            self.adb_started.store(true, Ordering::SeqCst);
        }
        if self.adb_boost.load(Ordering::SeqCst) {
            self.apply_boost(); // (a restarted adb server is a new process)
        }

        let mut devices = adb.devices()?;
        if let Some(wanted) = self.preferred_serial.as_deref().filter(|s| !s.is_empty()) {
            devices.retain(|d| d.serial == wanted);
        }
        let Some(dev) = devices.iter().find(|d| d.state == "device").cloned() else {
            if devices.iter().any(|d| d.state == "unauthorized") {
                self.set(
                    State::Unauthorized,
                    "Phone found but not authorized: unlock it and tap 'Allow USB debugging'.",
                );
            } else if let Some(first) = devices.first() {
                self.set(State::Waiting, format!("Phone is '{}'. Replug the cable.", first.state));
            } else {
                let due = lock(&self.shared).other_adb_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(8));
                if due {
                    lock(&self.shared).other_adb_checked = Some(Instant::now());
                    let others = other_adb_processes(Some(&adb.path));
                    lock(&self.shared).other_adb = others;
                }
                let first_other = lock(&self.shared).other_adb.first().map(|(_, path)| path.clone());
                match first_other {
                    Some(path) => self.set(
                        State::Waiting,
                        format!(
                            "Another adb is running ({path}). Two adb versions fight over the phone: stop it (sidebar button)."
                        ),
                    ),
                    None => self.set(State::Waiting, "Waiting for phone... Plug in USB and enable USB debugging."),
                }
            }
            return Ok(());
        };
        {
            let mut sh = lock(&self.shared);
            sh.other_adb.clear();
            sh.serial = Some(dev.serial.clone());
        }

        let jar = paths::server_jar().map_err(LinkError)?;
        let label = if dev.model.is_empty() { &dev.serial } else { &dev.model };
        self.set(State::Connecting, format!("Connecting to {label}..."));
        adb.push(&dev.serial, &jar, REMOTE_JAR)?;

        let name = random_name();
        let port = adb.forward(&dev.serial, "tcp:0", &format!("localabstract:{name}"))?;
        *lock(&self.forward) = Some(format!("tcp:{port}"));
        // `trap '' HUP`: when the cable is pulled the shell session hangs up; a server that ignores the hangup lives on
        // until its socket closes and then lifts its fingers (Server.java, finally) instead of dying with them pressed.
        // (The ignore is inherited by app_process; the server still ends with its socket, and on BYE.)
        let proc = Arc::new(adb.shell_popen(
            &dev.serial,
            &format!("trap '' HUP; CLASSPATH={REMOTE_JAR} app_process / {SERVER_CLASS} {name}"),
        )?);
        *lock(&self.proc) = Some(Arc::clone(&proc));
        if let Some(output) = proc.take_output() {
            let inner = Arc::clone(self);
            let _ = std::thread::Builder::new()
                .name("server-output".into())
                .spawn(move || inner.pump_server_output(output));
        }

        let (sock, hello) = self.open(port, Some(&proc), 8.0)?;
        self.serve(sock, hello);
        let still = lock(&self.proc).clone();
        if still.is_some_and(|proc| proc.poll().is_some()) {
            let tail = self.server_tail(3);
            if !tail.is_empty() {
                self.set(State::Error, format!("Server stopped: {tail}"));
            }
        }
        Ok(())
    }

    /// The last `n` lines the server printed, joined with " | ".
    fn server_tail(&self, n: usize) -> String {
        let sh = lock(&self.shared);
        let skip = sh.server_log.len().saturating_sub(n);
        sh.server_log.iter().skip(skip).cloned().collect::<Vec<_>>().join(" | ")
    }

    /// Read the lines the phone server prints (stdout and stderr of `adb shell`) into the server log.
    fn pump_server_output<R: Read>(&self, output: R) {
        let mut lines = BufReader::new(output);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            match lines.read_until(b'\n', &mut raw) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let text = String::from_utf8_lossy(&raw);
            let line = text.trim_end();
            if line.is_empty() {
                continue;
            }
            {
                let mut sh = lock(&self.shared);
                if sh.server_log.len() >= SERVER_LOG_LINES {
                    sh.server_log.pop_front();
                }
                sh.server_log.push_back(line.to_string());
            }
            log::info!(target: LOG, "device: {line}");
        }
    }

    /// Connect and read HELLO. adb accepts the TCP connection even before the server
    /// listens (then closes it), so retry until a real HELLO arrives.
    fn open(&self, port: u16, proc: Option<&Arc<ShellProc>>, timeout: f64) -> Result<(TcpStream, DisplayInfo), LinkError> {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout);
        let mut last: Option<String> = None;
        while Instant::now() < deadline && !self.stop.is_set() {
            if let Some(code) = proc.and_then(|proc| proc.poll()) {
                let tail = self.server_tail(3);
                let tail = if tail.is_empty() { format!("exit code {code}") } else { tail };
                return Err(LinkError(format!("Phone server exited: {tail}")));
            }
            match read_hello(port) {
                Ok(connection) => return Ok(connection),
                Err(HelloError::Fatal(e)) => return Err(e),
                Err(HelloError::Retry(why)) => {
                    last = Some(why);
                    self.stop.wait(0.15);
                }
            }
        }
        Err(LinkError(format!("Could not reach the phone server ({})", last.as_deref().unwrap_or("None"))))
    }

    fn serve(self: &Arc<Self>, sock: TcpStream, hello: DisplayInfo) {
        let sock = Arc::new(sock);
        lock(&self.out).clear();
        *lock(&self.sock) = Some(Arc::clone(&sock));
        {
            let mut sh = lock(&self.shared);
            sh.cursor_failed = false;
            sh.foreground = None; // the phone sends it right after HELLO
            sh.display = Some(hello);
            sh.frames = None; // frames() / phone_stats() report this connection only
            sh.phone_stats = None;
        }
        // (state and display are in place before `connected` flips and the events are queued)
        self.set(State::Connected, "Connected");
        self.connected.store(true, Ordering::SeqCst);
        let (width, height, rotation) = hello;
        self.events.put(LinkEvent::Connected);
        self.events.put(LinkEvent::Display { width, height, rotation });

        let (done_tx, reader_done) = mpsc::channel::<()>();
        let reader = {
            let inner = Arc::clone(self);
            let sock = Arc::clone(&sock);
            std::thread::Builder::new().name("link-reader".into()).spawn(move || {
                inner.reader(&sock);
                drop(done_tx);
            })
        };
        if let Err(e) = reader {
            log::error!(target: LOG, "cannot start the link reader: {e}");
            return;
        }
        let mut next_ping: Option<Instant> = None;
        let mut reader_alive = true;
        while !self.stop.is_set() && reader_alive && self.is_current_socket(&sock) {
            let now = Instant::now();
            if next_ping.is_none_or(|t| now >= t) {
                self.send(&p::ping(clock::now_ns()));
                next_ping = Some(now + Duration::from_secs(1));
            }
            if lock(&self.proc).as_ref().is_some_and(|proc| proc.poll().is_some()) {
                break;
            }
            reader_alive = matches!(reader_done.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout));
        }
    }

    fn is_current_socket(&self, sock: &Arc<TcpStream>) -> bool {
        lock(&self.sock).as_ref().is_some_and(|s| Arc::ptr_eq(s, sock))
    }

    fn reader(&self, sock: &Arc<TcpStream>) {
        let mut f = BufReader::new(&**sock);
        loop {
            match p::read_device_message(&mut f) {
                Ok(None) => break,
                Ok(Some(msg)) => self.on_device_message(msg),
                Err(e) => {
                    log::info!(target: LOG, "reader stopped: {e}");
                    break;
                }
            }
        }
        self.close_socket(sock);
    }

    fn on_device_message(&self, msg: DeviceMessage) {
        match msg {
            DeviceMessage::Pong(payload) => {
                lock(&self.shared).latency_ms = Some((clock::now_ns() - payload) as f64 / 1e6);
            }
            DeviceMessage::Stats { buffer_us, max_buffer_us, late_events, events } => {
                let log_line = {
                    let mut sh = lock(&self.shared);
                    let (buf, mx) = (f64::from(buffer_us) / 1000.0, f64::from(max_buffer_us) / 1000.0);
                    sh.buffer_ms = Some(buf);
                    sh.buffer_max_ms = Some(mx);
                    sh.late_events = late_events;
                    sh.touch_events = events;
                    if sh.stats_logged.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
                        sh.stats_logged = Some(Instant::now());
                        let latency = sh.latency_ms.filter(|l| *l != 0.0).unwrap_or(-1.0);
                        Some(format!(
                            "link: round trip {latency:.1} ms, phone buffer {buf:.1} ms (max {mx:.1}), late {late_events} of {events} touches"
                        ))
                    } else {
                        None
                    }
                };
                if let Some(line) = log_line {
                    log::info!(target: LOG, "{line}");
                }
            }
            DeviceMessage::Display { width, height, rotation } => {
                lock(&self.shared).display = Some((width, height, rotation));
                self.events.put(LinkEvent::Display { width, height, rotation });
            }
            DeviceMessage::Info(text) => {
                lock(&self.shared).device_info = text.clone();
                self.events.put(LinkEvent::Info(text));
            }
            DeviceMessage::Error(text) => {
                log::warn!(target: LOG, "device error: {text}");
                self.events.put(LinkEvent::Error(text));
            }
            DeviceMessage::Cursor(state) => {
                if state == p::CURSOR_FAILED {
                    lock(&self.shared).cursor_failed = true;
                }
                self.events.put(LinkEvent::Cursor(state));
            }
            DeviceMessage::Foreground(package) => {
                lock(&self.shared).foreground = if package.is_empty() { None } else { Some(package.clone()) };
                self.events.put(LinkEvent::Foreground(package));
            }
            DeviceMessage::Frames(stats) => {
                // (a message the reader decoded while the link was tearing down must not outlive the connection)
                if self.connected.load(Ordering::SeqCst) {
                    lock(&self.shared).frames = Some((stats, Instant::now()));
                }
            }
            DeviceMessage::Phone(stats) => {
                if self.connected.load(Ordering::SeqCst) {
                    lock(&self.shared).phone_stats = Some((stats, Instant::now()));
                }
            }
            DeviceMessage::Hello { .. } => {} // only valid at the start (read by open())
        }
    }

    fn close_socket(&self, sock: &Arc<TcpStream>) {
        {
            let mut slot = lock(&self.sock);
            if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, sock)) {
                *slot = None;
            }
        }
        let _ = sock.shutdown(Shutdown::Both);
    }

    fn teardown(&self) {
        let _teardown = lock(&self.teardown_lock);
        let sock = lock(&self.sock).clone();
        if let Some(sock) = sock {
            {
                let _send = lock(&self.send_lock);
                let mut data = Vec::with_capacity(2);
                data.extend_from_slice(&p::reset());
                data.extend_from_slice(&p::bye());
                let mut w: &TcpStream = &sock;
                let _ = w.write_all(&data);
            }
            self.close_socket(&sock);
        }
        let proc = lock(&self.proc).take();
        if let Some(proc) = proc
            && proc.poll().is_none()
        {
            proc.terminate();
            if proc.wait_timeout(2.0).is_none() {
                proc.kill();
            }
        }
        let forward = lock(&self.forward).take();
        if let Some(forward) = forward {
            let (adb, serial) = {
                let sh = lock(&self.shared);
                (sh.adb.clone(), sh.serial.clone())
            };
            if let (Some(adb), Some(serial)) = (adb, serial.filter(|s| !s.is_empty())) {
                adb.forward_remove(&serial, &forward);
            }
        }
        let mock = lock(&self.mock).take();
        if let Some(mock) = mock {
            mock.stop();
        }
        if self.connected.swap(false, Ordering::SeqCst) {
            {
                let mut sh = lock(&self.shared);
                sh.display = None;
                sh.foreground = None;
                sh.latency_ms = None;
                sh.frames = None;
                sh.phone_stats = None;
            }
            self.events.put(LinkEvent::Disconnected);
            if lock(&self.shared).state == State::Connected {
                self.set(State::Waiting, "Disconnected. Reconnecting...");
            }
        }
    }

    fn screenshot(&self, adb: &Adb, serial: &str) {
        match adb.screencap(serial) {
            Ok(png) => self.events.put(LinkEvent::Screenshot(png)),
            Err(e) => self.events.put(LinkEvent::Toast(format!("Screenshot failed: {e}"))),
        }
        self.shot_busy.store(false, Ordering::SeqCst);
    }
}

/// Why `read_hello` did not produce a connection.
enum HelloError {
    /// The connection or the HELLO failed (adb accepts before the server listens): try again.
    Retry(String),
    /// A server that answers wrongly will not get better by retrying.
    Fatal(LinkError),
}

/// One try of `open()`: connect to the forwarded port and read the HELLO.
fn read_hello(port: u16) -> Result<(TcpStream, DisplayInfo), HelloError> {
    let retry = |e: std::io::Error| HelloError::Retry(e.to_string());
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let sock = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(retry)?;
    sock.set_nodelay(true).map_err(retry)?;
    sock.set_read_timeout(Some(Duration::from_secs(2))).map_err(retry)?;
    let data = {
        let mut r: &TcpStream = &sock;
        match p::read_exact(&mut r, 1 + p::HELLO_SIZE) {
            Ok(data) => data,
            Err(p::ReadError::Closed) => return Err(HelloError::Retry("closed".to_string())),
            Err(e) => return Err(HelloError::Retry(e.to_string())),
        }
    };
    if data[0] != p::S_HELLO {
        return Err(HelloError::Fatal(LinkError("bad hello".to_string())));
    }
    if &data[1..5] != p::MAGIC {
        return Err(HelloError::Fatal(LinkError("bad magic".to_string())));
    }
    let version = data[5];
    if version != p::VERSION {
        return Err(HelloError::Fatal(LinkError(format!(
            "server protocol v{version}, client v{}: rebuild the server",
            p::VERSION
        ))));
    }
    let width = i32::from_be_bytes([data[6], data[7], data[8], data[9]]);
    let height = i32::from_be_bytes([data[10], data[11], data[12], data[13]]);
    let rotation = data[14];
    // the hello is read with a timeout, then the socket blocks (a quiet phone is not an error)
    sock.set_read_timeout(None).map_err(retry)?;
    sock.set_write_timeout(Some(SEND_TIMEOUT)).map_err(retry)?;
    Ok((sock, (width, height, rotation)))
}

/// A name for the phone's abstract socket: `phonekey_` and 8 hex digits (Python: `os.urandom(4).hex()`).
fn random_name() -> String {
    use std::hash::{BuildHasher, RandomState};
    let v = RandomState::new().hash_one(clock::now_ns()) as u32;
    format!("phonekey_{v:08x}")
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    }
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
