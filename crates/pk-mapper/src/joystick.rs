//! `Joystick`: four direction keys drag one finger from the stick center toward the pressed direction.

use std::collections::HashSet;

use serde_json::Value;

use crate::jv::{float, key_name};
use crate::{JOYSTICK_ACTIVATION_SECONDS, Mapper};

/// Four direction keys drag one finger from the stick center toward the pressed direction.
pub struct Joystick {
    pub d: Value,
    pub profile_index: usize,
    pub pid: Option<usize>,
    pub held: HashSet<String>,
    pub activate_at: Option<f64>,
    /// the finger rests on the stick's centre until then (all direction keys up: `Mapper::stick_rest_s`)
    pub rest_until: Option<f64>,
}

impl Joystick {
    pub fn new(d: Value, profile_index: usize) -> Joystick {
        Joystick {
            d,
            profile_index,
            pid: None,
            held: HashSet::new(),
            activate_at: None,
            rest_until: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.activate_at.is_some() || self.rest_until.is_some()
    }

    pub fn bound_keys(&self) -> Vec<String> {
        ["up", "left", "down", "right", "modifier_key"].iter().filter_map(|k| key_name(&self.d, k)).collect()
    }

    pub fn on_key(m: &mut Mapper, i: usize, key: &str, down: bool, now: f64) {
        let j = m.joystick_mut(i);
        if down {
            j.held.insert(key.to_string());
        } else {
            j.held.remove(key);
        }
        Joystick::update(m, i, now, false);
    }

    pub fn tick(m: &mut Mapper, i: usize, now: f64) {
        if m.joystick(i).activate_at.is_some_and(|at| now >= at) {
            m.joystick_mut(i).activate_at = None;
            Joystick::update(m, i, now, true);
        }
        if m.joystick(i).rest_until.is_some_and(|at| now >= at) {
            m.joystick_mut(i).rest_until = None;
            if m.joystick(i).knob() == (0, 0) {
                Joystick::lift(m, i);
            }
        }
    }

    pub fn release(m: &mut Mapper, i: usize) {
        m.joystick_mut(i).held.clear();
        Joystick::lift(m, i);
    }

    /// (dx, dy) of the pressed directions: -1, 0 or 1 each.
    pub fn knob(&self) -> (i32, i32) {
        let has = |k: &str| i32::from(key_name(&self.d, k).is_some_and(|name| self.held.contains(&name)));
        (has("right") - has("left"), has("down") - has("up"))
    }

    fn update(m: &mut Mapper, i: usize, now: f64, first: bool) {
        let (dx, dy) = m.joystick(i).knob();
        if dx == 0 && dy == 0 {
            if m.stick_rest_s > 0.0 && m.captured() && m.joystick(i).pid.is_some() {
                Joystick::rest(m, i, now);
            } else {
                Joystick::lift(m, i);
            }
            return;
        }
        // a direction again while the finger rests: the same finger moves (no new landing, no activation wait)
        let resting = m.joystick_mut(i).rest_until.take().is_some();
        let first = first || resting;
        let j = m.joystick(i);
        let mut scale = 1.0;
        if let Some(modifier) = key_name(&j.d, "modifier_key")
            && j.held.contains(&modifier)
        {
            scale = float(&j.d, "modifier_scale", 0.5);
        }
        let (dx, dy) = (f64::from(dx), f64::from(dy));
        let length = dx.hypot(dy);
        let r = float(&j.d, "radius", 0.13) * m.short() * scale;
        let (cx, cy) = m.control_center(i);
        let (tx, ty) = (cx + dx / length * r, cy + dy / length * r);
        let Some(pid) = m.joystick(i).pid else {
            // Land on the stick first and move a moment later: the game then always sees a clean joystick touch
            // instead of a fast swipe.
            let name = m.control_name(i);
            let pid = m.stick_down(cx, cy, &name);
            let j = m.joystick_mut(i);
            j.pid = pid;
            if pid.is_some() {
                j.activate_at = Some(now + JOYSTICK_ACTIVATION_SECONDS);
            }
            return;
        };
        if m.joystick(i).activate_at.is_some() {
            return; // still landing; tick() moves it
        }
        if first {
            // An intermediate step makes games register a drag rather than a tap.
            m.finger_move(pid, cx + (tx - cx) * 0.4, cy + (ty - cy) * 0.4, true);
        }
        m.finger_move(pid, tx, ty, true);
    }

    /// All direction keys are up: the finger goes back to the stick's centre (the character stops, as when it lifts)
    /// and stays down `Mapper::stick_rest_s`, then lifts (`tick`).
    ///
    /// The tester's four F10 files of 2026-11-19 (18:51, 19:04:09, 19:04:50, 19:15:27; PhoneKey 25.1 and 25.2): every
    /// time the mouse started driving the stick, Left Shift (a held button on the left half at 0.07, 0.49) had been
    /// pressed 25 to 65 ms after the last direction key was let go, so it landed while the game's floating stick had
    /// no finger, and the camera finger was on the left half when it lifted or got there soon after. Ten of the eleven
    /// Left Shift presses in the files came 25 to 305 ms after the stick lifted. With the stick finger resting there,
    /// the stick is held when they land. Why the game then hands the stick to the camera finger is not known, and what
    /// sits at (0.07, 0.49) in a match is not checked. Only while mouse look is on (in a match): in menus the stick's
    /// spot may be a button.
    fn rest(m: &mut Mapper, i: usize, now: f64) {
        let rest = m.stick_rest_s;
        let (cx, cy) = m.control_center(i);
        let j = m.joystick_mut(i);
        j.rest_until = Some(now + rest);
        if j.activate_at.is_some() {
            return; // still landing on the centre: it simply never moves
        }
        if let Some(pid) = j.pid {
            m.finger_move(pid, cx, cy, true);
        }
    }

    fn lift(m: &mut Mapper, i: usize) {
        let j = m.joystick_mut(i);
        j.activate_at = None;
        j.rest_until = None;
        if let Some(pid) = j.pid.take() {
            m.finger_up(pid);
        }
    }
}
