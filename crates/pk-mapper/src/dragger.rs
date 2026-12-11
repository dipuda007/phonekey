//! `Dragger`: a finger that follows mouse movement around an anchor point.

use pk_base::curves::CurveFn;

use crate::{
    CAMERA_GUARD_X, CATCHUP_SECONDS, CURVE_MAX_TOTAL, FAR_DAMPED_MAX_X, Mapper, SAFE_EDGE_X, SETTLE_SECONDS,
    REFERENCE_SHORT_SIDE, RELAND_SETTLE_SECONDS, STEP_TOLERANCE, UNBOUNDED_LIMIT_SCREENS, WIDE_RELAND_CLEARANCE,
    WIDE_RELAND_MIN_GAIN, WIDE_RELAND_RESERVE,
};

/// A finger that follows mouse movement around an anchor point.
///
/// It moves freely until it would pass the range (unlimited by default) or get close to the
/// screen edge. Then it lifts and lands on the anchor again, so the drag can go on forever.
/// Games ignore movement in the frame a finger lands, so the movement of that moment is kept
/// and sent one frame later instead of being lost.
/// Used by mouse look (the camera) and by fire buttons that aim while held.
///
/// The methods that need the mapper take it as `m` like the Python ones. The mapper runs them on a
/// dragger it has taken out of its control for the moment (`Mapper::with_finger`), which is why a
/// dragger that is mid-call reads as "no finger" to the mapper's "before a new finger lands" step:
/// that step skips the camera's own fingers anyway.
#[derive(Debug, Clone, Default)]
pub struct Dragger {
    pub owner: String,
    /// unbounded: the finger keeps sliding past the screen edge (a real finger cannot, an
    /// injected one can), so a turn never has to stop to lift and land again.
    pub unbounded: bool,
    /// Keep out of the joystick area: games hand any finger found there to the joystick.
    pub avoid_joystick: bool,
    /// Keep out of the whole joystick territory (`Mapper::in_joystick_territory`: also the strip left of
    /// JOYSTICK_TERRITORY_X). For an aiming fire finger: a finger that lands there becomes the stick (measured
    /// 2026-11-10), and a fire finger that is lifted and lands again needs a fresh fire press, so it never goes there.
    /// (A finger already down in the territory is not taken by the stick when another one lands: 12 of 12 trials.)
    pub avoid_territory: bool,
    /// > 0: sideways steps shrink by 1 + far_damping * (distance from the landing point / width)
    pub far_damping: f64,
    /// or a curve: sideways distance from the landing point = curve(total sideways movement, width)
    pub curve: Option<CurveFn>,
    /// sideways movement (phone px, before the curve) since this finger landed
    pub total_x: f64,
    /// The game ignores the first ~20 px of a new camera touch completely (measured 2026-09-28:
    /// frames identical for 0-20 px, turning from 20-25 px). The first sideways move of a fresh
    /// finger jumps this many extra px, which the game swallows, so turning starts at once (0 = off).
    pub start_kick: f64,
    /// px (on a 1080p screen) the first move of this finger jumps further the way it moves: PhoneKey landed it again
    /// in the middle of a movement (`Mapper::reland_dead_zone_px`); 0 = no jump
    pub kick_due: f64,
    /// seconds between the lift and the new landing when this finger lands again at a wall (0: at once). For a
    /// finger that holds a button: see FIRE_RELAND_GAP_SECONDS.
    pub reland_gap: f64,
    /// the camera's finger (`Look`): with `Mapper::wide_relands` on, a wall re-land in a sideways turn may land away
    /// from the anchor (`wide_landing`). A fire finger never does: it must land on its button.
    pub land_wide: bool,
    pub fresh: bool,
    pub pid: Option<usize>,
    pub px: f64,
    pub py: f64,
    /// where the current finger landed
    pub land_x: f64,
    pub land_y: f64,
    /// mouse counts not yet sent
    pub acc_x: f64,
    pub acc_y: f64,
    /// phone pixels held back while a new finger lands
    pub carry_x: f64,
    pub carry_y: f64,
    pub hold_until: f64,
    /// a hold is running; what builds up in it becomes backlog
    pub held: bool,
    /// phone pixels being paid out after a hold ...
    pub back_x: f64,
    pub back_y: f64,
    /// ... until this time
    pub back_until: f64,
    pub last_send: f64,
    pub last_motion: f64,
    /// v28 `Mapper::smooth_mouse`: mouse counts of the latest report still to be paid out ...
    pub ramp_x: f64,
    pub ramp_y: f64,
    /// ... paid up to this time so far ...
    pub ramp_paid: f64,
    /// ... and all of it by this time (`add_spread`)
    pub ramp_until: f64,
}

