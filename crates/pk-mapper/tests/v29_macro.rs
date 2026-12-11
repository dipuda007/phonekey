//! v29.1: the tester's report (2026-11-29): "after my G HUB sniper macro the screen refuses to move for some
//! milliseconds" (wide re-lands off), and "with wide re-lands on, a move from X to Y sticks in between". The macro:
//! "0" down 35 ms (two fire buttons), 23 ms, "e" tap (0 ms), 3 ms, "q" down 104 ms. This replays a turn, the macro
//! and the next movement through the tester's camera and prints what the camera finger does.
//!
//! `cargo test -p pk-mapper --test v29_macro -- --nocapture`

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use pk_base::protocol::{DOWN, MOVE, UP};
use serde_json::Value;

const W: f64 = 2400.0;
const H: f64 = 1080.0;

fn test_profile() -> Value {
    let text = include_str!("data/shooter_profile.json");
    let p: Value = serde_json::from_str(text).unwrap();
    pk_base::profiles::normalize(&p)
}

/// (time, action, pointer, x px, y px, owner)
type Ev = (f64, u8, u8, f64, f64, String);

struct Out {
    events: Vec<Ev>,
    /// the camera's game turn (fresh-touch px units, dead zone 20 px) in the first 60 / 150 ms after moving again
    turn_60: f64,
    turn_150: f64,
    /// camera finger landings between the end of the turn and the next movement (the macro's time)
    camera_lands_in_macro: usize,
}

fn run(wide: bool, macro_on: bool, resume_rate: f64) -> Out {
    let r = Rec::new();
    let mut m = r.mapper(500.0, 90.0);
    m.set_display(2400, 1080);
    m.load(&test_profile());
    m.wide_relands = wide;
    let seen: Arc<Mutex<Vec<Ev>>> = Arc::default();
    let clock: Arc<Mutex<f64>> = Arc::default();
    let (s, c) = (seen.clone(), clock.clone());
    m.set_touch_observer(Some(Box::new(move |a, p, nx, ny, owner: &str| {
        s.lock().unwrap().push((*c.lock().unwrap(), a, p, nx * (W - 1.0), ny * (H - 1.0), owner.to_string()));
    })));
    let set = |t: f64| *clock.lock().unwrap() = t;
    set(0.0);
    m.key("left ctrl", true, 0.0);
    m.key("left ctrl", false, 0.0);
    m.update(0.0);
    // 125 Hz reports: turn right 0.3-1.1 s at 2500 counts/s, still, then move right again from 1.30 s
    let mut reports: Vec<(f64, f64)> = Vec::new();
    let mut t = 0.3;
    while t < 1.1 {
        reports.push((t, 2500.0 * 0.008));
        t += 0.008;
    }
    let resume = 1.30;
    let mut t = resume;
    while t < 1.7 {
        reports.push((t, resume_rate * 0.008));
        t += 0.008;
    }
    // the G HUB macro, pressed right after the hand stopped (a sniper shot)
    let mut keys: Vec<(f64, &str, bool)> = Vec::new();
    if macro_on {
        let t0 = 1.12;
        keys.extend([
            (t0, "0", true),
            (t0 + 0.035, "0", false),
            (t0 + 0.058, "e", true),
            (t0 + 0.058, "e", false),
            (t0 + 0.061, "q", true),
            (t0 + 0.165, "q", false),
        ]);
    }
    let (mut ri, mut ki) = (0, 0);
    let mut now = 0.0;
    while now < 1.8 {
        now += 0.001;
        set(now);
        while ki < keys.len() && keys[ki].0 <= now {
            m.key(keys[ki].1, keys[ki].2, now);
            ki += 1;
        }
        let mut dx = 0.0;
        let mut last = 0.0;
        while ri < reports.len() && reports[ri].0 <= now {
            dx += reports[ri].1;
            last = reports[ri].0;
            ri += 1;
        }
        if dx != 0.0 {
            m.mouse_motion(dx, 0.0, last);
        }
        m.update(now);
    }
    let events = seen.lock().unwrap().clone();
    // the camera's game turn: gain 1 + d/123 from its landing point, first 20 px of a new touch turn nothing
    let mut st: std::collections::HashMap<u8, (f64, f64, f64)> = Default::default();
    let (mut turn_60, mut turn_150) = (0.0, 0.0);
    for (t, a, p, x, _, owner) in &events {
        if owner != "Camera" {
            continue;
        }
        match *a {
            DOWN => {
                st.insert(*p, (*x, *x, 0.0));
            }
            MOVE => {
                if let Some((lx, px, path)) = st.get_mut(p) {
                    let dx = x - *px;
                    let before = *path;
                    *path += dx.abs();
                    let live = (*path - 20.0f64.max(before)).max(0.0).min(dx.abs());
                    let g = live.copysign(dx) * (1.0 + (((*px + x) / 2.0) - *lx).abs() / 123.0);
                    if *t >= resume && *t < resume + 0.060 {
                        turn_60 += g;
                    }
                    if *t >= resume && *t < resume + 0.150 {
                        turn_150 += g;
                    }
                    *px = *x;
                }
            }
            UP => {
                st.remove(p);
            }
            _ => {}
        }
    }
    let camera_lands_in_macro =
        events.iter().filter(|e| e.5 == "Camera" && e.1 == DOWN && e.0 > 1.1 && e.0 < resume).count();
    Out { events, turn_60, turn_150, camera_lands_in_macro }
}

