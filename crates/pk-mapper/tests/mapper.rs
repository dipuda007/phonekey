//! Mapper behaviour: joystick, taps, mouse look, fire aiming, macros, and the wire encoding.

mod common;

use common::*;
use pk_base::profiles;
use pk_base::protocol::{self as P, DOWN, MOVE, UP};
use pk_mapper::{MEASURED_DAMPING, Mapper, RELAND_DEAD_ZONE_PX};
use serde_json::{Value, json};

fn make_profile() -> Value {
    profile_with(vec![
        ctl(
            "joystick",
            Some(0.2),
            Some(0.7),
            json!({"radius": 0.1, "modifier_key": "left ctrl", "modifier_scale": 0.5}),
        ),
        ctl("look", Some(0.6), Some(0.4), json!({"range": 0.2, "sens_x": 1.0, "sens_y": 1.0})),
        ctl("tap", Some(0.9), Some(0.6), json!({"key": "mouse left"})),
        ctl("tap", Some(0.8), Some(0.8), json!({"key": "r", "mode": "tap"})),
        ctl("tap", Some(0.7), Some(0.8), json!({"key": "c", "mode": "toggle"})),
        ctl("android_key", None, None, json!({"key": "backspace", "android_key": "BACK"})),
    ])
}

fn px(t: Touch) -> (f64, f64) {
    (t.2 * 2399.0, t.3 * 1079.0)
}

/// `MapperTest.setUp`
fn setup() -> (Rec, Mapper) {
    let r = Rec::new();
    let mut m = r.mapper(1000.0, 250.0);
    m.set_display(2400, 1080);
    m.load(&make_profile());
    (r, m)
}

fn run_until(m: &mut Mapper, mut t: f64, end: f64) -> f64 {
    while t < end - 1e-9 {
        t += 0.001;
        m.update(t);
    }
    t
}

fn drive(m: &mut Mapper, dx: f64, dy: f64, steps: usize, mut t: f64) -> f64 {
    for _ in 0..steps {
        t += 0.003;
        m.mouse_motion(dx, dy, t);
        m.update(t);
    }
    t
}

/// `self.m.load(p)` with the look control changed first, then mouse look on (`unlimited_look`).
fn unlimited_look(m: &mut Mapper, x: f64, y: f64) {
    let mut p = make_profile();
    update(control_of(&mut p, "look"), json!({"range": 1.0, "offscreen": true, "x": x, "y": y}));
    m.load(&p);
    m.set_look_mode(true, 0.0);
}

fn look_set(m: &mut Mapper, key: &str, value: Value) {
    m.look_data_mut().expect("a look control")[key] = value;
}

fn cam(m: &Mapper) -> usize {
    m.look_pid().expect("the camera finger is down")
}

fn pos(m: &Mapper, pid: usize) -> (f64, f64) {
    m.fingers.pos[pid]
}

fn aim_pid(m: &Mapper) -> usize {
    m.tap(m.active_aim().expect("an aiming fire button")).pid().expect("its finger is down")
}

#[test]
fn test_joystick_press_and_release() {
    let (r, mut m) = setup();
    m.key("w", true, 0.0);
    assert_eq!(r.actions(), [DOWN]); // lands first
    m.update(0.02);
    assert_eq!(r.len(), 1); // still activating
    m.update(0.06);
    assert_eq!(r.actions(), [DOWN, MOVE, MOVE]);
    let (cx, cy) = px(r.touches()[0]);
    almost(cx, 0.2 * 2399.0, 0.1);
    let (tx, ty) = px(r.last());
    almost(tx, cx, 0.5);
    almost(cy - ty, 0.1 * 1080.0, 0.5); // radius * short side, upward
    m.key("w", false, 0.1);
    assert_eq!(r.last().0, UP);
    assert!(m.fingers.pos.is_empty());
}

#[test]
fn test_joystick_diagonal_and_modifier() {
    let (r, mut m) = setup();
    m.key("w", true, 0.0);
    m.key("d", true, 0.0);
    m.update(0.06);
    let (cx, cy) = px(r.touches()[0]);
    let (tx, ty) = px(r.last());
    almost((tx - cx).hypot(ty - cy), 108.0, 0.5);
    assert!(tx > cx);
    m.key("left ctrl", true, 0.0);
    let (tx, ty) = px(r.last());
    almost((tx - cx).hypot(ty - cy), 54.0, 0.5);
    // only one finger for the stick
    assert_eq!(m.fingers.pos.len(), 1);
}

