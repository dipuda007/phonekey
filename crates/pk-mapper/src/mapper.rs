//! `Mapper`: keyboard, mouse and timers in, virtual fingers out.

use std::collections::{BTreeSet, HashMap};

use pk_base::keys::{same_key, split_combo};
use pk_base::protocol as P;
use serde_json::{Value, json};

use crate::jv::{boolean, float, round4};
use crate::{
    Control, DEFAULT_LOOK_RATE_HZ, DEFAULT_RECENTER_MS, Dragger, FIRE_DRAG_GAIN_X, FIRE_DRAG_GAIN_Y, Fingers,
    JOYSTICK_TERRITORY_X, JOYSTICK_ZONE_SCALE, Joystick, KeySender, Look, Macro, PidMap,
    RELAND_DEAD_ZONE_PX, SWIPE_STEP_SECONDS, Tap, TouchObserver, TouchSender, UNLIMITED_RANGE, WHEEL_PULSE_SECONDS,
};

/// The macro recorder's state (`Mapper::start_recording`): Python's `recording` dict.
#[derive(Debug, Clone)]
pub struct Recording {
    pub t0: Option<f64>,
    pub events: Vec<Value>,
    /// pointer id -> recorded finger number
    pub ids: PidMap<i64>,
    pub next: i64,
    pub camera: bool,
    /// finger number -> (time of the last kept event, last x, last y, whether that position was kept)
    pub last: Vec<(i64, (f64, f64, f64, bool))>,
    pub start: f64,
}

/// Why dragged fingers lifted and landed again, counted since the mapper was made (tests, the flight recorder).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reland {
    /// a finger reached a wall: its range, the screen edge, the joystick area, the far-curve limit
    pub wall: u64,
    /// another finger was about to land while this one was off the screen
    pub landing: u64,
    /// the mouse rested and the camera finger had wandered far from where it landed
    pub rest: u64,
    /// a button asked for a fresh camera drag (recenter_camera)
    pub recenter: u64,
    /// a button on the left half was about to land or lift while the camera finger was near the stick line
    /// (`Mapper::home_camera_for_territory`)
    pub territory: u64,
}

impl Reland {
    /// Re-lands of every cause.
    pub fn total(&self) -> u64 {
        self.wall + self.landing + self.rest + self.recenter + self.territory
    }
}

pub struct Mapper {
    pub fingers: Fingers,
    /// re-lands so far, by cause
    pub relands: Reland,
    /// px (1080p) a dragged finger jumps on its first move after PhoneKey landed it again mid-movement
    /// (RELAND_DEAD_ZONE_PX; a field so a measured value can be tried without a rebuild)
    pub reland_dead_zone_px: f64,
    /// seconds between the lift and the new press when an aiming fire finger lands again at a wall
    /// (FIRE_RELAND_GAP_SECONDS; a field so that tests and the lab can produce the old back-to-back stream with 0)
    pub fire_reland_gap: f64,
    /// measured correction of fire-button drags (FIRE_DRAG_GAIN_X, FIRE_DRAG_GAIN_Y)
    pub fire_gain: (f64, f64),
    /// v25.2: before a button on the left half lands or lifts, a camera finger near the stick line lands again on its
    /// anchor (`before_territory_change`). OFF since v25.3: it did not stop the glitch (the tester's 19:15:27 F10 file)
    /// and cost camera re-lands.
    pub home_camera_for_territory: bool,
    /// seconds the stick finger rests on the stick's centre after the last direction key (`Joystick::rest`); 0 lifts it
    /// at once. v25.3 had 0.5; OFF since v25.4: a finger resting on the stick stopped the tester's Sprint button (Left
    /// Shift) from working when pressed right after WASD (tester, 2026-11-19 19:37).
    pub stick_rest_s: f64,
    /// The sprint guard (`arm_sprint_guard` explains it). Off in v25.5, blamed for a "sensi problem" that the phone
    /// server's long-pause bug explains (TouchPacer.RESYNC_US); the glitch got worse at once (tester, 2026-11-19 ~21:45).
    /// On again from v25.6.
    pub sprint_guard: bool,
    /// The key of the game's Sprint (running) button: it arms the guard wherever its button is (`arm_sprint`). The
    /// tester moved theirs to the right half (0.600, 0.945) in v25.5, where a landing no longer arms it.
    pub sprint_key: String,
    /// The guard is on: a button on the left half was tapped (Sprint) and no stick finger has landed since. The camera
    /// finger then treats the joystick territory as a wall.
    pub sprint_armed: bool,
    /// v28, opt-in (setting `smooth_mouse`, default off): when the mouse reports slowly (every 2.5 ms or more), each
    /// report's movement goes out spread over the time until the next report (`Dragger::add_spread`) instead of in
    /// one step. Off: the touch stream is exactly v27's.
    pub smooth_mouse: bool,
    /// v29, opt-in (setting `wide_relands`, default off): when the camera finger must land again because it ran into a
    /// wall during a sustained horizontal turn, the new finger lands on the side AWAY from the turn (a left turn lands
    /// near the right end of the allowed camera area, a right turn near the left end but never in the joystick zone
    /// nor where the sprint guard forbids), so the next drag gets the full width instead of the anchor's half.
    /// Off: the touch stream is exactly v28's (the finger lands on the anchor).
    pub wide_relands: bool,
    /// v30.3 (setting `steady_sens`, default on in the app, off here so the fingerprint tests keep v29's stream): a
    /// fresh camera finger when the mouse rests and the finger has drifted STEADY_REFRESH_PX from its landing point
    /// (both styles), the dead-zone jump after every fresh camera finger, and the exact damping step (PhoneKey style)
    pub steady: bool,
    /// v30.3: mouse speed (counts/s, smoothed over a few reports) and whether a flick is still to slow down
    pub steady_speed: f64,
    pub steady_flick: bool,
    /// the last gaps between mouse reports (`mouse_report_interval`), a ring
    report_gaps: [f64; 9],
    report_gap_count: usize,
    last_report: f64,
    /// `release_all` is lifting everything: no finger lands again on the way
    releasing: bool,
    send_key: KeySender,
    pub move_interval: f64,
    pub recenter_s: f64,
    pub profile: Value,
    pub controls: Vec<Control>,
    /// key name -> the controls bound to it (indexes into `controls`), in the order the keys first appear
    by_key: Vec<(String, Vec<usize>)>,
    /// the first Look control (index into `controls`)
    pub look: Option<usize>,
    pub joysticks: Vec<usize>,
    pub now: f64,
    /// Python `_homing`: a camera finger is being brought home right now
    pub homing: bool,
    pub aim_taps: Vec<usize>,
    pub pressed: BTreeSet<String>,
    /// every key physically down (for combos)
    pub held: BTreeSet<String>,
    /// (first, second, combo name) bound in the profile
    pub combos: Vec<(String, String, String)>,
    /// second key -> the combo it pressed
    pub active_combos: HashMap<String, String>,
    pub enabled: bool,
    /// toggled by the profile's look_toggle_key
    pub look_mode: bool,
    /// free_cursor_key held down
    pub free_hold: bool,
    pub timers: Vec<(f64, String)>,
    pub direct_pid: Option<usize>,
    /// macro recorder state (start_recording)
    pub recording: Option<Recording>,
}

