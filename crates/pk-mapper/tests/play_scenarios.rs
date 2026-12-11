//! The tester's the test game setup driven like a player drives it: mouse look on, WASD, Space, the fire button held
//! and dragged. These tests look at every touch the phone gets: which finger it is, where it lands, where it goes.
//!
//! The controls are a copy of `tests/data/shooter_profile.json` (2026-11-10): camera
//! "phonekey" style at (0.55, 0.62), range 1.0, not off screen, sens 0.3 / 0.4, far curve "custom" with damping 5;
//! Fire (mouse left, aim drag, hold) at (0.8256, 0.721); the stick at (0.1759, 0.7879) with radius 0.1618; Space a
//! tap at (0.948, 0.687); mouse right a held button on the left side at (0.081, 0.656). Camera at 500 Hz, 90 ms rest.
//!
//! Tester reports (2026-11-10): A "the turn rate fluctuates and lags while I press jump during a turn"; B "while
//! holding Fire and dragging it feels off"; C "sometimes the movement joystick gets triggered together with the fire
//! button, like when you drag on the empty left half of the screen".

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use pk_base::protocol::{DOWN, MOVE, UP};
use pk_mapper::{CAMERA_GUARD_X, JOYSTICK_TERRITORY_X, Mapper, Reland, STICK_REST_SECONDS};
use serde_json::{Value, json};

const W: f64 = 2400.0;
const H: f64 = 1080.0;

fn test_profile() -> Value {
    let mut p = profile_with(vec![
        ctl(
            "look",
            Some(0.55),
            Some(0.62),
            json!({"range": 1.0, "offscreen": false, "sens_x": 0.3, "sens_y": 0.4, "invert_y": false,
                   "far_damping": 5.0, "far_curve": "custom", "start_kick": 0.0, "style": "phonekey", "label": "Camera"}),
        ),
        ctl(
            "tap",
            Some(0.8256),
            Some(0.721),
            json!({"key": "mouse left", "mode": "hold", "size": 0.06, "label": "Fire", "aim_drag": true}),
        ),
        ctl(
            "joystick",
            Some(0.1759),
            Some(0.7879),
            json!({"radius": 0.1618, "up": "w", "left": "a", "down": "s", "right": "d", "modifier_key": null,
                   "label": "Move"}),
        ),
        ctl("tap", Some(0.948), Some(0.687), json!({"key": "space", "mode": "tap", "label": "Jump"})),
        ctl("tap", Some(0.081), Some(0.656), json!({"key": "mouse right", "mode": "hold", "label": "Left button"})),
    ]);
    p["look_toggle_key"] = json!("left ctrl");
    p["free_cursor_key"] = json!("left alt");
    p
}

/// The tester's profile with changes to the look control.
fn profile_with_look(extra: Value) -> Value {
    let mut p = test_profile();
    update(control_of(&mut p, "look"), extra);
    p
}

/// One touch as the phone gets it: (time, action, owner, x px, y px).
type Seen = (f64, u8, String, f64, f64);

/// A player at the PC: the engine passes every 2 ms (mouse reports summed), timers tick every pass.
struct Player {
    r: Rec,
    m: Mapper,
    t: f64,
    log: Arc<Mutex<Vec<Seen>>>,
    clock: Arc<Mutex<f64>>,
}

impl Player {
    fn new(profile: Value) -> Player {
        let r = Rec::new();
        let mut m = r.mapper(500.0, 90.0);
        m.set_display(2400, 1080);
        m.load(&profile);
        let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let clock: Arc<Mutex<f64>> = Arc::default();
        let (l, c) = (log.clone(), clock.clone());
        m.set_touch_observer(Some(Box::new(move |action, _pid, nx, ny, owner| {
            let t = *c.lock().unwrap();
            l.lock().unwrap().push((t, action, owner.to_string(), nx * (W - 1.0), ny * (H - 1.0)));
        })));
        Player { r, m, t: 0.0, log, clock }
    }

    fn at(&mut self, t: f64) {
        self.t = t;
        *self.clock.lock().unwrap() = t;
    }

    fn key(&mut self, name: &str, down: bool) {
        let t = self.t;
        self.at(t);
        self.m.key(name, down, t);
    }

    fn look_on(&mut self) {
        self.key("left ctrl", true);
        self.key("left ctrl", false);
    }

    /// One engine pass of 2 ms with this much mouse movement.
    fn pass(&mut self, dx: f64, dy: f64) {
        let t = self.t + 0.002;
        self.at(t);
        if dx != 0.0 || dy != 0.0 {
            self.m.mouse_motion(dx, dy, t);
        }
        self.m.update(t);
    }

    fn turn(&mut self, dx: f64, dy: f64, secs: f64) {
        for _ in 0..(secs / 0.002).round() as usize {
            self.pass(dx, dy);
        }
    }

    fn rest(&mut self, secs: f64) {
        self.turn(0.0, 0.0, secs);
    }

    fn seen(&self) -> Vec<Seen> {
        self.log.lock().unwrap().clone()
    }