#[test]
fn test_hold_tap_uses_second_finger() {
    let (r, mut m) = setup();
    m.key("w", true, 0.0);
    m.key("mouse left", true, 0.0);
    assert_eq!(m.fingers.pos.len(), 2);
    let mut pids: Vec<u8> = r.touches().iter().map(|t| t.1).collect();
    pids.sort_unstable();
    pids.dedup();
    assert_eq!(pids, [0, 2]); // the stick on its own id 0, the button on the first id above the stick's (STICK_IDS)
    m.key("mouse left", false, 0.0);
    let last = r.last();
    assert_eq!((last.0, last.1), (UP, 2));
}

#[test]
fn test_tap_mode_auto_release() {
    let (r, mut m) = setup();
    m.key("r", true, 1.0);
    assert_eq!(r.last().0, DOWN);
    m.key("r", false, 1.01);
    assert_eq!(m.fingers.pos.len(), 1); // still down until the timer
    assert!(m.needs_fast_tick());
    m.update(1.2);
    assert_eq!(r.last().0, UP);
    assert_eq!(m.fingers.pos.len(), 0);
}

#[test]
fn test_toggle_mode() {
    let (_r, mut m) = setup();
    m.key("c", true, 0.0);
    m.key("c", false, 0.0);
    assert_eq!(m.fingers.pos.len(), 1);
    m.key("c", true, 0.1);
    m.key("c", false, 0.1);
    assert_eq!(m.fingers.pos.len(), 0);
}

#[test]
fn test_look_mode_engage_move_and_recenter() {
    let (r, mut m) = setup();
    m.key("`", true, 0.0);
    assert!(m.captured());
    assert_eq!(r.last().0, DOWN);
    let (ax, ay) = px(r.last());
    m.mouse_motion(10.0, 5.0, 0.0);
    m.update(0.01); // the finger just landed: movement waits one frame
    assert_eq!(r.last().0, DOWN);
    m.update(0.019);
    assert_eq!(r.last().0, MOVE);
    let (mx, _) = px(r.last());
    assert!(mx - ax < 5.0); // held-back movement is paid out, not sent in one jump
    let mut t = run_until(&mut m, 0.019, 0.06);
    let (mx, my) = px(r.last());
    almost(mx - ax, 10.0, 0.5);
    almost(my - ay, 5.0, 0.5);
    // push past the 0.2 * 1080 = 216 px range: finger lifts and lands on the anchor again,
    // and the movement of that moment follows after the landing instead of being lost
    m.mouse_motion(195.0, 0.0, t); // 205 px from the anchor: still inside
    t += 0.001;
    m.update(t);
    let (mx, _) = px(r.last());
    almost(mx - ax, 205.0, 0.5); // no hold: sent at once
    let n = r.len();
    m.mouse_motion(50.0, 0.0, t); // 255 px: past the range
    t += 0.001;
    m.update(t);
    assert_eq!(r.actions_from(n), [UP, DOWN]);
    m.update(t + 0.01); // still settling: nothing sent
    assert_eq!(r.len(), n + 2);
    t = run_until(&mut m, t, t + 0.07);
    assert_eq!(r.last().0, MOVE);
    let (mx, _) = px(r.last());
    // the 50 px step is not lost, and the new finger jumps the game's dead zone further (1080p screen: 1 px per px)
    almost(mx - ax, 50.0 + RELAND_DEAD_ZONE_PX, 0.5);
    let _ = t;
    // idle -> quiet recenter (only once the finger is a fair way from the anchor: here 70 px, over a quarter of the
    // 216 px range; test_resting_mouse_keeps_a_near_finger covers the near finger that stays)
    let n = r.len();
    m.update(2.0);
    assert_eq!(r.actions_from(n), [UP, DOWN]);
    // toggle off lifts the camera finger
    m.key("`", true, 1.1); // (auto-repeat of the first press: ignored)
    assert!(m.captured());
    m.key("`", false, 1.1);
    m.key("`", true, 1.1);
    assert!(!m.captured());
    assert!(m.fingers.pos.is_empty());
}

