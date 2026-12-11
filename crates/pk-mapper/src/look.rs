//! `Look`: mouse movement drags a finger around an anchor point, like swiping the camera.

use pk_base::curves::CurveFn;
use serde_json::Value;

use crate::jv::{boolean, control_name, float, float_or};
use crate::{Dragger, IDLE_RELAND_TOTAL, IDLE_RELAND_X, IDLE_RELAND_Y, MEASURED_DAMPING, Mapper, RELAND_SETTLE_SECONDS, UNLIMITED_RANGE};

/// Mouse movement drags a finger around an anchor point, like swiping the camera.
///
/// `range` >= 1.0 means unlimited: the finger may cross the whole screen and only lands again
/// on the anchor near the screen edge. After the mouse rests a moment (about 90 ms) a finger that
/// has wandered off quietly lands back on the anchor too, so the next turn starts fresh.
/// `far_curve` / `far_damping` cancel a game's own speed-up of long drags ("long-drag fix").
pub struct Look {
    pub d: Value,
    pub profile_index: usize,
    pub finger: Dragger,
}

impl Look {
    pub fn new(d: Value, profile_index: usize) -> Look {
        let name = control_name(&d);
        let mut finger = Dragger::new(&name, false);
        finger.avoid_joystick = true;
        finger.land_wide = true; // only with Mapper::wide_relands on
        Look { d, profile_index, finger }
    }

    pub fn pid(&self) -> Option<usize> {
        self.finger.pid
    }

    /// Mouse look drives this control.
    pub fn active(&self) -> bool {
        self.finger.pid.is_some()
    }

    pub fn busy(&self) -> bool {
        self.finger.pending()
    }

