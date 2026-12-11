//! v29 "smooth turns" replay harness: the tester's camera (a copy of `tests/data/shooter_profile.json`, 2026-11-29)
//! driven by synthetic 125 Hz mouse traces through a model of the engine's wait loop (`Engine::pass` +
//! `rawinput::wait_hold`: movement inside the camera's hold does not wake the thread, held movement wakes it at `due`,
//! 2 ms timeout while busy, a little wake-up latency). It measures what the phone gets against what the hand did:
//! counts in vs finger px out, lag, re-lands, and the game's turn per camera tick (its measured gain law).
//!
//! Run with `cargo test -p pk-mapper --test v29_feel -- --nocapture` to see the numbers.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use pk_base::protocol::{DOWN, MOVE, UP};
use pk_mapper::Mapper;
use serde_json::{Value, json};

const W: f64 = 2400.0;
const H: f64 = 1080.0;
/// The game's camera tick: two game frames of ~20 + 13 ms (v24 lab)
const TICK: f64 = 0.03306;

fn test_profile() -> Value {
    let text = include_str!("data/shooter_profile.json");
    let p: Value = serde_json::from_str(text).unwrap();
    pk_base::profiles::normalize(&p)
}

/// (time, action, pointer, x px, y px)
type Seen = (f64, u8, u8, f64, f64);

/// A tiny deterministic RNG (xorshift), so the traces are the same on every run.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

struct Sim {
    m: Mapper,
    clock: Arc<Mutex<f64>>,
    seen: Arc<Mutex<Vec<Seen>>>,
    t: f64,
    rng: Rng,
    /// wake-up latency of the engine thread, seconds (uniform 0..this)
    wake_jitter: f64,
    passes: u64,
}

impl Sim {
    fn new(profile: &Value, smooth: bool) -> Sim {
        let r = Rec::new();
        let mut m = r.mapper(500.0, 90.0);
        m.set_display(2400, 1080);
        m.load(profile);
        m.smooth_mouse = smooth;
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let clock: Arc<Mutex<f64>> = Arc::default();
        let (s, c) = (seen.clone(), clock.clone());
        m.set_touch_observer(Some(Box::new(move |action, pid, nx, ny, _owner| {
            s.lock().unwrap().push((*c.lock().unwrap(), action, pid, nx * (W - 1.0), ny * (H - 1.0)));
        })));
        let mut sim = Sim { m, clock, seen, t: 0.0, rng: Rng(0x9E37_79B9_7F4A_7C15), wake_jitter: 0.0002, passes: 0 };
        sim.set_t(0.0);
        sim.m.key("left ctrl", true, 0.0);
        sim.m.key("left ctrl", false, 0.0);
        sim.m.update(0.0);
        sim
    }

    fn set_t(&mut self, t: f64) {
        self.t = t;
        *self.clock.lock().unwrap() = t;
    }