    fn mark(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    /// The touches of one control from log index `from` on: (time, action, x, y).
    fn of(&self, who: &str, from: usize) -> Vec<(f64, u8, f64, f64)> {
        self.seen()[from..].iter().filter(|e| e.2 == who).map(|e| (e.0, e.1, e.3, e.4)).collect()
    }

    /// Where a finger of this control is now (the last touch it sent), if it is down.
    fn where_is(&self, who: &str) -> Option<(f64, f64)> {
        let last = self.seen().into_iter().rev().find(|e| e.2 == who)?;
        (last.1 != UP).then_some((last.3, last.4))
    }

    fn center(&self, who: &str) -> (f64, f64) {
        let c = self.m.profile["controls"].as_array().unwrap().iter().find(|c| c["label"] == who).unwrap();
        (c["x"].as_f64().unwrap() * (W - 1.0), c["y"].as_f64().unwrap() * (H - 1.0))
    }

    fn territory(&self, x: f64, y: f64) -> bool {
        self.m.in_joystick_territory(x, y)
    }

    fn relands_since(&self, before: Reland) -> Reland {
        let r = self.m.relands;
        Reland {
            wall: r.wall - before.wall,
            landing: r.landing - before.landing,
            rest: r.rest - before.rest,
            recenter: r.recenter - before.recenter,
            territory: r.territory - before.territory,
        }
    }
}

/// FNV-1a over the touches, rounded to 1/100 px (a fingerprint of a whole camera path), with each pointer id replaced by
/// the number of its landing (0 for the first finger that landed, 1 for the next ...): what the phone gets, whatever
/// ids the fingers were given.
fn fingerprint_without_ids(r: &Rec) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut landing: std::collections::HashMap<u8, u64> = Default::default();
    let mut landings = 0;
    for (a, p, x, y) in r.touches() {
        if a == DOWN {
            landing.insert(p, landings);
            landings += 1;
        }
        let n = landing.get(&p).copied().unwrap_or(u64::MAX);
        let xs = (x * (W - 1.0) * 100.0).round() as i64 as u64;
        let ys = (y * (H - 1.0) * 100.0).round() as i64 as u64;
        for v in [u64::from(a), n, xs, ys] {
            h ^= v;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// A camera-only session: turns both ways at several speeds, up and down, rests (idle re-lands), long left turns
/// into the joystick wall and long right turns into the screen edge. No key is pressed.
fn camera_only_session(p: &mut Player) {
    p.look_on();
    p.rest(0.05);
    p.turn(-6.0, 0.0, 0.6);
    p.rest(0.2);
    p.turn(8.0, 1.0, 0.8);
    p.turn(2.0, -3.0, 0.4);
    p.rest(0.15);
    p.turn(-12.0, 2.0, 1.2);
    p.turn(-1.0, 0.0, 0.3);
    p.rest(0.3);
    p.turn(15.0, -2.0, 1.0);
    p.turn(0.0, 6.0, 0.3);
    p.rest(0.2);
    for i in 0..40 {
        let s = if i % 2 == 0 { 9.0 } else { -7.0 };
        p.turn(s, 0.5, 0.05);
    }
    p.rest(0.2);
}

#[test]
fn owner_camera_path_without_keys_is_unchanged() {
    // The normal camera path (no key, no fire) is exactly what v23 / the first v24 sent: the fingerprint was taken
    // from the mapper before the v24 changes for issues A, B and C (3287 touches, 3 re-lands), with the dead-zone jump
    // of a re-land off. With RELAND_DEAD_ZONE_PX (20 px) the same path differs only in the first move after each of
    // the 3 wall re-lands: same touches, other positions. Since v25.1's finger numbering (`Fingers` explains it) the
    // camera finger lands on ids 2, 3, 4 ... instead of 0, 1, 2 ...: the fingerprint without ids is the old fingerprint
    // (a session with fewer than ten landings used ids 0, 1, 2 ... in landing order, which is what it counts).
    let mut p = Player::new(test_profile());
    p.m.reland_dead_zone_px = 0.0;
    camera_only_session(&mut p);
    assert_eq!(p.r.len(), 3287);
    assert_eq!(fingerprint_without_ids(&p.r), 0xa888_5ebf_9543_794d);
    let mut q = Player::new(test_profile());
    camera_only_session(&mut q);
    assert_eq!(q.r.len(), 3287);
    // v29.1: the idle re-lands (mouse resting 90 ms) get the dead-zone jump too, so the first move after each of
    // them differs (v29: 0xa026_0cb1_4c65_37ac); the path with the jump off (above) is unchanged.
    assert_eq!(fingerprint_without_ids(&q.r), 0x3bdb_1f07_8d35_5057);
}

// ---- issue C: no finger but the stick's in the stick's territory ---------------------------------------------------

/// A long fight: walking, strafing with A / D, the stick landing again (W let go and pressed), a spray dragged far
/// left and down, a spray dragged right, jumps, the left button, camera turns between the sprays.
fn fight(p: &mut Player) {
    p.look_on();
    p.key("w", true);
    p.rest(0.1);
    p.turn(-8.0, 0.0, 0.5); // camera turns left, past the territory line
    for round in 0..3 {
        p.key("mouse left", true);
        for i in 0..1200 {
            // a spray dragged left and a little down (rounds 0 and 2: it reaches the territory line) or right and
            // down (round 1: it reaches the bottom and right edges)
            let (dx, dy) = if round == 1 { (7.0, 1.0) } else { (-7.0, 0.3) };
            p.pass(dx, dy);
            match i % 150 {
                40 => p.key("a", true),
                90 => p.key("a", false),
                100 => p.key("d", true),
                120 => p.key("d", false),
                _ => {}
            }
            if i % 300 == 200 {
                p.key("w", false);
                p.pass(dx, dy);
                p.key("w", true); // the stick finger lands again
            }
            if i % 250 == 60 {
                p.key("space", true);
                p.pass(dx, dy);
                p.key("space", false);
            }
            if i == 500 {
                p.key("mouse right", true);
                p.pass(dx, dy);
                p.key("mouse right", false);
            }
        }
        p.key("mouse left", false);
        p.turn(-9.0, 0.0, 0.6);
        p.key("w", false);
        p.turn(-9.0, 0.5, 0.4); // standing, still turning left
        p.key("w", true);
    }
}

#[test]
fn the_fire_finger_never_goes_into_the_joystick_territory() {
    let mut p = Player::new(test_profile());
    fight(&mut p);
    let line = JOYSTICK_TERRITORY_X * (W - 1.0);
    let fire = p.of("Fire", 0);
    assert!(fire.len() > 1000, "the fire finger dragged a lot ({})", fire.len());
    let mut leftmost = f64::INFINITY;
    for &(t, a, x, y) in &fire {
        assert!(!p.territory(x, y), "fire finger in the territory at {t:.3}: ({x:.0}, {y:.0}) action {a}");
        assert!(x >= line, "fire finger left of the safe line at {t:.3}: {x:.0}");
        leftmost = leftmost.min(x);
    }
    assert!(leftmost < line + 30.0, "the spray did reach the safe line ({leftmost:.0})");
    // the fire finger only ever lands on the fire button
    let (fx, fy) = p.center("Fire");
    for &(_, a, x, y) in &fire {
        if a == DOWN {
            almost(x, fx, 0.01);
            almost(y, fy, 0.01);
        }
    }
}

#[test]
fn the_camera_finger_never_enters_the_joystick_zone_and_lands_only_on_its_anchor() {
    let mut p = Player::new(test_profile());
    fight(&mut p);
    camera_only_session(&mut p);
    let (cx, cy) = p.center("Camera");
    let cam = p.of("Camera", 0);
    assert!(cam.len() > 1000);
    for &(t, a, x, y) in &cam {
        assert!(!p.m.in_joystick_zone(x, y), "camera finger in the joystick zone at {t:.3}: ({x:.0}, {y:.0})");
        if a == DOWN {
            almost(x, cx, 0.01);
            almost(y, cy, 0.01);
        }
    }
}

#[test]
fn whenever_a_finger_lands_no_dragged_finger_is_off_the_screen_and_only_the_stick_lands_in_the_territory() {
    // At every landing (the stick's, a jump, the left button, the fire button, the camera's own), the camera and fire
    // fingers already down are on the screen: the game drops one it finds off the screen. A finger already down in the
    // territory is not taken by the stick (measured 2026-11-10), so being there is no reason for a re-land.
    let mut p = Player::new(test_profile());
    fight(&mut p);
    let all = p.seen();
    let mut down: std::collections::HashMap<String, (f64, f64)> = Default::default();
    let mut landings = 0;
    for (t, a, who, x, y) in all {
        if a == DOWN {
            landings += 1;
            for (other, &(ox, oy)) in &down {
                if (other == "Camera" || other == "Fire") && other != &who {
                    assert!(
                        p.m.inside(ox, oy, 1.0),
                        "{who} landed at {t:.3} while {other} was off the screen at ({ox:.0}, {oy:.0})"
                    );
                }
            }
            // and nothing but the stick lands in the territory, except a button placed there (the left button)
            if p.territory(x, y) {
                assert!(who == "Move" || who == "Left button", "{who} landed in the territory at ({x:.0}, {y:.0})");
            }
        }
        if a == UP {
            down.remove(&who);
        } else {
            down.insert(who, (x, y));
        }
    }
    assert!(landings > 30, "{landings}");
}

#[test]
fn a_fire_press_lifts_the_camera_first_and_the_release_lands_it_after() {
    let mut p = Player::new(test_profile());
    p.look_on();
    p.key("w", true);
    p.rest(0.05);
    p.turn(-8.0, 0.0, 0.4); // the camera finger is left of the territory line now
    let (camx, _) = p.where_is("Camera").unwrap();
    assert!(camx < JOYSTICK_TERRITORY_X * (W - 1.0));
    let n = p.mark();
    p.key("mouse left", true);
    let press: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(press, [(UP, "Camera".to_string()), (DOWN, "Fire".to_string())]);
    p.turn(-8.0, 1.0, 0.5);
    let n = p.mark();
    p.key("mouse left", false);
    let release: Vec<Seen> = p.seen()[n..].to_vec();
    assert_eq!(release.iter().map(|e| (e.1, e.2.as_str())).collect::<Vec<_>>(), [(UP, "Fire"), (DOWN, "Camera")]);
    let (cx, cy) = p.center("Camera");
    almost(release[1].3, cx, 0.01); // the camera lands on its anchor, never where the fire finger was
    almost(release[1].4, cy, 0.01);
}

#[test]
fn a_landing_finger_leaves_a_camera_in_the_territory_alone() {
    // 2026-11-10: a finger already down in the territory is not taken by the stick when another one lands, and a
    // re-land mid-turn loses a quarter of the turn. The stick's own landing, a jump and the fire press leave it be.
    for key in ["w", "space"] {
        let mut p = Player::new(test_profile());
        p.look_on();
        p.rest(0.05);
        p.turn(-8.0, 0.0, 0.4);
        let (x, y) = p.where_is("Camera").unwrap();
        assert!(p.territory(x, y));
        let n = p.mark();
        p.key(key, true);
        let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
        assert_eq!(order.len(), 1, "{key}: {order:?}");
        assert_eq!(order[0].0, DOWN);
        assert_ne!(order[0].1, "Camera");
    }
}

#[test]
fn an_off_screen_fire_finger_goes_home_before_another_finger_lands() {
    // range unlimited + "offscreen": the fire finger may slide past the right edge; the game drops a finger it
    // finds off the screen when another one lands, and would stop firing
    let mut p = Player::new(profile_with_look(json!({"offscreen": true})));
    p.look_on();
    p.key("w", true);
    p.rest(0.05);
    p.key("mouse left", true);
    p.turn(12.0, 0.0, 0.6);
    let (x, _) = p.where_is("Fire").unwrap();
    assert!(x > W - 1.0, "off the screen: {x:.0}");
    let n = p.mark();
    p.key("space", true);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Fire".into()), (DOWN, "Fire".into()), (DOWN, "Jump".into())]);
    let (fx, _) = p.center("Fire");
    almost(p.seen()[n + 1].3, fx, 0.01);
}

#[test]
fn a_fire_button_held_before_mouse_look_came_on_aims_like_one_pressed_after() {
    let mut p = Player::new(test_profile());
    p.key("w", true);
    p.key("mouse left", true); // fire held first (a plain tap: mouse look is off)
    p.rest(0.05);
    p.look_on();
    p.turn(-8.0, 0.5, 2.0);
    for (_, _, x, y) in p.of("Fire", 0) {
        assert!(!p.territory(x, y));
    }
    let aim = p.m.active_aim().expect("it aims now");
    assert!(p.m.tap(aim).finger.avoid_territory);
    almost(p.m.tap(aim).finger.far_damping, 5.0, 1e-9); // the camera's long-drag fix too
}

// ---- issue A: jumping during a turn --------------------------------------------------------------------------------

/// A left turn of 1.2 s at 3000 counts/s (6 counts per 2 ms pass), Space tapped every 250 ms from 150 ms in.
/// Returns the re-lands during the turn and the number of jumps.
fn left_turn_with_jumps(p: &mut Player, running: bool, dx: f64) -> (Reland, usize) {
    p.look_on();
    if running {
        p.key("w", true);
    }
    p.rest(0.1);
    let before = p.m.relands;
    let mut jumps = 0;
    let mut since = 0.0;
    for _ in 0..600 {
        p.pass(dx, 0.0);
        since += 0.002;
        if (jumps == 0 && since >= 0.15) || (jumps > 0 && since >= 0.25) {
            since = 0.0;
            jumps += 1;
            p.key("space", true);
            p.pass(dx, 0.0);
            p.key("space", false);
        }
    }
    (p.relands_since(before), jumps)
}

#[test]
fn jumping_while_running_never_lands_the_camera_again() {
    // Before v24's fix every jump with the camera finger left of 0.45 of the width re-landed it: 2 of these 5
    // jumps, running or not. With WASD held the stick has its finger, so a jump cannot hand it another one.
    let mut p = Player::new(test_profile());
    let (r, jumps) = left_turn_with_jumps(&mut p, true, -6.0);
    assert_eq!(jumps, 5);
    assert_eq!(r.landing, 0, "{r:?}");
    assert_eq!(r.wall, 1, "the turn itself reaches the joystick-zone wall once, as without jumps: {r:?}");
    // the same turn without jumps re-lands exactly the same way
    let mut q = Player::new(test_profile());
    q.look_on();
    q.key("w", true);
    q.rest(0.1);
    let before = q.m.relands;
    q.turn(-6.0, 0.0, 1.2 + 5.0 * 0.002);
    assert_eq!(q.relands_since(before), r);
}

#[test]
fn jumping_while_standing_never_lands_the_camera_again() {
    // Standing still, the camera finger is in the territory for most of this turn (the tester's anchor at 0.55 has only
    // 96 px of room to the left of the line). The stick does not take a finger that is already down, so no jump lands
    // the camera again, and the finger stays on the screen.
    let mut p = Player::new(test_profile());
    let (r, jumps) = left_turn_with_jumps(&mut p, false, -6.0);
    assert_eq!(jumps, 5);
    assert_eq!(r.landing, 0, "{r:?}");
    let (x, y) = p.where_is("Camera").unwrap();
    assert!(p.m.inside(x, y, 1.0), "({x:.0}, {y:.0})");
}

#[test]
fn an_off_screen_camera_finger_goes_home_before_a_jump_lands() {
    // range unlimited + "offscreen": the camera finger slides past the right edge; the game drops a finger it finds
    // off the screen when another one lands (the turn would stop), so it lands on its anchor first
    let mut p = Player::new(profile_with_look(json!({"range": 1.0, "offscreen": true, "far_curve": "off"})));
    p.look_on();
    p.rest(0.05);
    p.turn(12.0, 0.0, 0.8);
    let (x, _) = p.where_is("Camera").unwrap();
    assert!(x > W - 1.0, "off the screen: {x:.0}");
    let before = p.m.relands;
    let n = p.mark();
    p.key("space", true);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Camera".into()), (DOWN, "Camera".into()), (DOWN, "Jump".into())]);
    assert_eq!(p.relands_since(before).landing, 1);
    let (cx, _) = p.center("Camera");
    almost(p.seen()[n + 1].3, cx, 0.01);
}

#[test]
fn jumping_during_a_right_turn_never_lands_the_camera_again() {
    for running in [false, true] {
        let mut p = Player::new(test_profile());
        let (r, _) = left_turn_with_jumps(&mut p, running, 6.0);
        assert_eq!(r.landing, 0, "running {running}: {r:?}");
    }
}

#[test]
fn a_camera_finger_left_of_the_old_line_but_right_of_the_zone_stays_down_while_running() {
    let mut p = Player::new(test_profile());
    p.look_on();
    p.key("w", true);
    p.rest(0.05);
    p.turn(-8.0, 0.0, 0.45);
    let (x, y) = p.where_is("Camera").unwrap();
    assert!(x < 0.42 * (W - 1.0) && !p.m.in_joystick_zone(x, y), "({x:.0}, {y:.0})");
    let n = p.mark();
    p.key("space", true);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(DOWN, "Jump".into())]);
}

/// How far the first move of `who`'s next finger lands from that finger's landing point, from log index `from` on.
fn first_move_after_landing(p: &Player, who: &str, from: usize) -> f64 {
    let touches = p.of(who, from);
    let d = touches.iter().position(|e| e.1 == DOWN).expect("a landing");
    let m = touches[d..].iter().find(|e| e.1 == MOVE).expect("a move after the landing");
    (m.2 - touches[d].2).hypot(m.3 - touches[d].3)
}

/// The camera finger turns left into the joystick zone (a wall re-land, standing or running) and its first move after
/// the landing, in px from where it landed.
fn camera_wall_jump(extra: Value, kick: f64) -> f64 {
    let mut p = Player::new(profile_with_look(extra));
    p.m.reland_dead_zone_px = kick;
    p.look_on();
    p.rest(0.05);
    let before = p.m.relands.wall;
    let mut n = p.mark();
    for _ in 0..600 {
        n = p.mark();
        p.pass(-8.0, 0.0);
        if p.m.relands.wall > before {
            break;
        }
    }
    assert!(p.m.relands.wall > before, "the turn reached the wall");
    p.turn(-8.0, 0.0, 0.04);
    first_move_after_landing(&p, "Camera", n)
}

/// The aiming fire finger is dragged left into the territory wall (a wall re-land) and its first move after the landing.
fn fire_wall_jump(extra: Value, kick: f64) -> f64 {
    let mut p = Player::new(profile_with_look(extra));
    p.m.reland_dead_zone_px = kick;
    p.look_on();
    p.key("mouse left", true);
    let before = p.m.relands.wall;
    let mut n = p.mark();
    for _ in 0..1500 {
        n = p.mark();
        p.pass(-7.0, 0.3);
        if p.m.relands.wall > before {
            break;
        }
    }
    assert!(p.m.relands.wall > before, "the spray reached the wall");
    p.turn(-7.0, 0.3, 0.04 + pk_mapper::FIRE_RELAND_GAP_SECONDS); // the new fire finger lands after the gap
    first_move_after_landing(&p, "Fire", n)
}

/// The off-screen camera finger goes home before a jump lands, in the middle of a turn: its first move after landing.
fn camera_homing_jump(kick: f64) -> f64 {
    let mut p = Player::new(profile_with_look(json!({"range": 1.0, "offscreen": true, "far_curve": "off"})));
    p.m.reland_dead_zone_px = kick;
    p.look_on();
    p.rest(0.05);
    p.turn(12.0, 0.0, 0.8);
    let n = p.mark();
    p.key("space", true);
    p.turn(12.0, 0.0, 0.04);
    first_move_after_landing(&p, "Camera", n)
}

/// The off-screen aiming fire finger goes home before a jump lands, in the middle of a spray.
fn fire_homing_jump(kick: f64) -> f64 {
    let mut p = Player::new(profile_with_look(json!({"offscreen": true, "far_curve": "off"})));
    p.m.reland_dead_zone_px = kick;
    p.look_on();
    p.key("mouse left", true);
    p.turn(12.0, 0.0, 0.6);
    let (x, _) = p.where_is("Fire").unwrap();
    assert!(x > W - 1.0, "off the screen: {x:.0}");
    let n = p.mark();
    p.key("space", true);
    p.turn(12.0, 0.0, 0.04);
    first_move_after_landing(&p, "Fire", n)
}

#[test]
fn every_reland_in_the_middle_of_a_movement_jumps_the_dead_zone_once() {
    // RELAND_DEAD_ZONE_PX (20 px, 2026-11-10: the game ignores the first 20 to 25 px of a fresh touch): when PhoneKey
    // itself lifts and lands a moving finger again, the first move of the new finger jumps that far further, in
    // every case: the camera at a wall and sent home off the screen, the aiming fire finger the same.
    let none = json!({});
    let cases: [(&str, Box<dyn Fn(f64) -> f64>); 4] = [
        ("camera at the wall", Box::new(|k| camera_wall_jump(none.clone(), k))),
        ("fire at the wall", Box::new(|k| fire_wall_jump(none.clone(), k))),
        ("camera sent home", Box::new(camera_homing_jump)),
        ("fire sent home", Box::new(fire_homing_jump)),
    ];
    for (name, jump) in &cases {
        let (without, with) = (jump(0.0), jump(20.0));
        assert!((with - without - 20.0).abs() < 0.5, "{name}: {without:.2} px without, {with:.2} px with the dead zone");
    }
}

#[test]
fn a_reland_jump_does_not_stack_with_the_profiles_start_kick() {
    // One landing, one jump: the larger of RELAND_DEAD_ZONE_PX and start_kick, never the sum. (start_kick alone: 25;
    // both: 25; start_kick 15 and the dead zone 20: 20.)
    let base = camera_wall_jump(json!({"start_kick": 0.0}), 0.0);
    let start_only = camera_wall_jump(json!({"start_kick": 25.0}), 0.0);
    assert!((start_only - base - 25.0).abs() < 0.5, "{base:.2} {start_only:.2}");
    let both = camera_wall_jump(json!({"start_kick": 25.0}), 20.0);
    assert!((both - start_only).abs() < 0.5, "start_kick 25, dead zone 20: {both:.2} vs {start_only:.2}");
    let small_start = camera_wall_jump(json!({"start_kick": 15.0}), 20.0);
    assert!((small_start - base - 20.0).abs() < 0.5, "start_kick 15, dead zone 20: {small_start:.2} vs {base:.2}");
    // the aiming fire finger too
    let base = fire_wall_jump(json!({"start_kick": 0.0}), 0.0);
    let both = fire_wall_jump(json!({"start_kick": 25.0}), 20.0);
    assert!((both - base - 25.0).abs() < 0.5, "fire: {base:.2} {both:.2}");
    let base_home = camera_homing_jump(0.0);
    assert!(base_home > 0.0);
}

#[test]
fn an_idle_reland_jumps_the_dead_zone_on_the_next_move() {
    // v29.1 (tester, 2026-11-29: "after my sniper shot the screen refuses to move for some milliseconds"): a re-land
    // while the mouse rests used to get no jump (v24), so the first 20-25 px of the next turn were the game's dead
    // zone and turned nothing. Now the first move after an idle re-land jumps it, like a wall re-land.
    let mut p = Player::new(test_profile());
    p.m.reland_dead_zone_px = 20.0;
    p.look_on();
    p.rest(0.05);
    p.turn(10.0, 0.0, 0.6); // 540 px right: more than a fifth of the width from where it landed
    let before = p.m.relands;
    p.rest(0.2);
    assert_eq!(p.relands_since(before).rest, 1, "the idle re-land");
    let n = p.mark();
    p.turn(2.0, 0.0, 0.03);
    let first = p.of("Camera", n).into_iter().find(|e| e.1 == MOVE).unwrap();
    let (cx, _) = p.center("Camera");
    assert!(first.2 - cx >= 19.0, "{}", first.2 - cx);
}

// ---- issue B: fire drags against camera drags ----------------------------------------------------------------------

/// Total sideways and vertical movement of a finger kind from `from` on (sum of MOVE steps from its landings).
fn travel(p: &Player, who: &str, from: usize) -> (f64, f64) {
    // where that finger was at `from`, if it was down
    let mut last: Option<(f64, f64)> =
        p.seen()[..from].iter().rev().find(|e| e.2 == who).filter(|e| e.1 != UP).map(|e| (e.3, e.4));
    let (mut tx, mut ty) = (0.0, 0.0);
    for (_, a, x, y) in p.of(who, from) {
        match a {
            DOWN => last = Some((x, y)),
            MOVE => {
                if let Some((lx, ly)) = last {
                    tx += x - lx;
                    ty += y - ly;
                }
                last = Some((x, y));
            }
            _ => last = None,
        }
    }
    (tx, ty)
}

#[test]
fn a_fire_drag_steps_like_a_camera_drag_at_the_same_distance_from_its_landing_point() {
    // same sensitivity, same long-drag damping (far_damping 5 of the width), measured from where each landed
    let step_at = |fire: bool| {
        let mut p = Player::new(test_profile());
        p.look_on();
        p.rest(0.05);
        if fire {
            p.key("mouse left", true);
            p.rest(0.1); // past the 40 ms wait
        }
        p.turn(-5.0, 0.0, 0.3); // 150 counts left
        p.rest(0.03);
        let who = if fire { "Fire" } else { "Camera" };
        let x0 = p.where_is(who).unwrap().0;
        p.pass(-10.0, 0.0);
        let x1 = p.where_is(who).unwrap().0;
        let (cx, _) = p.center(who);
        (x0 - x1, cx - x0)
    };
    let (cam_step, cam_d) = step_at(false);
    let (fire_step, fire_d) = step_at(true);
    almost(cam_d, fire_d, 1e-6);
    almost(cam_step, fire_step, 1e-9);
    almost(cam_step, 3.0 / (1.0 + 5.0 * cam_d / W), 1e-9);
}

#[test]
fn fire_sens_trims_only_the_fire_drag_and_applies_live() {
    let mut p = Player::new(profile_with_look(json!({"far_curve": "off", "fire_sens_x": 0.5, "fire_sens_y": 2.0})));
    p.look_on();
    p.rest(0.05);
    let n = p.mark();
    p.turn(4.0, 2.0, 0.2); // camera: 400 x 200 counts at 0.3 / 0.4
    p.rest(0.05);
    let (cx, cy) = travel(&p, "Camera", n);
    almost(cx, 400.0 * 0.3, 1e-6);
    almost(cy, 200.0 * 0.4, 1e-6);
    p.key("mouse left", true);
    let n = p.mark();
    p.turn(4.0, 2.0, 0.2);
    p.rest(0.1);
    let (fx, fy) = travel(&p, "Fire", n);
    almost(fx, 400.0 * 0.3 * 0.5, 1e-6);
    almost(fy, 200.0 * 0.4 * 2.0, 1e-6);
    // changed while the button is held: the next movement uses it
    p.m.look_data_mut().unwrap()["fire_sens_x"] = json!(1.0);
    let n = p.mark();
    p.turn(4.0, 0.0, 0.1);
    p.rest(0.05);
    almost(travel(&p, "Fire", n).0, 200.0 * 0.3, 1e-6);
}

#[test]
fn movement_during_the_fire_wait_is_kept_and_paid_out() {
    // the fire finger lands, waits 40 ms (a clean press for the game), then pays out what the mouse did meanwhile
    // over 25 ms, like a re-land does: nothing is lost
    let mut p = Player::new(profile_with_look(json!({"far_curve": "off"})));
    p.look_on();
    p.rest(0.05);
    p.key("mouse left", true);
    let n = p.mark();
    p.turn(-6.0, 3.0, 0.03); // all inside the wait
    assert!(p.of("Fire", n).is_empty(), "nothing moves during the wait");
    p.turn(-6.0, 3.0, 0.07);
    p.rest(0.1);
    let (fx, fy) = travel(&p, "Fire", n);
    almost(fx, -6.0 * 50.0 * 0.3, 1e-6);
    almost(fy, 3.0 * 50.0 * 0.4, 1e-6);
    let fire = p.of("Fire", n);
    let first = fire[0].0 - (p.t - 0.2);
    assert!((0.039..0.045).contains(&first), "first move {first:.4} s after the press");
}

#[test]
fn a_short_click_keeps_the_movement_made_while_the_button_was_down() {
    // a sniper shot clicked in 20 ms, under the 40 ms wait: the movement made meanwhile used to be dropped with the
    // fire finger; now the camera finger carries on with it after it lands again
    let total = |click: bool| {
        let mut p = Player::new(profile_with_look(json!({"far_curve": "off"})));
        p.look_on();
        p.rest(0.05);
        let n = p.mark();
        p.turn(5.0, 0.0, 0.1);
        if click {
            p.key("mouse left", true);
        }
        p.turn(5.0, 0.0, 0.02);
        if click {
            p.key("mouse left", false);
        }
        p.turn(5.0, 0.0, 0.1);
        p.rest(0.1);
        let (cx, _) = travel(&p, "Camera", n);
        let (fx, _) = travel(&p, "Fire", n);
        cx + fx
    };
    almost(total(false), 5.0 * 110.0 * 0.3, 1e-6);
    almost(total(true), 5.0 * 110.0 * 0.3, 1e-6);
}

#[test]
fn camera_movement_not_yet_sent_carries_into_the_fire_finger() {
    let mut p = Player::new(profile_with_look(json!({"far_curve": "off"})));
    p.look_on();
    p.rest(0.05);
    let n = p.mark();
    let mut passes = 0;
    while p.m.relands.wall == 0 {
        p.pass(-9.0, 0.0); // into the joystick-zone wall: the camera finger lands again on its anchor
        passes += 1;
    }
    p.pass(-9.0, 0.0); // still settling: the movement waits
    p.pass(-9.0, 0.0);
    passes += 2;
    let cam = p.m.look_ref().unwrap().finger.unsent();
    assert!(cam.0 != 0.0 && cam.2 != 0.0, "movement is waiting: {cam:?}");
    p.key("mouse left", true);
    p.turn(-9.0, 0.0, 0.05);
    passes += 25;
    p.rest(0.15);
    let (cx, _) = travel(&p, "Camera", n);
    let (fx, _) = travel(&p, "Fire", n);
    // the far curve is off, so all the movement shows up, on the camera and then on the fire finger: the jump the
    // camera finger did not make into the wall is carried by its new finger, and what was waiting then goes on
    // with the fire finger
    let want = -9.0 * f64::from(passes) * 0.3;
    assert!((cx + fx - want).abs() < 1e-6, "camera {cx:.2} + fire {fx:.2} != {want:.2}");
}

// ---- review pass (session 3) -----------------------------------------------------------------------------------------

#[test]
fn an_aiming_button_that_sits_in_the_territory_is_not_landed_again_at_every_step() {
    // The tester's os-link profile has an aim-drag button at (0.2286, 0.896): inside the joystick zone and left of the
    // territory line. The guards (avoid_joystick, avoid_territory) treated every step as "went into the wall" and
    // lifted and landed the finger again at each one: the button flickered while the mouse moved.
    let mut prof = test_profile();
    prof["controls"].as_array_mut().unwrap().push(ctl(
        "tap",
        Some(0.2286),
        Some(0.896),
        json!({"key": "x", "mode": "hold", "label": "Left fire", "aim_drag": true}),
    ));
    let mut p = Player::new(prof);
    p.look_on();
    p.rest(0.05);
    p.key("x", true);
    p.rest(0.1);
    let n = p.mark();
    p.turn(2.0, -0.5, 1.0); // a gentle drag: no wall of the screen or the damping range is reached
    p.key("x", false);
    let downs = p.of("Left fire", n).iter().filter(|e| e.1 == DOWN).count();
    let ups = p.of("Left fire", n).iter().filter(|e| e.1 == UP).count();
    assert!(downs <= 1 && ups <= 1, "the held button was lifted and landed {downs} / {ups} times while the mouse moved");
}

#[test]
fn a_button_resting_on_its_own_spot_in_the_territory_is_not_lifted_by_other_landings() {
    // Same left-side aiming button, held and still: a jump (any landing while no WASD is held) used to take it home,
    // and home is the same spot in the territory, so every landing lifted and pressed the held button again.
    let mut prof = test_profile();
    prof["controls"].as_array_mut().unwrap().push(ctl(
        "tap",
        Some(0.2286),
        Some(0.896),
        json!({"key": "x", "mode": "hold", "label": "Left fire", "aim_drag": true}),
    ));
    let mut p = Player::new(prof);
    p.look_on();
    p.rest(0.05);
    p.key("x", true);
    p.rest(0.1);
    let n = p.mark();
    for _ in 0..5 {
        p.key("space", true);
        p.rest(0.06);
        p.key("space", false);
        p.rest(0.06);
    }
    let evs = p.of("Left fire", n);
    assert!(evs.is_empty(), "the held button was touched again by other landings: {evs:?}");
}

// ---- tester report (2026-11-10): "after 3 to 4 shots it stops firing, I have to click again" ---------------------------

/// Fire held and the mouse pulled down (recoil control): the fire finger reaches the bottom edge and lands again on
/// the button. Returns the Fire touches: (time, action, x, y).
fn fire_pulled_down(p: &mut Player, secs: f64) -> Vec<(f64, u8, f64, f64)> {
    p.look_on();
    p.rest(0.1);
    let from = p.mark();
    p.key("mouse left", true);
    p.turn(0.0, 2.0, secs);
    p.of("Fire", from)
}

#[test]
fn a_fire_finger_that_lands_again_leaves_a_gap_between_lift_and_press() {
    let mut p = Player::new(test_profile());
    let before = p.m.relands;
    let fire = fire_pulled_down(&mut p, 3.0);
    assert!(p.relands_since(before).wall >= 2, "the pull reaches the edge: {:?}", p.relands_since(before));
    let (fx, fy) = p.center("Fire");
    let mut lifted: Option<f64> = None;
    let mut gaps = 0;
    for &(t, action, x, y) in &fire {
        if action == UP {
            lifted = Some(t);
        } else if action == DOWN {
            almost(x, fx, 0.01); // every press is on the button
            almost(y, fy, 0.01);
            if let Some(up) = lifted.take() {
                gaps += 1;
                assert!(t - up >= pk_mapper::FIRE_RELAND_GAP_SECONDS - 1e-9, "lift {up:.3}, press {t:.3}");
                assert!(t - up <= pk_mapper::FIRE_RELAND_GAP_SECONDS + 0.004, "lift {up:.3}, press {t:.3}");
            }
        } else {
            assert!(lifted.is_none(), "no move between the lift and the new press (t {t:.3})");
        }
    }
    assert!(gaps >= 2);
    assert!(p.where_is("Fire").is_some(), "Fire is held: a finger is on the phone at the end");
}

#[test]
fn letting_go_of_fire_in_the_gap_presses_nothing() {
    let mut p = Player::new(test_profile());
    p.look_on();
    p.rest(0.1);
    p.key("mouse left", true);
    let from = p.mark();
    // pull down until the fire finger lifts at the edge
    let mut lifted = false;
    for _ in 0..2000 {
        p.pass(0.0, 0.8);
        if p.of("Fire", from).iter().any(|e| e.1 == UP) {
            lifted = true;
            break;
        }
    }
    assert!(lifted);
    let after_lift = p.mark();
    p.key("mouse left", false); // inside the gap
    p.rest(0.3);
    assert!(p.of("Fire", after_lift).is_empty(), "no press after the button was let go: {:?}", p.of("Fire", after_lift));
    assert!(!p.m.fingers.landing_later());
    // the camera finger is back and follows the mouse
    let cam_from = p.mark();
    p.turn(4.0, 0.0, 0.2);
    assert!(p.of("Camera", cam_from).iter().any(|e| e.1 == MOVE));
}

#[test]
fn the_camera_finger_still_lands_again_at_once() {
    // only a finger that holds a button needs the gap; the camera's re-land stays back to back
    let mut p = Player::new(test_profile());
    p.look_on();
    p.rest(0.1);
    let from = p.mark();
    p.turn(0.0, 0.8, 3.0);
    let cam = p.of("Camera", from);
    let ups: Vec<f64> = cam.iter().filter(|e| e.1 == UP).map(|e| e.0).collect();
    assert!(!ups.is_empty());
    for up in ups {
        assert!(cam.iter().any(|e| e.1 == DOWN && (e.0 - up).abs() < 1e-9), "camera lift at {up:.3} without a press");
    }
}

// ---- lab export: the touches the app sends for a scenario, as a play file --------------------------

/// Not a test of behaviour: writes the touch stream of "scope with T, hold Fire, pull the mouse down" with the
/// test profile to the folder in PK_EXPORT_DIR, once with the fire finger landing again back to back (before
/// 2026-11-11) and once with today's gap. `cargo test -p pk-mapper --test play_scenarios export_ -- --ignored`
#[test]
#[ignore]
fn export_scoped_spray_streams() {
    let Ok(dir) = std::env::var("PK_EXPORT_DIR") else { return };
    let profile: Value = serde_json::from_str(
        include_str!("data/shooter_profile.json"),
    )
    .unwrap();
    for (name, gap, scope, dy, secs) in [
        ("spray_scoped_gap0", 0.0, true, 0.8, 5.0),
        ("spray_scoped_gap40", pk_mapper::FIRE_RELAND_GAP_SECONDS, true, 0.8, 5.0),
        ("spray_hip_gap0", 0.0, false, 0.8, 5.0),
        ("spray_scoped_still", 0.0, true, 0.0, 5.0),
    ] {
        let r = Rec::new();
        let mut m = r.mapper(500.0, 90.0);
        m.set_display(2400, 1080);
        m.load(&profile);
        m.fire_reland_gap = gap;
        let log: Arc<Mutex<Vec<(f64, u8, u8, f64, f64)>>> = Arc::default();
        let clock: Arc<Mutex<f64>> = Arc::default();
        let (l, c) = (log.clone(), clock.clone());
        m.set_touch_observer(Some(Box::new(move |action, pid, nx, ny, _owner| {
            l.lock().unwrap().push((*c.lock().unwrap(), action, pid, nx, ny));
        })));
        let mut t = 0.0;
        let mut pass = |m: &mut Mapper, t: &mut f64, dx: f64, dy: f64| {
            *t += 0.002;
            *clock.lock().unwrap() = *t;
            if dx != 0.0 || dy != 0.0 {
                m.mouse_motion(dx, dy, *t);
            }
            m.update(*t);
        };
        let rest = |m: &mut Mapper, t: &mut f64, secs: f64, pass: &mut dyn FnMut(&mut Mapper, &mut f64, f64, f64)| {
            for _ in 0..(secs / 0.002) as usize {
                pass(m, t, 0.0, 0.0);
            }
        };
        m.key("left ctrl", true, t);
        m.key("left ctrl", false, t);
        rest(&mut m, &mut t, 0.3, &mut pass);
        if scope {
            m.key("t", true, t);
            pass(&mut m, &mut t, 0.0, 0.0);
            m.key("t", false, t);
        }
        rest(&mut m, &mut t, 0.7, &mut pass);
        m.key("mouse left", true, t);
        for _ in 0..(secs / 0.002) as usize {
            pass(&mut m, &mut t, 0.0, dy);
        }
        m.key("mouse left", false, t);
        rest(&mut m, &mut t, 0.4, &mut pass);
        if scope {
            m.key("t", true, t);
            pass(&mut m, &mut t, 0.0, 0.0);
            m.key("t", false, t);
        }
        rest(&mut m, &mut t, 0.3, &mut pass);
        m.key("left ctrl", true, t);
        m.key("left ctrl", false, t);
        rest(&mut m, &mut t, 0.1, &mut pass);
        let rows: Vec<Value> = log
            .lock()
            .unwrap()
            .iter()
            .map(|&(t, a, p, x, y)| json!([t, if a == DOWN { "DOWN" } else if a == UP { "UP" } else { "MOVE" }, p, x, y]))
            .collect();
        let lifts = rows.iter().filter(|r| r[1] == "UP").count();
        std::fs::write(format!("{dir}/{name}.json"), serde_json::to_string(&rows).unwrap()).unwrap();
        println!("{name}: {} touches, {} lifts, {:.2} s, relands {:?}", rows.len(), lifts, t, m.relands);
    }
}

// ---- finger ids like a hand's (tester, 2026-11-19, v25: "sometimes the mouse suddenly starts controlling the joystick
// instead of the camera, mainly when I fire and use WASD") ---------------------------------------------------------

/// (time, action, pointer id, owner) of every touch so far: the observer's log and the link's, side by side.
fn with_ids(p: &Player) -> Vec<(f64, u8, u8, String)> {
    let seen = p.seen();
    let touches = p.r.touches();
    assert_eq!(seen.len(), touches.len());
    seen.into_iter().zip(touches).map(|(s, t)| (s.0, s.1, t.1, s.2)).collect()
}

/// A fight with the tester's habits, in a fixed random order: Fire clicked and held, W A S D pressed and let go
/// (opposite keys together lift the stick), jumps, Left Ctrl tapped twice to get a fresh camera, the mouse always moving.
fn random_fight(p: &mut Player, seed: u64, secs: f64) {
    let mut s = seed;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % 10_000) as f64 / 10_000.0
    };
    p.look_on();
    let keys = ["w", "a", "s", "d"];
    let mut held: Vec<&str> = Vec::new();
    let mut fire = false;
    for step in 0..(secs / 0.002) as usize {
        if step % 25 == 0 {
            let x = rnd();
            if x < 0.15 {
                fire = !fire;
                p.key("mouse left", fire);
            } else if x < 0.38 {
                let k = keys[(rnd() * 4.0) as usize % 4];
                if let Some(at) = held.iter().position(|h| *h == k) {
                    held.remove(at);
                    p.key(k, false);
                } else {
                    held.push(k);
                    p.key(k, true);
                }
            } else if x < 0.41 {
                p.key("space", true);
                p.pass(0.0, 0.0);
                p.key("space", false);
            } else if x < 0.42 {
                p.look_on(); // look off ...
                p.rest(0.19);
                p.look_on(); // ... and on again 190 ms later, like the tester's v25 log
            }
        }
        p.pass((rnd() - 0.5) * 30.0, (rnd() - 0.5) * 8.0);
    }
}

