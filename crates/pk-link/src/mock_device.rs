//! In-process fake phone that speaks the device side of the protocol (port of `phonekey/mock_device.py`).
//!
//! Used by `--demo` (try the app without a phone) and by the tests.

use std::collections::BTreeMap;
use std::io::{BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use pk_base::protocol::{self as p, ClientMessage, FrameStats, PhoneStats};

/// The app "in front" on the demo phone (no profile is made for it).
pub const DEMO_APP: &str = "com.phonekey.demo";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the fake phone has received and holds. Python keeps these as attributes of `MockDevice`.
#[derive(Debug, Clone, Default)]
pub struct MockState {
    /// Package of the app "in front"; `set_foreground()` changes it like a phone does.
    pub foreground: String,
    /// (action, pointer, x, y) in 16.16 fractions.
    pub touches: Vec<(u8, u8, i32, i32)>,
    /// (action, keycode, meta).
    pub keys: Vec<(u8, i32, i32)>,
    pub resets: u32,
    pub pacer_base_us: Option<i32>,
    /// (mode, backdate_us, min_gap_us).
    pub timing: Option<(u8, i32, i32)>,
    /// (visible, x16, y16).
    pub cursor: Option<(u8, u16, u16)>,
    /// (visible, diameter, argb).
    pub crosshair: Option<(u8, u8, i32)>,
    /// v32: the last C_STYLE: [shape, thickness, gap, outline, cursor shape, cursor size %]
    pub style: Option<[u8; 6]>,
    /// pointer -> (x, y): the fingers that are down.
    pub fingers: BTreeMap<u8, (i32, i32)>,
    /// key -> value of the v8 server's delivery options (TUNE_*), the last one sent for each key.
    pub tune: BTreeMap<u8, i32>,
    /// The last C_HUD (v28): (visible, corner, scale %, text), and how many came.
    pub hud: Option<(u8, u8, u8, String)>,
    pub hud_messages: u32,
    /// What this connection asked for (v28 TUNE_FRAMES / TUNE_PHONE_STATS in ms, TUNE_AUTO_BUFFER in us; 0 = off).
    /// A real phone server starts afresh for each connection, so these do too.
    pub frames_ms: i32,
    pub phone_ms: i32,
    pub auto_buffer_us: i32,
    /// S_FRAMES / S_PHONE messages sent so far.
    pub frames_sent: u32,
    pub phone_sent: u32,
}

struct Inner {
    width: i32,
    height: i32,
    rotation: u8,
    port: u16,
    state: Mutex<MockState>,
    stop: AtomicBool,
    conn: Mutex<Option<Arc<TcpStream>>>,
    /// The serving thread and `set_foreground()` both write to the socket.
    send_lock: Mutex<()>,
}

/// The fake phone: a listener on a free local port and the thread that serves one connection at a time.
/// Cheap to clone (all clones are the same device).
#[derive(Clone)]
pub struct MockDevice {
    inner: Arc<Inner>,
}

impl MockDevice {
    /// A device with Python's defaults: 2400 x 1080, rotation 1.
    pub fn new() -> Result<MockDevice, String> {
        MockDevice::with_display(2400, 1080, 1)
    }

    pub fn with_display(width: i32, height: i32, rotation: u8) -> Result<MockDevice, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("mock device: cannot listen: {e}"))?;
        let port = listener.local_addr().map_err(|e| format!("mock device: {e}"))?.port();
        let inner = Arc::new(Inner {
            width,
            height,
            rotation,
            port,
            state: Mutex::new(MockState { foreground: DEMO_APP.to_string(), ..MockState::default() }),
            stop: AtomicBool::new(false),
            conn: Mutex::new(None),
            send_lock: Mutex::new(()),
        });
        let thread_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("mock-device".into())
            .spawn(move || thread_inner.run(listener))
            .map_err(|e| format!("mock device: cannot start its thread: {e}"))?;
        Ok(MockDevice { inner })
    }

    /// The local TCP port the device listens on.
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn width(&self) -> i32 {
        self.inner.width
    }

    pub fn height(&self) -> i32 {
        self.inner.height
    }

    pub fn rotation(&self) -> u8 {
        self.inner.rotation
    }

    /// Stop serving: the connection and the listener are closed.
    pub fn stop(&self) {
        let already_stopped = self.inner.stop.swap(true, Ordering::SeqCst);
        if let Some(conn) = lock(&self.inner.conn).take() {
            let _ = conn.shutdown(Shutdown::Both);
        }
        if !already_stopped {
            // The thread waits in a blocking accept(): a connection of our own wakes it, it sees `stop` and
            // ends (dropping the listener).
            let addr = SocketAddr::from(([127, 0, 0, 1], self.inner.port));
            let _ = TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500));
        }
    }

    /// Another app comes to the front, as it does on a real phone (used by tests).
    pub fn set_foreground(&self, package: &str) {
        lock(&self.inner.state).foreground = package.to_string();
        let conn = lock(&self.inner.conn).clone();
        if let Some(conn) = conn {
            let _ = self.inner.send(&conn, &p::foreground(package));
        }
    }

    // ---- what the device has seen (Python: the attributes) ---------------------------------------

    /// A copy of everything the device holds at this moment.
    pub fn snapshot(&self) -> MockState {
        lock(&self.inner.state).clone()
    }

    pub fn foreground(&self) -> String {
        lock(&self.inner.state).foreground.clone()
    }

    /// (action, pointer, x, y) in 16.16 fractions, in the order they came.
    pub fn touches(&self) -> Vec<(u8, u8, i32, i32)> {
        lock(&self.inner.state).touches.clone()
    }

    /// (action, keycode, meta), in the order they came.
    pub fn keys(&self) -> Vec<(u8, i32, i32)> {
        lock(&self.inner.state).keys.clone()
    }

    pub fn resets(&self) -> u32 {
        lock(&self.inner.state).resets
    }

    pub fn pacer_base_us(&self) -> Option<i32> {
        lock(&self.inner.state).pacer_base_us
    }

    /// (mode, backdate_us, min_gap_us).
    pub fn timing(&self) -> Option<(u8, i32, i32)> {
        lock(&self.inner.state).timing
    }

    /// (visible, x16, y16).
    pub fn cursor(&self) -> Option<(u8, u16, u16)> {
        lock(&self.inner.state).cursor
    }

    /// (visible, diameter, argb).
    pub fn crosshair(&self) -> Option<(u8, u8, i32)> {
        lock(&self.inner.state).crosshair
    }

    /// v32: the last C_STYLE as [shape, thickness, gap, outline, cursor shape, cursor size %].
    pub fn style(&self) -> Option<[u8; 6]> {
        lock(&self.inner.state).style
    }

    /// pointer -> (x, y) of the fingers that are down.
    pub fn fingers(&self) -> BTreeMap<u8, (i32, i32)> {
        lock(&self.inner.state).fingers.clone()
    }

    /// The last C_HUD: (visible, corner, scale %, text).
    pub fn hud(&self) -> Option<(u8, u8, u8, String)> {
        lock(&self.inner.state).hud.clone()
    }
}