impl Dragger {
    pub fn new(owner: &str, unbounded: bool) -> Dragger {
        Dragger { owner: owner.to_string(), unbounded, last_send: -1.0, ..Dragger::default() }
    }

    pub fn pending(&self) -> bool {
        self.pid.is_some()
            && (self.acc_x != 0.0
                || self.acc_y != 0.0
                || self.carry_x != 0.0
                || self.carry_y != 0.0
                || self.back_x != 0.0
                || self.back_y != 0.0
                || self.ramp_x != 0.0
                || self.ramp_y != 0.0)
    }

    fn clear_ramp(&mut self) {
        self.ramp_x = 0.0;
        self.ramp_y = 0.0;
    }

    /// Hold movement back until `until` (a finger just landed); then pay it out smoothly.
    pub fn hold(&mut self, until: f64) {
        self.hold_until = until;
        self.held = true;
    }

    pub fn start(&mut self, m: &mut Mapper, ax: f64, ay: f64, now: f64) {
        if self.pid.is_none() {
            self.px = ax;
            self.py = ay;
            self.land_x = ax;
            self.land_y = ay;
            self.total_x = 0.0;
            self.fresh = true;
            self.kick_due = 0.0;
            self.pid = m.finger_down(ax, ay, &self.owner);
            self.acc_x = 0.0;
            self.acc_y = 0.0;
            self.carry_x = 0.0;
            self.carry_y = 0.0;
            self.back_x = 0.0;
            self.back_y = 0.0;
            self.clear_ramp();
            self.last_motion = now;
        }
    }

    pub fn stop(&mut self, m: &mut Mapper) {
        self.acc_x = 0.0;
        self.acc_y = 0.0;
        self.clear_ramp();
        self.carry_x = 0.0;
        self.carry_y = 0.0;
        self.back_x = 0.0;
        self.back_y = 0.0;
        self.hold_until = 0.0;
        self.held = false;
        self.kick_due = 0.0;
        if let Some(pid) = self.pid.take() {
            m.finger_up(pid);
        }
    }

    pub fn add(&mut self, dx: f64, dy: f64, now: f64) {
        self.acc_x += dx;
        self.acc_y += dy;
        self.last_motion = now;
    }

    /// v28 `Mapper::smooth_mouse`: like `add`, but the report's counts go out spread evenly over the next `window`
    /// seconds (the time until the mouse's next report) instead of in one step. What is left of the previous report
    /// joins this one, so nothing piles up when a report comes early. `window` <= 0 is `add`.
    ///
    /// Why (v28 research, research/feel.md): the tester's mouse reports every 8 ms (125 Hz) and each report went out as
    /// one MOVE, so the game's 30.25 Hz camera tick got 4 or 5 reports' worth of turn (4.13 on average): an ~8 % turn
    /// wobble at a steady hand speed, a +25 % tick every ~250 ms. Spread, every tick gets the same share. Cost: a
    /// report's counts reach the phone 3 ms later on average (125 Hz, 2 ms steps).
    pub fn add_spread(&mut self, dx: f64, dy: f64, now: f64, window: f64) {
        if window <= 0.0 {
            self.add(dx, dy, now);
            return;
        }
        self.ramp_x += dx;
        self.ramp_y += dy;
        self.ramp_paid = now;
        self.ramp_until = now + window;
        self.last_motion = now;
    }