#[test]
fn the_stick_finger_always_has_the_lowest_id_of_the_fingers_down() {
    // Android numbers a hand's fingers from 0, each new one taking the lowest free number, and lists them in that order
    // in every touch event. A thumb that holds the stick through a fight keeps its low number and its first place.
    // PhoneKey gave each new finger the number released longest ago, so the numbers went round 0..9: every Fire press
    // and release (camera finger up, fire finger down, and back) landed a finger below the stick about half the time,
    // and the stick's place in the touch events moved 22 times in a 12 s fight. All the lab tests that found nothing
    // (v24/lab exp_stick.py, exp_inherit.py: stick 3, others 7 and 9) had the stick lowest.
    for seed in [1_u64, 7, 12345] {
        let mut p = Player::new(test_profile());
        if seed == 1 {
            fight(&mut p);
        } else {
            random_fight(&mut p, seed, 12.0);
        }
        let mut down: Vec<(u8, String)> = Vec::new();
        let mut stick_downs = 0;
        for (t, action, pid, who) in with_ids(&p) {
            match action {
                DOWN => down.push((pid, who.clone())),
                UP => down.retain(|d| d.0 != pid),
                _ => continue,
            }
            stick_downs += usize::from(action == DOWN && who == "Move");
            if let Some(stick) = down.iter().find(|d| d.1 == "Move") {
                assert!(down.iter().all(|d| d.0 >= stick.0), "seed {seed}, {t:.3}: a finger below the stick: {down:?}");
            }
        }
        assert!(stick_downs >= 1, "seed {seed}: the stick landed {stick_downs} times");
    }
}

