//! Port of `tests/test_macros.py`.

mod common;

use common::*;
use pk_base::protocol::{DOWN, MOVE, UP};
use pk_mapper::{Macro, Mapper, TAP_SECONDS, swipe_points};
use serde_json::{Value, json};

/// `profile(*macros, extra=())`
fn profile(macros: Vec<Value>, extra: Vec<Value>) -> Value {
    let mut controls = vec![ctl("tap", Some(0.8), Some(0.8), json!({"key": "2"}))];
    controls.extend(extra);
    for m in macros {
        controls.push(ctl("macro", None, None, m));
    }
    profile_with(controls)
}

struct Fx {
    r: Rec,
    m: Mapper,
    t: f64,
}

impl Fx {
    fn new() -> Fx {
        let r = Rec::new();
        let mut m = r.default_mapper();
        m.set_display(2400, 1080);
        Fx { r, m, t: 0.0 }
    }

    fn run_until(&mut self, end: f64) {
        while self.t < end - 1e-9 {
            self.t += 0.002;
            self.m.update(self.t);
        }
    }

    /// The touches as the Python recorder keeps them: nx, ny rounded to 3 places.
    fn touches(&self) -> Vec<Touch> {
        self.r.rounded(3)
    }
}

#[test]
fn test_swipe_slides_one_finger_from_start_to_end() {
    let mut s = Fx::new();
    s.m.load(&profile(vec![json!({"key": "q", "steps": [{"swipe": [[0.5, 0.5], [0.7, 0.5]], "secs": 0.1}]})], vec![]));
    s.m.key("q", true, s.t);
    s.run_until(0.3);
    let acts = s.r.actions();
    assert_eq!(acts[0], DOWN);
    assert_eq!(*acts.last().unwrap(), UP);
    assert!(acts.iter().filter(|a| **a == MOVE).count() > 5);
    let mut pids: Vec<u8> = s.r.touches().iter().map(|t| t.1).collect();
    pids.dedup();
    assert_eq!(pids.len(), 1);
    let t = s.touches();
    assert_eq!((t[0].2, t[0].3), (0.5, 0.5));
    assert_eq!((t.last().unwrap().2, t.last().unwrap().3), (0.7, 0.5));
    assert!(s.m.fingers.pos.is_empty());
}

#[test]
fn test_swipe_flat_form_still_reads() {
    assert_eq!(
        swipe_points(&json!({"swipe": [0.1, 0.2, 0.3, 0.4, 0.5]})),
        ((0.1, 0.2), (0.3, 0.4), 0.5)
    );
    // the pair form, with the step's "secs" (0.2 when there is none)
    assert_eq!(swipe_points(&json!({"swipe": [[0.1, 0.2], [0.3, 0.4]], "secs": 0.1})), ((0.1, 0.2), (0.3, 0.4), 0.1));
    assert_eq!(swipe_points(&json!({"swipe": [[0.1, 0.2], [0.3, 0.4]]})), ((0.1, 0.2), (0.3, 0.4), 0.2));
    assert_eq!(swipe_points(&json!({"swipe": [0.1, 0.2, 0.3, 0.4], "secs": 0.7})), ((0.1, 0.2), (0.3, 0.4), 0.7));
}

#[test]
fn test_key_step_presses_another_control() {
    let mut s = Fx::new();
    s.m.load(&profile(vec![json!({"key": "q", "steps": [{"key": "2", "action": "press", "secs": 0.1}]})], vec![]));
    s.m.key("q", true, s.t);
    s.run_until(0.05);
    assert_eq!(s.m.fingers.pos.len(), 1); // the "2" tap is held
    s.run_until(0.2);
    assert!(s.m.fingers.pos.is_empty());
    assert_eq!(s.r.actions(), [DOWN, UP]);
    let t = s.touches();
    assert_eq!((t[0].2, t[0].3), (0.8, 0.8));
}

#[test]
fn test_key_down_then_up_steps() {
    let mut s = Fx::new();
    s.m.load(&profile(
        vec![json!({"key": "q", "steps": [{"key": "2", "action": "down"}, {"wait": 0.1}, {"key": "2", "action": "up"}]})],
        vec![],
    ));
    s.m.key("q", true, s.t);
    s.run_until(0.05);
    assert!(s.m.pressed.contains("2"));
    s.run_until(0.2);
    assert!(!s.m.pressed.contains("2"));
}

#[test]
fn test_a_macro_never_presses_its_own_key() {
    let mut s = Fx::new();
    s.m.load(&profile(
        vec![json!({"key": "q", "play": "repeat", "steps": [{"key": "q"}, {"tap": [0.1, 0.1]}]})],
        vec![],
    ));
    s.m.key("q", true, s.t);
    s.run_until(0.2); // no recursion, no crash; the tap still plays
    assert!(s.r.actions().contains(&DOWN));
    s.m.key("q", false, s.t);
}

#[test]
fn test_repeat_plays_again_while_held_and_stops_on_release() {
    let mut s = Fx::new();
    s.m.load(&profile(
        vec![json!({"key": "q", "play": "repeat", "steps": [{"tap": [0.3, 0.3]}, {"wait": 0.05}]})],
        vec![],
    ));
    s.m.key("q", true, s.t);
    s.run_until(0.5);
    let downs = s.r.actions().iter().filter(|a| **a == DOWN).count();
    assert!(downs >= 4);
    s.m.key("q", false, s.t);
    s.run_until(0.8);
    assert_eq!(s.r.actions().iter().filter(|a| **a == DOWN).count(), downs);
    assert!(s.m.fingers.pos.is_empty());
    assert!(!s.m.needs_fast_tick());
}