    /// Move the part of the spread report that is due by `upto` into the counts to send.
    fn take_ramp(&mut self, upto: f64) {
        if self.ramp_x == 0.0 && self.ramp_y == 0.0 {
            return;
        }
        let left = self.ramp_until - self.ramp_paid;
        let f = if upto >= self.ramp_until || left <= 0.0 { 1.0 } else { ((upto - self.ramp_paid) / left).clamp(0.0, 1.0) };
        let (tx, ty) = (self.ramp_x * f, self.ramp_y * f);
        self.acc_x += tx;
        self.acc_y += ty;
        self.ramp_x -= tx;
        self.ramp_y -= ty;
        self.ramp_paid = self.ramp_paid.max(upto.min(self.ramp_until));
        if f >= 1.0 || (self.ramp_x.abs() < 1e-9 && self.ramp_y.abs() < 1e-9) {
            self.clear_ramp();
        }
    }

    /// Movement this finger has not sent yet, lost if it lifts now: (mouse counts x, y, phone px x, y).
    pub fn unsent(&self) -> (f64, f64, f64, f64) {
        (self.acc_x + self.ramp_x, self.acc_y + self.ramp_y, self.carry_x + self.back_x, self.carry_y + self.back_y)
    }

    /// Carry on with another finger's unsent movement (`unsent`): it goes out like this finger's own, after its
    /// settle if it is still settling.
    pub fn take_over(&mut self, (cx, cy, px, py): (f64, f64, f64, f64), now: f64) {
        if self.pid.is_none() {
            return;
        }
        self.acc_x += cx;
        self.acc_y += cy;
        self.carry_x += px;
        self.carry_y += py;
        if cx != 0.0 || cy != 0.0 {
            self.last_motion = now;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        m: &mut Mapper,
        now: f64,
        ax: f64,
        ay: f64,
        rng: f64,
        sens_x: f64,
        sens_y: f64,
        invert_y: bool,
    ) {
        if !self.pending() || now < self.hold_until || now - self.last_send < m.move_interval * STEP_TOLERANCE {
            return;
        }
        if self.ramp_x != 0.0 || self.ramp_y != 0.0 {
            // a spread report (smooth_mouse): this step pays out its share up to the next step's time
            self.take_ramp(now + m.move_interval);
            let idle = self.acc_x == 0.0
                && self.acc_y == 0.0
                && self.carry_x == 0.0
                && self.carry_y == 0.0
                && self.back_x == 0.0
                && self.back_y == 0.0;
            if idle {
                return;
            }
        }
        let k = m.short() / REFERENCE_SHORT_SIDE;
        // raw: the move a freshly landed finger makes (carry is movement held back while landing)
        let mut rx = self.acc_x * sens_x * k + self.carry_x;
        let mut ry = self.acc_y * sens_y * k * (if invert_y { -1.0 } else { 1.0 }) + self.carry_y;
        self.acc_x = 0.0;
        self.acc_y = 0.0;
        self.carry_x = 0.0;
        self.carry_y = 0.0;
        if self.held {
            // First move after a hold: what built up is paid out over CATCHUP_SECONDS instead of in
            // one jump, so the game never sees a sudden burst right after a finger lands.
            self.held = false;
            self.back_x += rx;
            self.back_y += ry;
            rx = 0.0;
            ry = 0.0;
            self.back_until = now + CATCHUP_SECONDS;
            self.last_send = now - m.move_interval;
        }
        if self.back_x != 0.0 || self.back_y != 0.0 {
            let left = self.back_until - now;
            let f = if left <= 0.0 { 1.0 } else { ((now - self.last_send) / (left + now - self.last_send)).min(1.0) };
            rx += self.back_x * f;
            ry += self.back_y * f;
            self.back_x -= self.back_x * f;
            self.back_y -= self.back_y * f;
            if self.back_x.abs() < 1e-6 && self.back_y.abs() < 1e-6 {
                self.back_x = 0.0;
                self.back_y = 0.0;
            }
        }
        self.last_send = now;
        let (mut sx, mut sy) = (rx, ry);
        if let Some(curve) = self.curve {
            self.total_x += rx;
            let dist = curve(self.total_x.abs(), m.fingers.w);
            sx = self.land_x + dist.copysign(self.total_x) - self.px;
        } else if self.far_damping > 0.0 && m.steady {
            // v30.3: the exact step for the linear law (the finger path whose game turn is rx), not the damping at the
            // step's start (that over-turned big 125 Hz steps by up to 18 %, v30/progress/sens-audit.md)
            let c = self.far_damping / m.fingers.w;
            let u = self.px - self.land_x;
            let f = |u: f64| u + c * u * u.abs() / 2.0;
            let v = f(u) + rx;
            let u2 = v.signum() * ((1.0 + 2.0 * c * v.abs()).sqrt() - 1.0) / c;
            sx = u2 - u;
        } else if self.far_damping > 0.0 {
            sx = rx / (1.0 + self.far_damping * (self.px - self.land_x).abs() / m.fingers.w);
        }
        if self.fresh && (rx != 0.0 || ry != 0.0) {
            self.fresh = false;
            // One landing, one jump over the game's dead zone. A fresh sideways move gets the profile's start_kick; a
            // finger PhoneKey landed again in the middle of a movement (kick_due) jumps the way it moves, whatever
            // the direction (the dead zone is a distance), so no movement is swallowed. Both on one landing: the
            // larger of the two, never the sum.
            let sideways = rx != 0.0 && rx.abs() >= 0.5 * ry.abs();
            let start = if self.start_kick > 0.0 && sideways { self.start_kick } else { 0.0 };
            let kick = std::mem::take(&mut self.kick_due);
            let length = sx.hypot(sy);
            if kick > 0.0 && length > 0.0 {
                let k = kick.max(start) * m.short() / REFERENCE_SHORT_SIDE;
                sx += k * sx / length;
                sy += k * sy / length;
            } else if start > 0.0 {
                sx += (start * m.short() / REFERENCE_SHORT_SIDE).copysign(rx);
            }
        }
        let (nx, ny) = (self.px + sx, self.py + sy);
        let mut out = if self.unbounded {
            // Only numbers far beyond anything a game could care about force a landing.
            (nx - ax).hypot(ny - ay) > UNBOUNDED_LIMIT_SCREENS * m.short()
        } else {
            (nx - ax).hypot(ny - ay) > rng || !m.inside(nx, ny, m.edge_margin())
        };
        if (self.far_damping > 0.0 || self.curve.is_some()) && (nx - self.land_x).abs() > FAR_DAMPED_MAX_X * m.fingers.w {
            out = true; // stay inside the distance range the damping was measured for
        }
        if self.curve.is_some() && self.total_x.abs() > CURVE_MAX_TOTAL * m.fingers.w {
            out = true; // stay where the curve has dense points
        }
        if self.avoid_joystick && m.in_joystick_zone(nx, ny) {
            out = true; // treat the joystick area like a wall
        }
        if self.avoid_joystick && m.sprint_armed && m.in_joystick_territory(nx, ny) {
            out = true; // the camera finger while the sprint guard is on (Mapper::arm_sprint_guard)
        }
        if self.avoid_territory && m.in_joystick_territory(nx, ny) {
            out = true; // and for a fire finger the whole territory
        }
        if out {
            m.relands.wall += 1;
            // where the new finger lands: the anchor, or (v29 wide_relands, a sideways turn) away from the turn
            let (lx, ly) = if m.wide_relands && self.land_wide {
                self.wide_landing(m, ax, ay, rng, nx, ny).map_or((ax, ay), |x| (x, ay))
            } else {
                (ax, ay)
            };
            let gap = self.reland_gap;
            if gap > 0.0 {
                self.reland_later(m, lx, ly, now + gap);
            } else {
                self.reland(m, lx, ly);
            }
            self.kick_due = m.reland_dead_zone_px; // the movement goes on with the new finger
            // Hand this movement to the new finger one frame later (the game drops movement in
            // the frame a finger lands). Keep it inside the room the landing point has.
            let margin = m.edge_margin();
            let circle = rng - (lx - ax).hypot(ly - ay); // the range circle is around the anchor (= rng on the anchor)
            let room =
                [lx - margin, m.fingers.w - 1.0 - margin - lx, ly - margin, m.fingers.h - 1.0 - margin - ly, circle]
                    .into_iter()
                    .fold(f64::INFINITY, f64::min);
            let limit = (0.8 * room).max(1.0);
            rx += self.back_x;
            ry += self.back_y;
            self.back_x = 0.0;
            self.back_y = 0.0;
            let length = rx.hypot(ry); // undamped: the new finger starts at its landing point
            if length > limit {
                rx = rx * limit / length;
                ry = ry * limit / length;
            }
            self.carry_x = rx;
            self.carry_y = ry;
            self.hold(now + gap + RELAND_SETTLE_SECONDS);
            return;
        }
        if let Some(pid) = self.pid {
            m.finger_move(pid, nx, ny, !self.unbounded);
            self.px = nx;
            self.py = ny;
        }
    }

    /// v29 `Mapper::wide_relands`: the x where this finger lands again after it ran into a wall at (`nx`, `ny`) while
    /// turning sideways, or `None` for the anchor (not a sideways turn, or no spot gives clearly more room).
    ///
    /// From the anchor the camera finger has ~1047 px of room to turn right but ~514 px to turn left (the joystick
    /// zone), and only ~96 px left with the sprint guard armed (the territory line): left turns landed again 3.5x (41x)
    /// as often, and each re-land costs part of a turn (research/v29/gain/gain.md). So the new finger lands on the side
    /// away from the turn, at the anchor's height, where the next drag in the same direction gets the most room, up to
    /// what the long-drag fix allows (FAR_DAMPED_MAX_X). The spot obeys every landing rule:
    /// - the walls `step` applies (edge margin, range circle, joystick zone, the sprint guard's territory);
    /// - never in the joystick territory (x >= JOYSTICK_TERRITORY_X: the stick takes a finger landing left of 0.50), nor
    ///   left of CAMERA_GUARD_X while `home_camera_for_territory` is on;
    /// - never in HyperOS's back-gesture strip at the right edge (SAFE_EDGE_X: a finger landing there and moving left
    ///   pulled up the system gesture);
    /// - WIDE_RELAND_CLEARANCE from every button of the profile (taps and macros), so the landing presses nothing;
    /// - at least WIDE_RELAND_RESERVE of room the other way, so a turn that reverses does not hit a wall at once.
    ///
    /// Of the spots that qualify it takes the one with the most room ahead, and of those the one nearest the anchor.
    fn wide_landing(&self, m: &Mapper, ax: f64, ay: f64, rng: f64, nx: f64, ny: f64) -> Option<f64> {
        // a sideways turn: the step went the same way the finger has travelled since it landed, mostly sideways
        let (step_x, dx, dy) = (nx - self.px, nx - self.land_x, ny - self.land_y);
        if step_x == 0.0 || dx == 0.0 || step_x.signum() != dx.signum() || dx.abs() <= dy.abs() {
            return None;
        }
        let dir = dx.signum(); // +1: turning right, -1: turning left
        const CELL: f64 = 4.0; // px between the spots looked at
        let w = m.fingers.w;
        let n = ((w - 1.0) / CELL).floor() as usize + 1;
        let x_of = |i: usize| i as f64 * CELL;
        let margin = m.edge_margin();
        let short = m.short();
        // the walls of `step` along the anchor's height
        let blocked: Vec<bool> = (0..n)
            .map(|i| {
                let x = x_of(i);
                let area = if self.unbounded {
                    (x - ax).abs() > UNBOUNDED_LIMIT_SCREENS * short
                } else {
                    (x - ax).abs() > rng || !m.inside(x, ay, margin)
                };
                area || (self.avoid_joystick && m.in_joystick_zone(x, ay))
                    || (((self.avoid_joystick && m.sprint_armed) || self.avoid_territory) && m.in_joystick_territory(x, ay))
            })
            .collect();
        let cap = if self.far_damping > 0.0 || self.curve.is_some() { FAR_DAMPED_MAX_X * w } else { f64::INFINITY };
        // room from x going `d` before the first blocked spot (or past the screen: no wall there), capped
        let room = |x: f64, d: f64| -> f64 {
            let mut i = (x / CELL).round() as i64;
            let mut free = 0.0f64;
            loop {
                i += d as i64;
                if i < 0 || i >= n as i64 {
                    return cap.min(free + w); // off the array: no wall on the screen that way
                }
                if blocked[i as usize] {
                    return cap.min(free);
                }
                free = (x_of(i as usize) - x).abs();
                if free >= cap {
                    return cap;
                }
            }
        };
        let buttons: Vec<(f64, f64)> = m
            .controls
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, crate::Control::Tap(_) | crate::Control::Macro(_)))
            .map(|(j, _)| m.control_center(j))
            .collect();
        let clearance = WIDE_RELAND_CLEARANCE * short;
        let right_limit = (w - 1.0) * (1.0 - SAFE_EDGE_X);
        let left_limit = if m.home_camera_for_territory { CAMERA_GUARD_X * (w - 1.0) } else { 0.0 };
        let reserve = WIDE_RELAND_RESERVE * w;
        let mut best: Option<(f64, f64)> = None; // (room ahead, x)
        for i in 0..n {
            let x = x_of(i);
            // away from the turn only, a spot the finger may land on
            if (x - ax) * dir >= 0.0
                || blocked[i]
                || m.in_joystick_territory(x, ay)
                || x > right_limit
                || x < left_limit
                || buttons.iter().any(|&(bx, by)| (bx - x).hypot(by - ay) < clearance)
            {
                continue;
            }
            let ahead = room(x, dir);
            if room(x, -dir) < reserve {
                continue;
            }
            let better = match best {
                None => true,
                Some((r, bx)) => ahead > r + 0.5 || (ahead > r - 0.5 && (x - ax).abs() < (bx - ax).abs()),
            };
            if better {
                best = Some((ahead, x));
            }
        }
        let (ahead, x) = best?;
        // worth it only when the new drag gets clearly more room than one from the anchor
        (ahead > room(ax, dir) + WIDE_RELAND_MIN_GAIN * w).then_some(x)
    }

    /// (earliest, regular) time the next step may send movement.
    pub fn send_times(&self, m: &Mapper) -> (f64, f64) {
        if self.pid.is_none() {
            return (0.0, 0.0);
        }
        (
            self.hold_until.max(self.last_send + m.move_interval * STEP_TOLERANCE),
            self.hold_until.max(self.last_send + m.move_interval),
        )
    }

    pub fn reland(&mut self, m: &mut Mapper, ax: f64, ay: f64) {
        if let Some(pid) = self.pid {
            m.finger_up(pid);
        }
        self.px = ax;
        self.py = ay;
        self.land_x = ax;
        self.land_y = ay;
        self.total_x = 0.0;
        self.fresh = true;
        self.pid = m.finger_down(ax, ay, &self.owner);
    }

    /// `reland`, but the phone sees the new finger land at time `at` (`reland_gap`).
    fn reland_later(&mut self, m: &mut Mapper, ax: f64, ay: f64, at: f64) {
        if let Some(pid) = self.pid {
            m.finger_up(pid);
        }
        self.px = ax;
        self.py = ay;
        self.land_x = ax;
        self.land_y = ay;
        self.total_x = 0.0;
        self.fresh = true;
        self.pid = m.finger_down_later(ax, ay, &self.owner, at);
    }

    /// Land on the anchor now; movement from the next frame on is kept and sent after it.
    pub fn go_home(&mut self, m: &mut Mapper, ax: f64, ay: f64, now: f64) {
        self.reland(m, ax, ay);
        self.hold(now + RELAND_SETTLE_SECONDS);
    }

    /// The mouse moved this finger a moment ago (or still has movement for it): a re-land now is in the middle of a
    /// movement.
    pub fn moving(&self, now: f64) -> bool {
        self.pending() || now - self.last_motion < SETTLE_SECONDS
    }
}