#[test]
fn sniper_macro_and_the_next_move() {
    for &rate in &[600.0, 1500.0] {
        for &(wide, mac) in &[(false, false), (false, true), (true, false), (true, true)] {
            let o = run(wide, mac, rate);
            println!(
                "resume {rate:>5} c/s  wide {:<5} macro {:<5}: camera landings 1.10-1.30 s: {}, game turn first 60 ms {:6.1}, first 150 ms {:6.1}",
                wide, mac, o.camera_lands_in_macro, o.turn_60, o.turn_150
            );
            if rate == 600.0 && mac {
                for e in o.events.iter().filter(|e| e.0 > 1.05 && e.0 < 1.36 && (e.1 != MOVE || e.5 != "Camera")) {
                    let a = match e.1 {
                        DOWN => "DOWN",
                        UP => "UP",
                        MOVE => "MOVE",
                        _ => "?",
                    };
                    println!("    {:7.3} {:<4} p{} ({:6.1}, {:6.1}) {}", e.0, a, e.2, e.3, e.4, e.5);
                }
            }
        }
    }
}

/// The built-in "Sniper quick switch" macro (v29.1, key Y): both fire buttons 35 ms, a fresh camera finger right after,
/// E (30 ms, was a 0 ms G HUB press) 23 ms later, Q 3 ms after E, held 104 ms.
fn sniper_macro() -> Value {
    serde_json::json!({
        "type": "macro", "key": "y", "x": 0.80, "y": 0.80, "label": "Sniper quick switch", "play": "once",
        "recenter_camera": false, "release_steps": [],
        "steps": [
            {"track": [[0.0, "d", 0, 0.6095, 0.7159], [0.0, "d", 1, 0.8368, 0.7663], [0.035, "u", 0], [0.035, "u", 1]]},
            {"mouse": "fresh"},
            {"track": [[0.023, "d", 0, 0.8775, 0.1727], [0.026, "d", 1, 0.9326, 0.0992], [0.053, "u", 0], [0.130, "u", 1]]}
        ]
    })
}

#[test]
fn built_in_sniper_macro_lands_a_fresh_camera_after_the_fire_taps() {
    let r = Rec::new();
    let mut m = r.mapper(500.0, 90.0);
    m.set_display(2400, 1080);
    let mut p = test_profile();
    p["controls"].as_array_mut().unwrap().push(sniper_macro());
    m.load(&pk_base::profiles::normalize(&p));
    let seen: Arc<Mutex<Vec<Ev>>> = Arc::default();
    let clock: Arc<Mutex<f64>> = Arc::default();
    let (s, c) = (seen.clone(), clock.clone());
    m.set_touch_observer(Some(Box::new(move |a, pid, nx, ny, owner: &str| {
        s.lock().unwrap().push((*c.lock().unwrap(), a, pid, nx * (W - 1.0), ny * (H - 1.0), owner.to_string()));
    })));
    let set = |t: f64| *clock.lock().unwrap() = t;
    m.key("left ctrl", true, 0.0);
    m.key("left ctrl", false, 0.0);
    m.update(0.0);
    let mut now = 0.0;
    // a short turn (the camera finger moves away from its landing point), then the macro at 0.50 s, then a turn again
    while now < 0.9 {
        now += 0.001;
        set(now);
        if now > 0.1 && now < 0.4 && ((now * 1000.0).round() as i64) % 8 == 0 {
            m.mouse_motion(16.0, 0.0, now);
        }
        if (now - 0.5).abs() < 0.0005 {
            m.key("y", true, now);
        }
        if (now - 0.52).abs() < 0.0005 {
            m.key("y", false, now);
        }
        if now > 0.75 && ((now * 1000.0).round() as i64) % 8 == 0 {
            m.mouse_motion(8.0, 0.0, now);
        }
        m.update(now);
    }
    let ev = seen.lock().unwrap().clone();
    let cam_downs: Vec<f64> = ev.iter().filter(|e| e.5 == "Camera" && e.1 == DOWN).map(|e| e.0).collect();
    let mac: Vec<(f64, u8)> = ev.iter().filter(|e| e.5 == "Sniper quick switch").map(|e| (e.0, e.1)).collect();
    println!("camera downs {cam_downs:?}");
    println!("macro touches {mac:?}");
    // the fire taps: two fingers down at 0.50, up at 0.535
    assert_eq!(mac.iter().filter(|e| e.1 == DOWN && (e.0 - 0.5).abs() < 0.003).count(), 2, "{mac:?}");
    assert_eq!(mac.iter().filter(|e| e.1 == UP && (e.0 - 0.535).abs() < 0.003).count(), 2, "{mac:?}");
    // a fresh camera finger lands right after them
    assert!(cam_downs.iter().any(|t| (t - 0.535).abs() < 0.004), "fresh camera after the fire taps: {cam_downs:?}");
    // E 0.558-0.588, Q 0.561-0.665
    assert!(mac.iter().any(|e| e.1 == DOWN && (e.0 - 0.558).abs() < 0.003));
    assert!(mac.iter().any(|e| e.1 == DOWN && (e.0 - 0.561).abs() < 0.003));
    assert!(mac.iter().any(|e| e.1 == UP && (e.0 - 0.588).abs() < 0.003));
    assert!(mac.iter().any(|e| e.1 == UP && (e.0 - 0.665).abs() < 0.003));
    // the turn after it: the first camera move after 0.75 s carries the dead-zone kick (20 px) on top of the hand's move
    let first = ev.iter().filter(|e| e.5 == "Camera" && e.0 > 0.75).find(|e| e.1 == MOVE).unwrap();
    let land = ev.iter().filter(|e| e.5 == "Camera" && e.1 == DOWN && e.0 < first.0).last().unwrap();
    println!("first move after the macro: {:.1} px from the landing", first.3 - land.3);
    assert!(first.3 - land.3 >= 20.0, "kick over the dead zone: {:.1} px", first.3 - land.3);
}
