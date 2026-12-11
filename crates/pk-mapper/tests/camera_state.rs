//! `Mapper::camera_state`: where the finger mouse look drives is relative to its landing point, and what the game's
//! gain and PhoneKey's long-drag fix make of that (v28 X-ray camera meter).

mod common;

use common::*;
use pk_base::protocol::{DOWN, MOVE};
use pk_mapper::{CameraState, Mapper, game_gain};
use serde_json::{Value, json};

const W: f64 = 2400.0;
const H: f64 = 1080.0;

/// The tester's camera (tests/data/shooter_profile.json, 2026-11-19): phonekey style at (0.55, 0.62), range 1, not off
/// screen, sens 0.27 / 0.4, far curve "custom" with damping 5; Fire (mouse left, aim drag) and the stick.
fn test_look(look: Value) -> Value {
    let mut camera = json!({"range": 1.0, "offscreen": false, "sens_x": 0.27, "sens_y": 0.4, "far_damping": 5.0,
                            "far_curve": "custom", "start_kick": 0.0, "style": "phonekey", "label": "Camera"});
    update(&mut camera, look);
    let mut p = profile_with(vec![
        ctl("look", Some(0.55), Some(0.62), camera),
        ctl("tap", Some(0.8256), Some(0.721), json!({"key": "mouse left", "mode": "hold", "label": "Fire", "aim_drag": true})),
        ctl("joystick", Some(0.1759), Some(0.7879), json!({"radius": 0.1618, "label": "Move"})),
    ]);
    p["look_toggle_key"] = json!("left ctrl");
    p
}

struct Rig {
    r: Rec,
    m: Mapper,
    t: f64,
}

impl Rig {
    fn new(profile: Value) -> Rig {
        let r = Rec::new();
        let mut m = r.mapper(500.0, 90.0);
        m.set_display(2400, 1080);
        m.load(&profile);
        Rig { r, m, t: 0.0 }
    }

    fn key(&mut self, name: &str, down: bool) {
        self.m.key(name, down, self.t);
    }

    fn look_toggle(&mut self) {
        self.key("left ctrl", true);
        self.key("left ctrl", false);
    }

    /// Engine passes 2 ms apart with this much mouse movement each.
    fn turn(&mut self, dx: f64, dy: f64, secs: f64) {
        for _ in 0..(secs / 0.002).round() as usize {
            self.t += 0.002;
            if dx != 0.0 || dy != 0.0 {
                self.m.mouse_motion(dx, dy, self.t);
            }
            self.m.update(self.t);
        }
    }

    /// (landing x, y, current x, y) in px of the last finger that landed, from the touches the phone got.
    fn last_finger(&self) -> (f64, f64, f64, f64) {
        let touches = self.r.touches();
        let at = touches.iter().rposition(|t| t.0 == DOWN).expect("a finger landed");
        let (_, pid, lx, ly) = touches[at];
        let (cx, cy) = touches[at..].iter().filter(|t| t.1 == pid && t.0 == MOVE).last().map_or((lx, ly), |t| (t.2, t.3));
        (lx * (W - 1.0), ly * (H - 1.0), cx * (W - 1.0), cy * (H - 1.0))
    }
}

#[track_caller]
fn near(a: f64, b: f64) {
    // touches go out as normalized floats: allow for their rounding (1e-4 of a px is plenty)
    almost(a, b, 1e-3);
}

#[test]
fn nothing_down_reads_as_a_fresh_touch() {
    let rig = Rig::new(test_look(json!({})));
    let s = rig.m.camera_state();
    assert_eq!(
        s,
        CameraState { down: false, dist_x_px: 0.0, dist_y_px: 0.0, game_gain: 1.0, damping: 1.0, net_gain: 1.0, relands: 0 }
    );
    // a mapper without any look control too
    let r = Rec::new();
    let m = r.default_mapper();
    assert!(!m.camera_state().down);
    assert_eq!(m.camera_state().net_gain, 1.0);
}

#[test]
fn a_fresh_camera_finger_is_at_its_landing_point() {
    let mut rig = Rig::new(test_look(json!({})));
    rig.look_toggle();
    let s = rig.m.camera_state();
    assert!(s.down);
    assert_eq!((s.dist_x_px, s.dist_y_px), (0.0, 0.0));
    assert_eq!((s.game_gain, s.damping, s.net_gain), (1.0, 1.0, 1.0));
}