#[test]
fn finger_ids_stay_small_and_are_never_handed_on_at_once() {
    // Like a hand's: at most a few numbers in use, so no finger gets a number like 9 while two are down. And a finger
    // that lifts does not give its number to the finger that lands next (the camera finger lifting as the fire finger
    // lands, the stick lifting as it lands again when opposite keys meet): the game would see one touch jump.
    for seed in [7_u64, 99, 12345] {
        let mut p = Player::new(test_profile());
        random_fight(&mut p, seed, 12.0);
        let all = with_ids(&p);
        let mut down: Vec<u8> = Vec::new();
        let mut last_up: Option<u8> = None;
        for (t, action, pid, who) in &all {
            match *action {
                DOWN => {
                    assert_ne!(last_up, Some(*pid), "seed {seed}, {t:.3}: {who} took the number just lifted");
                    down.push(*pid);
                    assert!(
                        usize::from(*pid) <= down.len() + 3,
                        "seed {seed}, {t:.3}: {who} got number {pid} with {} fingers down",
                        down.len()
                    );
                }
                UP => {
                    down.retain(|d| d != pid);
                    last_up = Some(*pid);
                }
                _ => {}
            }
        }
    }
}

#[test]
fn the_new_numbering_changes_nothing_but_the_numbers() {
    // Taken before the numbering changed (2026-11-19): the same touches, positions and times, finger for finger.
    // (v25.2's camera homing before left-half finger changes is off here: it adds touches of its own.)
    let mut c = Player::new(test_profile());
    c.m.home_camera_for_territory = false;
    c.m.stick_rest_s = 0.0; // (and v25.3's resting stick finger)
    c.m.sprint_guard = false; // (and v25.4's sprint guard: the fight presses the left button)
    fight(&mut c);
    camera_only_session(&mut c);
    assert_eq!(c.r.len(), 5291);
    assert_eq!(fingerprint_without_ids(&c.r), 0x1cbb_57ba_0acc_dc4b);
}