/// The ticker sends S_FRAMES / S_PHONE no faster than this, whatever the client asks for.
const MIN_PERIOD_MS: i32 = 50;
/// How often the ticker looks at the periods the client asked for.
const TICK: Duration = Duration::from_millis(20);

/// A small xorshift generator: the demo numbers wobble a little, like measured ones (no crate needed).
pub struct Wobble(u64);

impl Wobble {
    pub fn new() -> Wobble {
        Wobble(pk_base::clock::now_ns() as u64 | 1)
    }

    /// A number in -0.5..0.5.
    pub fn next(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    }
}

impl Default for Wobble {
    fn default() -> Wobble {
        Wobble::new()
    }
}

/// Plausible frame statistics for the demo, shaped like the test game on the tester's phone (2026-11): ~60.5 fps,
/// frames alternating ~20 / 13 ms (p95 ~20 ms), compositor queue ~19 ms at 120 Hz.
pub fn demo_frames(w: &mut Wobble, package: &str) -> FrameStats {
    let fps = 60.4 + 1.2 * w.next();
    FrameStats {
        fps,
        frame_p50_ms: 1000.0 / fps,
        frame_p95_ms: 20.1 + w.next(),
        jank_pct: 2.0 + 2.0 * w.next(),
        queue_ms: 19.0 + 1.6 * w.next(),
        gpu_ms: 3.0 + w.next(),
        refresh_hz: 120.0,
        frames: (fps * 2.0).round() as i32,
        layer: format!("SurfaceView[{package}/com.unity3d.player.UnityPlayerActivity]#0(BLAST)"),
    }
}