#[test]
fn test_toggle_starts_on_one_press_and_stops_on_the_next() {
    let mut s = Fx::new();
    s.m.load(&profile(
        vec![json!({"key": "q", "play": "toggle", "steps": [{"tap": [0.3, 0.3]}, {"wait": 0.05}]})],
        vec![],
    ));
    s.m.key("q", true, s.t);
    s.m.key("q", false, s.t);
    s.run_until(0.5);
    let downs = s.r.actions().iter().filter(|a| **a == DOWN).count();
    assert!(downs >= 4);
    s.m.key("q", true, s.t);
    s.m.key("q", false, s.t);
    s.run_until(0.8);
    assert_eq!(s.r.actions().iter().filter(|a| **a == DOWN).count(), downs);
    assert!(s.m.fingers.pos.is_empty());
}

#[test]
fn test_empty_repeat_macro_does_not_spin() {
    let mut s = Fx::new();
    s.m.load(&profile(vec![json!({"key": "q", "play": "repeat", "steps": []})], vec![]));
    s.m.key("q", true, s.t);
    s.run_until(0.1);
    s.m.key("q", false, s.t);
    assert!(s.r.touches().is_empty());
}

#[test]
fn test_release_all_lets_go_of_fingers_and_keys() {
    let mut s = Fx::new();
    s.m.load(&profile(
        vec![json!({"key": "q", "steps": [{"key": "2", "action": "down"}, {"hold": [0.4, 0.4, 5.0]}]})],
        vec![],
    ));
    s.m.key("q", true, s.t);
    s.run_until(0.05);
    assert_eq!(s.m.fingers.pos.len(), 2);
    s.m.release_all();
    assert!(s.m.fingers.pos.is_empty());
    assert!(!s.m.pressed.contains("2"));
}

#[test]
fn test_parallel_taps_and_old_steps_still_work() {
    let mut s = Fx::new();
    s.m.load(&profile(
        vec![json!({"key": "q", "steps": [{"taps": [[0.1, 0.1], [0.2, 0.2]]}, {"wait": 0.1},
                                          {"tap": [0.3, 0.3]}, {"hold": [0.4, 0.4, 0.1]}]})],
        vec![],
    ));
    s.m.key("q", true, s.t);
    s.run_until(0.02);
    assert_eq!(s.m.fingers.pos.len(), 2);
    s.run_until(1.0);
    assert_eq!(s.r.actions().iter().filter(|a| **a == DOWN).count(), 4);
    assert!(s.m.fingers.pos.is_empty());
}

#[test]
fn test_recorded_touches_replay_the_same_way() {
    let mut s = Fx::new();
    let extra = vec![ctl("tap", Some(0.25), Some(0.75), json!({"key": "e"}))];
    s.m.load(&profile(vec![], extra));
    s.m.start_recording(s.t, false);
    s.run_until(0.1);
    s.m.key("e", true, s.t);
    s.run_until(0.3);
    s.m.key("2", true, s.t);
    s.run_until(0.35);
    s.m.key("e", false, s.t);
    s.m.key("2", false, s.t);
    s.run_until(0.5);
    let track = s.m.stop_recording(s.t);
    let kinds: Vec<&str> = track.iter().map(|e| e[1].as_str().unwrap()).collect();
    assert_eq!(kinds, ["d", "d", "u", "u"]);
    let (t1, t0) = (track[1][0].as_f64().unwrap(), track[0][0].as_f64().unwrap());
    assert!(((t1 - t0) - 0.2).abs() < 0.005, "{}", t1 - t0); // places=2
    let recorded: Vec<(u8, f64, f64)> = s.touches().iter().map(|&(a, _, x, y)| (a, x, y)).collect();

    s.r.clear();
    s.m.load(&profile(vec![json!({"key": "q", "steps": [{"track": track}]})], vec![]));
    s.m.key("q", true, s.t);
    s.run_until(s.t + 1.0);
    let replayed: Vec<(u8, f64, f64)> = s.touches().iter().map(|&(a, _, x, y)| (a, x, y)).collect();
    assert_eq!(replayed, recorded);
    assert!(s.m.fingers.pos.is_empty());
}

#[test]
fn test_recording_skips_the_camera_unless_asked() {
    let mut s = Fx::new();
    let mut p = profile(vec![], vec![ctl("look", Some(0.6), Some(0.4), json!({}))]);
    p["look_toggle_key"] = json!("`");
    s.m.load(&p);
    s.m.start_recording(s.t, false);
    s.m.key("`", true, s.t);
    s.m.key("`", false, s.t);
    s.run_until(0.1); // the camera finger lands
    assert_eq!(s.m.fingers.pos.len(), 1);
    assert_eq!(s.m.stop_recording(s.t), Vec::<Value>::new());
}

#[test]
fn test_schedule_orders_events_in_time() {
    let steps = [json!({"tap": [0.1, 0.1]}), json!({"swipe": [[0, 0], [1, 1]], "secs": 0.05})];
    let q = Macro::schedule(&steps, 1.0, 0);
    let times: Vec<f64> = q.iter().map(|e| e.t()).collect();
    let mut sorted = times.clone();
    sorted.sort_by(f64::total_cmp);
    assert_eq!(times, sorted);
    almost7(q[0].t(), 1.0);
    almost7(q.last().unwrap().t(), 1.0 + TAP_SECONDS + 0.05 + TAP_SECONDS / 2.0);
}