// ---- the camera finger on the left half when a finger there changes (tester's F10 file, 2026-11-19 18:51) ----------
//
// The glitch (the mouse walks the character) came after the camera finger had been dragged fast to x 0.42, y 0.76
// (left of the game's stick line, beside the stick) while W A was held: then A was let go (stick finger up, -6.360 s)
// and 64 ms later Left Shift landed on the left half at (0.07, 0.49). Two Left Ctrl taps (a fresh camera finger) ended
// it. The lab never ran a finger changing on the left half while a moving camera finger was there (v24 lab case b: S
// lifts while C rests at 0.40, y 0.62: 6 of 6 fine).

/// v25.2's mapper: the camera homing on, the stick lifting at once (both changed in v25.3; these tests keep v25.2's
/// rule tested in case it is switched on again).
fn v25_2(p: &mut Player) {
    p.m.home_camera_for_territory = true;
    p.m.stick_rest_s = 0.0;
    p.m.sprint_guard = false;
}

/// Camera finger dragged left into the territory; `w` holds W meanwhile.
fn camera_to_left_half(p: &mut Player, w: bool) {
    p.look_on();
    if w {
        p.key("w", true);
    }
    p.rest(0.05);
    p.turn(-8.0, 0.0, 0.4);
    let (x, y) = p.where_is("Camera").unwrap();
    assert!(x < 0.5 * (W - 1.0) && p.territory(x, y), "camera at ({x:.0}, {y:.0})");
}