impl Mapper {
    /// `touch` and `key` are the `link.touch(action, pointer, nx, ny)` and `link.key(action, keycode)` of
    /// the device link.
    pub fn new(touch: TouchSender, key: KeySender, look_rate_hz: f64, recenter_ms: f64) -> Mapper {
        Mapper {
            fingers: Fingers::new(touch),
            relands: Reland::default(),
            reland_dead_zone_px: RELAND_DEAD_ZONE_PX,
            fire_reland_gap: crate::FIRE_RELAND_GAP_SECONDS,
            fire_gain: (FIRE_DRAG_GAIN_X, FIRE_DRAG_GAIN_Y),
            home_camera_for_territory: false,
            stick_rest_s: 0.0,
            sprint_guard: true,
            sprint_key: "left shift".to_string(),
            sprint_armed: false,
            smooth_mouse: false,
            wide_relands: false,
            steady: false,
            steady_speed: 0.0,
            steady_flick: false,
            report_gaps: [0.0; 9],
            report_gap_count: 0,
            last_report: f64::NEG_INFINITY,
            releasing: false,
            send_key: key,
            move_interval: 1.0 / look_rate_hz.max(30.0),
            recenter_s: recenter_ms / 1000.0,
            profile: json!({"controls": []}),
            controls: Vec::new(),
            by_key: Vec::new(),
            look: None,
            joysticks: Vec::new(),
            now: 0.0,
            homing: false,
            aim_taps: Vec::new(),
            pressed: BTreeSet::new(),
            held: BTreeSet::new(),
            combos: Vec::new(),
            active_combos: HashMap::new(),
            enabled: true,
            look_mode: false,
            free_hold: false,
            timers: Vec::new(),
            direct_pid: None,
            recording: None,
        }
    }

