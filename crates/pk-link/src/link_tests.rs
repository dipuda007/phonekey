//! Tests of the link beyond the ports of `tests/test_link.py` (those are in `tests/test_link.rs`): the
//! HELLO handshake against hand-made servers, the whole adb path against a fake `adb.cmd`, the reader
//! against a scripted phone, and the senders from several threads.

use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

use super::*;
use pk_base::protocol::ClientMessage;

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

// ---- small pieces -------------------------------------------------------------------------

#[test]
fn link_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<DeviceLink>();
    check::<Arc<DeviceLink>>();
    check::<LinkEvent>();
}

#[test]
fn state_names_are_pythons() {
    let names: Vec<&str> =
        [State::NoAdb, State::Waiting, State::Unauthorized, State::Connecting, State::Connected, State::Error]
            .iter()
            .map(|s| s.as_str())
            .collect();
    assert_eq!(names, ["no_adb", "waiting", "unauthorized", "connecting", "connected", "error"]);
    assert_eq!(State::Connected.to_string(), "connected");
}

#[test]
fn a_new_link_starts_out_waiting() {
    let link = DeviceLink::new(None, false);
    assert_eq!(link.state(), State::Waiting);
    assert_eq!(link.status(), "Starting...");
    assert!(!link.connected());
    assert!(!link.demo());
    assert_eq!(link.display(), None);
    assert_eq!(link.foreground(), None);
    assert_eq!(link.latency_ms(), None);
    assert_eq!(link.buffer_ms(), None);
    assert!(link.events().empty());
    assert!(link.server_log().is_empty());
    assert!(!link.request_screenshot()); // not connected
    link.stop(); // never started: still fine
}

#[test]
fn event_queue_is_first_in_first_out() {
    let q = EventQueue::default();
    assert!(q.empty());
    assert_eq!(q.get_nowait(), None);
    q.put(LinkEvent::Connected);
    q.put(LinkEvent::Info("a".into()));
    q.put(LinkEvent::Toast("b".into()));
    assert_eq!(q.len(), 3);
    assert_eq!(q.get_nowait(), Some(LinkEvent::Connected));
    assert_eq!(q.drain(), vec![LinkEvent::Info("a".into()), LinkEvent::Toast("b".into())]);
    assert!(q.empty());
}