#[test]
fn letting_wasd_go_with_the_camera_on_the_left_half_leaves_the_camera_alone() {
    // The stick's own lift is measured harmless (v24 lab case b) and in the tester's third F10 file the camera finger
    // was at 0.550 when the stick lifted: the glitch came with the Left Shift landing after it.
    let mut p = Player::new(test_profile());
    v25_2(&mut p);
    camera_to_left_half(&mut p, true);
    let n = p.mark();
    p.key("w", false);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Move".into())]);
}

/// The tester's Left Shift: a held button on the left half at (0.07, 0.49).
fn with_left_shift() -> Value {
    let mut p = test_profile();
    p["controls"].as_array_mut().unwrap().push(ctl(
        "tap",
        Some(0.07),
        Some(0.49),
        json!({"key": "left shift", "mode": "hold", "label": "Left Shift"}),
    ));
    p
}

#[test]
fn left_shift_right_after_wasd_with_the_camera_near_the_line_lands_the_camera_first() {
    // The tester's F10 files: A or W let go, Left Shift about 65 ms later, the camera finger at x 0.513 / 0.520 (right
    // of the line, inside CAMERA_GUARD_X) or 0.418 (left of it). And at 0.56 (like the harmless presses): nothing.
    for (dx, secs, guarded) in [(-3.0, 0.1, true), (-8.0, 0.4, true), (1.5, 0.1, false)] {
        let mut p = Player::new(with_left_shift());
        v25_2(&mut p);
        p.look_on();
        p.key("a", true);
        p.rest(0.05);
        p.turn(dx, 0.0, secs);
        let (x, _) = p.where_is("Camera").unwrap();
        assert_eq!(x < CAMERA_GUARD_X * (W - 1.0), guarded, "camera at {:.3}", x / (W - 1.0));
        p.key("a", false);
        p.turn(dx, 0.0, 0.064);
        let n = p.mark();
        p.key("left shift", true);
        let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
        if guarded {
            assert_eq!(order, [(UP, "Camera".into()), (DOWN, "Camera".into()), (DOWN, "Left Shift".into())], "{x:.0}");
        } else {
            assert_eq!(order, [(DOWN, "Left Shift".into())], "{x:.0}");
        }
    }
}

