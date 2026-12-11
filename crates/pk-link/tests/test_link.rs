//! Port of `tests/test_link.py`: end to end over a real socket, with the mock device standing in for the
//! phone, plus the protocol message tests that file also holds.

use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use pk_base::protocol::{self as p, ClientMessage, DeviceMessage};
use pk_link::{DeviceLink, LinkEvent, State};

fn server_java() -> String {
    let path: PathBuf =
        [env!("CARGO_MANIFEST_DIR"), "..", "..", "server", "src", "com", "phonekey", "server", "Server.java"]
            .iter()
            .collect();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// The number after `NAME = ` in the Java source (decimal or 0x hex), like the Python tests' regexes.
fn java_const(java: &str, name: &str) -> u32 {
    let key = format!("{name} = ");
    let at = java.find(&key).unwrap_or_else(|| panic!("{name} not found in Server.java")) + key.len();
    let text = java[at..].split(';').next().unwrap().trim();
    match text.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).unwrap(),
        None => text.parse().unwrap(),
    }
}

fn wait_for(mut cond: impl FnMut() -> bool, timeout: f64) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(timeout);
    while Instant::now() < end {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

// ---- DemoLinkTest -----------------------------------------------------------------------

#[test]
fn demo_link_connect_send_and_ping() {
    let link = DeviceLink::new(None, true);
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    assert_eq!(link.state(), State::Connected);
    assert_eq!(link.display(), Some((2400, 1080, 1)));
    let mock = link.mock().expect("a demo link has its mock device");
    link.touch(p::DOWN, 0, 0.25, 0.5);
    link.touch(p::MOVE, 0, 0.30, 0.5);
    link.touch(p::UP, 0, 0.30, 0.5);
    link.key(p::DOWN, 4, 0);
    assert_eq!(mock.touches(), vec![]); // buffered until flush
    link.cursor(true, 0.5, 0.25);
    link.crosshair(true, 8, 0xFF07FF18);
    link.pacer(0.5);
    link.flush();
    assert!(wait_for(|| mock.touches().len() == 3 && mock.keys().len() == 1, 5.0));
    assert_eq!(mock.touches()[0], (p::DOWN, 0, 16384, 32768));
    assert_eq!(mock.keys()[0], (p::DOWN, 4, 0));
    assert!(wait_for(|| mock.cursor().is_some(), 5.0));
    assert_eq!(mock.cursor(), Some((1, 32768, 16384)));
    assert!(wait_for(|| mock.crosshair().is_some(), 5.0));
    assert_eq!(mock.crosshair(), Some((1, 8, 0xFF07FF18_u32 as i32))); // Python: 0xFF07FF18 - 2**32
    assert!(wait_for(|| mock.pacer_base_us() == Some(500), 5.0));
    assert!(wait_for(|| link.latency_ms().is_some(), 3.0));
    assert!(link.latency_ms().unwrap() < 100.0);
    let events = link.events().drain();
    assert!(events.contains(&LinkEvent::Connected), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, LinkEvent::Display { .. })), "{events:?}");
    link.stop();
    assert!(!link.connected());
}

#[test]
fn demo_link_timing_reaches_the_device() {
    let link = DeviceLink::new(None, true);
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    let mock = link.mock().unwrap();
    assert_eq!(mock.timing(), None);
    link.timing(p::TIMING_FRAME, 5.0, 2.0);
    link.flush();
    assert!(wait_for(|| mock.timing() == Some((p::TIMING_FRAME, 5000, 2000)), 5.0), "{:?}", mock.timing());
    link.timing(p::TIMING_CLASSIC, 5.0, 2.0);
    link.flush();
    assert!(wait_for(|| mock.timing() == Some((p::TIMING_CLASSIC, 5000, 2000)), 5.0), "{:?}", mock.timing());
    link.stop();
}

/// Every `Foreground` event queued up to now, added to `heard`. The link sets `link.foreground()` just
/// before it queues one, so wait for the event and only then look at the attribute.
fn heard_so_far(link: &DeviceLink, heard: &mut Vec<String>) {
    while let Some(ev) = link.events().get_nowait() {
        if let LinkEvent::Foreground(package) = ev {
            heard.push(package);
        }
    }
}

#[test]
fn demo_link_foreground_app_follows_the_phone() {
    let mut heard: Vec<String> = Vec::new();
    let link = DeviceLink::new(None, true);
    link.start();
    assert!(wait_for(|| link.connected(), 5.0), "{}", link.status());
    let mock = link.mock().unwrap();
    // the phone says which app is in front right after HELLO, and the link keeps it
    assert!(
        wait_for(
            || {
                heard_so_far(&link, &mut heard);
                heard == ["com.phonekey.demo"]
            },
            5.0
        ),
        "{heard:?}"
    );
    assert_eq!(link.foreground().as_deref(), Some("com.phonekey.demo"));
    mock.set_foreground("com.example.shooter");
    assert!(
        wait_for(
            || {
                heard_so_far(&link, &mut heard);
                heard.get(1..) == Some(&["com.example.shooter".to_string()][..])
            },
            5.0
        ),
        "{heard:?}"
    );
    assert_eq!(link.foreground().as_deref(), Some("com.example.shooter"));
    // "" is the phone's way to say it cannot tell: nothing is known, and the app is told so
    mock.set_foreground("");
    assert!(
        wait_for(
            || {
                heard_so_far(&link, &mut heard);
                heard.get(2..) == Some(&[String::new()][..])
            },
            5.0
        ),
        "{heard:?}"
    );
    assert_eq!(link.foreground(), None);
    link.stop();
    assert_eq!(heard, ["com.phonekey.demo", "com.example.shooter", ""]);
    assert_eq!(link.foreground(), None); // not known any more once the phone is gone
}