#[test]
fn event_waits_and_wakes() {
    let e = Arc::new(Event::default());
    let t = Instant::now();
    assert!(!e.wait(0.05));
    assert!(t.elapsed() >= Duration::from_millis(45));
    let waiter = {
        let e = Arc::clone(&e);
        std::thread::spawn(move || {
            let t = Instant::now();
            (e.wait(10.0), t.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(50));
    e.set();
    let (flag, waited) = waiter.join().unwrap();
    assert!(flag);
    assert!(waited < Duration::from_secs(5));
    assert!(e.wait(0.0)); // set stays set
}

#[test]
fn milliseconds_become_microseconds_like_pythons_round() {
    assert_eq!(base_ms_to_us(2.0), 2000);
    assert_eq!(base_ms_to_us(0.5), 500);
    assert_eq!(base_ms_to_us(0.0005), 0); // 0.5 rounds to even
    assert_eq!(base_ms_to_us(0.0015), 2); // 1.5 rounds to even
    assert_eq!(base_ms_to_us(0.0025), 2); // 2.5 rounds to even
    assert_eq!(base_ms_to_us(-1.0), -1000);
}

#[test]
fn panic_messages_are_readable() {
    let a = std::panic::catch_unwind(|| panic!("plain")).unwrap_err();
    assert_eq!(panic_message(a.as_ref()), "plain");
    let b = std::panic::catch_unwind(|| panic!("with {}", 5)).unwrap_err();
    assert_eq!(panic_message(b.as_ref()), "with 5");
}

#[test]
fn random_names_look_right_and_differ() {
    let a = random_name();
    let b = random_name();
    assert!(a.starts_with("phonekey_") && a.len() == "phonekey_".len() + 8, "{a}");
    assert!(a["phonekey_".len()..].bytes().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}

#[test]
fn messages_are_buffered_until_flush_and_dropped_without_a_phone() {
    let link = DeviceLink::new(None, true);
    link.touch(p::DOWN, 0, 0.5, 0.5);
    link.key(p::DOWN, 4, 0);
    link.cursor(true, 0.1, 0.2);
    link.crosshair(true, 8, 0xFF07FF18);
    link.pacer(2.0);
    link.timing(p::TIMING_FRAME, 5.0, 2.0);
    link.reset();
    let expected = p::TOUCH_SIZE + p::KEY_SIZE + p::CURSOR_SIZE + p::CROSSHAIR_SIZE + p::PACER_SIZE + p::TIMING_SIZE + 1;
    assert_eq!(lock(&link.inner.out).len(), expected);
    link.flush(); // no socket: the data is taken and dropped, as in Python
    assert!(lock(&link.inner.out).is_empty());
    link.flush();
}

// ---- the HELLO handshake -------------------------------------------------------------------

/// A phone stand-in: accepts connections on a free port; the first `drop_first` are closed at once (adb
/// accepts before the server listens), the others get `script` and are read to the end into `received`.
struct FakePhone {
    port: u16,
    received: Arc<Mutex<Vec<u8>>>,
    stop: Arc<AtomicBool>,
}

impl FakePhone {
    fn start(script: Vec<u8>, drop_first: usize) -> FakePhone {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (rec, halt) = (Arc::clone(&received), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut n = 0usize;
            for conn in listener.incoming() {
                if halt.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut conn) = conn else { return };
                n += 1;
                if n <= drop_first {
                    continue; // dropped: closed
                }
                let (script, rec) = (script.clone(), Arc::clone(&rec));
                std::thread::spawn(move || {
                    let _ = conn.write_all(&script);
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = conn.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        lock(&rec).extend_from_slice(&buf[..n]);
                    }
                });
            }
        });
        FakePhone { port, received, stop }
    }

    fn received(&self) -> Vec<u8> {
        lock(&self.received).clone()
    }

    /// Everything the link sent, decoded.
    fn client_messages(&self) -> Vec<ClientMessage> {
        decode_client(&self.received())
    }
}

impl Drop for FakePhone {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn decode_client(bytes: &[u8]) -> Vec<ClientMessage> {
    let mut cur = Cursor::new(bytes.to_vec());
    let mut out = Vec::new();
    while let Ok(Some(msg)) = p::read_client_message(&mut cur) {
        out.push(msg);
    }
    out
}

fn open_err(link: &DeviceLink, port: u16) -> String {
    match link.inner.open(port, None, 2.0) {
        Ok(_) => panic!("open() should have failed"),
        Err(e) => e.0,
    }
}

#[test]
fn open_reads_the_hello_and_leaves_a_blocking_nodelay_socket() {
    let phone = FakePhone::start(p::hello(2400, 1080, 1).to_vec(), 0);
    let link = DeviceLink::new(None, false);
    let (sock, hello) = link.inner.open(phone.port, None, 2.0).unwrap();
    assert_eq!(hello, (2400, 1080, 1));
    assert!(sock.nodelay().unwrap());
    assert_eq!(sock.read_timeout().unwrap(), None); // a quiet phone is not an error
    assert_eq!(sock.write_timeout().unwrap(), Some(SEND_TIMEOUT));
}

#[test]
fn open_retries_while_the_server_is_not_listening_yet() {
    let phone = FakePhone::start(p::hello(1920, 1080, 3).to_vec(), 2);
    let link = DeviceLink::new(None, false);
    let t = Instant::now();
    let (_sock, hello) = link.inner.open(phone.port, None, 5.0).unwrap();
    assert_eq!(hello, (1920, 1080, 3));
    assert!(t.elapsed() >= Duration::from_millis(250), "two retries wait 0.15 s each: {:?}", t.elapsed());
}

#[test]
fn open_gives_up_after_the_timeout_and_says_why() {
    let phone = FakePhone::start(Vec::new(), usize::MAX); // every connection is closed at once
    let link = DeviceLink::new(None, false);
    let t = Instant::now();
    let err = match link.inner.open(phone.port, None, 0.5) {
        Ok(_) => panic!("open() should have failed"),
        Err(e) => e.0,
    };
    assert_eq!(err, "Could not reach the phone server (closed)");
    assert!(t.elapsed() >= Duration::from_millis(500));
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn open_with_stop_set_does_not_even_try() {
    let phone = FakePhone::start(p::hello(1, 2, 0).to_vec(), 0);
    let link = DeviceLink::new(None, false);
    link.inner.stop.set();
    assert_eq!(open_err(&link, phone.port), "Could not reach the phone server (None)");
}

#[test]
fn open_rejects_a_server_that_does_not_say_hello() {
    let mut bytes = p::hello(1, 2, 0).to_vec();
    bytes[0] = p::S_DISPLAY;
    let phone = FakePhone::start(bytes, 0);
    let link = DeviceLink::new(None, false);
    assert_eq!(open_err(&link, phone.port), "bad hello");
}

#[test]
fn open_rejects_the_wrong_magic() {
    let mut bytes = p::hello(1, 2, 0).to_vec();
    bytes[1] = b'X';
    let phone = FakePhone::start(bytes, 0);
    let link = DeviceLink::new(None, false);
    assert_eq!(open_err(&link, phone.port), "bad magic");
}

#[test]
fn open_rejects_an_old_server_and_says_to_rebuild_it() {
    let mut bytes = p::hello(1, 2, 0).to_vec();
    bytes[5] = p::VERSION - 1;
    let phone = FakePhone::start(bytes, 0);
    let link = DeviceLink::new(None, false);
    assert_eq!(open_err(&link, phone.port), "server protocol v6, client v7: rebuild the server");
}

// ---- the server log ------------------------------------------------------------------------

#[test]
fn server_output_is_logged_line_by_line() {
    let link = DeviceLink::new(None, false);
    let mut text = b"first line\r\n\r\n   \nsecond \xff line\nno newline at the end   ".to_vec();
    text.extend_from_slice(b"");
    link.inner.pump_server_output(Cursor::new(text));
    assert_eq!(link.server_log(), ["first line", "second \u{fffd} line", "no newline at the end"]);
    assert_eq!(link.inner.server_tail(2), "second \u{fffd} line | no newline at the end");
    assert_eq!(link.inner.server_tail(10), "first line | second \u{fffd} line | no newline at the end");
}

#[test]
fn server_log_keeps_the_last_forty_lines() {
    let link = DeviceLink::new(None, false);
    let text: String = (0..55).map(|i| format!("line {i}\n")).collect();
    link.inner.pump_server_output(Cursor::new(text.into_bytes()));
    let log = link.server_log();
    assert_eq!(log.len(), 40);
    assert_eq!(log[0], "line 15");
    assert_eq!(log[39], "line 54");
}

// ---- the reconnect loop (demo) ---------------------------------------------------------------

#[test]
fn demo_link_reconnects_when_the_phone_goes_away() {
    let link = DeviceLink::new(None, true);
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    let first = link.mock().unwrap();
    assert!(wait_for(|| link.device_info() == "PhoneKey demo device (no phone connected)", 3.0));
    link.events().drain();

    first.stop(); // the cable is pulled
    assert!(wait_for(|| !link.connected(), 5.0), "still connected");
    assert!(wait_for(|| link.connected(), 8.0), "no reconnect: {}", link.status());
    let second = link.mock().unwrap();
    assert_ne!(first.port(), second.port(), "a new demo device for the new session");
    let events = link.events().drain();
    let at = |ev: &LinkEvent| events.iter().position(|e| e == ev).unwrap_or_else(|| panic!("{ev:?} missing in {events:?}"));
    let display = LinkEvent::Display { width: 2400, height: 1080, rotation: 1 };
    assert!(at(&LinkEvent::Disconnected) < at(&LinkEvent::Connected), "{events:?}");
    assert!(events.contains(&display));
    assert_eq!(link.state(), State::Connected);
    link.stop();
    assert!(!link.connected());
    assert_eq!(link.state(), State::Waiting);
    assert_eq!(link.status(), "Disconnected. Reconnecting...");
    assert!(link.events().drain().contains(&LinkEvent::Disconnected));
}

#[test]
fn demo_link_announces_the_cursor_once_it_shows() {
    let link = DeviceLink::new(None, true);
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    link.cursor(true, 0.5, 0.5);
    link.flush();
    let mut heard = Vec::new();
    assert!(wait_for(
        || {
            heard.extend(link.events().drain());
            heard.contains(&LinkEvent::Cursor(p::CURSOR_SHOWN))
        },
        5.0
    ));
    assert!(!link.cursor_failed());
    link.stop();
}

#[test]
fn senders_on_several_threads_keep_each_fingers_order() {
    let link = Arc::new(DeviceLink::new(None, true));
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    let mock = link.mock().unwrap();
    const FINGERS: u8 = 4;
    const MOVES: usize = 500;
    let running = Arc::new(AtomicBool::new(true));
    // two threads flush all the time, like the window thread and the raw-input thread
    let flushers: Vec<_> = (0..2)
        .map(|_| {
            let (link, running) = (Arc::clone(&link), Arc::clone(&running));
            std::thread::spawn(move || {
                while running.load(Ordering::SeqCst) {
                    link.flush();
                    std::thread::yield_now();
                }
            })
        })
        .collect();
    let senders: Vec<_> = (0..FINGERS)
        .map(|pointer| {
            let link = Arc::clone(&link);
            std::thread::spawn(move || {
                for n in 0..MOVES {
                    link.touch(p::MOVE, pointer, n as f64 / 1000.0, 0.5);
                }
            })
        })
        .collect();
    for s in senders {
        s.join().unwrap();
    }
    running.store(false, Ordering::SeqCst);
    for f in flushers {
        f.join().unwrap();
    }
    link.flush();
    assert!(wait_for(|| mock.touches().len() == usize::from(FINGERS) * MOVES, 5.0), "{}", mock.touches().len());
    for pointer in 0..FINGERS {
        let xs: Vec<i32> = mock.touches().iter().filter(|t| t.1 == pointer).map(|t| t.2).collect();
        assert_eq!(xs.len(), MOVES);
        assert!(xs.windows(2).all(|w| w[0] < w[1]), "finger {pointer} arrived out of order");
    }
    link.stop();
}

// ---- the whole adb path against a fake adb ----------------------------------------------------

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A folder with an `adb.cmd` that behaves like adb for the calls the link makes: `start-server`, `devices -l`
/// (it prints `devices.txt`), `push`, `forward` (answers with the port of a fake phone, and writes the
/// `forward --remove` it gets to `removed.txt`) and `shell` (runs `shell_body`). Anything else fails.
struct FakeAdb {
    dir: PathBuf,
}

impl FakeAdb {
    fn new(forward_port: u16, shell_body: &str) -> FakeAdb {
        let n = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("pk-link-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = [
            "@echo off",
            "if \"%1\"==\"start-server\" exit /b 0",
            "if \"%1\"==\"devices\" goto devices",
            "if \"%1\"==\"-s\" goto serial",
            "exit /b 1",
            ":devices",
            "echo List of devices attached",
            "type \"%~dp0devices.txt\"",
            "exit /b 0",
            ":serial",
            "if \"%3\"==\"push\" exit /b 0",
            "if \"%3\"==\"forward\" goto forward",
            "if \"%3\"==\"shell\" goto shell",
            "exit /b 1",
            ":forward",
            "if \"%4\"==\"--remove\" goto remove",
            &format!("echo {forward_port}"),
            "exit /b 0",
            ":remove",
            ">\"%~dp0removed.txt\" echo %5",
            "exit /b 0",
            ":shell",
            shell_body,
            "",
        ]
        .join("\r\n");
        std::fs::write(dir.join("adb.cmd"), script).unwrap();
        let fake = FakeAdb { dir };
        fake.set_devices("");
        fake
    }

    fn path(&self) -> String {
        self.dir.join("adb.cmd").to_string_lossy().into_owned()
    }

    fn adb(&self) -> Adb {
        Adb::new(self.path())
    }

    fn set_devices(&self, lines: &str) {
        let tmp = self.dir.join("devices.tmp");
        std::fs::write(&tmp, lines).unwrap();
        std::fs::rename(&tmp, self.dir.join("devices.txt")).unwrap();
    }

    /// What the link asked to remove, once it did.
    fn removed(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("removed.txt")).ok().map(|s| s.trim().to_string())
    }
}

impl Drop for FakeAdb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const SERVER_RUNS: &str = "echo server up\r\nping -n 8 127.0.0.1 >nul\r\nexit /b 0";

/// A link that uses `adb` instead of looking for one.
fn adb_link(adb: &FakeAdb, serial: Option<&str>) -> DeviceLink {
    let link = DeviceLink::new(serial.map(str::to_string), false);
    lock(&link.inner.shared).adb = Some(adb.adb());
    link
}

#[test]
fn fake_adb_works_as_an_adb() {
    let phone = FakePhone::start(Vec::new(), 0);
    let fake = FakeAdb::new(phone.port, SERVER_RUNS);
    fake.set_devices("R5CT12345X             device usb:1-2 model:Redmi_Note_12 transport_id:3\n");
    let adb = fake.adb();
    adb.start_server().unwrap();
    let devices = adb.devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!((devices[0].serial.as_str(), devices[0].state.as_str(), devices[0].model.as_str()), ("R5CT12345X", "device", "Redmi Note 12"));
    assert_eq!(adb.forward("R5CT12345X", "tcp:0", "localabstract:x").unwrap(), phone.port);
    adb.forward_remove("R5CT12345X", &format!("tcp:{}", phone.port));
    assert_eq!(fake.removed(), Some(format!("tcp:{}", phone.port)));
}

#[test]
fn adb_session_reports_what_is_wrong_with_the_phone() {
    let fake = FakeAdb::new(1, SERVER_RUNS);
    let link = adb_link(&fake, None);
    link.start();
    fake.set_devices("emulator-5554          unauthorized\n");
    assert!(wait_for(|| link.state() == State::Unauthorized, 10.0), "{} / {}", link.state(), link.status());
    assert_eq!(link.status(), "Phone found but not authorized: unlock it and tap 'Allow USB debugging'.");
    fake.set_devices("emulator-5554          offline\n");
    assert!(wait_for(|| link.status() == "Phone is 'offline'. Replug the cable.", 10.0), "{}", link.status());
    assert_eq!(link.state(), State::Waiting);
    // nothing plugged in: waiting (or an adb of another install is blamed, if one runs on this PC)
    fake.set_devices("");
    assert!(
        wait_for(
            || {
                let s = link.status();
                s.starts_with("Waiting for phone... Plug in USB and enable USB debugging.") || s.starts_with("Another adb is running (")
            },
            10.0
        ),
        "{}",
        link.status()
    );
    assert_eq!(link.state(), State::Waiting);
    assert!(!link.connected());
    link.stop();
}

#[test]
fn adb_session_ignores_phones_other_than_the_preferred_serial() {
    let fake = FakeAdb::new(1, SERVER_RUNS);
    fake.set_devices("serial123 device model:Fake_Phone\n");
    let link = adb_link(&fake, Some("other-phone"));
    link.start();
    assert!(
        wait_for(
            || {
                let s = link.status();
                s.starts_with("Waiting for phone...") || s.starts_with("Another adb is running (")
            },
            10.0
        ),
        "{}",
        link.status()
    );
    assert_eq!(link.serial(), None);
    link.stop();
}

/// What the scripted phone says after HELLO.
fn phone_script() -> Vec<u8> {
    let mut s = Vec::new();
    s.extend_from_slice(&p::hello(2400, 1080, 1));
    s.extend_from_slice(&p::text(p::S_INFO, "fake phone"));
    s.extend_from_slice(&p::foreground("com.x.y"));
    s.extend_from_slice(&p::display(1080, 2400, 0));
    s.extend_from_slice(&p::text(p::S_ERROR, "boom"));
    s.extend_from_slice(&p::cursor_state(p::CURSOR_FAILED));
    s.extend_from_slice(&p::stats(3000, 8000, 2, 100));
    s
}

#[test]
fn adb_session_connects_talks_and_says_goodbye() {
    let phone = FakePhone::start(phone_script(), 0);
    let fake = FakeAdb::new(phone.port, SERVER_RUNS);
    fake.set_devices("serial123 device model:Fake_Phone\n");
    let link = adb_link(&fake, None);
    link.start();
    assert!(wait_for(|| link.connected(), 15.0), "{} / {}", link.state(), link.status());
    assert_eq!(link.state(), State::Connected);
    assert_eq!(link.status(), "Connected");
    assert_eq!(link.serial().as_deref(), Some("serial123"));
    assert_eq!(link.adb().map(|a| a.path), Some(fake.path()));

    // everything the phone said right after HELLO reaches the link
    assert!(wait_for(|| link.cursor_failed() && link.buffer_ms().is_some(), 5.0));
    assert_eq!(link.device_info(), "fake phone");
    assert_eq!(link.foreground().as_deref(), Some("com.x.y"));
    assert_eq!(link.display(), Some((1080, 2400, 0))); // the DISPLAY message after HELLO's size
    assert_eq!((link.buffer_ms(), link.buffer_max_ms()), (Some(3.0), Some(8.0)));
    assert_eq!((link.late_events(), link.touch_events()), (2, 100));
    assert!(wait_for(|| link.server_log() == ["server up"], 5.0), "{:?}", link.server_log());
    let events = link.events().drain();
    assert_eq!(
        events,
        vec![
            LinkEvent::Connected,
            LinkEvent::Display { width: 2400, height: 1080, rotation: 1 },
            LinkEvent::Info("fake phone".into()),
            LinkEvent::Foreground("com.x.y".into()),
            LinkEvent::Display { width: 1080, height: 2400, rotation: 0 },
            LinkEvent::Error("boom".into()),
            LinkEvent::Cursor(p::CURSOR_FAILED),
        ]
    );

    // what the link sends: a ping first, then the flushed batch in one piece
    assert!(wait_for(|| matches!(phone.client_messages().first(), Some(ClientMessage::Ping(_))), 5.0));
    link.touch(p::DOWN, 1, 0.5, 0.25);
    link.touch(p::MOVE, 1, 0.75, 0.25);
    link.key(p::DOWN, 4, 0);
    link.flush();
    let sent_touches = |phone: &FakePhone| {
        phone.client_messages().into_iter().filter(|m| !matches!(m, ClientMessage::Ping(_))).collect::<Vec<_>>()
    };
    assert!(wait_for(|| sent_touches(&phone).len() == 3, 5.0), "{:?}", sent_touches(&phone));
    assert_eq!(
        sent_touches(&phone),
        vec![
            ClientMessage::Touch { action: p::DOWN, pointer: 1, x: 32768, y: 16384 },
            ClientMessage::Touch { action: p::MOVE, pointer: 1, x: 49152, y: 16384 },
            ClientMessage::Key { action: p::DOWN, keycode: 4, meta: 0 },
        ]
    );

    // a screenshot request goes to adb (the fake has no screencap: it fails, and the link says so)
    assert!(link.request_screenshot());
    let mut toast = None;
    assert!(wait_for(
        || {
            toast = link.events().drain().into_iter().find(|e| matches!(e, LinkEvent::Toast(_)));
            toast.is_some()
        },
        10.0
    ));
    let Some(LinkEvent::Toast(text)) = toast else { unreachable!() };
    assert!(text.starts_with("Screenshot failed: adb exec-out failed"), "{text}");
    assert!(wait_for(|| link.request_screenshot(), 5.0), "the screenshot flag was not released");
    assert!(wait_for(|| link.events().drain().iter().any(|e| matches!(e, LinkEvent::Toast(_))), 10.0));

    link.stop();
    assert!(!link.connected());
    assert_eq!(link.display(), None);
    assert_eq!(link.foreground(), None);
    assert_eq!(link.latency_ms(), None);
    assert!(link.events().drain().contains(&LinkEvent::Disconnected));
    // the phone is told to lift every finger and that we are gone, and the port forward is removed
    assert!(wait_for(|| {
        let all = decode_client(&phone.received());
        all.len() >= 2 && all[all.len() - 2..] == [ClientMessage::Reset, ClientMessage::Bye]
    }, 5.0), "{:?}", phone.client_messages());
    assert_eq!(fake.removed(), Some(format!("tcp:{}", phone.port)));
}

#[test]
fn adb_session_says_when_the_phone_server_dies() {
    let phone = FakePhone::start(Vec::new(), usize::MAX); // nothing to connect to
    let fake = FakeAdb::new(phone.port, "echo boom: crashed\r\nexit /b 3");
    fake.set_devices("serial123 device model:Fake_Phone\n");
    let link = adb_link(&fake, None);
    link.start();
    assert!(wait_for(|| link.state() == State::Error, 15.0), "{} / {}", link.state(), link.status());
    let status = link.status();
    assert!(
        status == "Phone server exited: boom: crashed" || status == "Phone server exited: exit code 3",
        "{status}"
    );
    link.stop();
}

#[test]
fn open_names_the_servers_last_words_when_it_exited() {
    let phone = FakePhone::start(Vec::new(), usize::MAX);
    let fake = FakeAdb::new(phone.port, "echo boom: crashed\r\necho second line\r\nexit /b 3");
    let adb = fake.adb();
    let link = DeviceLink::new(None, false);
    let proc = Arc::new(adb.shell_popen("serial123", "whatever").unwrap());
    link.inner.pump_server_output(proc.take_output().unwrap()); // reads until the process is gone
    assert!(wait_for(|| proc.poll().is_some(), 5.0));
    match link.inner.open(phone.port, Some(&proc), 2.0) {
        Err(LinkError(msg)) => assert_eq!(msg, "Phone server exited: boom: crashed | second line"),
        Ok(_) => panic!("open() should have failed"),
    }
    // and without any words: the exit code
    let silent = FakeAdb::new(phone.port, "exit /b 3");
    let link = DeviceLink::new(None, false);
    let proc = Arc::new(silent.adb().shell_popen("serial123", "whatever").unwrap());
    assert!(wait_for(|| proc.poll().is_some(), 5.0));
    match link.inner.open(phone.port, Some(&proc), 2.0) {
        Err(LinkError(msg)) => assert_eq!(msg, "Phone server exited: exit code 3"),
        Ok(_) => panic!("open() should have failed"),
    }
}

// ---- v28: frame statistics, phone health, HUD -------------------------------------------------

#[test]
fn demo_link_gets_frames_and_phone_stats_and_shows_the_hud() {
    let link = DeviceLink::new(None, true);
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    assert_eq!(link.frames(), None, "nothing asked for yet");
    assert_eq!(link.phone_stats(), None);
    link.tune(p::TUNE_FRAMES, 500);
    link.tune(p::TUNE_PHONE_STATS, 5000);
    link.hud(true, p::HUD_TOP_CENTER, 100, "USB 1.3 ms");
    link.flush();
    assert!(wait_for(|| link.frames().is_some() && link.phone_stats().is_some(), 5.0));
    let f = link.frames().unwrap();
    assert!((55.0..66.0).contains(&f.fps), "{f:?}");
    assert!((15.0..18.5).contains(&f.frame_p50_ms), "{f:?}");
    assert!(f.frame_p95_ms >= f.frame_p50_ms, "{f:?}");
    assert!((17.0..21.0).contains(&f.queue_ms), "{f:?}");
    assert_eq!(f.refresh_hz, 120.0);
    assert!(f.frames > 100, "{f:?}");
    assert!(f.layer.contains(crate::mock_device::DEMO_APP), "{}", f.layer);
    let ph = link.phone_stats().unwrap();
    assert_eq!((ph.thermal, ph.battery_pct), (Some(0), Some(80)));
    assert!(ph.battery_temp_c.is_some_and(|t| (37.0..38.0).contains(&t)), "{ph:?}");
    let mock = link.mock().unwrap();
    assert!(wait_for(|| mock.hud() == Some((1, p::HUD_TOP_CENTER, 100, "USB 1.3 ms".into())), 3.0));
    // they belong to the connection
    link.stop();
    assert_eq!(link.frames(), None);
    assert_eq!(link.phone_stats(), None);
}

#[test]
fn frames_and_phone_stats_go_stale() {
    let link = DeviceLink::new(None, false);
    let ago = |s: u64| Instant::now().checked_sub(Duration::from_secs(s)).unwrap();
    {
        let mut sh = lock(&link.inner.shared);
        sh.frames = Some((FrameStats { fps: 60.0, ..FrameStats::default() }, ago(2)));
        sh.phone_stats = Some((PhoneStats { battery_pct: Some(50), ..PhoneStats::default() }, ago(14)));
    }
    assert_eq!(link.frames().map(|f| f.fps), Some(60.0));
    assert_eq!(link.phone_stats().and_then(|s| s.battery_pct), Some(50));
    {
        let mut sh = lock(&link.inner.shared);
        sh.frames.as_mut().unwrap().1 = ago(4); // older than 3 s
        sh.phone_stats.as_mut().unwrap().1 = ago(16); // older than 15 s
    }
    assert_eq!(link.frames(), None);
    assert_eq!(link.phone_stats(), None);
}

#[test]
fn stats_outside_a_connection_are_dropped_and_a_disconnect_clears_them() {
    let link = DeviceLink::new(None, false);
    link.inner.on_device_message(DeviceMessage::Frames(FrameStats::default()));
    link.inner.on_device_message(DeviceMessage::Phone(PhoneStats::default()));
    assert!(lock(&link.inner.shared).frames.is_none(), "decoded while not connected");
    assert!(lock(&link.inner.shared).phone_stats.is_none());
    link.inner.connected.store(true, Ordering::SeqCst);
    link.inner.on_device_message(DeviceMessage::Frames(FrameStats { fps: 1.0, ..FrameStats::default() }));
    link.inner.on_device_message(DeviceMessage::Phone(PhoneStats { thermal: Some(2), ..PhoneStats::default() }));
    assert_eq!(link.frames().map(|f| f.fps), Some(1.0));
    assert_eq!(link.phone_stats().and_then(|s| s.thermal), Some(2));
    link.inner.teardown();
    assert_eq!(link.frames(), None);
    assert_eq!(link.phone_stats(), None);
    assert!(link.events().drain().contains(&LinkEvent::Disconnected));
}

#[test]
fn hud_is_buffered_until_flush_like_the_rest() {
    let link = DeviceLink::new(None, false);
    link.hud(true, p::HUD_BOTTOM_LEFT, 150, "late 0.4%");
    link.tune(p::TUNE_FRAMES, 500);
    let out = lock(&link.inner.out).clone();
    let mut want = p::hud(true, p::HUD_BOTTOM_LEFT, 150, "late 0.4%");
    want.extend_from_slice(&p::tune(p::TUNE_FRAMES, 500));
    assert_eq!(out, want);
    link.flush(); // no phone: dropped
    assert!(lock(&link.inner.out).is_empty());
}

#[test]
fn adb_boost_and_burst_mode_are_switches_that_do_nothing_without_adb() {
    let link = DeviceLink::new(None, true);
    assert!(!link.adb_boost() && !link.adb_burst_mode(), "off until the app says");
    link.set_adb_boost(true); // demo: never touches a process
    link.set_adb_burst_mode(true);
    assert!(link.adb_boost() && link.adb_burst_mode());
    assert!(lock(&link.inner.boosted).is_empty());
    link.set_adb_boost(false);
    assert!(!link.adb_boost());
    let real = DeviceLink::new(None, false);
    real.set_adb_boost(true); // adb not found yet: applied when the link starts adb
    assert!(lock(&real.inner.boosted).is_empty());
    real.set_adb_boost(false);
}
