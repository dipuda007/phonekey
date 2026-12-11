//! Turns keyboard and mouse input into virtual fingers on the phone.
//!
//! Works in phone pixel space; the [`Fingers`] object normalizes coordinates before sending,
//! so the phone server scales them to its real resolution.
//!
//! - [`Fingers`], [`Dragger`] and [`Mapper`] are structs.
//! - `Control` is an enum [`Control`] over the structs [`Tap`], [`Joystick`], [`Look`], [`AndroidKey`], [`Macro`]. A
//!   control is addressed by its index in `Mapper::controls`; the methods that need the mapper are associated
//!   functions taking `(m: &mut Mapper, i: usize, ..)` (a Rust struct cannot hold a pointer to the mapper that owns
//!   it).
//! - A control's settings (`d`) are a `serde_json::Value` copy of the profile's control; the mapper reads it live on
//!   every move (see [`Mapper::look_data_mut`] to change it while playing).
//!
//! Threading: the app holds the `Mapper` in a `Mutex`, so there is no lock here (every method takes `&mut self`, and
//! nested calls like `key` -> `set_look_mode` just work).

mod android_key;
mod camera_state;
mod control;
mod dragger;
mod fingers;
mod joystick;
mod jv;
mod look;
mod macros;
mod mapper;
mod tap;

pub use android_key::AndroidKey;
pub use camera_state::{CameraState, game_gain};
pub use control::Control;
pub use dragger::Dragger;
pub use fingers::{Fingers, KeySender, PidMap, TouchObserver, TouchSender};
pub use joystick::Joystick;
pub use look::Look;
pub use macros::{FingerId, Macro, MacroEvent, swipe_points};
pub use mapper::{Mapper, Recording, Reland};
pub use tap::Tap;

// The tuning constants live in pk-base (one copy).
pub use pk_base::tuning::{DEFAULT_FAR_DAMPING, MEASURED_DAMPING};