#[test]
fn test_look_rate_limit_accumulates() {
    let r = Rec::new();
    let mut m = r.mapper(100.0, 90.0);
    m.load(&make_profile());
    m.set_look_mode(true, 0.0);
    m.mouse_motion(1.0, 0.0, 0.05);
    m.update(0.05);
    let n = r.len();
    m.mouse_motion(2.0, 0.0, 0.051);
    m.mouse_motion(3.0, 0.0, 0.052);
    m.update(0.053); // too soon: nothing sent
    assert_eq!(r.len(), n);
    m.update(0.061);
    assert_eq!(r.len(), n + 1);
}

#[test]
fn test_free_cursor_hold() {
    let (_r, mut m) = setup();
    m.key("`", true, 0.0);
    m.key("left alt", true, 0.1);
    assert!(!m.captured());
    assert!(m.fingers.pos.is_empty());
    m.key("left alt", false, 0.2);
    m.update(0.2);
    assert!(m.captured());
    assert_eq!(m.fingers.pos.len(), 1);
}

#[test]
fn test_android_key() {
    let (r, mut m) = setup();
    m.key("backspace", true, 0.0);
    m.key("backspace", false, 0.0);
    assert_eq!(r.keys(), [(DOWN, 4), (UP, 4)]);
}

#[test]
fn test_wheel_pulse() {
    let (_r, mut m) = setup();
    let mut p = make_profile();
    p["controls"].as_array_mut().unwrap().push(ctl("tap", Some(0.5), Some(0.5), json!({"key": "wheel up"})));
    m.load(&p);
    m.wheel("wheel up", 0.0);
    assert_eq!(m.fingers.pos.len(), 1);
    m.update(0.1);
    assert_eq!(m.fingers.pos.len(), 0);
}

#[test]
fn test_release_all_and_pause() {
    let (_r, mut m) = setup();
    m.key("w", true, 0.0);
    m.key("mouse left", true, 0.0);
    m.set_look_mode(true, 0.0);
    assert_eq!(m.fingers.pos.len(), 3);
    m.set_enabled(false);
    assert!(m.fingers.pos.is_empty());
    assert!(!m.key("w", true, 0.1));
}

#[test]
fn test_direct_touch() {
    let (r, mut m) = setup();
    m.direct_down(0.5, 0.5);
    m.direct_move(0.6, 0.5);
    m.direct_up();
    assert_eq!(r.actions(), [DOWN, MOVE, UP]);
}

#[test]
fn test_ten_finger_limit() {
    let (_r, mut m) = setup();
    let mut p = profiles::normalize(&json!({"name": "many"}));
    p["controls"] = Value::Array(
        (0..12).map(|i| ctl("tap", Some(f64::from(i) / 12.0), Some(0.5), json!({"key": i.to_string()}))).collect(),
    );
    m.load(&p);
    for i in 0..12 {
        m.key(i.to_string().as_str(), true, 0.0);
    }
    assert_eq!(m.fingers.pos.len(), 10);
    for i in 0..12 {
        m.key(i.to_string().as_str(), false, 0.0);
    }
    assert!(m.fingers.pos.is_empty());
}

#[test]
fn test_relanding_finger_gets_new_pointer_id() {
    let (r, mut m) = setup();
    m.key("w", true, 0.0); // stick takes id 0
    m.key("`", true, 0.0); // camera takes id 1
    let cam0 = cam(&m);
    m.mouse_motion(400.0, 0.0, 0.01); // past the range: lift and land again
    run_until(&mut m, 0.01, 0.08);
    assert_ne!(m.look_pid(), Some(cam0));
    let ups: Vec<Touch> = r.touches().into_iter().filter(|t| t.0 == UP).collect();
    assert_eq!(usize::from(ups.last().unwrap().1), cam0);
}

#[test]
fn test_fire_aims_with_the_mouse() {
    let (r, mut m) = setup();
    let mut p = make_profile();
    control_with_key(&mut p, "mouse left")["aim_drag"] = json!(true);
    m.load(&p);
    m.set_look_mode(true, 0.0);
    assert!(m.look_pid().is_some());
    let n = r.len();
    m.key("mouse left", true, 0.1);
    assert_eq!(r.actions_from(n), [UP, DOWN]); // camera lifts, then fire lands
    assert!(m.look_pid().is_none()); // camera finger lifts while firing
    assert_eq!(m.active_aim(), Some(m.controls_for_key("mouse left")[0]));
    let (fx, fy) = pos(&m, aim_pid(&m));
    m.mouse_motion(20.0, -10.0, 0.11);
    m.update(0.12); // waiting after the shot: nothing moves yet
    assert_eq!(pos(&m, aim_pid(&m)), (fx, fy));
    run_until(&mut m, 0.12, 0.19);
    let (nx, ny) = pos(&m, aim_pid(&m));
    almost(nx - fx, 20.0, 0.5); // the fire finger follows the mouse
    almost(ny - fy, -10.0, 0.5);
    m.key("mouse left", false, 0.2);
    assert!(m.look_pid().is_some()); // camera finger is back on its anchor
    assert_eq!(m.fingers.pos.len(), 1);
}

