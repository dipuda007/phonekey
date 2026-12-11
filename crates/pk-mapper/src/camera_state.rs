//! What the finger that mouse look drives feels like to the game right now (`Mapper::camera_state`): for the X-ray
//! panel's camera gain meter and the v28 camera research (`v28/research/feel.md`).
//!
//! The game turns the camera more per finger pixel the farther the finger is from where it landed. Measured on the
//! tester's phone (Redmi Note 12 Pro, 2400 x 1080, a training map, tools/measure_camera.py, 2026-09-26):
//! 3.24 * (1 + d / 123) image px per finger px, d = the finger's sideways distance from its landing point, for
//! d >= 35 px. A new touch first loses ~20-25 px to the game's dead zone (frames identical for 0-20 px), so for d under
//! ~35 px the law is an extrapolation: the game has not turned at all for the first 20-25 px of a fresh touch.
//! PhoneKey's long-drag fix (the look control's "far_curve") divides the finger's sideways steps by a damping that grows
//! with the same distance; when the damping grows more slowly than the game's gain, the camera speeds up as a drag goes
//! on ("net gain" above 1).

use pk_base::curves::CurveFn;

use crate::{Dragger, MEASURED_DAMPING, Mapper};

/// The finger mouse look drives right now: the camera finger, or the aiming fire finger while a fire button with
/// `aim_drag` is held (the game's gain law holds for fire-button drags too: measured 0.95-1.00 of the camera's turn
/// per px, 2026-11-10). With no such finger down, `down` is false, the distances are 0 and the gains are 1 (what the
/// next fresh touch starts with).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CameraState {
    /// a camera (mouse look) finger is down
    pub down: bool,
    /// that finger's distance from where it landed, in screen pixels (signed: + right / down)
    pub dist_x_px: f64,
    pub dist_y_px: f64,
    /// The game's turn per pixel there relative to a fresh touch (measured: 1 + |dx| / 123 on the 2400 px wide phone;
    /// `game_gain`)
    pub game_gain: f64,
    /// what PhoneKey's long-drag fix divides movement by there (1 = none)
    pub damping: f64,
    /// game_gain / damping: above 1 the camera turns faster than near the landing point
    pub net_gain: f64,
    /// camera re-lands since the mapper started: every time PhoneKey lifted a dragged finger (camera or aiming fire
    /// finger) and landed it again (`Reland::total`). The tester's own look-mode toggles are not counted.
    pub relands: u32,
}

/// The game's turn per finger pixel at `dist_x_px` sideways from the finger's landing point, relative to a fresh
/// touch: 1 + d / 123 on the tester's 2400 px wide phone, i.e. 1 + 19.5 * d / width (MEASURED_DAMPING), assuming the
/// game measures the distance in screen widths like the long-drag fix does. Measured for d >= 35 px; below that the
/// game's dead zone (the first ~20-25 px of a new touch turn nothing) makes the real turn smaller than this.
pub fn game_gain(dist_x_px: f64, width: f64) -> f64 {
    1.0 + MEASURED_DAMPING * dist_x_px.abs() / width.max(1.0)
}

/// What a far curve divides a sideways step by after `total` px of sideways movement since the landing: 1 / the
/// curve's slope there.
fn curve_damping(curve: CurveFn, total: f64, width: f64) -> f64 {
    let t = total.abs();
    let (lo, hi) = ((t - 0.5).max(0.0), t + 0.5);
    let slope = (curve(hi, width) - curve(lo, width)) / (hi - lo);
    if slope > 1e-9 { 1.0 / slope } else { 1.0 }
}

impl Dragger {
    /// What this finger's long-drag fix divides a sideways step by where it is now (1 = none): the same numbers
    /// `step` uses (`far_damping`, or the slope of the `curve`).
    pub fn damping(&self, width: f64) -> f64 {
        if let Some(curve) = self.curve {
            curve_damping(curve, self.total_x, width)
        } else if self.far_damping > 0.0 {
            1.0 + self.far_damping * (self.px - self.land_x).abs() / width.max(1.0)
        } else {
            1.0
        }
    }
}

impl Mapper {
    /// The state of the finger mouse look drives right now ([`CameraState`]). Cheap; reads only.
    pub fn camera_state(&self) -> CameraState {
        let w = self.fingers.w;
        let mut s = CameraState {
            down: false,
            dist_x_px: 0.0,
            dist_y_px: 0.0,
            game_gain: 1.0,
            damping: 1.0,
            net_gain: 1.0,
            relands: u32::try_from(self.relands.total()).unwrap_or(u32::MAX),
        };
        let (dx, dy, damping) = if let Some(a) = self.active_aim() {
            let f = &self.tap(a).finger;
            if f.pid.is_none() {
                return s;
            }
            (f.px - f.land_x, f.py - f.land_y, f.damping(w))
        } else {
            let Some(look) = self.look_ref() else { return s };
            let f = &look.finger;
            if f.pid.is_none() {
                return s;
            }
            (f.px - f.land_x, f.py - f.land_y, f.damping(w))
        };
        s.down = true;
        s.dist_x_px = dx;
        s.dist_y_px = dy;
        s.game_gain = game_gain(dx, w);
        s.damping = damping;
        s.net_gain = s.game_gain / damping;
        s
    }
}