/// Plausible phone health for the demo: no throttling, a battery at ~37.5 C and 80 %, the CPU a little warmer.
pub fn demo_phone(w: &mut Wobble) -> PhoneStats {
    PhoneStats {
        thermal: Some(0),
        battery_temp_c: Some(37.5 + 0.4 * w.next()),
        battery_pct: Some(80),
        cpu_temp_c: Some(44.0 + 2.0 * w.next()),
    }
}

/// The touch buffer as the demo STATS report it: the fixed 2 ms, or (auto buffer on) what an adaptive buffer
/// settles at on a quiet USB link, never above its bound.
fn demo_buffer(auto_buffer_us: i32) -> (i32, i32) {
    if auto_buffer_us > 0 { (auto_buffer_us.min(900), auto_buffer_us.min(1400)) } else { (2000, 2000) }
}

impl Inner {
    fn send(&self, conn: &TcpStream, data: &[u8]) -> std::io::Result<()> {
        let _guard = lock(&self.send_lock);
        let mut w = conn;
        w.write_all(data)
    }

    fn run(self: Arc<Self>, listener: TcpListener) {
        while !self.stop.load(Ordering::SeqCst) {
            let conn = match listener.accept() {
                Ok((conn, _)) => conn,
                Err(_) => return,
            };
            if self.stop.load(Ordering::SeqCst) {
                return; // (the wake-up connection of stop())
            }
            let conn = Arc::new(conn);
            *lock(&self.conn) = Some(Arc::clone(&conn));
            let _ = conn.set_nodelay(true);
            let foreground = {
                let mut st = lock(&self.state);
                (st.frames_ms, st.phone_ms, st.auto_buffer_us) = (0, 0, 0); // a new server process, as on a phone
                st.foreground.clone()
            };
            let live = Arc::new(AtomicBool::new(true));
            let served = (|| -> std::io::Result<()> {
                self.send(&conn, &p::hello(self.width, self.height, self.rotation))?;
                self.send(&conn, &p::text(p::S_INFO, "PhoneKey demo device (no phone connected)"))?;
                self.send(&conn, &p::foreground(&foreground))?; // like the phone server, right after HELLO
                // S_FRAMES / S_PHONE come from a thread of their own (this one waits for the client's messages)
                let (inner, tick_conn, tick_live) = (Arc::clone(&self), Arc::clone(&conn), Arc::clone(&live));
                std::thread::Builder::new()
                    .name("mock-ticker".into())
                    .spawn(move || inner.ticker(&tick_conn, &tick_live))?;
                self.serve(&conn)
            })();
            let _ = served; // (OSError, EOFError, ValueError: the connection is over)
            live.store(false, Ordering::SeqCst);
            lock(&self.state).fingers.clear();
            let _ = conn.shutdown(Shutdown::Both);
            let mut slot = lock(&self.conn);
            if slot.as_ref().is_some_and(|c| Arc::ptr_eq(c, &conn)) {
                *slot = None;
            }
        }
    }