    /// `Mapper(touch, key)` with Python's defaults: 500 Hz camera, 90 ms recenter.
    pub fn with_defaults(touch: TouchSender, key: KeySender) -> Mapper {
        Mapper::new(touch, key, DEFAULT_LOOK_RATE_HZ, DEFAULT_RECENTER_MS)
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    /// See every touch with the name of the control it belongs to, right after it is sent (`None` stops).
    pub fn set_touch_observer(&mut self, observer: Option<TouchObserver>) {
        self.fingers.set_observer(observer);
    }

    // ---- geometry ---------------------------------------------------------------

    pub fn short(&self) -> f64 {
        self.fingers.w.min(self.fingers.h)
    }

    pub fn to_px(&self, nx: f64, ny: f64) -> (f64, f64) {
        (nx * (self.fingers.w - 1.0), ny * (self.fingers.h - 1.0))
    }

    /// `margin` is 1.0 in Python unless given.
    pub fn inside(&self, x: f64, y: f64, margin: f64) -> bool {
        margin <= x && x <= self.fingers.w - 1.0 - margin && margin <= y && y <= self.fingers.h - 1.0 - margin
    }

    /// Drag fingers land again before they get this close to the screen edge.
    pub fn edge_margin(&self) -> f64 {
        0.03 * self.short()
    }

    pub fn set_display(&mut self, w: i32, h: i32) {
        let (wf, hf) = (f64::from(w), f64::from(h));
        if (wf, hf) != (self.fingers.w, self.fingers.h) && w > 1 && h > 1 {
            self.release_all();
            self.fingers.w = wf;
            self.fingers.h = hf;
        }
    }

    // ---- fingers (Python's `fingers.down/move/up` with the mapper's hooks) -----------

    /// Land a finger: first `_before_finger_lands` (Python's `Fingers.before_down`), then the touch, then
    /// the macro recorder (Python's `Fingers.listener`).
    pub fn finger_down(&mut self, x: f64, y: f64, owner: &str) -> Option<usize> {
        self.land(x, y, owner, false)
    }

    /// `finger_down` for the movement stick's finger: it gets an id no other finger uses, the lowest
    /// (`Fingers::down_stick`).
    pub fn stick_down(&mut self, x: f64, y: f64, owner: &str) -> Option<usize> {
        self.land(x, y, owner, true)
    }

    fn land(&mut self, x: f64, y: f64, owner: &str, stick: bool) -> Option<usize> {
        self.before_finger_lands(owner);
        if stick {
            self.sprint_armed = false; // the stick has a finger again: the game's auto-run is over
        } else {
            self.before_territory_change(x, y, owner); // (the stick's own landing is left out: see there)
            self.arm_sprint_guard(x, y, owner);
        }
        let pid = if stick { self.fingers.down_stick(x, y, owner)? } else { self.fingers.down(x, y, owner)? };
        if self.recording.is_some() {
            let (cx, cy) = self.fingers.pos[pid];
            self.record(P::DOWN, pid, cx, cy, owner);
        }
        Some(pid)
    }

    /// Like `finger_down`, but the phone sees the finger land at time `at` (`Fingers::down_later`); `update` sends it.
    pub fn finger_down_later(&mut self, x: f64, y: f64, owner: &str, at: f64) -> Option<usize> {
        self.before_finger_lands(owner);
        self.before_territory_change(x, y, owner);
        self.arm_sprint_guard(x, y, owner);
        self.fingers.down_later(x, y, owner, at)
    }

    fn land_due_fingers(&mut self, now: f64) {
        for (pid, x, y) in self.fingers.land_due(now) {
            if self.recording.is_some() {
                let owner = self.fingers.owner.get(pid).cloned().unwrap_or_default();
                self.record(P::DOWN, pid, x, y, &owner);
            }
        }
    }

    /// `clamp` false lets a finger that is already down slide past the screen edge.
    pub fn finger_move(&mut self, pid: usize, x: f64, y: f64, clamp: bool) {
        if self.fingers.move_to(pid, x, y, clamp) && self.recording.is_some() {
            let (cx, cy) = self.fingers.pos[pid];
            let owner = self.fingers.owner.get(pid).cloned().unwrap_or_default();
            self.record(P::MOVE, pid, cx, cy, &owner);
        }
    }

    pub fn finger_up(&mut self, pid: usize) {
        if let Some(&(x, y)) = self.fingers.pos.get(pid) {
            let owner = self.fingers.owner.get(pid).cloned().unwrap_or_default();
            self.before_territory_change(x, y, &owner);
        }
        let before = if self.recording.is_some() {
            self.fingers.pos.get(pid).map(|xy| (*xy, self.fingers.owner.get(pid).cloned().unwrap_or_default()))
        } else {
            None
        };
        if self.fingers.up(pid)
            && let Some(((x, y), owner)) = before
        {
            self.record(P::UP, pid, x, y, &owner);
        }
    }

    pub(crate) fn send_key(&mut self, action: u8, code: i32) {
        (self.send_key)(action, code);
    }

    // ---- profile ------------------------------------------------------------------

    pub fn load(&mut self, profile: &Value) {
        self.release_all();
        self.profile = profile.clone();
        let list = profile.get("controls").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        self.controls = list.iter().enumerate().filter_map(|(n, c)| Control::from_profile(c, n)).collect();
        self.by_key = Vec::new();
        for (i, c) in self.controls.iter().enumerate() {
            let mut seen: Vec<String> = Vec::new();
            for k in c.bound_keys() {
                if seen.contains(&k) {
                    continue;
                }
                match self.by_key.iter_mut().find(|(name, _)| *name == k) {
                    Some((_, v)) => v.push(i),
                    None => self.by_key.push((k.clone(), vec![i])),
                }
                seen.push(k);
            }
        }
        self.combos = self
            .by_key
            .iter()
            .filter_map(|(k, _)| split_combo(k.as_str()).map(|(a, b)| (a.to_string(), b.to_string(), k.clone())))
            .collect();
        self.look = self.controls.iter().position(|c| matches!(c, Control::Look(_)));
        self.joysticks =
            self.controls.iter().enumerate().filter(|(_, c)| matches!(c, Control::Joystick(_))).map(|(i, _)| i).collect();
        self.aim_taps = self
            .controls
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, Control::Tap(t) if t.aims()))
            .map(|(i, _)| i)
            .collect();
    }

    // ---- control access (Python reaches the control objects directly) ------------------

    pub fn tap(&self, i: usize) -> &Tap {
        match &self.controls[i] {
            Control::Tap(t) => t,
            _ => panic!("control {i} is not a Tap"),
        }
    }

    pub fn tap_mut(&mut self, i: usize) -> &mut Tap {
        match &mut self.controls[i] {
            Control::Tap(t) => t,
            _ => panic!("control {i} is not a Tap"),
        }
    }

    pub fn joystick(&self, i: usize) -> &Joystick {
        match &self.controls[i] {
            Control::Joystick(j) => j,
            _ => panic!("control {i} is not a Joystick"),
        }
    }

    pub fn joystick_mut(&mut self, i: usize) -> &mut Joystick {
        match &mut self.controls[i] {
            Control::Joystick(j) => j,
            _ => panic!("control {i} is not a Joystick"),
        }
    }

    pub fn look_at(&self, i: usize) -> &Look {
        match &self.controls[i] {
            Control::Look(l) => l,
            _ => panic!("control {i} is not a Look"),
        }
    }

    pub fn look_at_mut(&mut self, i: usize) -> &mut Look {
        match &mut self.controls[i] {
            Control::Look(l) => l,
            _ => panic!("control {i} is not a Look"),
        }
    }

    pub fn macro_at(&self, i: usize) -> &Macro {
        match &self.controls[i] {
            Control::Macro(mac) => mac,
            _ => panic!("control {i} is not a Macro"),
        }
    }

    pub fn macro_mut(&mut self, i: usize) -> &mut Macro {
        match &mut self.controls[i] {
            Control::Macro(mac) => mac,
            _ => panic!("control {i} is not a Macro"),
        }
    }

    pub(crate) fn android_key_mut(&mut self, i: usize) -> &mut crate::AndroidKey {
        match &mut self.controls[i] {
            Control::AndroidKey(a) => a,
            _ => panic!("control {i} is not an AndroidKey"),
        }
    }

    pub fn control_name(&self, i: usize) -> String {
        self.controls[i].name()
    }

    pub fn control_center(&self, i: usize) -> (f64, f64) {
        self.controls[i].center(self)
    }

    /// `control.busy` (the editor's macro test waits for it).
    pub fn control_busy(&self, i: usize) -> bool {
        self.controls[i].busy()
    }

    /// The controls bound to a key name (Python `by_key[name]`, empty if none).
    pub fn controls_for_key(&self, name: &str) -> &[usize] {
        self.by_key.iter().find(|(k, _)| k == name).map_or(&[][..], |(_, v)| v.as_slice())
    }

    /// The mapper's control made from `profile["controls"][profile_index]` (what Python finds with
    /// `next(x for x in mapper.controls if x.d is c)`).
    pub fn control_for_profile_index(&self, profile_index: usize) -> Option<usize> {
        self.controls.iter().position(|c| c.profile_index() == profile_index)
    }

    pub fn look_ref(&self) -> Option<&Look> {
        self.look.map(|i| self.look_at(i))
    }

    pub fn look_mut(&mut self) -> Option<&mut Look> {
        let i = self.look?;
        Some(self.look_at_mut(i))
    }

    /// The pointer id of the camera finger (`mapper.look.pid`).
    pub fn look_pid(&self) -> Option<usize> {
        self.look_ref().and_then(Look::pid)
    }

    /// The look control's settings (`mapper.look.d`).
    pub fn look_data(&self) -> Option<&Value> {
        self.look_ref().map(|l| &l.d)
    }

    /// The look control's settings, to change while playing (sensitivity, far curve ...: the mapper reads
    /// them on every move). The app keeps its own copy of the profile; change both.
    pub fn look_data_mut(&mut self) -> Option<&mut Value> {
        self.look_mut().map(|l| &mut l.d)
    }

    /// Where the mapper's look control sits in the profile's `controls` list (Python's
    /// `mapper.look.d is look` test: compare this with the look's index in the app's profile).
    pub fn look_profile_index(&self) -> Option<usize> {
        self.look_ref().map(|l| l.profile_index)
    }

    /// Run a Dragger-using method on the dragger of control `i` (a Tap's or the Look's finger). The
    /// dragger is taken out of its control for the call (and put back after it), so the method can have
    /// the whole mapper like the Python ones; see [`Dragger`] for why that is safe.
    pub(crate) fn with_finger<R>(&mut self, i: usize, f: impl FnOnce(&mut Dragger, &mut Mapper) -> R) -> R {
        let mut d = match &mut self.controls[i] {
            Control::Tap(t) => std::mem::take(&mut t.finger),
            Control::Look(l) => std::mem::take(&mut l.finger),
            _ => panic!("control {i} has no dragger"),
        };
        let r = f(&mut d, self);
        match &mut self.controls[i] {
            Control::Tap(t) => t.finger = d,
            Control::Look(l) => l.finger = d,
            _ => {}
        }
        r
    }

    // ---- state ----------------------------------------------------------------------

    /// True while the mouse drives the camera (cursor hidden and locked).
    pub fn captured(&self) -> bool {
        self.enabled && self.look_mode && !self.free_hold
    }

    pub fn needs_fast_tick(&self) -> bool {
        !self.timers.is_empty()
            || self.fingers.landing_later()
            || self.controls.iter().any(Control::busy)
    }

    pub fn set_enabled(&mut self, on: bool) {
        if !on {
            self.release_all();
            self.look_mode = false;
        }
        self.enabled = on;
    }

    pub fn set_look_mode(&mut self, on: bool, now: f64) {
        self.look_mode = on;
        self.sync_look(now);
    }

    // ---- input ------------------------------------------------------------------------

    pub fn look_unbounded(&self) -> bool {
        match self.look_ref() {
            Some(look) => float(&look.d, "range", 1.0) >= UNLIMITED_RANGE && boolean(&look.d, "offscreen", true),
            None => false,
        }
    }

    /// Give mouse look a fresh finger. The game speeds a drag up the farther it has gone, so a
    /// new drag (e.g. right after opening the scope) aims with the least speed-up.
    pub fn recenter_camera(&mut self, now: f64) {
        let Some(li) = self.look else { return };
        if !self.look_at(li).active() || self.active_aim().is_some() {
            return;
        }
        let f = &self.look_at(li).finger;
        let (ax, ay) = self.control_center(li);
        // (wide_relands: a finger that landed away from the anchor is not home either)
        let away = self.wide_relands && (f.px - ax).hypot(f.py - ay) > 2.0;
        if f.pid.is_some() && ((f.px - f.land_x).hypot(f.py - f.land_y) > 2.0 || away) {
            self.relands.recenter += 1;
            let kick = self.reland_dead_zone_px;
            self.with_finger(li, |f, m| {
                f.go_home(m, ax, ay, now);
                // v29.1: the first movement after this landing jumps over the game's dead zone (20-25 px of a new
                // touch turn nothing), like a wall re-land: the camera follows the hand at once after a scope / shot
                f.kick_due = kick;
            });
        }
    }

    /// v29.1: land a fresh camera finger now, wherever the current one is (a macro's `{"mouse": "fresh"}` step). Free
    /// Fire stops following a camera finger that stayed down while fire buttons were pressed on top of it (the tester's
    /// G HUB sniper macro, 2026-11-29: "after it the screen refuses to move for some milliseconds"; PhoneKey's own Fire
    /// button never shows it because the camera finger is lifted while an aiming fire finger is down). The new finger
    /// gets the dead-zone kick, so the next movement turns at once.
    pub fn fresh_camera(&mut self, now: f64) {
        let Some(li) = self.look else { return };
        if !self.look_at(li).active() || self.active_aim().is_some() {
            return;
        }
        if self.look_at(li).finger.pid.is_none() {
            return;
        }
        let (ax, ay) = self.control_center(li);
        let kick = self.reland_dead_zone_px;
        self.relands.recenter += 1;
        self.with_finger(li, |f, m| {
            f.go_home(m, ax, ay, now);
            f.kick_due = kick;
        });
    }

    /// Set the camera style (lifts the camera finger first).
    pub fn set_look_style(&mut self, style: &str, now: f64) {
        let Some(li) = self.look else { return };
        Look::disengage(self, li);
        if let Some(obj) = self.look_at_mut(li).d.as_object_mut() {
            obj.insert("style".to_string(), json!(style));
        }
        self.sync_look(now);
    }

    /// Bottom-left block around each joystick (and off screen past it), stretched generously.
    pub fn in_joystick_zone(&self, x: f64, y: f64) -> bool {
        for &j in &self.joysticks {
            let (cx, cy) = self.control_center(j);
            let r = float(self.controls[j].d(), "radius", 0.13) * self.short() * JOYSTICK_ZONE_SCALE;
            if x <= cx + r && y >= cy - r {
                return true;
            }
        }
        false
    }

    /// Where the game's movement stick may take a finger (JOYSTICK_TERRITORY_X explains it): the joystick zone, or
    /// left of the territory line.
    pub fn in_joystick_territory(&self, x: f64, y: f64) -> bool {
        x < JOYSTICK_TERRITORY_X * (self.fingers.w - 1.0) || self.in_joystick_zone(x, y)
    }

    /// The game looks at the fingers already down when another one lands. Measured on the phone on 2026-11-10 (v24/lab,
    /// PROGRESS_phone_lab.md "Session 3"):
    /// - a finger it finds off the screen is dropped (seen with an off-screen camera, 2026-10-01): such a dragged finger
    ///   lands back home first, the camera finger on its anchor, an aiming fire finger on its button;
    /// - a finger that is already down inside the joystick territory is NOT taken by the stick when another finger
    ///   lands (a camera finger stayed a camera finger in 41 of 42 trials at x 0.47, 0.40 and 0.30, a fire finger
    ///   dragged there in 12 of 12), so nothing is landed again for that: a re-land in the middle of a drag loses 24% of
    ///   the turn (26.5 of 110 degrees), which is what made the turn rate fluctuate when jump was pressed.
    fn before_finger_lands(&mut self, owner: &str) {
        if self.homing {
            return;
        }
        self.home_camera_before(owner);
        self.home_aim_before(owner);
    }

    fn home_camera_before(&mut self, owner: &str) {
        let Some(li) = self.look else { return };
        if self.look_at(li).pid().is_none() || owner == self.controls[li].name() {
            return;
        }
        let look = self.look_at(li);
        let now = self.now;
        if look.off_screen(self) {
            let kick = if look.finger.moving(now) { self.reland_dead_zone_px } else { 0.0 };
            self.relands.landing += 1;
            self.homing = true;
            let (ax, ay) = self.control_center(li);
            self.with_finger(li, |f, m| {
                f.go_home(m, ax, ay, now);
                f.kick_due = kick;
            });
            self.homing = false;
        }
    }

    fn home_aim_before(&mut self, owner: &str) {
        // An aiming fire finger that may slide off the screen (range unlimited + "offscreen") would be dropped: the
        // game would stop firing.
        let Some(a) = self.active_aim() else { return };
        if owner == self.controls[a].name() {
            return;
        }
        let f = &self.tap(a).finger;
        let (x, y) = (f.px, f.py);
        let (ax, ay) = self.control_center(a);
        if !self.inside(x, y, 1.0) {
            let now = self.now;
            let kick = if f.moving(now) { self.reland_dead_zone_px } else { 0.0 };
            self.relands.landing += 1;
            self.homing = true;
            self.with_finger(a, |f, m| {
                f.go_home(m, ax, ay, now);
                f.kick_due = kick;
            });
            self.homing = false;
        }
    }

    /// The camera finger is down left of CAMERA_GUARD_X (or in the joystick zone): near the game's stick line.
    pub fn camera_near_territory(&self) -> bool {
        let Some(look) = self.look_ref() else { return false };
        let (down, x, y) = {
            (look.finger.pid.is_some(), look.finger.px, look.finger.py)
        };
        down && (x < crate::CAMERA_GUARD_X * (self.fingers.w - 1.0) || self.in_joystick_zone(x, y))
    }

    /// A finger of `owner` at (x, y) is about to land or lift. If it is a button in the joystick territory (not the
    /// camera's, not the stick's) and the camera finger is near the territory (`camera_near_territory`), the camera
    /// finger lands again on its anchor first.
    ///
    /// The tester's F10 files of 2026-11-19 (PhoneKey 25.1; CAMERA_GUARD_X has the numbers): each time the mouse started
    /// walking the character, Left Shift (a movement button on the left half, at 0.07, 0.49) had landed about 65 ms after
    /// WASD was let go, with the camera finger near the stick line; two Left Ctrl taps (a fresh camera finger) ended it.
    /// With the stick just lifted, such a button finger probably lands on empty screen (the game shows its run button
    /// only while running), where the floating stick takes touches. How the stick then gets the camera finger is not
    /// known. Left out: the stick's own landing and lift (measured harmless with a camera finger resting in the
    /// territory, v24 lab cases a, b, c, f; in the third file the camera finger was at 0.550 when the stick lifted). A
    /// re-land costs part of a turn (the game ignores the first 20-25 px of a touch: `reland_dead_zone_px` makes up
    /// for it).
    fn before_territory_change(&mut self, x: f64, y: f64, owner: &str) {
        if !self.home_camera_for_territory || self.homing || self.releasing {
            return;
        }
        let Some(li) = self.look else { return };
        if owner == self.controls[li].name()
            || self.joysticks.iter().any(|&j| self.controls[j].name() == owner)
            || !self.in_joystick_territory(x, y)
            || !self.camera_near_territory()
        {
            return;
        }
        self.relands.territory += 1;
        let now = self.now;
        self.homing = true;
        let kick = if self.look_at(li).finger.moving(now) { self.reland_dead_zone_px } else { 0.0 };
        let (ax, ay) = self.control_center(li);
        self.with_finger(li, |f, m| {
            f.go_home(m, ax, ay, now);
            f.kick_due = kick;
        });
        self.homing = false;
    }

    /// A finger of `owner` is about to land at (x, y). If it is a button in the joystick territory (not the camera's, not
    /// the stick's), the sprint guard goes on until the next stick landing: from then on the camera finger treats the
    /// territory as a wall (`Dragger::step`), and one that is in it now lands again on its anchor first.
    ///
    /// The tester's Left Shift is the game's Sprint button (the auto-run button of a shooter). After a Sprint tap the character runs on its own with no finger on the stick, and the game lets a
    /// finger on the left half steer that run. In all five F10 files of 2026-11-19 (18:51 to 19:37, PhoneKey 25.1 to
    /// 25.3) the mouse started driving the stick after Left Shift was tapped, once the camera finger was on the left half
    /// (it roams there in long left turns: the anchor 0.55 is 120 px from the line); in the last one Left Shift came 5 s
    /// after the last direction key. A hand never has its camera thumb there. A WASD press lands the stick finger, which
    /// takes the stick back, so the guard goes off then. Cost: while it is on, a camera finger turning left lands again
    /// at the territory line (about 96 px from the anchor).
    fn arm_sprint_guard(&mut self, x: f64, y: f64, owner: &str) {
        if !self.sprint_guard || self.homing || self.releasing || !self.in_joystick_territory(x, y) {
            return;
        }
        let Some(li) = self.look else { return };
        if owner == self.controls[li].name() || self.joysticks.iter().any(|&j| self.controls[j].name() == owner) {
            return;
        }
        self.arm_sprint();
    }

    /// Turns the sprint guard on: a button on the left half landed (`arm_sprint_guard`), or the Sprint key went down
    /// (`sprint_key`, from v25.6, for a Sprint button on the right half). A camera finger already on the left half lands
    /// home first, before the button's finger lands.
    fn arm_sprint(&mut self) {
        if !self.sprint_guard || self.homing || self.releasing {
            return;
        }
        let Some(li) = self.look else { return };
        self.sprint_armed = true;
        let look = self.look_at(li);
        if look.finger.pid.is_none() {
            return;
        }
        let (cx, cy) = (look.finger.px, look.finger.py);
        if self.in_joystick_territory(cx, cy) {
            let now = self.now;
            let kick = if look.finger.moving(now) { self.reland_dead_zone_px } else { 0.0 };
            let (ax, ay) = self.control_center(li);
            self.relands.territory += 1;
            self.homing = true;
            self.with_finger(li, |f, m| {
                f.go_home(m, ax, ay, now);
                f.kick_due = kick;
            });
            self.homing = false;
        }
    }

    /// The bound combo that `name` completes (its first key is held), if any.
    fn combo_for(&self, name: &str) -> Option<String> {
        for (first, second, combo) in &self.combos {
            if same_key(second, name) && self.held.iter().any(|h| !same_key(h, name) && same_key(first, h)) {
                return Some(combo.clone());
            }
        }
        None
    }

    /// Feed a key or mouse button. Returns True if the mapping used it.
    pub fn key<'a>(&mut self, name: impl Into<Option<&'a str>>, down: bool, now: f64) -> bool {
        self.now = now;
        let Some(name) = name.into().filter(|n| !n.is_empty()) else { return false };
        if !self.enabled {
            return false;
        }
        if split_combo(name).is_none() {
            // a real key (macros may also press combo names directly)
            if down {
                if self.held.contains(name) {
                    return true; // auto-repeat
                }
                self.held.insert(name.to_string());
                let combo = if self.combos.is_empty() { None } else { self.combo_for(name) };
                if let Some(combo) = combo {
                    // "left ctrl + 1": this press belongs to the combo, not to a plain "1" control
                    self.active_combos.insert(name.to_string(), combo.clone());
                    return self.key(combo.as_str(), true, now);
                }
            } else {
                self.held.remove(name);
                if let Some(combo) = self.active_combos.remove(name) {
                    return self.key(combo.as_str(), false, now);
                }
            }
        }
        if self.profile.get("look_toggle_key").and_then(Value::as_str) == Some(name) {
            if down {
                let on = !self.look_mode;
                self.set_look_mode(on, now);
            }
            return true;
        }
        if self.profile.get("free_cursor_key").and_then(Value::as_str) == Some(name) {
            self.free_hold = down;
            self.sync_look(now);
            return true;
        }
        if down {
            if self.pressed.contains(name) {
                return true;
            }
            self.pressed.insert(name.to_string());
        } else {
            if !self.pressed.contains(name) {
                return false;
            }
            self.pressed.remove(name);
        }
        let controls: Vec<usize> = self.controls_for_key(name).to_vec();
        if down && !controls.is_empty() && same_key(name, &self.sprint_key) {
            self.arm_sprint(); // Sprint, wherever its button is: before its finger lands
        }
        let shoot = down
            && self.captured()
            && self.look_ref().is_some_and(Look::active)
            && controls.iter().any(|&c| matches!(&self.controls[c], Control::Tap(t) if t.aims()));
        let li = self.look;
        // Movement one dragged finger has not sent yet goes on with the next one: the camera finger's to the fire
        // finger on a press, the fire finger's back to the camera on the release. Before v24 it was dropped, and a
        // short click (under the 40 ms wait) dropped all the movement made while the button was down.
        let mut handover = None;
        if shoot && let Some(li) = li {
            handover = Some(self.look_at(li).finger.unsent());
            // the camera finger lifts before the fire finger lands, so only one finger ever follows the mouse and no
            // stray camera finger is left for the game
            Look::disengage(self, li);
        }
        if !down {
            if let Some(a) = self.active_aim().filter(|a| controls.contains(a)) {
                handover = Some(self.tap(a).finger.unsent());
            }
        }
        for &c in &controls {
            Control::on_key(self, c, name, down, now);
        }
        // A fire button that aims takes over the camera at once (and gives it back on release).
        self.sync_look(now);
        if let Some(u) = handover {
            if shoot {
                if let Some(a) = self.active_aim() {
                    self.tap_mut(a).finger.take_over(u, now);
                }
            } else if let Some(li) = li {
                self.look_at_mut(li).finger.take_over(u, now);
            }
        }
        !controls.is_empty()
    }

    pub fn wheel(&mut self, name: &str, now: f64) {
        if self.pressed.contains(name) {
            return;
        }
        if self.key(name, true, now) {
            self.timers.push((now + WHEEL_PULSE_SECONDS, name.to_string()));
        }
    }

    /// The held fire button that currently aims with the mouse, if any (index of the Tap control).
    pub fn active_aim(&self) -> Option<usize> {
        if !self.captured() {
            return None;
        }
        self.aim_taps.iter().copied().find(|&c| self.tap(c).pid().is_some())
    }

    /// (range px, sens x, sens y, invert y) for aiming fire buttons: borrowed from mouse look, times the look
    /// control's "while firing" trims (fire_sens_x, fire_sens_y) and the measured fire-button correction (fire_gain).
    pub fn aim_params(&self) -> (f64, f64, f64, bool) {
        let Some(look) = self.look_ref() else { return (0.25 * self.short(), 1.0, 1.0, false) };
        let invert_y = boolean(&look.d, "invert_y", false);
        let (sx, sy) = look.sens();
        let (fx, fy) = look.fire_sens();
        let (sx, sy) = (sx * fx * self.fire_gain.0, sy * fy * self.fire_gain.1);
        (look.range_px(self), sx, sy, invert_y)
    }

    /// (earliest, regular) perf_counter time mouse movement can next be sent: movement that
    /// arrives before the first cannot go out before it anyway. (0, 0) = at once.
    pub fn motion_send_times(&self) -> (f64, f64) {
        if !self.captured() {
            return (0.0, 0.0);
        }
        if let Some(aim) = self.active_aim() {
            return self.tap(aim).finger.send_times(self);
        }
        match self.look_ref() {
            Some(look) if look.active() => {
                look.finger.send_times(self)
            }
            _ => (0.0, 0.0),
        }
    }

    pub fn mouse_motion(&mut self, dx: f64, dy: f64, now: f64) {
        self.now = now;
        if self.steady {
            // v30.3: mouse speed for the flick-end refresh (Look::tick)
            let gap = now - self.last_report;
            let inst = if gap > 0.0 && gap < 0.05 { (dx.abs() + dy.abs()) / gap.max(0.001) } else { 0.0 };
            self.steady_speed = 0.5 * self.steady_speed + 0.5 * inst;
            if self.steady_speed >= crate::STEADY_FLICK_CPS {
                self.steady_flick = true;
            }
        }
        self.note_report(now);
        if !self.captured() {
            return;
        }
        let window = self.spread_window();
        if let Some(aim) = self.active_aim() {
            self.tap_mut(aim).finger.add_spread(dx, dy, now, window);
        } else if let Some(look) = self.look_mut()
            && look.active()
        {
            if window > 0.0 {
                look.finger.add_spread(dx, dy, now, window);
            } else {
                look.add(dx, dy, now);
            }
        }
    }

    /// v30.3: a flick has just slowed down (STEADY_FLICK_CPS, then under STEADY_SLOW_CPS): the camera may take a fresh
    /// finger now. The mouse resting 30 ms counts as slow.
    pub fn steady_flick_ended(&self, now: f64) -> bool {
        let speed = if now - self.last_report > 0.03 { 0.0 } else { self.steady_speed };
        self.steady && self.steady_flick && speed < crate::STEADY_SLOW_CPS
    }

    /// Bookkeeping for `mouse_report_interval` (never changes what is sent).
    fn note_report(&mut self, now: f64) {
        let gap = now - self.last_report;
        self.last_report = now;
        if gap > 0.0 && gap < 0.025 {
            // only gaps inside a movement: a pause is not the mouse's rhythm
            self.report_gaps[self.report_gap_count % self.report_gaps.len()] = gap;
            self.report_gap_count += 1;
        }
    }

    /// How often movement reaches the mapper while the mouse moves, in seconds: the median of the last 9 gaps between
    /// `mouse_motion` calls under 25 ms; None before there are 5. With a slow mouse (one report per engine pass) this
    /// is the mouse's report interval: 0.008 for the tester's (125 Hz, black boxes of 2026-11-19). With a fast mouse it
    /// is the camera's send interval (several reports per pass).
    pub fn mouse_report_interval(&self) -> Option<f64> {
        let n = self.report_gap_count.min(self.report_gaps.len());
        if n < 5 {
            return None;
        }
        let mut v: Vec<f64> = self.report_gaps[..n].to_vec();
        v.sort_by(f64::total_cmp);
        Some(v[n / 2])
    }

    /// The time to spread a report over (`smooth_mouse`), 0 = send it at once: the report interval when the mouse
    /// reports every 2.5 ms or more and the camera could send more than once in between, at most 12 ms.
    fn spread_window(&self) -> f64 {
        if !self.smooth_mouse {
            return 0.0;
        }
        match self.mouse_report_interval() {
            Some(gap) if gap >= 0.0025 && gap > 1.5 * self.move_interval => gap.min(0.012),
            _ => 0.0,
        }
    }

    /// Cursor mode: a click on the preview touches that spot on the phone.
    pub fn direct_down(&mut self, nx: f64, ny: f64) {
        if !self.enabled {
            return;
        }
        self.direct_up();
        let (x, y) = self.to_px(nx, ny);
        self.direct_pid = self.finger_down(x, y, "cursor");
    }

    pub fn direct_move(&mut self, nx: f64, ny: f64) {
        if let Some(pid) = self.direct_pid {
            let (x, y) = self.to_px(nx, ny);
            self.finger_move(pid, x, y, true);
        }
    }

    pub fn direct_up(&mut self) {
        if let Some(pid) = self.direct_pid.take() {
            self.finger_up(pid);
        }
    }

    pub fn update(&mut self, now: f64) {
        self.now = now;
        self.land_due_fingers(now);
        if !self.timers.is_empty() {
            let due: Vec<String> = self.timers.iter().filter(|t| t.0 <= now).map(|t| t.1.clone()).collect();
            if !due.is_empty() {
                self.timers.retain(|t| t.0 > now);
                for name in due {
                    self.key(name.as_str(), false, now);
                }
            }
        }
        self.sync_look(now);
        for i in 0..self.controls.len() {
            Control::tick(self, i, now);
        }
    }

    // ---- macro recorder -----------------------------------------------------------------

    /// Record every touch sent from now on (camera=False: not the mouse-look finger).
    pub fn start_recording(&mut self, now: f64, camera: bool) {
        self.recording = Some(Recording {
            t0: None,
            events: Vec::new(),
            ids: PidMap::new(),
            next: 0,
            camera,
            last: Vec::new(),
            start: now,
        });
    }

    /// Python's `_record`, the `Fingers.listener` while recording.
    fn record(&mut self, action: u8, pid: usize, x: f64, y: f64, owner: &str) {
        let Some(r) = &self.recording else { return };
        if !r.camera
            && let Some(li) = self.look
            && owner == self.controls[li].name()
        {
            return;
        }
        let t = self.now;
        let (nx, ny) = (round4(x / (self.fingers.w - 1.0)), round4(y / (self.fingers.h - 1.0)));
        let Some(r) = self.recording.as_mut() else { return };
        if action == P::DOWN {
            let t0 = *r.t0.get_or_insert(t);
            let fid = r.next;
            r.next += 1;
            r.ids.insert(pid, fid);
            r.events.push(json!([round4(t - t0), "d", fid, nx, ny]));
            r.last.push((fid, (t, nx, ny, true)));
            return;
        }
        let Some(&fid) = r.ids.get(pid) else { return }; // this finger was down before the recording began
        let Some(at) = r.last.iter().position(|(f, _)| *f == fid) else { return };
        let (lt, lx, ly, kept) = r.last[at].1;
        let t0 = r.t0.unwrap_or(t);
        if action == P::MOVE {
            // moves at most every SWIPE_STEP_SECONDS: plenty for a game that looks once a frame
            if t - lt >= SWIPE_STEP_SECONDS {
                r.events.push(json!([round4(t - t0), "m", fid, nx, ny]));
                r.last[at].1 = (t, nx, ny, true);
            } else {
                r.last[at].1 = (lt, nx, ny, false);
            }
        } else if action == P::UP {
            if !kept {
                // end exactly where the finger really was
                r.events.push(json!([round4(t - t0), "m", fid, lx, ly]));
            }
            r.events.push(json!([round4(t - t0), "u", fid]));
            r.ids.remove(pid);
            r.last.remove(at);
        }
    }

    /// Stop recording. Returns the touches as a macro "track" (empty if nothing was touched).
    pub fn stop_recording(&mut self, now: f64) -> Vec<Value> {
        let r = self.recording.take();
        let Some(mut r) = r else { return Vec::new() };
        let Some(t0) = r.t0 else { return Vec::new() };
        let end = round4(now.max(self.now) - t0);
        for (fid, (_lt, lx, ly, kept)) in std::mem::take(&mut r.last) {
            if !kept {
                r.events.push(json!([end, "m", fid, lx, ly]));
            }
            r.events.push(json!([end, "u", fid])); // still held when the recording stopped
        }
        r.events
    }

    pub fn release_all(&mut self) {
        self.releasing = true;
        for i in 0..self.controls.len() {
            Control::release(self, i);
        }
        self.direct_up();
        for pid in self.fingers.pos.keys() {
            self.finger_up(pid);
        }
        self.releasing = false;
        self.pressed.clear();
        self.held.clear();
        self.active_combos.clear();
        self.timers.clear();
        self.free_hold = false;
        self.sprint_armed = false;
    }

    fn sync_look(&mut self, now: f64) {
        let Some(li) = self.look else { return };
        let want = self.captured() && self.active_aim().is_none();
        let active = self.look_at(li).active();
        if want && !active {
            self.direct_up();
            Look::engage(self, li, now);
        } else if !want && active {
            Look::disengage(self, li);
        }
    }
}