// ---- ForegroundMessageTest --------------------------------------------------------------

#[test]
fn foreground_message_round_trip() {
    let data = p::foreground("com.example.shooter");
    let mut want = vec![0x89, 0, 19];
    want.extend_from_slice(b"com.example.shooter");
    assert_eq!(data, want);
    assert_eq!(
        p::read_device_message(&mut Cursor::new(data)).unwrap(),
        Some(DeviceMessage::Foreground("com.example.shooter".into()))
    );
    assert_eq!(
        p::read_device_message(&mut Cursor::new(p::foreground(""))).unwrap(),
        Some(DeviceMessage::Foreground(String::new()))
    );
    assert_eq!(
        p::read_device_message(&mut Cursor::new(p::foreground("com.\u{e9}.\u{f1}"))).unwrap(),
        Some(DeviceMessage::Foreground("com.\u{e9}.\u{f1}".into()))
    );
}

#[test]
fn foreground_messages_after_it_still_decode() {
    let mut bytes = p::foreground("a.b");
    bytes.extend_from_slice(&p::pong(7));
    bytes.extend(p::foreground("c.d"));
    let mut stream = Cursor::new(bytes);
    assert_eq!(p::read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Foreground("a.b".into())));
    assert_eq!(p::read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Pong(7)));
    assert_eq!(p::read_device_message(&mut stream).unwrap(), Some(DeviceMessage::Foreground("c.d".into())));
    assert_eq!(p::read_device_message(&mut stream).unwrap(), None);
}

#[test]
fn foreground_python_and_java_agree() {
    let java = server_java();
    assert_eq!(java_const(&java, "MSG_FOREGROUND"), u32::from(p::S_FOREGROUND));
    assert!(java.contains("0x89 FOREGROUND")); // and the protocol comment in Server.java says so
}

// ---- PacerMessageTest -------------------------------------------------------------------

#[test]
fn pacer_encoding_is_clamped() {
    let mut want = vec![p::C_PACER];
    want.extend_from_slice(&1500i32.to_be_bytes());
    assert_eq!(p::pacer(1500).to_vec(), want);
    assert_eq!(p::pacer(-5)[1..], 0i32.to_be_bytes());
    assert_eq!(p::pacer(99999)[1..], 10000i32.to_be_bytes());
}

// ---- TimingMessageTest ------------------------------------------------------------------

#[test]
fn timing_message_round_trip() {
    let data = p::timing(p::TIMING_FRAME, 5000, 2000);
    let mut want = vec![p::C_TIMING, 1];
    want.extend_from_slice(&5000i32.to_be_bytes());
    want.extend_from_slice(&2000i32.to_be_bytes());
    assert_eq!(data.to_vec(), want);
    assert_eq!(
        p::read_client_message(&mut Cursor::new(data)).unwrap(),
        Some(ClientMessage::Timing { mode: p::TIMING_FRAME, backdate_us: 5000, min_gap_us: 2000 })
    );
    let data = p::timing(p::TIMING_CLASSIC, 0, 0);
    let mut want = vec![p::C_TIMING, 0];
    want.extend_from_slice(&[0u8; 8]);
    assert_eq!(data.to_vec(), want);
    assert_eq!(
        p::read_client_message(&mut Cursor::new(data)).unwrap(),
        Some(ClientMessage::Timing { mode: p::TIMING_CLASSIC, backdate_us: 0, min_gap_us: 0 })
    );
}

fn timing_fields(data: [u8; p::TIMING_SIZE]) -> (u8, i32, i32) {
    match p::read_client_message(&mut Cursor::new(data)).unwrap() {
        Some(ClientMessage::Timing { mode, backdate_us, min_gap_us }) => (mode, backdate_us, min_gap_us),
        other => panic!("not a timing message: {other:?}"),
    }
}

#[test]
fn timing_values_are_clamped() {
    assert_eq!(timing_fields(p::timing(p::TIMING_FRAME, -5, -1)), (1, 0, 0));
    assert_eq!(timing_fields(p::timing(p::TIMING_FRAME, 99999, 99999)), (1, 20000, 10000));
    assert_eq!(timing_fields(p::timing(7, 5000, 2000)).0, p::TIMING_CLASSIC);
}

#[test]
fn timing_python_and_java_agree() {
    // a mismatch only shows on a phone ("server protocol v6, client v7: rebuild the server"): check it here
    let java = server_java();
    assert_eq!(java_const(&java, "PROTOCOL_VERSION"), u32::from(p::VERSION));
    assert_eq!(java_const(&java, "MSG_TIMING"), u32::from(p::C_TIMING));
    assert_eq!(java_const(&java, "MSG_PACER"), u32::from(p::C_PACER));
}