pub const MAX_FINGERS: usize = 10;
pub const REFERENCE_SHORT_SIDE: f64 = 1080.0; // sensitivity 1.0 = 1 phone pixel per mouse count on a 1080p screen
pub const TAP_SECONDS: f64 = 0.05;
pub const WHEEL_PULSE_SECONDS: f64 = 0.06;
pub const MAX_REPEAT_RATE: f64 = 30.0; // taps per second; faster taps get merged by the game's frame loop
pub const UNLIMITED_RANGE: f64 = 1.0; // look range at or above this: no circle, only the screen edge
pub const JOYSTICK_ZONE_SCALE: f64 = 2.2; // the camera finger keeps out of this many stick radii around a joystick
// The game's joystick territory: where its movement stick takes a LANDING finger. The stick floats: a touch that
// begins on the empty left part of the screen becomes the stick there (the tester: "like when you drag on the empty
// left half"). PhoneKey counts two parts as territory: the block around each joystick (JOYSTICK_ZONE_SCALE radii, to
// the left and bottom edges) and everything left of JOYSTICK_TERRITORY_X of the width. Fingers land outside it, and
// the aiming fire finger never drags into it (Dragger::avoid_territory).
// Measured on the phone on 2026-11-10 (v24/lab/exp_border.py, the test game, 2400x1080): a finger landing at
// x <= 0.495 of the width went to the stick and one landing at x >= 0.500 turned the camera, the same at y 0.30, 0.50
// and 0.60. So the game's line is 0.50; 0.51 keeps 24 px of margin. v16-v23 used 0.45 ("HOME_MIN_X"), which left the
// strip from 0.45 to 0.50 unguarded for landings. A finger that is already down is a different case: it is NOT taken
// by the stick when another finger lands (a camera finger at x 0.47, 0.40 and 0.30: 41 of 42 trials stayed a camera
// finger; a fire finger dragged to 0.47 or 0.40: 12 of 12). Only a finger off the screen is dropped then.
pub const JOYSTICK_TERRITORY_X: f64 = 0.51;
// v25.2, now OFF (Mapper::home_camera_for_territory false): it did not stop the glitch in the tester's 19:15:27 F10
// file and cost 17 camera re-lands in about 2.5 minutes. A camera finger left of this (of the width), or in the
// joystick zone, landed again on its anchor before a button on
// the left half (in the joystick territory, not the stick) landed or lifted: Mapper::before_territory_change. From the
// tester's F10 files of 2026-11-19 (18:51, 19:04:09, 19:04:50): every joystick glitch began when Left Shift (a
// movement button at 0.07, 0.49) landed about 65 ms after WASD was let go while the camera finger was at x 0.418,
// 0.513, 0.520 (and 0.473); the same press with the camera finger at 0.550 to 0.671 did nothing (5 times). 0.51 would
// have missed two of them. The tester's anchor is 0.55, so a camera finger that has just landed is never re-landed.
pub const CAMERA_GUARD_X: f64 = 0.54;
pub const UNBOUNDED_LIMIT_SCREENS: f64 = 3.0; // an unbounded finger lands again this many screen heights from its anchor
pub const RELAND_SETTLE_SECONDS: f64 = 0.018; // about one game frame: let the game see a new finger land before it moves
// What a re-land in the middle of a drag costs: the game ignores the first 20 to 25 px of a fresh touch (measured
// 2026-09-28: frames identical for 0-20 px; on 2026-11-10 a 20 px move after a fresh landing turned exactly 0.0
// degrees in 10 of 10 trials), so lifting and landing a camera finger again mid-turn lost 24% of a 110 degree turn
// (26.5 degrees). When PhoneKey itself lands a dragged finger again while it moves (it reached a wall, or another
// finger lands while it is off the screen), the first move of the new finger jumps this many px further the way it
// moves, so the game swallows the jump and not the player's movement. One landing gets one jump: the larger of this
// and the profile's own "start_kick".
pub const RELAND_DEAD_ZONE_PX: f64 = 20.0;
// Fire-button drags (aim_drag): a correction for how much the game turns per finger px of a finger that landed on
// the fire button, relative to one that landed on the camera anchor. Applied on top of the camera sensitivity and the
// look control's fire_sens_x / fire_sens_y. Measured on the phone on 2026-11-10: the Fire button turns 0.95 to 1.00 of
// the camera's turn per px, so both stay 1.0.
pub const FIRE_DRAG_GAIN_X: f64 = 1.0;
pub const FIRE_DRAG_GAIN_Y: f64 = 1.0;
// The game turns the camera more per pixel the farther a drag gets from where the finger landed.
// The look control's "far_curve" undoes that:
//   "custom":     each sideways step / (1 + far_damping * distance / width), far_damping 4.0 by default.
//   "measured":   the same formula with the strength measured on a test phone (tools/measure_camera.py,
//                 2026-09-26): the test game turns 3.24 * (1 + distance / 123 px) image px per finger px,
//                 i.e. strength 2400 / 123 = 19.5. Fire-button drags speed up the same way.
//   "off"
// (DEFAULT_FAR_DAMPING and MEASURED_DAMPING are re-exported from pk-base above.)
// v29 wide re-lands (Mapper::wide_relands, opt-in; Dragger::wide_landing): a camera finger that lands again at a wall in
// a sideways turn lands on the side away from the turn. The spot keeps this far (of the short side; 130 px at 1080)
// from the centre of every button of the profile (taps and macros), so the landing presses nothing ...
pub const WIDE_RELAND_CLEARANCE: f64 = 0.12;
// ... leaves at least this much room (of the width; 120 px at 2400) the other way, so a turn that reverses right after
// does not run into a wall at once ...
pub const WIDE_RELAND_RESERVE: f64 = 0.05;
// ... and is used only when the next drag gets at least this much more room (of the width; 48 px) than from the anchor.
pub const WIDE_RELAND_MIN_GAIN: f64 = 0.02;
pub const FAR_DAMPED_MAX_X: f64 = 0.5; // a damped camera finger lands again after this many screen widths sideways
/// v30.3 steady sensitivity (`Mapper::steady`): a resting camera finger farther than this from its landing point (px
/// on a 1080 px short side, any direction) gets a fresh finger, after the mouse rested STEADY_REST_SECONDS
pub const STEADY_REFRESH_PX: f64 = 120.0;
pub const STEADY_REST_SECONDS: f64 = 0.040;
/// v30.3: a flick (mouse faster than this, counts per second) that slows below STEADY_SLOW_CPS also refreshes a drifted
/// finger: the aim after a flick starts on a fresh finger (v30/progress/sens-sim.md)
pub const STEADY_FLICK_CPS: f64 = 6000.0;
pub const STEADY_SLOW_CPS: f64 = 1500.0;
/// v30.3: the dead-zone jump with steady sensitivity on (the game's dead zone measured 20-25 px; a jump shorter than
/// the zone swallows a reversed stroke)
pub const STEADY_KICK_PX: f64 = 22.0;
pub const IDLE_RELAND_X: f64 = 0.2; // resting mouse: land again if the finger is this many widths from its landing point
pub const IDLE_RELAND_Y: f64 = 0.5; // ... or this many heights
pub const IDLE_RELAND_TOTAL: f64 = 0.23; // ... or (with a curve) after this many widths of sideways mouse movement
pub const CURVE_MAX_TOTAL: f64 = 2.5; // a curved drag lands again after this many widths of sideways mouse movement
pub const CATCHUP_SECONDS: f64 = 0.025; // movement held back while a finger lands is paid out over this long, not in one jump
// A loop pass that comes a little early still sends: without this, passes that arrive every ~2 ms
// against a 2 ms limit skip every other time and the camera updates unevenly.
pub const STEP_TOLERANCE: f64 = 0.75;