    fn serve(&self, conn: &Arc<TcpStream>) -> std::io::Result<()> {
        let mut f = BufReader::new(&**conn);
        while !self.stop.load(Ordering::SeqCst) {
            let msg = match p::read_client_message(&mut f) {
                Ok(Some(msg)) => msg,
                Ok(None) => return Ok(()),
                Err(e) => return Err(std::io::Error::other(e.to_string())),
            };
            match msg {
                ClientMessage::Touch { action, pointer, x, y } => {
                    let mut st = lock(&self.state);
                    st.touches.push((action, pointer, x, y));
                    if action == p::UP {
                        st.fingers.remove(&pointer);
                    } else {
                        st.fingers.insert(pointer, (x, y));
                    }
                }
                ClientMessage::Key { action, keycode, meta } => lock(&self.state).keys.push((action, keycode, meta)),
                ClientMessage::Reset => {
                    let mut st = lock(&self.state);
                    st.resets += 1;
                    st.fingers.clear();
                }
                ClientMessage::Ping(payload) => {
                    let (buffer_us, max_us) = demo_buffer(lock(&self.state).auto_buffer_us);
                    let mut reply = Vec::with_capacity(p::PONG_SIZE + 1 + p::STATS_SIZE + 1);
                    reply.extend_from_slice(&p::pong(payload));
                    reply.extend_from_slice(&p::stats(buffer_us, max_us, 0, 0));
                    self.send(conn, &reply)?;
                }
                ClientMessage::Crosshair { visible, diameter, argb } => {
                    lock(&self.state).crosshair = Some((visible, diameter, argb));
                }
                ClientMessage::Style { shape, thickness, gap, outline, cursor_shape, cursor_scale_pct, cursor_argb } => {
                    lock(&self.state).style = Some([shape, thickness, gap, outline, cursor_shape, cursor_scale_pct]);
                    let _ = cursor_argb;
                }
                ClientMessage::Pacer(base_us) => lock(&self.state).pacer_base_us = Some(base_us),
                ClientMessage::Timing { mode, backdate_us, min_gap_us } => {
                    lock(&self.state).timing = Some((mode, backdate_us, min_gap_us));
                }
                ClientMessage::Tune { key, value } => {
                    let mut st = lock(&self.state);
                    st.tune.insert(key, value);
                    match key {
                        p::TUNE_FRAMES => st.frames_ms = value.max(0),
                        p::TUNE_PHONE_STATS => st.phone_ms = value.max(0),
                        p::TUNE_AUTO_BUFFER => st.auto_buffer_us = value.max(0),
                        _ => {}
                    }
                }
                ClientMessage::Hud { visible, corner, scale_pct, text } => {
                    let mut st = lock(&self.state);
                    st.hud = Some((visible, corner, scale_pct, text));
                    st.hud_messages += 1;
                }
                // v30: the demo phone has no screen to draw the controls overlay on
                ClientMessage::Keymap { .. } => {}
                ClientMessage::Cursor { visible, x, y } => {
                    let shown_first_time = {
                        let st = lock(&self.state);
                        visible != 0 && st.cursor.is_none_or(|c| c.0 == 0)
                    };
                    if shown_first_time {
                        self.send(conn, &p::cursor_state(p::CURSOR_SHOWN))?;
                    }
                    lock(&self.state).cursor = Some((visible, x, y));
                }
                ClientMessage::Bye => return Ok(()),
            }
        }
        Ok(())
    }