#[test]
fn test_fire_drag_left_never_reaches_the_joystick() {
    let (r, mut m) = setup();
    let mut p = make_profile();
    control_with_key(&mut p, "mouse left")["aim_drag"] = json!(true);
    update(control_of(&mut p, "look"), json!({"range": 1.0, "offscreen": true}));
    m.load(&p);
    m.set_look_mode(true, 0.0);
    m.key("w", true, 0.0); // walking forward
    m.update(0.06);
    let w = m.controls_for_key("w")[0];
    let stick = m.controls[w].pid().unwrap();
    m.key("mouse left", true, 0.1); // fire, then drag hard to the left and down
    let mut t = 0.1;
    for _ in 0..200 {
        t += 0.003;
        m.mouse_motion(-15.0, 2.0, t);
        m.update(t);
    }
    for (action, pid, nx, ny) in r.touches() {
        if usize::from(pid) != stick && action == MOVE {
            assert!(!m.in_joystick_zone(nx * 2399.0, ny * 1079.0), "{pid} {nx} {ny}");
        }
    }
    assert_eq!(m.controls[w].pid(), Some(stick)); // the stick finger was never disturbed
    assert_eq!(m.fingers.pos.len(), 2); // stick + fire, no camera finger
}

#[test]
fn test_fire_without_aim_drag_keeps_camera() {
    let (_r, mut m) = setup();
    m.set_look_mode(true, 0.0);
    m.key("mouse left", true, 0.1);
    assert!(m.look_pid().is_some());
    assert!(m.active_aim().is_none());
}

#[test]
fn test_unlimited_range_slides_past_the_screen_edge() {
    let (r, mut m) = setup();
    let mut p = make_profile();
    let look = control_of(&mut p, "look");
    look["range"] = json!(1.0);
    look["x"] = json!(0.5);
    m.load(&p);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = 0.0;
    for _ in 0..250 {
        // 2500 px right: past the edge, within the 3-screen limit
        t += 0.003;
        m.mouse_motion(10.0, 0.0, t);
        m.update(t);
    }
    assert_eq!(m.look_pid(), Some(cam0)); // never lifted
    let x = pos(&m, cam0).0;
    almost(x - 0.5 * 2399.0, 2500.0, 12.0);
    assert!(r.last().2 > 1.0); // sent past the right edge
    m.update(t + 1.0); // resting: lands back on the anchor
    assert_ne!(m.look_pid(), Some(cam0));
    almost(pos(&m, cam(&m)).0, 0.5 * 2399.0, 1.0);
}

#[test]
fn test_unlimited_range_uses_the_whole_screen() {
    let (_r, mut m) = setup();
    let mut p = make_profile();
    let look = control_of(&mut p, "look");
    look["offscreen"] = json!(false);
    look["range"] = json!(1.0); // unlimited
    look["x"] = json!(0.5);
    m.load(&p);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = 0.0;
    for _ in 0..100 {
        // 1000 px to the right in small steps
        t += 0.003;
        m.mouse_motion(10.0, 0.0, t);
        m.update(t);
    }
    assert_eq!(m.look_pid(), Some(cam0)); // never lifted: 1000 px fits between anchor and edge
    let ax = 0.5 * 2399.0;
    almost(pos(&m, cam0).0 - ax, 1000.0, 1.0);
    for _ in 0..30 {
        // 300 px more reaches the screen edge: lands again
        t += 0.003;
        m.mouse_motion(10.0, 0.0, t);
        m.update(t);
    }
    assert_ne!(m.look_pid(), Some(cam0));
}