#[test]
fn a_left_half_button_pressed_or_let_go_with_the_camera_on_the_left_half_lands_the_camera_first() {
    let mut p = Player::new(test_profile());
    v25_2(&mut p);
    camera_to_left_half(&mut p, false);
    let n = p.mark();
    p.key("mouse right", true); // the left button (0.081, 0.656), like the tester's Left Shift at (0.07, 0.49)
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Camera".into()), (DOWN, "Camera".into()), (DOWN, "Left button".into())]);
    p.turn(-8.0, 0.0, 0.4); // back onto the left half, the button held
    let (x, y) = p.where_is("Camera").unwrap();
    assert!(p.territory(x, y));
    let n = p.mark();
    p.key("mouse right", false);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Camera".into()), (DOWN, "Camera".into()), (UP, "Left button".into())]);
}

#[test]
fn right_half_changes_and_a_camera_on_the_right_half_are_left_alone() {
    // A jump (right half) with the camera on the left half, and W let go with the camera on the right half: no re-land.
    let mut p = Player::new(test_profile());
    v25_2(&mut p);
    camera_to_left_half(&mut p, false);
    let n = p.mark();
    p.key("space", true);
    p.pass(-8.0, 0.0);
    p.key("space", false);
    assert!(p.of("Camera", n).iter().all(|e| e.1 == MOVE));
    let mut q = Player::new(test_profile());
    v25_2(&mut q);
    q.look_on();
    q.key("w", true);
    q.rest(0.05);
    q.turn(3.0, 0.0, 0.2);
    let n = q.mark();
    q.key("w", false);
    let order: Vec<(u8, String)> = q.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Move".into())]);
}

#[test]
fn letting_everything_go_does_not_land_the_camera_again() {
    let mut p = Player::new(test_profile());
    v25_2(&mut p);
    camera_to_left_half(&mut p, true);
    let n = p.mark();
    p.m.release_all();
    assert!(p.seen()[n..].iter().all(|e| e.1 == UP), "{:?}", &p.seen()[n..]);
}

#[test]
fn the_owners_fight_lands_the_camera_again_only_a_few_times_for_the_left_half() {
    // The cost: every such re-land loses part of a turn (v24 issue A). The scripted fight turns left a lot with W, A, D
    // and the left button.
    let mut p = Player::new(test_profile());
    v25_2(&mut p);
    let before = p.m.relands;
    fight(&mut p);
    let r = p.relands_since(before);
    let stick_lifts = p.seen().iter().filter(|e| e.1 == UP && e.2 == "Move").count();
    println!("left-half re-lands {} of {} stick lifts; all re-lands {:?}", r.territory, stick_lifts, r);
    assert!(r.territory <= stick_lifts as u64 + 4, "{r:?}");
}

// ---- v25.3: the stick finger rests on the centre after the last direction key (Joystick::rest; off since v25.4) --

#[test]
fn letting_wasd_go_rests_the_stick_finger_on_the_centre_then_lifts_it() {
    let mut p = Player::new(with_left_shift());
    p.m.stick_rest_s = STICK_REST_SECONDS; // (v25.3; off since v25.4)
    p.look_on();
    p.key("a", true);
    p.rest(0.1);
    let n = p.mark();
    p.key("a", false);
    let (cx, cy) = p.center("Move");
    let stick = p.of("Move", n);
    assert_eq!(stick.len(), 1, "{stick:?}");
    assert_eq!(stick[0].1, MOVE);
    almost(stick[0].2, cx, 0.01);
    almost(stick[0].3, cy, 0.01);
    assert!(p.m.needs_fast_tick(), "the engine must tick to lift it on time");
    p.rest(STICK_REST_SECONDS - 0.01);
    assert!(p.of("Move", n).iter().all(|e| e.1 != UP), "still resting");
    p.rest(0.02);
    assert_eq!(p.of("Move", n).last().unwrap().1, UP);
}

#[test]
fn a_direction_key_while_resting_moves_the_same_finger() {
    let mut p = Player::new(with_left_shift());
    p.m.stick_rest_s = STICK_REST_SECONDS; // (v25.3; off since v25.4)
    p.look_on();
    p.key("w", true);
    p.rest(0.1);
    p.key("w", false);
    p.rest(0.2);
    let n = p.mark();
    p.key("d", true);
    let stick = p.of("Move", n);
    assert!(stick.iter().all(|e| e.1 == MOVE), "{stick:?}");
    let (cx, _) = p.center("Move");
    assert!(stick.last().unwrap().2 > cx + 100.0, "moved right at once: {stick:?}");
    p.key("d", false);
    p.rest(STICK_REST_SECONDS + 0.02);
    assert_eq!(p.of("Move", n).iter().filter(|e| e.1 == UP).count(), 1);
}

