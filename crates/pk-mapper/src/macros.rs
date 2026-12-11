//! `Macro`: one key press plays a sequence of steps, one after another (plus `swipe_points`).

use std::collections::VecDeque;

use serde_json::Value;

use crate::jv::{float, key_name, string, to_f64, truthy};
use crate::{Mapper, MIN_LOOP_SECONDS, PLAY_MODES, SWIPE_STEP_SECONDS, TAP_SECONDS};

/// A macro finger: `(round, step, n)` like the Python tuples (n: the point of a "taps" step, or the
/// finger number of a recorded "track").
pub type FingerId = (i64, usize, i64);

/// One timed event of a macro (Python: `(t, "down", finger, x, y)`, `(t, "move", finger, x, y)`,
/// `(t, "up", finger)`, `(t, "mouse", mode)`, `(t, "key", name, down)`).
#[derive(Debug, Clone, PartialEq)]
pub enum MacroEvent {
    Down { t: f64, finger: FingerId, x: f64, y: f64 },
    Move { t: f64, finger: FingerId, x: f64, y: f64 },
    Up { t: f64, finger: FingerId },
    Mouse { t: f64, mode: String },
    Key { t: f64, name: String, down: bool },
}

impl MacroEvent {
    /// When the event is due (`e[0]`).
    pub fn t(&self) -> f64 {
        match self {
            MacroEvent::Down { t, .. }
            | MacroEvent::Move { t, .. }
            | MacroEvent::Up { t, .. }
            | MacroEvent::Mouse { t, .. }
            | MacroEvent::Key { t, .. } => *t,
        }
    }
}

/// `_point(v)`: `(float(v[0]), float(v[1]))`; `None` if `v` is not a pair of numbers.
fn point(v: &Value) -> Option<(f64, f64)> {
    let a = v.as_array()?;
    Some((to_f64(a.first()?)?, to_f64(a.get(1)?)?))
}

/// (start, end, seconds) of a swipe step: {"swipe": [[x0, y0], [x1, y1]], "secs": 0.2}
/// (also the flat form [x0, y0, x1, y1, secs]). Missing numbers read as 0 (Python would raise).
pub fn swipe_points(step: &Value) -> ((f64, f64), (f64, f64), f64) {
    let empty = Vec::new();
    let v = step.get("swipe").and_then(Value::as_array).unwrap_or(&empty);
    let secs = float(step, "secs", 0.2);
    if v.first().is_some_and(Value::is_array) {
        return (
            point(&v[0]).unwrap_or((0.0, 0.0)),
            v.get(1).and_then(point).unwrap_or((0.0, 0.0)),
            secs,
        );
    }
    let n = |k: usize| v.get(k).and_then(to_f64).unwrap_or(0.0);
    let secs = if v.len() > 4 { n(4) } else { secs };
    ((n(0), n(1)), (n(2), n(3)), secs)
}

/// One key press plays a sequence of steps, one after another.
///
/// steps (positions are screen fractions like every other control):
///   {"tap": [x, y]}                                a short tap
///   {"taps": [[x, y], [x, y]]}                     several points at the same moment (crouch + shield)
///   {"hold": [x, y, seconds]}                      press and hold
///   {"swipe": [[x0, y0], [x1, y1]], "secs": 0.2}   press, slide, lift
///   {"wait": seconds}
///   {"key": "2", "action": "press", "secs": 0.05}  act as if another key were pressed ("down" / "up"
///                                                  too: key down / key up)
///   {"mouse": "toggle" | "look" | "free"}          switch mouse look
///   {"mouse": "fresh"}                             (v29.1) land a fresh camera finger now (`Mapper::fresh_camera`)
///   {"track": [[t, "d"|"m"|"u", finger, x, y], ...]}  recorded touches (F9 recorder), t from the step start
/// play: "once" (default), "repeat" (again and again while the key is held),
///       "toggle" (a press starts repeating, the next press stops).
/// release_steps: played when the key is let go.
///
/// A step that cannot be read (a "tap" that is not a pair of numbers ...) is skipped; Python raises.
pub struct Macro {
    pub d: Value,
    pub profile_index: usize,
    /// macro finger -> pointer id on the phone (insertion ordered, like the Python dict)
    pub fingers: Vec<(FingerId, usize)>,
    pub queue: VecDeque<MacroEvent>,
    pub looping: bool,
    /// keys this macro pressed and has not let go yet
    pub keys_down: Vec<String>,
    pub round: i64,
    pub round_start: f64,
}