#[test]
fn test_camera_finger_keeps_out_of_the_joystick_area() {
    let (r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5); // stick at (0.2, 0.7), radius 0.1 -> zone x<=~717, y>=~518
    let cam0 = cam(&m);
    drive(&mut m, -10.0, 1.0, 100, 0.0); // drift left and a little down, toward the stick
    assert_ne!(m.look_pid(), Some(cam0)); // landed again instead of entering the zone
    for (action, _pid, nx, ny) in r.touches() {
        if action == MOVE {
            assert!(!m.in_joystick_zone(nx * 2399.0, ny * 1079.0), "{nx} {ny}");
        }
    }
}

#[test]
fn test_camera_finger_goes_home_before_fire_lands() {
    let (r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    let t = drive(&mut m, 20.0, 0.0, 80, 0.0); // 1600 px right: past the screen edge
    let cam0 = cam(&m);
    assert!(pos(&m, cam0).0 > 2399.0);
    let n = r.len();
    m.key("mouse left", true, t + 0.01);
    let new = r.from(n);
    assert_eq!(r.actions_from(n), [UP, DOWN, DOWN]); // camera home first, then fire
    assert_eq!(usize::from(new[0].1), cam0);
    almost(new[1].2 * 2399.0, 0.5 * 2399.0, 1.0); // camera back on its anchor
    almost(new[2].2, 0.9, 0.001); // fire button
    assert_eq!(m.fingers.pos.len(), 2);
}

#[test]
fn test_camera_near_home_is_left_alone_when_firing() {
    let (r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    let t = drive(&mut m, 5.0, 0.0, 10, 0.0); // 50 px: still near home
    let cam0 = cam(&m);
    let n = r.len();
    m.key("mouse left", true, t + 0.01);
    assert_eq!(r.actions_from(n), [DOWN]);
    assert_eq!(m.look_pid(), Some(cam0));
}

#[test]
fn test_display_change_releases() {
    let (_r, mut m) = setup();
    m.key("w", true, 0.0);
    m.set_display(1080, 2400);
    assert!(m.fingers.pos.is_empty());
}

#[test]
fn test_far_damping_cancels_the_long_drag_speed_up() {
    let (_r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    look_set(&mut m, "far_damping", json!(4.0));
    m.set_look_mode(false, 0.0);
    m.set_look_mode(true, 0.0); // engage again to pick up the setting
    let mut t = drive(&mut m, 2.0, 0.0, 10, 0.02); // near the landing point: 2 counts = 2 px
    let x0 = pos(&m, cam(&m)).0;
    almost(x0 - 0.5 * 2399.0, 20.0, 1.5);
    t = drive(&mut m, 10.0, 0.0, 58, t); // ~600 px out: steps shrink to 1 / (1 + 4 * 600 / 2400)
    let x1 = pos(&m, cam(&m)).0;
    t = drive(&mut m, 10.0, 0.0, 1, t);
    let step = pos(&m, cam(&m)).0 - x1;
    almost(step, 10.0 / (1.0 + 4.0 * (x1 - 0.5 * 2399.0) / 2400.0), 0.05);
    let y0 = pos(&m, cam(&m)).1;
    drive(&mut m, 0.0, 10.0, 1, t); // up and down are not damped
    almost(pos(&m, cam(&m)).1 - y0, 10.0, 0.01);
}

#[test]
fn test_macro_with_recenter_camera_gives_a_fresh_camera_finger() {
    let (_r, mut m) = setup();
    let mut p = make_profile();
    update(control_of(&mut p, "look"), json!({"range": 1.0, "offscreen": true, "x": 0.5, "y": 0.5}));
    p["controls"].as_array_mut().unwrap().push(ctl(
        "macro",
        None,
        None,
        json!({"key": "mouse 5", "recenter_camera": true,
               "steps": [{"tap": [0.87, 0.18]}, {"wait": 0.05}, {"tap": [0.95, 0.53]}]}),
    ));
    m.load(&p);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = drive(&mut m, 10.0, 0.0, 30, 0.02); // 300 px from the landing point
    t = run_until(&mut m, t, t + 0.05);
    m.key("mouse 5", true, t);
    run_until(&mut m, t, t + 0.3);
    assert_ne!(m.look_pid(), Some(cam0)); // landed again when the macro finished
    almost(pos(&m, cam(&m)).0, 0.5 * 2399.0, 0.5);
    assert_eq!(m.fingers.pos.len(), 1);
}

#[test]
fn test_hold_tap_with_recenter_camera() {
    let (_r, mut m) = setup();
    let mut p = make_profile();
    update(control_of(&mut p, "look"), json!({"range": 1.0, "offscreen": true, "x": 0.5, "y": 0.5}));
    update(control_with_key(&mut p, "r"), json!({"mode": "hold", "recenter_camera": true}));
    m.load(&p);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = drive(&mut m, 10.0, 0.0, 30, 0.02);
    t = run_until(&mut m, t, t + 0.05);
    m.key("r", true, t);
    assert_eq!(m.look_pid(), Some(cam0)); // nothing yet while the button is held
    m.key("r", false, t + 0.05);
    assert_ne!(m.look_pid(), Some(cam0));
}

#[test]
fn test_measured_fix_damps_camera_and_aiming_drags() {
    let (_r, mut m) = setup();
    let mut p = make_profile();
    update(
        control_of(&mut p, "look"),
        json!({"range": 1.0, "offscreen": true, "x": 0.5, "y": 0.5, "far_curve": "measured"}),
    );
    control_with_key(&mut p, "mouse left")["aim_drag"] = json!(true);
    m.load(&p);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = drive(&mut m, 10.0, 0.0, 30, 0.02); // well into a drag
    t = run_until(&mut m, t, t + 0.05);
    let x1 = pos(&m, cam0).0;
    t = drive(&mut m, 10.0, 0.0, 1, t);
    let d = x1 - 0.5 * 2399.0;
    almost(pos(&m, cam0).0 - x1, 10.0 / (1.0 + MEASURED_DAMPING * d / 2400.0), 0.02);
    m.key("mouse left", true, t + 0.01); // aiming: the fire finger gets the same fix
    let aim = m.active_aim().expect("aiming");
    almost7(m.tap(aim).finger.far_damping, MEASURED_DAMPING);
}

#[test]
fn test_start_nudge_on_first_sideways_move_of_a_fresh_finger() {
    let (_r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    look_set(&mut m, "start_kick", json!(15.0));
    m.set_look_mode(false, 0.0);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = run_until(&mut m, 0.0, 0.03);
    t = drive(&mut m, 2.0, 0.0, 1, t);
    t = run_until(&mut m, t, t + 0.06);
    almost(pos(&m, cam0).0 - 0.5 * 2399.0, 17.0, 0.01); // 2 + 15
    t = drive(&mut m, 2.0, 0.0, 1, t);
    t = run_until(&mut m, t, t + 0.06);
    almost(pos(&m, cam0).0 - 0.5 * 2399.0, 19.0, 0.01); // only once
    t = drive(&mut m, 0.0, 5.0, 1, t);
    run_until(&mut m, t, t + 0.06);
    almost(pos(&m, cam0).0 - 0.5 * 2399.0, 19.0, 0.01);
}

#[test]
fn test_no_nudge_for_an_upward_first_move() {
    let (_r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    look_set(&mut m, "start_kick", json!(15.0));
    m.set_look_mode(false, 0.0);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    let mut t = run_until(&mut m, 0.0, 0.03);
    t = drive(&mut m, 1.0, -8.0, 1, t);
    run_until(&mut m, t, t + 0.06);
    almost(pos(&m, cam0).0 - 0.5 * 2399.0, 1.0, 0.01);
}

#[test]
fn test_curve_name_falls_back_for_older_profiles() {
    let (_r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    assert_eq!(m.look_ref().unwrap().curve_name(), "off");
    look_set(&mut m, "far_damping", json!(4.0));
    assert_eq!(m.look_ref().unwrap().curve_name(), "custom");
    look_set(&mut m, "far_curve", json!("measured"));
    assert_eq!(m.look_ref().unwrap().curve_name(), "measured");
    look_set(&mut m, "far_curve", json!("off"));
    assert_eq!(m.look_ref().unwrap().curve_name(), "off");
}

#[test]
fn test_far_damped_finger_lands_again_after_half_a_screen() {
    let (r, mut m) = setup();
    unlimited_look(&mut m, 0.5, 0.5);
    look_set(&mut m, "far_damping", json!(4.0));
    m.set_look_mode(false, 0.0);
    m.set_look_mode(true, 0.0);
    let cam0 = cam(&m);
    drive(&mut m, 20.0, 0.0, 200, 0.02);
    assert_ne!(m.look_pid(), Some(cam0));
    for (action, _pid, nx, _ny) in r.touches() {
        if action == MOVE {
            assert!((nx * 2399.0 - 0.5 * 2399.0).abs() < 0.5 * 2400.0 + 1.0);
        }
    }
}

#[test]
fn test_resting_mouse_lands_a_wandered_camera_finger_again() {
    let (r, _old) = setup();
    let mut m = r.mapper(1000.0, 90.0); // default rest time
    m.set_display(2400, 1080);
    unlimited_look(&mut m, 0.5, 0.5);
    let t = drive(&mut m, 10.0, 0.0, 60, 0.02); // 600 px: past a fifth of the width
    let cam0 = cam(&m);
    m.update(t + 0.05);
    assert_eq!(m.look_pid(), Some(cam0)); // not rested long enough yet
    m.update(t + 0.1);
    assert_ne!(m.look_pid(), Some(cam0));
    almost(pos(&m, cam(&m)).0, 0.5 * 2399.0, 0.5);
}

#[test]
fn test_resting_mouse_keeps_a_camera_finger_near_its_landing_point() {
    let (r, _old) = setup();
    let mut m = r.mapper(1000.0, 90.0);
    m.set_display(2400, 1080);
    unlimited_look(&mut m, 0.5, 0.5);
    let t = drive(&mut m, 10.0, 0.0, 30, 0.02); // 300 px: under a fifth of the width
    let cam0 = cam(&m);
    m.update(t + 1.0);
    assert_eq!(m.look_pid(), Some(cam0));
}

#[test]
fn test_macro_taps_press_several_points_at_once() {
    let (r, mut m) = setup();
    let mut p = make_profile();
    p["controls"].as_array_mut().unwrap().push(ctl(
        "macro",
        None,
        None,
        json!({"key": "g", "steps": [{"taps": [[0.1, 0.6], [0.9, 0.8]]}, {"wait": 0.05}, {"tap": [0.8, 0.7]}]}),
    ));
    m.load(&p);
    m.key("g", true, 0.0);
    assert_eq!(r.actions(), [DOWN, DOWN]);
    assert_eq!(m.fingers.pos.len(), 2);
    let mut t = 0.0;
    while m.needs_fast_tick() && t < 1.0 {
        t += 0.005;
        m.update(t);
    }
    assert_eq!(r.actions(), [DOWN, DOWN, UP, UP, DOWN, UP]);
    assert!(m.fingers.pos.is_empty());
}

// ---- ProtocolTest -------------------------------------------------------------------------------------

#[test]
fn test_touch_encoding() {
    let data = P::touch(MOVE, 3, 0.5, -1.25, Some((1i64 << 32) + 7));
    let mut want = vec![1u8, 1, 3];
    want.extend_from_slice(&32768i32.to_be_bytes());
    want.extend_from_slice(&(-81920i32).to_be_bytes());
    want.extend_from_slice(&7u32.to_be_bytes());
    assert_eq!(data.to_vec(), want);
}

#[test]
fn test_stats_message_after_pong() {
    let mut bytes = P::pong(42).to_vec();
    bytes.extend_from_slice(&P::stats(3500, 12000, 7, 900));
    let mut f = std::io::Cursor::new(bytes);
    assert_eq!(P::read_device_message(&mut f).unwrap(), Some(P::DeviceMessage::Pong(42)));
    assert_eq!(
        P::read_device_message(&mut f).unwrap(),
        Some(P::DeviceMessage::Stats { buffer_us: 3500, max_buffer_us: 12000, late_events: 7, events: 900 })
    );
}

#[test]
fn test_crosshair_encoding() {
    assert_eq!(P::crosshair(true, 8, 0xFF07FF18).to_vec(), [9, 1, 8, 0xFF, 0x07, 0xFF, 0x18]);
}

#[test]
fn test_shipped_profiles_load() {
    let paths = profiles::list_profiles();
    assert!(!paths.is_empty());
    for path in paths {
        let p = profiles::load(&path).unwrap();
        let mut m = Mapper::with_defaults(Box::new(|_, _, _, _| {}), Box::new(|_, _| {}));
        m.load(&p);
        for c in p["controls"].as_array().unwrap() {
            let (x, y) = (c["x"].as_f64().unwrap(), c["y"].as_f64().unwrap());
            assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y), "{}: {c}", path.display());
        }
    }
}

#[test]
fn the_mapper_can_move_to_another_thread() {
    fn assert_send<T: Send>() {}
    assert_send::<Mapper>();
}