#[test]
fn left_shift_pressed_soon_after_wasd_lands_while_the_stick_is_held() {
    // The tester's F10 files: Left Shift 25, 56, 63, 64, 72, 80 and 305 ms after the last direction key.
    for gap in [0.025, 0.064, 0.305] {
        let mut p = Player::new(with_left_shift());
        p.m.stick_rest_s = STICK_REST_SECONDS; // (v25.3; off since v25.4)
        p.look_on();
        p.key("w", true);
        p.turn(-6.0, 0.0, 0.2);
        p.key("w", false);
        p.turn(-6.0, 0.0, gap);
        let n = p.mark();
        p.key("left shift", true);
        p.turn(-6.0, 0.0, 0.15);
        p.key("left shift", false);
        let stick = p.of("Move", 0);
        let lifted = stick.iter().rposition(|e| e.1 == UP);
        let ls_down = p.seen()[n..].iter().position(|e| e.2 == "Left Shift" && e.1 == DOWN).unwrap() + n;
        let ls_up = p.seen().iter().rposition(|e| e.2 == "Left Shift" && e.1 == UP).unwrap();
        // the stick finger is down from before Left Shift lands until after it lifts
        let up_at = p.seen().iter().rposition(|e| e.2 == "Move" && e.1 == UP);
        assert!(up_at.is_none() || up_at.unwrap() > ls_up, "gap {gap}: stick lifted at {up_at:?}, LS {ls_down}..{ls_up}");
        assert!(lifted.is_none(), "gap {gap}");
    }
}

#[test]
fn with_mouse_look_off_the_stick_lifts_at_once() {
    // In menus the stick's spot may be a button: no resting finger there.
    let mut p = Player::new(with_left_shift());
    p.m.stick_rest_s = STICK_REST_SECONDS; // (v25.3; off since v25.4)
    p.key("w", true);
    p.rest(0.1);
    let n = p.mark();
    p.key("w", false);
    assert_eq!(p.of("Move", n).iter().map(|e| e.1).collect::<Vec<_>>(), [UP]);
}

#[test]
fn letting_everything_go_lifts_a_resting_stick_at_once() {
    let mut p = Player::new(with_left_shift());
    p.m.stick_rest_s = STICK_REST_SECONDS; // (v25.3; off since v25.4)
    p.look_on();
    p.key("w", true);
    p.rest(0.1);
    p.key("w", false);
    let n = p.mark();
    p.m.release_all();
    assert!(p.of("Move", n).iter().any(|e| e.1 == UP));
    assert!(!p.m.needs_fast_tick());
}

// ---- v25.4: the sprint guard (Mapper::arm_sprint_guard) --------------------------------------------------------------
//
// Left Shift is the game's Sprint button. After a Sprint tap the character runs with no finger on the stick and a
// finger on the left half steers the run: the camera finger, once a left turn takes it there (all five F10 files).
// Off in v25.5 (blamed for a "sensi problem" that the pacer's long-pause bug explains): the glitch got worse at once
// (owner 2026-11-19 ~21:45). On again from v25.6, and armed by the Sprint key itself wherever its button is.

/// Leftmost x (px) the camera finger reached from log index `from` on, and how often it landed.
fn camera_leftmost(p: &Player, from: usize) -> (f64, usize) {
    let cam = p.of("Camera", from);
    (cam.iter().map(|e| e.2).fold(f64::INFINITY, f64::min), cam.iter().filter(|e| e.1 == DOWN).count())
}

#[test]
fn after_a_sprint_tap_the_camera_finger_keeps_out_of_the_left_half_until_wasd() {
    let line = JOYSTICK_TERRITORY_X * (W - 1.0);
    let mut p = Player::new(with_left_shift());
    p.look_on();
    p.key("w", true);
    p.rest(0.2);
    p.key("w", false);
    p.rest(0.1);
    p.key("left shift", true); // Sprint
    p.rest(0.12);
    p.key("left shift", false);
    let n = p.mark();
    p.turn(-8.0, 0.0, 1.5); // a long left turn while sprinting
    let (leftmost, landings) = camera_leftmost(&p, n);
    assert!(leftmost >= line, "the camera finger reached {:.3} of the width", leftmost / (W - 1.0));
    assert!(landings >= 2, "it landed again at the line instead ({landings})");
    // WASD takes the stick back: the camera finger may roam left again
    p.key("a", true);
    p.rest(0.1);
    let n = p.mark();
    p.turn(-8.0, 0.0, 0.4);
    let (leftmost, landings) = camera_leftmost(&p, n);
    assert!(leftmost < line && landings == 0, "{:.3} {landings}", leftmost / (W - 1.0));
}

#[test]
fn a_camera_finger_on_the_left_half_when_sprint_is_tapped_lands_home_first() {
    let mut p = Player::new(with_left_shift());
    camera_to_left_half(&mut p, false);
    let n = p.mark();
    p.key("left shift", true);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Camera".into()), (DOWN, "Camera".into()), (DOWN, "Left Shift".into())]);
}

#[test]
fn without_a_sprint_tap_a_left_turn_roams_as_before() {
    let line = JOYSTICK_TERRITORY_X * (W - 1.0);
    let mut p = Player::new(with_left_shift());
    p.look_on();
    p.key("w", true);
    p.rest(0.2);
    p.key("w", false);
    p.key("space", true); // a button on the right half arms nothing
    p.key("space", false);
    let n = p.mark();
    p.turn(-8.0, 0.0, 0.5);
    let (leftmost, landings) = camera_leftmost(&p, n);
    assert!(leftmost < line && landings == 0, "{:.3} {landings}", leftmost / (W - 1.0));
    assert!(!p.m.sprint_armed);
}

#[test]
fn letting_everything_go_turns_the_sprint_guard_off() {
    let mut p = Player::new(with_left_shift());
    p.look_on();
    p.key("left shift", true);
    p.key("left shift", false);
    assert!(p.m.sprint_armed);
    p.m.release_all();
    assert!(!p.m.sprint_armed);
}

// ---- v25.6: the Sprint key arms the guard wherever its button is (the tester's is now on the right half) ------------

/// The tester's Left Shift from v25.5 on: the game's running button, moved in their HUD 2 to the bottom right of the
/// middle (0.600, 0.945).
fn with_sprint_on_the_right() -> Value {
    let mut p = test_profile();
    p["controls"].as_array_mut().unwrap().push(ctl(
        "tap",
        Some(0.600),
        Some(0.945),
        json!({"key": "left shift", "mode": "hold", "label": "Left Shift"}),
    ));
    p
}

#[test]
fn sprint_on_the_right_half_keeps_the_camera_finger_off_the_left_half_until_wasd() {
    let line = JOYSTICK_TERRITORY_X * (W - 1.0);
    let mut p = Player::new(with_sprint_on_the_right());
    p.look_on();
    p.key("w", true);
    p.rest(0.2);
    p.key("w", false);
    p.rest(0.1);
    p.key("left shift", true); // Sprint, on the right half
    p.rest(0.12);
    p.key("left shift", false);
    assert!(p.m.sprint_armed, "the Sprint key arms the guard although its button is on the right half");
    let n = p.mark();
    p.turn(-8.0, 0.0, 1.5); // a long left turn while running
    let (leftmost, landings) = camera_leftmost(&p, n);
    assert!(leftmost >= line, "the camera finger reached {:.3} of the width", leftmost / (W - 1.0));
    assert!(landings >= 2, "it landed again at the line instead ({landings})");
    p.key("a", true); // WASD: the stick finger takes the stick back
    assert!(!p.m.sprint_armed);
    p.rest(0.1);
    let n = p.mark();
    p.turn(-8.0, 0.0, 0.4);
    let (leftmost, landings) = camera_leftmost(&p, n);
    assert!(leftmost < line && landings == 0, "{:.3} {landings}", leftmost / (W - 1.0));
}

#[test]
fn a_camera_finger_on_the_left_half_when_sprint_on_the_right_is_tapped_lands_home_first() {
    let mut p = Player::new(with_sprint_on_the_right());
    camera_to_left_half(&mut p, false);
    let n = p.mark();
    p.key("left shift", true);
    let order: Vec<(u8, String)> = p.seen()[n..].iter().map(|e| (e.1, e.2.clone())).collect();
    assert_eq!(order, [(UP, "Camera".into()), (DOWN, "Camera".into()), (DOWN, "Left Shift".into())]);
}

#[test]
fn other_right_half_buttons_arm_nothing_and_the_guard_can_be_switched_off() {
    let line = JOYSTICK_TERRITORY_X * (W - 1.0);
    let mut p = Player::new(with_sprint_on_the_right());
    p.look_on();
    p.key("space", true);
    p.key("space", false);
    assert!(!p.m.sprint_armed);
    p.m.sprint_guard = false;
    p.key("left shift", true);
    p.key("left shift", false);
    assert!(!p.m.sprint_armed);
    let n = p.mark();
    p.turn(-8.0, 0.0, 0.5);
    let (leftmost, landings) = camera_leftmost(&p, n);
    assert!(leftmost < line && landings == 0, "{:.3} {landings}", leftmost / (W - 1.0));
}