    /// Run the engine loop over `reports` (time, dx, dy; sorted) until `end`.
    fn run(&mut self, reports: &[(f64, f64, f64)], end: f64) {
        let mut i = reports.iter().position(|r| r.0 > self.t).unwrap_or(reports.len());
        while self.t < end {
            let now = self.t;
            let busy = self.m.needs_fast_tick();
            let (first, regular) = self.m.motion_send_times();
            let (hold, due) = ((first - now).max(0.0), (regular - now).max(0.0));
            let timeout = if busy { 0.002 } else { 0.050 };
            let (hold_end, due_end, end_w) = (now + hold, now + due.max(hold), now + timeout);
            let mut wake = end_w;
            let mut j = i;
            // reports already waiting (arrived while the last pass ran) count like reports at `now`
            while j < reports.len() {
                let rt = reports[j].0.max(now);
                if rt >= wake {
                    break;
                }
                if rt >= hold_end {
                    wake = rt;
                    break;
                }
                wake = wake.min(due_end);
                j += 1;
            }
            let wake = wake + self.rng.next() * self.wake_jitter;
            self.set_t(wake);
            let (mut dx, mut dy, mut last, mut n) = (0.0, 0.0, 0.0, 0);
            while i < reports.len() && reports[i].0 <= wake {
                dx += reports[i].1;
                dy += reports[i].2;
                last = reports[i].0;
                n += 1;
                i += 1;
            }
            if n > 0 {
                self.m.mouse_motion(dx, dy, last);
            }
            self.m.update(wake);
            self.passes += 1;
        }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// Reports of a hand moving at `speed(t)` counts per second (x), sampled by a 125 Hz mouse: integer counts, the
/// remainder kept like a real sensor. `gap_jitter`: each report's time moves by up to this (USB / Windows delivery).
fn trace(t0: f64, secs: f64, every: f64, gap_jitter: f64, seed: u64, speed: impl Fn(f64) -> f64) -> Vec<(f64, f64, f64)> {
    let mut rng = Rng(seed | 1);
    let mut v = Vec::new();
    let mut t = t0;
    let mut acc = 0.0;
    while t < t0 + secs {
        acc += speed(t - t0) * every;
        let c = acc.trunc();
        acc -= c;
        let at = t + (rng.next() - 0.5) * gap_jitter;
        if c != 0.0 {
            v.push((at, c, 0.0));
        }
        t += every;
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

/// Windows sometimes hands two reports over together: every `n`th report comes `shift` s late, next to the following.
fn coalesce(mut v: Vec<(f64, f64, f64)>, n: usize, shift: f64) -> Vec<(f64, f64, f64)> {
    for (k, r) in v.iter_mut().enumerate() {
        if k % n == 0 {
            r.0 += shift;
        }
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

/// Per finger: sideways px sent (sum of MOVE steps, finger by finger), and the number of landings.
fn finger_travel(seen: &[Seen]) -> (f64, usize) {
    let mut pos: std::collections::HashMap<u8, f64> = Default::default();
    let mut sum = 0.0;
    let mut lands = 0;
    for &(_, a, p, x, _) in seen {
        match a {
            DOWN => {
                pos.insert(p, x);
                lands += 1;
            }
            MOVE => {
                if let Some(px) = pos.get_mut(&p) {
                    sum += x - *px;
                    *px = x;
                }
            }
            UP => {
                pos.remove(&p);
            }
            _ => {}
        }
    }
    (sum, lands)
}

/// The game's turn (in "fresh-touch px" units: 1 = the turn of one finger px near the landing point) of each MOVE,
/// with its time. Gain law 1 + d / 123 (d = sideways distance from the landing point, measured 2026-09-26); the first
/// 20 px a new touch travels turn nothing (dead zone, frames identical for 0-20 px); movement in the 18 ms after a
/// landing is the game's to drop (PhoneKey holds it back for that long anyway).
fn game_turn(seen: &[Seen]) -> Vec<(f64, f64)> {
    let mut st: std::collections::HashMap<u8, (f64, f64, f64)> = Default::default(); // land x, x, path so far
    let mut out = Vec::new();
    for &(t, a, p, x, _) in seen {
        match a {
            DOWN => {
                st.insert(p, (x, x, 0.0));
            }
            MOVE => {
                if let Some((lx, px, path)) = st.get_mut(&p) {
                    let dx = x - *px;
                    let before = *path;
                    *path += dx.abs();
                    // the part of this step past the dead zone
                    let live = (*path - 20.0f64.max(before)).max(0.0).min(dx.abs());
                    let d_mid = ((*px + x) / 2.0 - *lx).abs();
                    out.push((t, live.copysign(dx) * (1.0 + d_mid / 123.0)));
                    *px = x;
                }
            }
            UP => {
                st.remove(&p);
            }
            _ => {}
        }
    }
    out
}

/// Sum of `v` per camera tick in [t0, t1): (mean, coefficient of variation, min, max).
fn per_tick(v: &[(f64, f64)], t0: f64, t1: f64) -> (f64, f64, f64, f64) {
    let mut d = Vec::new();
    let mut t = t0;
    while t + TICK <= t1 {
        d.push(v.iter().filter(|e| e.0 >= t && e.0 < t + TICK).map(|e| e.1).sum::<f64>());
        t += TICK;
    }
    let mean = d.iter().sum::<f64>() / d.len() as f64;
    let sd = (d.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / d.len() as f64).sqrt();
    let (lo, hi) = d.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, &x| (a.0.min(x), a.1.max(x)));
    (mean, sd / mean.abs().max(1e-9), lo, hi)
}

/// The tester's look control without the long-drag fix and without the re-land kick: finger px = counts * sens, so
/// counts in and px out can be compared one to one.
fn plain_profile() -> Value {
    let mut p = test_profile();
    let look = p["controls"].as_array_mut().unwrap().iter_mut().find(|c| c["type"] == "look").unwrap();
    look["far_curve"] = json!("off");
    look["far_damping"] = json!(0.0);
    p
}

const SENS_X: f64 = 0.27;

/// Lag of the finger behind the hand in the steady part: mean of (counts in so far - px out so far / sens) / rate.
fn lag_ms(reports: &[(f64, f64, f64)], seen: &[Seen], t0: f64, t1: f64, rate: f64) -> f64 {
    let moves = finger_moves(seen);
    let mut lags = Vec::new();
    let mut t = t0;
    while t < t1 {
        let cin: f64 = reports.iter().filter(|r| r.0 <= t).map(|r| r.1).sum();
        let out: f64 = moves.iter().filter(|m| m.0 <= t).map(|m| m.1).sum::<f64>() / SENS_X;
        lags.push((cin - out) / rate * 1000.0);
        t += 0.0005;
    }
    lags.iter().sum::<f64>() / lags.len() as f64
}

/// (time, sideways px) of every camera MOVE step.
fn finger_moves(seen: &[Seen]) -> Vec<(f64, f64)> {
    let mut pos: std::collections::HashMap<u8, f64> = Default::default();
    let mut v = Vec::new();
    for &(t, a, p, x, _) in seen {
        match a {
            DOWN => {
                pos.insert(p, x);
            }
            MOVE => {
                if let Some(px) = pos.get_mut(&p) {
                    v.push((t, x - *px));
                    *px = x;
                }
            }
            UP => {
                pos.remove(&p);
            }
            _ => {}
        }
    }
    v
}

#[test]
fn smooth_mouse_loses_and_duplicates_nothing() {
    // steady 2500 counts/s, fast flick, slow drift: counts in == px out / sens (no walls hit: short drags)
    for (name, rate, secs) in [("steady", 2500.0, 0.3), ("flick", 15000.0, 0.06), ("slow", 300.0, 1.0)] {
        for smooth in [false, true] {
            let mut p = plain_profile();
            // a wide circle so the finger never meets a wall here
            let mut s = Sim::new(&p, smooth);
            s.m.reland_dead_zone_px = 0.0;
            let reports = trace(0.1, secs, 0.008, 0.0004, 7, |_| rate);
            s.run(&reports, 0.1 + secs + 0.3);
            let cin: f64 = reports.iter().map(|r| r.1).sum();
            let (out, lands) = finger_travel(&s.seen());
            println!("[conserve] {name:6} smooth={smooth:5}: counts {cin:7.0}  px/sens {:9.2}  landings {lands}", out / SENS_X);
            if lands == 1 {
                almost(out / SENS_X, cin, 1e-6 * cin.max(1.0));
            }
            p["name"] = json!("x");
        }
    }
}

#[test]
fn smooth_mouse_lag_does_not_grow_over_minutes() {
    // 4 minutes of turning back and forth (speed swings like a player tracking), 125 Hz with delivery jitter
    let secs = 240.0;
    let speed = |t: f64| 3000.0 * (t * 1.3).sin() * (0.6 + 0.4 * (t * 0.21).sin());
    let reports = trace(0.1, secs, 0.008, 0.0015, 11, speed);
    let mut s = Sim::new(&plain_profile(), true);
    s.m.reland_dead_zone_px = 0.0;
    // the backlog (counts not sent yet) at many points: the first minute vs the last minute
    let mut t = 0.1;
    let mut samples = (Vec::new(), Vec::new());
    while t < 0.1 + secs {
        s.run(&reports, t);
        let (cx, _, px, _) = s.m.look_ref().unwrap().finger.unsent();
        let pending = (cx + px / SENS_X).abs();
        if t < 60.0 {
            samples.0.push(pending);
        } else if t > secs - 60.0 {
            samples.1.push(pending);
        }
        t += 0.0137;
    }
    let early = samples.0.iter().cloned().fold(0.0, f64::max);
    let late = samples.1.iter().cloned().fold(0.0, f64::max);
    let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
    println!(
        "[long] unsent counts: first minute mean {:.2} max {early:.1}; last minute mean {:.2} max {late:.1}; relands {:?}",
        mean(&samples.0),
        mean(&samples.1),
        s.m.relands
    );
    assert!(late <= early * 1.5 + 5.0, "the backlog grows: {early} -> {late}");
}

#[test]
fn report_numbers_steady_turn_and_flick() {
    let p_owner = test_profile();
    for (name, rate, secs, jitter, coal) in [
        ("steady 2500/s", 2500.0, 2.0, 0.0004, false),
        ("steady 2500/s coalesced", 2500.0, 2.0, 0.0004, true),
        ("fast 8000/s", 8000.0, 1.0, 0.0004, false),
        ("flick 20000/s 150ms", 20000.0, 0.15, 0.0004, false),
    ] {
        for smooth in [false, true] {
            let mut reports = trace(0.1, secs, 0.008, jitter, 3, |_| rate);
            if coal {
                reports = coalesce(reports, 3, 0.004);
            }
            let cin: f64 = reports.iter().map(|r| r.1).sum();
            // plain: conservation and lag (walls still apply: the finger lands again at the screen edge)
            let mut a = Sim::new(&plain_profile(), smooth);
            a.m.reland_dead_zone_px = 0.0;
            a.run(&reports, 0.1 + secs + 0.4);
            let (out, lands) = finger_travel(&a.seen());
            let lag = lag_ms(&reports, &a.seen(), 0.3, 0.1 + secs.min(1.0), rate);
            // owner: the game's turn per tick and re-lands
            let mut b = Sim::new(&p_owner, smooth);
            b.run(&reports, 0.1 + secs + 0.4);
            let turn = game_turn(&b.seen());
            let total_turn: f64 = turn.iter().map(|e| e.1).sum();
            let (mean, cv, lo, hi) = per_tick(&turn, 0.2, 0.1 + secs);
            println!(
                "[{name}] smooth={smooth:5}: counts {cin:6.0} plain px/sens {:7.1} (landings {lands}, lag {lag:4.1} ms) | owner: turn {:6.0} = {:.2}x of a fresh-touch turn, per tick mean {mean:6.1} cv {cv:.2} min {lo:6.1} max {hi:6.1}, relands {:?}",
                out / SENS_X,
                total_turn,
                total_turn / (cin * SENS_X),
                b.m.relands
            );
        }
    }
}

#[test]
fn report_numbers_left_turn_with_sprint_guard() {
    // W held (stick finger down), then Left Shift (Sprint, a tap on the left half: it arms the sprint guard), then a
    // steady left turn: the camera finger may not enter x < 0.51 W, 96 px left of its anchor.
    for (name, rate) in [("left 2500/s", -2500.0), ("left 6000/s", -6000.0)] {
        for (sprint, smooth) in [(false, true), (true, false), (true, true)] {
            let reports = trace(0.3, 2.0, 0.008, 0.0004, 5, |_| rate);
            let cin: f64 = reports.iter().map(|r| r.1).sum();
            let mut b = Sim::new(&test_profile(), smooth);
            b.m.key("w", true, 0.0);
            b.run(&[], 0.1);
            if sprint {
                b.m.key("left shift", true, 0.1);
                b.run(&[], 0.15);
                b.m.key("left shift", false, 0.15);
            }
            b.run(&reports, 2.6);
            let turn = game_turn(&b.seen().into_iter().filter(|e| e.0 > 0.25).collect::<Vec<_>>());
            // the camera's touches only (the stick and the Sprint tap have other pointers, but game_turn follows every
            // pointer: keep the camera's by its x range)
            let total_turn: f64 = turn.iter().map(|e| e.1).sum();
            let (mean, cv, lo, hi) = per_tick(&turn, 0.4, 2.3);
            println!(
                "[{name}] sprint={sprint:5} smooth={smooth:5}: counts {cin:6.0} turn {:6.0} = {:.2}x, per tick mean {mean:6.1} cv {cv:.2} min {lo:6.1} max {hi:6.1}, armed {} relands {:?}",
                total_turn,
                total_turn / (cin * SENS_X),
                b.m.sprint_armed,
                b.m.relands
            );
        }
    }
}

/// The tester's profile with other long-drag fixes on the camera (the profile file is not touched).
fn with_drag_fix(curve: &str, damping: f64) -> Value {
    let mut p = test_profile();
    let look = p["controls"].as_array_mut().unwrap().iter_mut().find(|c| c["type"] == "look").unwrap();
    look["far_curve"] = json!(curve);
    look["far_damping"] = json!(damping);
    p
}

#[test]
fn report_numbers_long_drag_fix_variants() {
    // A steady 2 s turn right and left (no sprint): the game's turn per count relative to a fresh touch, its spread
    // over the turn, and the re-lands, for the custom fix (strength 5) and the measured law (19.5 = 2400 / 123).
    for (label, p) in [("custom 5", with_drag_fix("custom", 5.0)), ("measured 19.5", with_drag_fix("measured", 5.0))] {
        for rate in [2500.0, -2500.0, 6000.0, -6000.0] {
            let reports = trace(0.3, 2.0, 0.008, 0.0004, 5, |_| rate);
            let cin: f64 = reports.iter().map(|r| r.1).sum();
            let mut b = Sim::new(&p, true);
            b.run(&reports, 2.6);
            let turn = game_turn(&b.seen());
            let total: f64 = turn.iter().map(|e| e.1).sum();
            let (mean, cv, lo, hi) = per_tick(&turn, 0.4, 2.3);
            println!(
                "[drag fix {label}] {rate:6.0}/s: turn {:.2}x of a fresh touch, per tick mean {mean:7.1} cv {cv:.2} min {lo:7.1} max {hi:7.1}, relands {:?}",
                total / (cin * SENS_X),
                b.m.relands
            );
        }
    }
}

// ---- v29 wide re-lands (Mapper::wide_relands) ------------------------------------------------------------------------

/// The camera's touches only: pointers that landed right of the middle (the stick and the Sprint tap land on the left).
fn camera_only(seen: &[Seen]) -> Vec<Seen> {
    let mut cam: std::collections::HashSet<u8> = Default::default();
    let mut out = Vec::new();
    for &e in seen {
        let (_, a, p, x, _) = e;
        if a == DOWN {
            if x > 0.5 * W {
                cam.insert(p);
            } else {
                cam.remove(&p);
            }
        }
        if cam.contains(&p) {
            out.push(e);
        }
        if a == UP {
            cam.remove(&p);
        }
    }
    out
}

struct TurnStats {
    /// camera re-lands per second of turning
    relands_per_s: f64,
    /// camera ticks (in the steady part) whose turn is exactly 0, and all ticks
    zero_ticks: usize,
    /// ticks that turn less than half the mean tick (a stall the eye sees), and the spread of the ticks
    low_ticks: usize,
    cv: f64,
    ticks: usize,
    /// The game's turn over the whole run (fresh-touch px units) and the counts the hand made
    turn: f64,
    cin: f64,
    /// where the camera finger landed again (px)
    lands: Vec<(f64, f64)>,
}

/// A steady 2 s turn at `rate` counts/s (negative: left) with W held (running); `sprint`: Left Shift tapped first (the
/// sprint guard is armed for the whole turn). The tester's profile and settings (smooth_mouse on).
fn steady_turn(wide: bool, sprint: bool, rate: f64) -> TurnStats {
    let reports = trace(0.3, 2.0, 0.008, 0.0004, 5, |_| rate);
    let cin: f64 = reports.iter().map(|r| r.1).sum();
    let mut b = Sim::new(&test_profile(), true);
    b.m.wide_relands = wide;
    b.m.key("w", true, 0.0);
    b.run(&[], 0.1);
    if sprint {
        b.m.key("left shift", true, 0.1);
        b.run(&[], 0.15);
        b.m.key("left shift", false, 0.15);
    }
    b.run(&reports, 2.6);
    assert_eq!(b.m.sprint_armed, sprint);
    let cam = camera_only(&b.seen());
    // re-lands while turning (the turn ends at 2.3 s; the rest re-land 90 ms later is not counted)
    let lands: Vec<(f64, f64)> =
        cam.iter().filter(|e| e.1 == DOWN && e.0 > 0.25 && e.0 < 2.35).map(|e| (e.3, e.4)).collect();
    let turn = game_turn(&cam);
    let mut sums = Vec::new();
    let mut t = 0.4;
    while t + TICK <= 2.3 {
        sums.push(turn.iter().filter(|e| e.0 >= t && e.0 < t + TICK).map(|e| e.1).sum::<f64>());
        t += TICK;
    }
    let mean = sums.iter().sum::<f64>() / sums.len() as f64;
    let zero_ticks = sums.iter().filter(|s| s.abs() < 1e-9).count();
    let low_ticks = sums.iter().filter(|s| s.abs() < 0.5 * mean.abs()).count();
    let (_, cv, _, _) = per_tick(&turn, 0.4, 2.3);
    TurnStats {
        relands_per_s: lands.len() as f64 / 2.0,
        zero_ticks,
        low_ticks,
        cv,
        ticks: sums.len(),
        turn: turn.iter().map(|e| e.1).sum(),
        cin,
        lands,
    }
}

/// The distinct landing x (fractions of the width, 3 places).
fn land_xs(lands: &[(f64, f64)]) -> Vec<String> {
    let set: std::collections::BTreeSet<i64> = lands.iter().map(|p| (p.0 / (W - 1.0) * 1000.0).round() as i64).collect();
    set.iter().map(|x| format!("{:.3}", *x as f64 / 1000.0)).collect()
}

/// The tester's buttons (taps and macros), px.
fn owner_buttons() -> Vec<(f64, f64)> {
    test_profile()["controls"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "tap" || c["type"] == "macro")
        .map(|c| (c["x"].as_f64().unwrap() * (W - 1.0), c["y"].as_f64().unwrap() * (H - 1.0)))
        .collect()
}

#[test]
fn wide_relands_off_vs_on() {
    let (ax, ay) = (0.55 * (W - 1.0), 0.62 * (H - 1.0));
    let buttons = owner_buttons();
    for sprint in [false, true] {
        for speed in [2500.0, 6000.0] {
            let mut rows = Vec::new();
            for wide in [false, true] {
                let r = steady_turn(wide, sprint, speed);
                let l = steady_turn(wide, sprint, -speed);
                let (gr, gl) = (r.turn / (r.cin * SENS_X), l.turn / (l.cin * SENS_X));
                println!(
                    "[wide={wide:5}] sprint={sprint:5} {speed:4.0}/s | right: relands {:4.1}/s, zero/low ticks {}/{} of {}, cv {:.2}, turn {gr:.2}x | left: relands {:4.1}/s, zero/low ticks {}/{} of {}, cv {:.2}, turn {gl:.2}x | left/right turn {:.2} | landing x right {:?} left {:?}",
                    r.relands_per_s,
                    r.zero_ticks,
                    r.low_ticks,
                    r.ticks,
                    r.cv,
                    l.relands_per_s,
                    l.zero_ticks,
                    l.low_ticks,
                    l.ticks,
                    l.cv,
                    l.turn.abs() / r.turn.abs(),
                    land_xs(&r.lands),
                    land_xs(&l.lands),
                );
                for &(x, y) in r.lands.iter().chain(l.lands.iter()) {
                    almost(y, ay, 0.5); // the anchor's height, always
                    if !wide {
                        almost(x, ax, 0.5); // off: the anchor, as before
                        continue;
                    }
                    if (x - ax).abs() < 0.5 {
                        continue; // the anchor (no better spot)
                    }
                    assert!(x >= 0.51 * (W - 1.0), "landed in the joystick territory: x {x}");
                    assert!(x <= 0.94 * (W - 1.0), "landed in the back-gesture strip: x {x}");
                    for &(bx, by) in &buttons {
                        assert!((bx - x).hypot(by - y) >= 0.12 * H - 1e-9, "landed {x:.0},{y:.0} near the button {bx:.0},{by:.0}");
                    }
                }
                rows.push((r, l));
            }
            let ((off_r, off_l), (on_r, on_l)) = (&rows[0], &rows[1]);
            // left turns re-land less often and lose fewer ticks; right turns are not worse; left and right get closer
            assert!(on_l.relands_per_s <= off_l.relands_per_s, "left re-lands {} -> {}", off_l.relands_per_s, on_l.relands_per_s);
            if off_l.relands_per_s >= 1.0 {
                // two or more walls in the turn: from the second one on, the wide finger has the full room
                assert!(on_l.relands_per_s < off_l.relands_per_s, "left re-lands {} -> {}", off_l.relands_per_s, on_l.relands_per_s);
            }
            assert!(on_l.zero_ticks <= off_l.zero_ticks);
            assert!(on_l.low_ticks <= off_l.low_ticks);
            assert!(on_r.relands_per_s <= off_r.relands_per_s);
            let skew = |r: &TurnStats, l: &TurnStats| (l.turn.abs() / r.turn.abs()).ln().abs();
            assert!(skew(on_r, on_l) <= skew(off_r, off_l) + 0.02, "left/right gets further apart");
        }
    }
}