impl Macro {
    pub fn new(d: Value, profile_index: usize) -> Macro {
        Macro {
            d,
            profile_index,
            fingers: Vec::new(),
            queue: VecDeque::new(),
            looping: false,
            keys_down: Vec::new(),
            round: 0,
            round_start: 0.0,
        }
    }

    pub fn busy(&self) -> bool {
        !self.queue.is_empty() || self.looping
    }

    /// "once", "repeat" or "toggle".
    pub fn play(&self) -> &'static str {
        let mode = string(&self.d, "play", "once");
        PLAY_MODES.iter().copied().find(|p| *p == mode).unwrap_or("once")
    }

    pub fn bound_keys(&self) -> Vec<String> {
        key_name(&self.d, "key").into_iter().collect()
    }

    pub fn on_key(m: &mut Mapper, i: usize, _key: &str, down: bool, now: f64) {
        let mode = m.macro_at(i).play();
        if mode == "toggle" {
            if down {
                if m.macro_at(i).looping {
                    Macro::stop(m, i, now);
                } else {
                    m.macro_mut(i).looping = true;
                    Macro::begin(m, i, now);
                }
            }
            return;
        }
        if mode == "repeat" {
            let looping = m.macro_at(i).looping;
            if down && !looping {
                m.macro_mut(i).looping = true;
                Macro::begin(m, i, now);
            } else if !down && looping {
                Macro::stop(m, i, now);
                Macro::release_steps(m, i, now);
            }
            return;
        }
        if down && m.macro_at(i).queue.is_empty() {
            Macro::begin(m, i, now);
        } else if !down {
            Macro::release_steps(m, i, now);
        }
    }

    /// Start a round of the steps (`_begin`; the editor's Test button calls it too).
    pub fn begin(m: &mut Mapper, i: usize, now: f64) {
        let mac = m.macro_at(i);
        let round = mac.round + 1;
        let steps = mac.d.get("steps").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let queue = Macro::schedule(steps, now, round);
        let mac = m.macro_mut(i);
        mac.round = round;
        mac.round_start = now;
        mac.queue = queue.into();
        Macro::tick(m, i, now);
    }

    fn release_steps(m: &mut Mapper, i: usize, now: f64) {
        let mac = m.macro_at(i);
        if mac.d.get("release_steps").is_some_and(truthy) {
            // key-up steps: after whatever is still playing
            let start = match mac.queue.back() {
                Some(last) => now.max(last.t()),
                None => now,
            };
            let round = mac.round + 1;
            let steps = mac.d.get("release_steps").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            let queue = Macro::schedule(steps, start, round);
            let mac = m.macro_mut(i);
            mac.round = round;
            mac.queue.extend(queue);
            Macro::tick(m, i, now);
        }
    }

    /// Timed events: down / move / up / mouse / key. Fingers are `(round, step, n)` tuples.
    pub fn schedule(steps: &[Value], start: f64, round_id: i64) -> Vec<MacroEvent> {
        let mut t = start;
        let mut q: Vec<MacroEvent> = Vec::new();
        for (n, step) in steps.iter().enumerate() {
            let f = |k: i64| -> FingerId { (round_id, n, k) };
            if let Some(v) = step.get("tap") {
                let Some((x, y)) = point(v) else { continue };
                q.push(MacroEvent::Down { t, finger: f(0), x, y });
                q.push(MacroEvent::Up { t: t + TAP_SECONDS, finger: f(0) });
                t += TAP_SECONDS;
            } else if let Some(v) = step.get("taps") {
                for (k, pt) in v.as_array().map_or(&[][..], Vec::as_slice).iter().enumerate() {
                    let Some((x, y)) = point(pt) else { continue };
                    q.push(MacroEvent::Down { t, finger: f(k as i64), x, y });
                    q.push(MacroEvent::Up { t: t + TAP_SECONDS, finger: f(k as i64) });
                }
                t += TAP_SECONDS;
            } else if let Some(v) = step.get("hold") {
                // x, y, secs = (list(step["hold"]) + [0.2])[:3]
                let Some(a) = v.as_array() else { continue };
                let (Some(x), Some(y)) = (a.first().and_then(to_f64), a.get(1).and_then(to_f64)) else { continue };
                let secs = a.get(2).map_or(Some(0.2), to_f64).unwrap_or(0.2).max(0.01);
                q.push(MacroEvent::Down { t, finger: f(0), x, y });
                q.push(MacroEvent::Up { t: t + secs, finger: f(0) });
                t += secs;
            } else if step.get("swipe").is_some() {
                let ((x0, y0), (x1, y1), secs) = swipe_points(step);
                let secs = secs.max(0.01);
                q.push(MacroEvent::Down { t, finger: f(0), x: x0, y: y0 });
                let parts = 2.max((secs / SWIPE_STEP_SECONDS) as i64);
                for i in 1..=parts {
                    let k = i as f64 / parts as f64;
                    q.push(MacroEvent::Move { t: t + secs * k, finger: f(0), x: x0 + (x1 - x0) * k, y: y0 + (y1 - y0) * k });
                }
                q.push(MacroEvent::Up { t: t + secs + TAP_SECONDS / 2.0, finger: f(0) }); // rest at the end before lifting
                t += secs + TAP_SECONDS / 2.0;
            } else if let Some(v) = step.get("wait") {
                let Some(w) = to_f64(v) else { continue };
                t += w.max(0.0);
            } else if let Some(v) = step.get("mouse") {
                // "toggle" | "look" | "free": switch mouse look
                q.push(MacroEvent::Mouse { t, mode: v.as_str().unwrap_or("").to_string() });
            } else if let Some(name) = key_name(step, "key") {
                let action = string(step, "action", "press");
                if action == "press" || action == "down" {
                    q.push(MacroEvent::Key { t, name: name.clone(), down: true });
                }
                if action == "press" {
                    t += float(step, "secs", TAP_SECONDS).max(0.01);
                }
                if action == "press" || action == "up" {
                    q.push(MacroEvent::Key { t, name, down: false });
                }
            } else if let Some(v) = step.get("track") {
                let mut end = 0.0f64;
                for ev in v.as_array().map_or(&[][..], Vec::as_slice) {
                    let Some(a) = ev.as_array() else { continue };
                    let Some(dt) = a.first().and_then(to_f64) else { continue };
                    let act = a.get(1).and_then(Value::as_str).unwrap_or("");
                    let fid = a.get(2).and_then(to_f64).unwrap_or(0.0) as i64;
                    let xy = || Some((to_f64(a.get(3)?)?, to_f64(a.get(4)?)?));
                    match act {
                        "d" => {
                            if let Some((x, y)) = xy() {
                                q.push(MacroEvent::Down { t: t + dt, finger: f(fid), x, y });
                            }
                        }
                        "m" => {
                            if let Some((x, y)) = xy() {
                                q.push(MacroEvent::Move { t: t + dt, finger: f(fid), x, y });
                            }
                        }
                        "u" => q.push(MacroEvent::Up { t: t + dt, finger: f(fid) }),
                        _ => {}
                    }
                    end = end.max(dt);
                }
                t += end;
            }
        }
        // stable: same-time events keep their order
        q.sort_by(|a, b| a.t().partial_cmp(&b.t()).unwrap_or(std::cmp::Ordering::Equal));
        q
    }

    pub fn tick(m: &mut Mapper, i: usize, now: f64) {
        let was_running = !m.macro_at(i).queue.is_empty();
        Macro::run(m, i, now);
        let mac = m.macro_at(i);
        if mac.queue.is_empty() && mac.looping {
            // next round, but never sooner than MIN_LOOP_SECONDS after the last one began
            if now >= mac.round_start + MIN_LOOP_SECONDS {
                Macro::begin(m, i, now);
            }
            return;
        }
        if was_running && mac.queue.is_empty() && crate::jv::boolean(&mac.d, "recenter_camera", false) {
            m.recenter_camera(now); // e.g. after opening the scope: aim from a fresh drag
        }
    }

    fn run(m: &mut Mapper, i: usize, now: f64) {
        loop {
            let mac = m.macro_mut(i);
            match mac.queue.front() {
                Some(e) if e.t() <= now => {}
                _ => break,
            }
            let Some(event) = mac.queue.pop_front() else { break };
            match event {
                MacroEvent::Mouse { mode, .. } => {
                    if mode == "fresh" {
                        // v29.1: a fresh camera finger now (e.g. right after the macro's fire taps: the game stops
                        // following a camera finger that was down while fire buttons were pressed on top of it)
                        m.fresh_camera(now);
                    } else {
                        let on = if mode == "toggle" { !m.look_mode } else { mode == "look" };
                        m.set_look_mode(on, now);
                    }
                }
                MacroEvent::Key { name, down, .. } => {
                    if m.macro_at(i).bound_keys().contains(&name) {
                        continue; // a macro never presses its own key
                    }
                    let mac = m.macro_mut(i);
                    if down {
                        if !mac.keys_down.contains(&name) {
                            mac.keys_down.push(name.clone());
                        }
                    } else {
                        mac.keys_down.retain(|k| *k != name);
                    }
                    m.key(name.as_str(), down, now);
                }
                MacroEvent::Down { finger, x, y, .. } => {
                    let old = Macro::fingers_pop(m.macro_mut(i), finger);
                    if let Some(old) = old {
                        m.finger_up(old);
                    }
                    let (px, py) = m.to_px(x, y);
                    let name = m.control_name(i);
                    if let Some(pid) = m.finger_down(px, py, &name) {
                        Macro::fingers_set(m.macro_mut(i), finger, pid);
                    }
                }
                MacroEvent::Move { finger, x, y, .. } => {
                    let pid = m.macro_at(i).fingers.iter().find(|(f, _)| *f == finger).map(|(_, p)| *p);
                    if let Some(pid) = pid {
                        let (px, py) = m.to_px(x, y);
                        m.finger_move(pid, px, py, true);
                    }
                }
                MacroEvent::Up { finger, .. } => {
                    if let Some(pid) = Macro::fingers_pop(m.macro_mut(i), finger) {
                        m.finger_up(pid);
                    }
                }
            }
        }
    }

    fn fingers_pop(mac: &mut Macro, finger: FingerId) -> Option<usize> {
        let at = mac.fingers.iter().position(|(f, _)| *f == finger)?;
        Some(mac.fingers.remove(at).1)
    }

    fn fingers_set(mac: &mut Macro, finger: FingerId, pid: usize) {
        match mac.fingers.iter_mut().find(|(f, _)| *f == finger) {
            Some(slot) => slot.1 = pid,
            None => mac.fingers.push((finger, pid)),
        }
    }

    pub fn stop(m: &mut Mapper, i: usize, now: f64) {
        let mac = m.macro_mut(i);
        mac.queue.clear();
        mac.looping = false;
        let fingers = std::mem::take(&mut mac.fingers);
        for (_, pid) in fingers {
            m.finger_up(pid);
        }
        let names = m.macro_at(i).keys_down.clone();
        for name in names {
            m.macro_mut(i).keys_down.retain(|k| *k != name);
            m.key(name.as_str(), false, now);
        }
    }

    pub fn release(m: &mut Mapper, i: usize) {
        let now = m.now;
        Macro::stop(m, i, now);
    }
}