#[test]
fn the_owners_damping_5_lets_the_camera_speed_up_as_the_finger_goes_right() {
    let mut rig = Rig::new(test_look(json!({})));
    rig.look_toggle();
    rig.turn(10.0, 2.0, 0.3);
    let (lx, ly, cx, cy) = rig.last_finger();
    let s = rig.m.camera_state();
    assert!(s.down);
    near(s.dist_x_px, cx - lx);
    near(s.dist_y_px, cy - ly);
    assert!(s.dist_x_px > 100.0, "{}", s.dist_x_px);
    let d = s.dist_x_px;
    almost(s.game_gain, 1.0 + d / 123.0, 0.002 * s.game_gain); // 2400 / 19.5 = 123.08
    almost(s.damping, 1.0 + 5.0 * d / W, 1e-9);
    almost(s.net_gain, s.game_gain / s.damping, 1e-12);
    assert!(s.net_gain > 1.3, "{}", s.net_gain); // the drift the tester feels
}

#[test]
fn the_measured_curve_cancels_the_games_gain_everywhere() {
    let mut rig = Rig::new(test_look(json!({"far_curve": "measured"})));
    rig.look_toggle();
    for _ in 0..5 {
        rig.turn(-14.0, 1.0, 0.1);
        let s = rig.m.camera_state();
        assert!(s.down && s.dist_x_px < 0.0);
        almost(s.net_gain, 1.0, 1e-12);
        almost(s.game_gain, s.damping, 1e-12);
    }
}

#[test]
fn far_curve_off_leaves_the_whole_speed_up() {
    let mut rig = Rig::new(test_look(json!({"far_curve": "off"})));
    rig.look_toggle();
    rig.turn(6.0, 0.0, 0.2);
    let s = rig.m.camera_state();
    assert_eq!(s.damping, 1.0);
    almost(s.net_gain, game_gain(s.dist_x_px, W), 1e-12);
    assert!(s.net_gain > 1.5);
}

#[test]
fn the_aiming_fire_finger_is_reported_while_fire_is_held() {
    let mut rig = Rig::new(test_look(json!({})));
    rig.look_toggle();
    rig.turn(5.0, 0.0, 0.1);
    rig.key("mouse left", true);
    let s = rig.m.camera_state();
    assert!(s.down);
    assert_eq!((s.dist_x_px, s.dist_y_px), (0.0, 0.0)); // the fire finger just landed on its button
    rig.turn(-4.0, 6.0, 0.3);
    let (lx, ly, cx, cy) = rig.last_finger();
    assert_eq!((lx, ly), (0.8256 * (W - 1.0), 0.721 * (H - 1.0)));
    let s = rig.m.camera_state();
    near(s.dist_x_px, cx - lx);
    near(s.dist_y_px, cy - ly);
    almost(s.damping, 1.0 + 5.0 * s.dist_x_px.abs() / W, 1e-9);
    rig.key("mouse left", false);
    let s = rig.m.camera_state();
    assert!(s.down);
    assert_eq!((s.dist_x_px, s.dist_y_px), (0.0, 0.0)); // the camera finger is back on its anchor
}

#[test]
fn look_off_lifts_the_finger_and_a_rest_reland_is_counted_and_starts_fresh() {
    let mut rig = Rig::new(test_look(json!({})));
    rig.look_toggle();
    rig.turn(20.0, 0.0, 0.35); // far right of the anchor (more than IDLE_RELAND_X of the width)
    let before = rig.m.camera_state();
    assert!(before.dist_x_px > 0.2 * W, "{}", before.dist_x_px);
    assert_eq!(before.relands, 0);
    rig.turn(0.0, 0.0, 0.2); // the mouse rests: the finger lands again on its anchor
    let after = rig.m.camera_state();
    assert_eq!(after.relands, 1);
    assert_eq!(rig.m.relands.rest, 1);
    assert_eq!((after.dist_x_px, after.net_gain), (0.0, 1.0));
    rig.look_toggle();
    assert!(!rig.m.camera_state().down);
    assert_eq!(rig.m.camera_state().relands, 1); // the tester's own toggle is not a re-land
}

#[test]
fn reading_the_state_sends_nothing() {
    let mut rig = Rig::new(test_look(json!({})));
    rig.look_toggle();
    rig.turn(7.0, 1.0, 0.1);
    let n = rig.r.len();
    for _ in 0..10 {
        let _ = rig.m.camera_state();
    }
    assert_eq!(rig.r.len(), n);
}