// A dragged finger never lands in the strip at the right edge where Android's back gesture starts (gesture
// navigation): a finger landing there and moving left pulled up the system gesture, and the system then took every
// PhoneKey finger away from the game until all were up.
pub const SAFE_EDGE_X: f64 = 0.06; // of the screen width, in from the right edge (2400 px: 144 px)
/// The mouse resting this long is a pause: a camera finger that should start a fresh drag or that roamed off screen /
/// into the joystick area lands again then, while nothing moves, instead of in the middle of a turn. 50 ms: a hand still
/// aiming sends a report every few ms.
pub const SETTLE_SECONDS: f64 = 0.05;

// Fire and stick timings: a finger lands and holds still for a couple of game frames before it moves, so the game
// always sees a clean press first.
pub const WAIT_AFTER_SHOOT_SECONDS: f64 = 0.040; // fire finger lands, then starts following the mouse
// An aiming fire finger that reaches a wall (the screen edge after 269 px of pulling down with the tester's layout)
// lifts and a new finger lands on the button. Sent back to back, the game got the lift of the old finger and the
// press of the new one in the same frame, and sometimes ended up not firing: the tester had to click again ("after 3
// to 4 shots it stops firing", 2026-11-10). With this gap the game sees the lift in one frame and the press in a
// later one, whatever order it handles fingers in. Two game frames and a little.
pub const FIRE_RELAND_GAP_SECONDS: f64 = 0.040;
pub const JOYSTICK_ACTIVATION_SECONDS: f64 = 0.030; // stick finger lands, then moves (30 ms: two frames at 60 fps)
// When the last direction key is let go the stick finger goes back to the centre and stays down this long before it
// lifts (Joystick::rest explains why: the tester's F10 files of 2026-11-19). A key pressed meanwhile moves the same
// finger. Mapper::stick_rest_s; 0 lifts at once (v25.2 and older, and again since v25.4: the resting finger stopped
// the tester's Sprint button from working; this is the value v25.3 used).
pub const STICK_REST_SECONDS: f64 = 0.5;

pub const SWIPE_STEP_SECONDS: f64 = 0.008; // a macro swipe moves its finger this often
pub const MIN_LOOP_SECONDS: f64 = 0.03; // a looping macro with (almost) no duration waits this long between rounds
pub const PLAY_MODES: [&str; 3] = ["once", "repeat", "toggle"];

/// The default camera rate (`Mapper::new`).
pub const DEFAULT_LOOK_RATE_HZ: f64 = 500.0;
/// The default rest before a wandered camera finger lands home (`Mapper::new`).
pub const DEFAULT_RECENTER_MS: f64 = 90.0;
