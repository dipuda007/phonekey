//! `Tap`: a key held = a finger held on a point.

use serde_json::Value;

use crate::jv::{boolean, control_name, float, float_or, int_or, key_name, string};
use crate::{Dragger, Mapper, MAX_REPEAT_RATE, TAP_SECONDS, WAIT_AFTER_SHOOT_SECONDS};

/// Key held = finger held on a point.
///
/// Modes: hold, tap (short press), toggle, repeat (tap `rate` times per second while the key
/// is held, or `repeat_count` times if that is above 0).
/// With `aim_drag` (hold mode), mouse movement drags the held finger while mouse look is on:
/// the way shooters aim when you drag the fire button.
pub struct Tap {
    pub d: Value,
    pub profile_index: usize,
    pub finger: Dragger,
    pub release_at: Option<f64>,
    pub repeat_next: Option<f64>,
    pub repeat_left: i64,
}

impl Tap {
    pub fn new(d: Value, profile_index: usize) -> Tap {
        let finger = Dragger::new(&control_name(&d), false);
        Tap { d, profile_index, finger, release_at: None, repeat_next: None, repeat_left: 0 }
    }

    pub fn pid(&self) -> Option<usize> {
        self.finger.pid
    }

    /// `bool(d.get("aim_drag")) and d.get("mode", "hold") == "hold"`
    pub fn aims(&self) -> bool {
        boolean(&self.d, "aim_drag", false) && string(&self.d, "mode", "hold") == "hold"
    }

    pub fn busy(&self) -> bool {
        self.release_at.is_some() || self.repeat_next.is_some() || self.finger.pending()
    }

    pub fn bound_keys(&self) -> Vec<String> {
        key_name(&self.d, "key").into_iter().collect()
    }

    pub fn on_key(m: &mut Mapper, i: usize, _key: &str, down: bool, now: f64) {
        let mode = string(&m.tap(i).d, "mode", "hold").to_string();
        if mode == "repeat" {
            let count = int_or(&m.tap(i).d, "repeat_count", 0);
            if down {
                let t = m.tap_mut(i);
                t.repeat_left = count;
                t.repeat_next = Some(now);
                Tap::tick(m, i, now);
            } else if count <= 0 {
                m.tap_mut(i).repeat_next = None;
                Tap::lift(m, i);
            }
            return;
        }
        if mode == "hold" {
            if down {
                Tap::press(m, i, now);
            } else {
                Tap::lift(m, i);
                Tap::recenter(m, i, now);
            }
            return;
        }
        if !down {
            return;
        }
        if mode == "tap" {
            Tap::lift(m, i);
            Tap::press(m, i, now);
            m.tap_mut(i).release_at = Some(now + TAP_SECONDS);
        } else if mode == "toggle" {
            if m.tap(i).pid().is_some() {
                Tap::lift(m, i);
            } else {
                Tap::press(m, i, now);
            }
        }
    }

    pub fn tick(m: &mut Mapper, i: usize, now: f64) {
        if m.tap(i).release_at.is_some_and(|at| now >= at) {
            Tap::lift(m, i);
            if m.tap(i).d.get("mode").and_then(Value::as_str) == Some("tap") {
                Tap::recenter(m, i, now);
            }
        }
        if let Some(next) = m.tap(i).repeat_next.filter(|&next| now >= next) {
            let rate = float(&m.tap(i).d, "rate", 15.0);
            let period = 1.0 / MAX_REPEAT_RATE.min(rate.max(1.0));
            Tap::lift(m, i);
            Tap::press(m, i, now);
            let t = m.tap_mut(i);
            t.release_at = Some(now + period / 2.0);
            t.repeat_next = Some((next + period).max(now + period / 2.0));
            if t.repeat_left > 0 {
                t.repeat_left -= 1;
                if t.repeat_left == 0 {
                    t.repeat_next = None;
                }
            }
        }
        if m.tap(i).finger.pending() {
            if !m.tap(i).finger.avoid_territory && m.tap(i).aims() && m.captured() {
                // held since before mouse look came on: it aims now, so it drags like an aiming finger
                Tap::configure(m, i, true);
            }
            let (rng, sx, sy, inv) = m.aim_params();
            let (ax, ay) = m.control_center(i);
            m.with_finger(i, |f, m| f.step(m, now, ax, ay, rng, sx, sy, inv));
        }
    }

    pub fn release(m: &mut Mapper, i: usize) {
        m.tap_mut(i).repeat_next = None;
        Tap::lift(m, i);
    }

    fn press(m: &mut Mapper, i: usize, now: f64) {
        if m.tap(i).pid().is_some() {
            return;
        }
        let aiming = m.tap(i).aims() && m.captured();
        Tap::configure(m, i, aiming);
        let (ax, ay) = m.control_center(i);
        m.with_finger(i, |f, m| f.start(m, ax, ay, now));
        if aiming {
            // The game sees a clean fire press first, then the drag (aim) begins.
            // Mouse movement in the meantime is kept and paid out after the wait.
            m.tap_mut(i).finger.hold(now + WAIT_AFTER_SHOOT_SECONDS);
        }
    }

    /// How the finger drags: like the camera finger when it aims, not at all otherwise.
    fn configure(m: &mut Mapper, i: usize, aiming: bool) {
        let unbounded = aiming && m.look_unbounded();
        // aiming drags speed up in many games like camera drags: same fix, and the same nudge past the game's dead zone
        // on the first sideways move
        let (curve, far_damping, start_kick) = match m.look_ref() {
            Some(look) if aiming => {
                let (curve, damping) = look.drag_fix();
                (curve, damping, float_or(&look.d, "start_kick", 0.0).max(0.0))
            }
            _ => (None, 0.0, 0.0),
        };
        // A button that itself sits in the joystick zone / territory cannot keep out of it: every step would then count
        // as "went into the wall" and land the finger again (the button flickered while the mouse moved).
        let (ax, ay) = m.control_center(i);
        let keep_out_zone = aiming && !m.in_joystick_zone(ax, ay);
        let keep_out_territory = aiming && !m.in_joystick_territory(ax, ay);
        let gap = m.fire_reland_gap;
        let f = &mut m.tap_mut(i).finger;
        f.unbounded = unbounded;
        f.avoid_joystick = keep_out_zone;
        // the fire finger keeps out of the whole joystick territory: the game's stick may take a finger it finds
        // there when another finger lands (WASD while spraying), and this one cannot go home first without a fresh
        // fire press (owner issue C, 2026-11-10)
        f.avoid_territory = keep_out_territory;
        f.reland_gap = if aiming { gap } else { 0.0 };
        f.curve = curve;
        f.far_damping = far_damping;
        f.start_kick = start_kick;
    }

    fn lift(m: &mut Mapper, i: usize) {
        m.tap_mut(i).release_at = None;
        m.with_finger(i, |f, m| f.stop(m));
    }

    fn recenter(m: &mut Mapper, i: usize, now: f64) {
        // "recenter_camera": after this button (e.g. the scope), the camera starts a fresh drag
        if boolean(&m.tap(i).d, "recenter_camera", false) {
            m.recenter_camera(now);
        }
    }
}