    /// While the connection lives: S_FRAMES every `frames_ms` and S_PHONE every `phone_ms` (the first one at once),
    /// like the v28 phone server after TUNE_FRAMES / TUNE_PHONE_STATS.
    fn ticker(&self, conn: &TcpStream, live: &AtomicBool) {
        let mut wobble = Wobble::new();
        let (mut next_frames, mut next_phone): (Option<Instant>, Option<Instant>) = (None, None);
        while live.load(Ordering::SeqCst) && !self.stop.load(Ordering::SeqCst) {
            let (frames_ms, phone_ms, package) = {
                let st = lock(&self.state);
                (st.frames_ms, st.phone_ms, st.foreground.clone())
            };
            let now = Instant::now();
            let period = |ms: i32| Duration::from_millis(ms.max(MIN_PERIOD_MS) as u64);
            let mut sent = Ok(());
            if frames_ms <= 0 {
                next_frames = None;
            } else if next_frames.is_none_or(|t| now >= t) {
                next_frames = Some(now + period(frames_ms));
                sent = self.send(conn, &p::frame_stats(&demo_frames(&mut wobble, &package)));
                lock(&self.state).frames_sent += 1;
            }
            if phone_ms <= 0 {
                next_phone = None;
            } else if sent.is_ok() && next_phone.is_none_or(|t| now >= t) {
                next_phone = Some(now + period(phone_ms));
                sent = self.send(conn, &p::phone_stats(&demo_phone(&mut wobble)));
                lock(&self.state).phone_sent += 1;
            }
            if sent.is_err() {
                return; // the connection is gone
            }
            std::thread::sleep(TICK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_base::protocol::DeviceMessage;
    use std::io::Read;
    use std::time::{Duration, Instant};

    fn wait_for(mut cond: impl FnMut() -> bool, timeout: f64) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(timeout);
        while Instant::now() < end {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn connect(mock: &MockDevice) -> BufReader<TcpStream> {
        let s = TcpStream::connect(("127.0.0.1", mock.port())).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        BufReader::new(s)
    }

    #[test]
    fn says_hello_info_and_foreground_first() {
        let mock = MockDevice::with_display(1920, 1080, 3).unwrap();
        let mut r = connect(&mock);
        assert_eq!(
            p::read_device_message(&mut r).unwrap(),
            Some(DeviceMessage::Hello { magic: *p::MAGIC, version: p::VERSION, width: 1920, height: 1080, rotation: 3 })
        );
        assert_eq!(
            p::read_device_message(&mut r).unwrap(),
            Some(DeviceMessage::Info("PhoneKey demo device (no phone connected)".into()))
        );
        assert_eq!(p::read_device_message(&mut r).unwrap(), Some(DeviceMessage::Foreground(DEMO_APP.into())));
        mock.stop();
    }

    #[test]
    fn records_what_the_client_sends_and_answers_pings() {
        let mock = MockDevice::new().unwrap();
        let mut r = connect(&mock);
        for _ in 0..3 {
            p::read_device_message(&mut r).unwrap(); // hello, info, foreground
        }
        let mut data = Vec::new();
        data.extend_from_slice(&p::touch(p::DOWN, 2, 0.25, 0.5, Some(1)));
        data.extend_from_slice(&p::touch(p::MOVE, 2, 0.5, 0.5, Some(2)));
        data.extend_from_slice(&p::touch(p::DOWN, 3, 0.75, 0.5, Some(3)));
        data.extend_from_slice(&p::touch(p::UP, 2, 0.5, 0.5, Some(4)));
        data.extend_from_slice(&p::key(p::DOWN, 29, 1));
        data.extend_from_slice(&p::pacer(1500));
        data.extend_from_slice(&p::timing(p::TIMING_FRAME, 5000, 2000));
        data.extend_from_slice(&p::tune(p::TUNE_FLUSH, 1)); // v24 sends these on connect: the demo must not hang up
        data.extend_from_slice(&p::tune(p::TUNE_EVEN, 16530));
        data.extend_from_slice(&p::crosshair(true, 8, 0xFF07FF18));
        data.extend_from_slice(&p::cursor(true, 0.5, 0.25));
        data.extend_from_slice(&p::cursor(true, 0.75, 0.25));
        data.extend_from_slice(&p::ping(1234));
        r.get_mut().write_all(&data).unwrap();

        // the cursor is announced once, when it first shows; the ping gets pong + stats
        assert_eq!(p::read_device_message(&mut r).unwrap(), Some(DeviceMessage::Cursor(p::CURSOR_SHOWN)));
        assert_eq!(p::read_device_message(&mut r).unwrap(), Some(DeviceMessage::Pong(1234)));
        assert_eq!(
            p::read_device_message(&mut r).unwrap(),
            Some(DeviceMessage::Stats { buffer_us: 2000, max_buffer_us: 2000, late_events: 0, events: 0 })
        );
        assert_eq!(
            mock.touches(),
            vec![
                (p::DOWN, 2, 16384, 32768),
                (p::MOVE, 2, 32768, 32768),
                (p::DOWN, 3, 49152, 32768),
                (p::UP, 2, 32768, 32768)
            ]
        );
        assert_eq!(mock.fingers().into_iter().collect::<Vec<_>>(), vec![(3, (49152, 32768))]); // pointer 2 is up
        assert_eq!(mock.keys(), vec![(p::DOWN, 29, 1)]);
        assert_eq!(mock.pacer_base_us(), Some(1500));
        assert_eq!(mock.timing(), Some((p::TIMING_FRAME, 5000, 2000)));
        assert_eq!(mock.snapshot().tune.into_iter().collect::<Vec<_>>(), vec![(p::TUNE_FLUSH, 1), (p::TUNE_EVEN, 16530)]);
        assert_eq!(mock.crosshair(), Some((1, 8, 0xFF07FF18_u32 as i32)));
        assert_eq!(mock.cursor(), Some((1, 49151, 16384)));

        r.get_mut().write_all(&p::reset()).unwrap();
        assert!(wait_for(|| mock.resets() == 1, 3.0));
        assert!(mock.fingers().is_empty());
        mock.stop();
    }

    #[test]
    fn set_foreground_reaches_the_client() {
        let mock = MockDevice::new().unwrap();
        let mut r = connect(&mock);
        for _ in 0..3 {
            p::read_device_message(&mut r).unwrap();
        }
        mock.set_foreground("com.example.shooter");
        assert_eq!(mock.foreground(), "com.example.shooter");
        assert_eq!(
            p::read_device_message(&mut r).unwrap(),
            Some(DeviceMessage::Foreground("com.example.shooter".into()))
        );
        mock.stop();
    }

    #[test]
    fn bye_ends_the_connection_and_stop_closes_everything() {
        let mock = MockDevice::new().unwrap();
        let mut r = connect(&mock);
        for _ in 0..3 {
            p::read_device_message(&mut r).unwrap();
        }
        r.get_mut().write_all(&p::bye()).unwrap();
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap(); // the device closed its end
        assert!(rest.is_empty());

        // a second client is served after the first one left; stop() then closes the listener
        let mut r2 = connect(&mock);
        assert!(matches!(p::read_device_message(&mut r2).unwrap(), Some(DeviceMessage::Hello { .. })));
        mock.stop();
        let mut rest = Vec::new();
        let _ = r2.read_to_end(&mut rest); // closed by stop()
        let port = mock.port();
        assert!(wait_for(|| TcpStream::connect(("127.0.0.1", port)).is_err(), 3.0));
    }

    #[test]
    fn sends_frames_and_phone_stats_when_asked_accepts_the_hud_and_starts_afresh() {
        let mock = MockDevice::new().unwrap();
        let mut r = connect(&mock);
        for _ in 0..3 {
            p::read_device_message(&mut r).unwrap();
        }
        let mut data = Vec::new();
        data.extend_from_slice(&p::tune(p::TUNE_FRAMES, 100));
        data.extend_from_slice(&p::tune(p::TUNE_PHONE_STATS, 100));
        data.extend(p::hud(true, p::HUD_TOP_RIGHT, 120, "USB 1.3 ms"));
        data.extend_from_slice(&p::tune(p::TUNE_AUTO_BUFFER, 3000));
        data.extend_from_slice(&p::ping(9));
        r.get_mut().write_all(&data).unwrap();
        let (mut frames, mut phone, mut stats) = (0, 0, None);
        let end = Instant::now() + Duration::from_secs(4);
        while (frames < 3 || phone < 2 || stats.is_none()) && Instant::now() < end {
            match p::read_device_message(&mut r).unwrap() {
                Some(DeviceMessage::Frames(f)) => {
                    assert!(f.fps > 55.0 && f.refresh_hz == 120.0 && f.layer.contains(DEMO_APP), "{f:?}");
                    frames += 1;
                }
                Some(DeviceMessage::Phone(ph)) => {
                    assert_eq!((ph.thermal, ph.battery_pct), (Some(0), Some(80)));
                    phone += 1;
                }
                Some(DeviceMessage::Stats { buffer_us, max_buffer_us, .. }) => stats = Some((buffer_us, max_buffer_us)),
                Some(DeviceMessage::Pong(9)) => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(frames >= 3 && phone >= 2, "frames {frames}, phone {phone}");
        assert_eq!(stats, Some((900, 1400)), "an adaptive buffer under its 3 ms bound");
        assert_eq!(mock.hud(), Some((1, p::HUD_TOP_RIGHT, 120, "USB 1.3 ms".into())));
        assert_eq!(mock.snapshot().hud_messages, 1);

        // 0 turns them off
        r.get_mut().write_all(&[p::tune(p::TUNE_FRAMES, 0), p::tune(p::TUNE_PHONE_STATS, 0)].concat()).unwrap();
        assert!(wait_for(|| { let s = mock.snapshot(); s.frames_ms == 0 && s.phone_ms == 0 }, 3.0));
        std::thread::sleep(Duration::from_millis(60)); // (a message already on its way)
        let sent = { let s = mock.snapshot(); (s.frames_sent, s.phone_sent) };
        std::thread::sleep(Duration::from_millis(250));
        let s = mock.snapshot();
        assert_eq!((s.frames_sent, s.phone_sent), sent);

        // a new connection is a new server process: nothing is sent until it is asked for again
        r.get_mut().write_all(&p::tune(p::TUNE_FRAMES, 100)).unwrap();
        assert!(wait_for(|| mock.snapshot().frames_ms == 100, 3.0));
        drop(r);
        let mut r2 = connect(&mock);
        for _ in 0..3 {
            p::read_device_message(&mut r2).unwrap();
        }
        assert!(wait_for(|| mock.snapshot().frames_ms == 0, 3.0));
        r2.get_mut().write_all(&p::ping(1)).unwrap();
        assert_eq!(p::read_device_message(&mut r2).unwrap(), Some(DeviceMessage::Pong(1)));
        assert!(matches!(p::read_device_message(&mut r2).unwrap(), Some(DeviceMessage::Stats { buffer_us: 2000, .. })));
        mock.stop();
    }

    #[test]
    fn demo_numbers_are_plausible() {
        let mut w = Wobble::new();
        for _ in 0..200 {
            let f = demo_frames(&mut w, DEMO_APP);
            assert!((59.5..61.5).contains(&f.fps) && (16.0..17.0).contains(&f.frame_p50_ms), "{f:?}");
            assert!((19.5..20.7).contains(&f.frame_p95_ms) && (17.9..20.1).contains(&f.queue_ms), "{f:?}");
            assert!((0.9..3.1).contains(&f.jank_pct) && (2.4..3.6).contains(&f.gpu_ms), "{f:?}");
            let ph = demo_phone(&mut w);
            assert!(ph.battery_temp_c.is_some_and(|t| (37.2..37.8).contains(&t)), "{ph:?}");
            assert!(ph.cpu_temp_c.is_some_and(|t| (42.9..45.1).contains(&t)), "{ph:?}");
            let x = w.next();
            assert!((-0.5..0.5).contains(&x));
        }
        assert_eq!(demo_buffer(0), (2000, 2000));
        assert_eq!(demo_buffer(500), (500, 500));
        assert_eq!(demo_buffer(2000), (900, 1400));
    }
}