    /// Long-drag fix: "measured" (the strength measured on a phone, MEASURED_DAMPING), "custom" (`far_damping`) or
    /// "off". A profile without the setting uses `far_damping` when it has one.
    pub fn curve_name(&self) -> &'static str {
        match self.d.get("far_curve").and_then(Value::as_str) {
            Some("measured") => "measured",
            Some("off") => "off",
            _ => {
                if float_or(&self.d, "far_damping", 0.0) > 0.0 {
                    "custom"
                } else {
                    "off"
                }
            }
        }
    }

    /// (curve, damping strength) for a finger that drags with the mouse.
    pub fn drag_fix(&self) -> (Option<CurveFn>, f64) {
        match self.curve_name() {
            "measured" => (None, float_or(&self.d, "measured_damping", MEASURED_DAMPING)),
            "custom" => (None, float_or(&self.d, "far_damping", 0.0).max(0.0)),
            _ => (None, 0.0),
        }
    }

    /// (sens x, sens y).
    pub fn sens(&self) -> (f64, f64) {
        // d["sens_x"], d["sens_y"]: a normalized profile always has them (1.0 is the default)
        (float(&self.d, "sens_x", 1.0), float(&self.d, "sens_y", 1.0))
    }

    /// "While firing": multipliers on the camera sensitivity while a fire button aims (`fire_sens_x`, `fire_sens_y`,
    /// 1.0 = the same). Read live, like the sensitivity.
    pub fn fire_sens(&self) -> (f64, f64) {
        let f = |k: &str| float_or(&self.d, k, 1.0).max(0.01);
        (f("fire_sens_x"), f("fire_sens_y"))
    }

    /// The finger is off the screen: a game drops it when another one lands (`Mapper::before_finger_lands`).
    pub fn off_screen(&self, m: &Mapper) -> bool {
        let f = &self.finger;
        !m.inside(f.px, f.py, 1.0)
    }

    pub fn range_px(&self, m: &Mapper) -> f64 {
        let r = float(&self.d, "range", 1.0);
        if r >= UNLIMITED_RANGE { f64::INFINITY } else { (r * m.short()).max(8.0) }
    }

    /// Far enough from the landing point to be worth landing again while the mouse rests.
    pub fn wandered(&self, m: &Mapper) -> bool {
        let f = &self.finger;
        let (dx, dy) = ((f.px - f.land_x).abs(), (f.py - f.land_y).abs());
        if dx > IDLE_RELAND_X * m.fingers.w || dy > IDLE_RELAND_Y * m.fingers.h || !m.inside(f.px, f.py, 1.0) {
            return true;
        }
        if f.curve.is_some() && f.total_x.abs() > IDLE_RELAND_TOTAL * m.fingers.w {
            return true;
        }
        dx.hypot(dy) > self.range_px(m) * 0.25 // small circle: its edge is near
    }

    pub fn engage(m: &mut Mapper, i: usize, now: f64) {
        let look = m.look_at(i);
        let start_kick = float_or(&look.d, "start_kick", 0.0).max(0.0);
        // (re)landing on the anchor: movement during the next frame is kept, not lost
        // Unlimited range + "offscreen": the finger slides past the screen edge instead of lifting.
        let unbounded = float(&look.d, "range", 1.0) >= UNLIMITED_RANGE && boolean(&look.d, "offscreen", true);
        let (curve, far_damping) = look.drag_fix();
        {
            let f = &mut m.look_at_mut(i).finger;
            f.unbounded = unbounded;
            f.curve = curve;
            f.far_damping = far_damping;
            f.start_kick = start_kick;
        }
        let (ax, ay) = m.control_center(i);
        m.with_finger(i, |f, m| f.start(m, ax, ay, now));
        m.look_at_mut(i).finger.hold(now + RELAND_SETTLE_SECONDS);
        if m.steady {
            // v30.3: Ctrl / a Fire release lands a fresh finger: its first move jumps the game's dead zone too
            m.look_at_mut(i).finger.kick_due = m.reland_dead_zone_px;
            m.steady_flick = false;
        }
    }

    /// v30.3: the finger is farther than STEADY_REFRESH_PX from where it landed (any direction).
    pub fn drifted(&self, m: &Mapper) -> bool {
        let f = &self.finger;
        (f.px - f.land_x).hypot(f.py - f.land_y) > crate::STEADY_REFRESH_PX * m.short() / crate::REFERENCE_SHORT_SIDE
    }

    /// `disengage` (Python also calls it `release`).
    pub fn disengage(m: &mut Mapper, i: usize) {
        m.with_finger(i, |f, m| f.stop(m));
    }

    pub fn add(&mut self, dx: f64, dy: f64, now: f64) {
        self.finger.add(dx, dy, now);
    }

    pub fn tick(m: &mut Mapper, i: usize, now: f64) {
        let look = m.look_at(i);
        let invert_y = boolean(&look.d, "invert_y", false);
        if look.finger.pid.is_none() {
            return;
        }
        let (ax, ay) = m.control_center(i);
        if m.steady_flick_ended(now) && look.drifted(m) && now >= look.finger.hold_until {
            // v30.3: the flick slowed down with the finger far out: the aim that follows starts on a fresh finger (the
            // movement of this moment is carried over, the next move jumps the dead zone)
            m.steady_flick = false;
            m.relands.rest += 1;
            let kick = m.reland_dead_zone_px;
            m.with_finger(i, |f, m| {
                f.go_home(m, ax, ay, now);
                f.kick_due = kick;
            });
            return;
        }
        if m.steady_flick_ended(now) {
            m.steady_flick = false; // slowed down near the landing point: nothing to do
        }
        let look = m.look_at(i);
        if look.finger.pending() {
            let rng = look.range_px(m);
            let (sx, sy) = look.sens();
            m.with_finger(i, |f, m| f.step(m, now, ax, ay, rng, sx, sy, invert_y));
        } else if now >= look.finger.hold_until
            && ((now - look.finger.last_motion > m.recenter_s && look.wandered(m))
                || (m.steady && now - look.finger.last_motion > crate::STEADY_REST_SECONDS && look.drifted(m)))
        {
            // The mouse is resting: land back on the anchor now, so the next turn starts fresh.
            m.relands.rest += 1;
            // v29.1: and the first movement after it jumps over the game's dead zone (many games ignore the first 20-25
            // px of a new touch), like a wall re-land, so the turn after a pause (a sniper shot) starts at once
            let kick = m.reland_dead_zone_px;
            m.with_finger(i, |f, m| {
                f.go_home(m, ax, ay, now);
                f.kick_due = kick;
            });
        }
    }
}
