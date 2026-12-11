//! v28 `Mapper::smooth_mouse` (opt-in, off by default): a slow mouse's reports are spread over the time until the next
//! report, so the game's 30 Hz camera tick gets the same share of a steady movement every time.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use pk_base::protocol::MOVE;
use pk_mapper::Mapper;
use serde_json::json;

const W: f64 = 2400.0;
/// The game's camera tick: two game frames of ~20 + 13 ms (v24 lab, 2026-11-10)
const TICK: f64 = 0.03306;

/// The tester's camera without walls or long-drag fix, so finger px are turn: (mapper, touches seen with their time).
fn rig(smooth: bool) -> (Mapper, Arc<Mutex<Vec<(f64, u8, f64)>>>, Arc<Mutex<f64>>) {
    let r = Rec::new();
    let mut m = r.mapper(500.0, 90.0);
    m.set_display(2400, 1080);
    let mut p = profile_with(vec![ctl(
        "look",
        Some(0.55),
        Some(0.62),
        json!({"range": 1.0, "offscreen": true, "sens_x": 0.27, "sens_y": 0.4, "far_curve": "off", "far_damping": 0.0,
               "start_kick": 0.0, "style": "phonekey", "label": "Camera"}),
    )]);
    p["look_toggle_key"] = json!("left ctrl");
    m.load(&p);
    m.smooth_mouse = smooth;
    let seen: Arc<Mutex<Vec<(f64, u8, f64)>>> = Arc::default();
    let clock: Arc<Mutex<f64>> = Arc::default();
    let (s, c) = (seen.clone(), clock.clone());
    m.set_touch_observer(Some(Box::new(move |action, _pid, nx, _ny, _owner| {
        s.lock().unwrap().push((*c.lock().unwrap(), action, nx * (W - 1.0)));
    })));
    m.key("left ctrl", true, 0.0);
    m.key("left ctrl", false, 0.0);
    (m, seen, clock)
}

/// A steady sideways drag: one report of `counts` every `every` seconds for `secs`, engine passes at each report and
/// every 2 ms after it while the mapper is busy (the engine's 2 ms timeout), then a rest.
fn drag(m: &mut Mapper, clock: &Arc<Mutex<f64>>, counts: f64, every: f64, secs: f64) {
    let mut t = 0.05;
    let end = t + secs;
    let mut next_report = t;
    while t < end + 0.2 {
        *clock.lock().unwrap() = t;
        if t >= next_report - 1e-9 && t < end {
            m.mouse_motion(counts, 0.0, t);
            next_report += every;
        }
        m.update(t);
        // next pass: the next report, or 2 ms later while busy
        let busy = m.needs_fast_tick();
        let after = if busy { t + 0.002 } else { t + 0.05 };
        t = if next_report < end { after.min(next_report) } else { after };
    }
}

/// Finger travel per camera tick in the steady part of the drag: (mean px, coefficient of variation).
fn per_tick(seen: &[(f64, u8, f64)], phase: f64) -> (f64, f64) {
    let moves: Vec<(f64, f64)> = seen.iter().filter(|e| e.1 == MOVE).map(|e| (e.0, e.2)).collect();
    let at = |t: f64| moves.iter().take_while(|m| m.0 <= t).last().map_or(moves[0].1, |m| m.1);
    let mut d = Vec::new();
    let mut t = 0.15 + phase;
    while t + TICK < 0.95 {
        d.push(at(t + TICK) - at(t));
        t += TICK;
    }
    let mean = d.iter().sum::<f64>() / d.len() as f64;
    let sd = (d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / d.len() as f64).sqrt();
    (mean, sd / mean)
}

#[test]
fn off_by_default() {
    let r = Rec::new();
    assert!(!r.default_mapper().smooth_mouse);
}

#[test]
fn a_125_hz_mouse_wobbles_8_percent_per_tick_and_spread_it_wobbles_far_less() {
    let (mut m, seen, clock) = rig(false);
    drag(&mut m, &clock, 20.0, 0.008, 1.0);
    let (mean_off, cv_off) = per_tick(&seen.lock().unwrap(), 0.0011);
    let (mut m2, seen2, clock2) = rig(true);
    drag(&mut m2, &clock2, 20.0, 0.008, 1.0);
    let (mean_on, cv_on) = per_tick(&seen2.lock().unwrap(), 0.0011);
    almost(m2.mouse_report_interval().unwrap(), 0.008, 1e-9);
    almost(mean_on, mean_off, 0.02 * mean_off); // the same turn speed
    assert!(cv_off > 0.06, "off {cv_off}");
    assert!(cv_on < 0.04, "on {cv_on}");
    // and the whole movement arrives: the finger ends where it ended without spreading
    let end_off = seen.lock().unwrap().iter().rev().find(|e| e.1 == MOVE).unwrap().2;
    let end_on = seen2.lock().unwrap().iter().rev().find(|e| e.1 == MOVE).unwrap().2;
    almost(end_on, end_off, 1e-3);
}

#[test]
fn each_report_goes_out_in_2_ms_steps_starting_at_once() {
    let (mut m, seen, clock) = rig(true);
    drag(&mut m, &clock, 20.0, 0.008, 0.2);
    let seen = seen.lock().unwrap();
    let moves: Vec<(f64, f64)> = seen.iter().filter(|e| e.1 == MOVE).map(|e| (e.0, e.2)).collect();
    // after the estimate settles (5 gaps), a report at t moves the finger at t, t+2, t+4, t+6 ms, a quarter each
    let late: Vec<&(f64, f64)> = moves.iter().filter(|m| m.0 > 0.12 && m.0 < 0.2).collect();
    for w in late.windows(2) {
        almost(w[1].0 - w[0].0, 0.002, 1e-6);
        almost(w[1].1 - w[0].1, 20.0 * 0.27 / 4.0, 1e-3);
    }
}

#[test]
fn a_fast_mouse_is_left_alone() {
    // 1000 Hz mouse at a 500 Hz camera: two reports per engine pass, passes 2 ms apart: nothing to spread
    let (mut a, seen_a, clock_a) = rig(false);
    drag(&mut a, &clock_a, 3.0, 0.002, 0.5);
    let (mut b, seen_b, clock_b) = rig(true);
    drag(&mut b, &clock_b, 3.0, 0.002, 0.5);
    almost(b.mouse_report_interval().unwrap(), 0.002, 1e-9);
    assert_eq!(*seen_a.lock().unwrap(), *seen_b.lock().unwrap());
}
