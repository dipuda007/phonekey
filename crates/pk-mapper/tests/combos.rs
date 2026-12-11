//! Port of `tests/test_combos.py`.

mod common;

use common::*;
use pk_base::keys;
use pk_base::profiles;
use pk_base::protocol::{DOWN, UP};
use pk_mapper::Mapper;
use serde_json::json;

/// `ComboTest.setUp` (the recorder rounds nx, ny to 2 places)
fn setup() -> (Rec, Mapper) {
    let r = Rec::new();
    let mut m = r.default_mapper();
    m.set_display(2400, 1080);
    let mut p = profiles::normalize(&json!({"name": "t", "look_toggle_key": "left ctrl"}));
    p["controls"] = json!([
        ctl("tap", Some(0.1), Some(0.1), json!({"key": "1"})),
        ctl("tap", Some(0.5), Some(0.5), json!({"key": keys::combo("left ctrl", "1")})),
        ctl("tap", Some(0.9), Some(0.9), json!({"key": keys::combo("l", "1")})),
        ctl("look", Some(0.6), Some(0.4), json!({})),
    ]);
    m.load(&p);
    (r, m)
}

fn down_at(r: &Rec) -> Vec<(f64, f64)> {
    r.rounded(2).into_iter().filter(|t| t.0 == DOWN).map(|t| (t.2, t.3)).collect()
}

#[test]
fn test_plain_key_without_the_first_key() {
    let (r, mut m) = setup();
    m.key("1", true, 0.0);
    m.key("1", false, 0.1);
    assert_eq!(down_at(&r), [(0.1, 0.1)]);
}

#[test]
fn test_ctrl_combo_wins_over_the_plain_key() {
    let (r, mut m) = setup();
    m.key("left ctrl", true, 0.0); // also the look toggle
    m.key("1", true, 0.1);
    assert!(down_at(&r).contains(&(0.5, 0.5)));
    assert!(!down_at(&r).contains(&(0.1, 0.1)));
    m.key("1", false, 0.2);
    m.key("left ctrl", false, 0.3);
    let tap_fingers: Vec<usize> = m.fingers.owner.iter().filter(|(_, xy)| xy.starts_with("Tap")).map(|(p, _)| p).collect();
    assert!(tap_fingers.is_empty());
}

#[test]
fn test_right_ctrl_counts_as_ctrl() {
    let (r, mut m) = setup();
    m.key("right ctrl", true, 0.0);
    m.key("1", true, 0.1);
    assert!(down_at(&r).contains(&(0.5, 0.5)));
}

#[test]
fn test_any_key_can_start_a_combo() {
    let (r, mut m) = setup();
    m.key("l", true, 0.0);
    m.key("1", true, 0.1);
    assert!(down_at(&r).contains(&(0.9, 0.9)));
    m.key("1", false, 0.2);
    assert_eq!(r.last().0, UP);
}

#[test]
fn test_letting_go_of_ctrl_first_keeps_the_combo_until_its_key_is_up() {
    let (_r, mut m) = setup();
    m.key("left ctrl", true, 0.0);
    m.key("1", true, 0.1);
    let n = m.fingers.pos.len();
    m.key("left ctrl", false, 0.2);
    assert_eq!(m.fingers.pos.len(), n);
    m.key("1", false, 0.3);
    // (as in Python: finger positions are pixels, so this can never see (0.5, 0.5); it is kept for the port)
    assert!(m.fingers.pos.iter().all(|(_, xy)| *xy != (0.5, 0.5)));
}

#[test]
fn test_auto_repeat_does_not_toggle_mouse_look_again() {
    let (_r, mut m) = setup();
    m.key("left ctrl", true, 0.0);
    assert!(m.captured());
    for t in [0.5, 0.53, 0.56] {
        // keyboard auto-repeat while held
        m.key("left ctrl", true, t);
    }
    assert!(m.captured());
    m.key("left ctrl", false, 0.6);
    m.key("left ctrl", true, 0.7);
    assert!(!m.captured());
}

#[test]
fn test_short_names() {
    assert_eq!(keys::short(keys::combo("left ctrl", "1").as_str()), "CTRL+1");
    assert_eq!(keys::short(keys::combo("l", "1").as_str()), "L+1");
    assert_eq!(keys::split_combo("left ctrl + 1"), Some(("left ctrl", "1")));
    assert_eq!(keys::split_combo("[+]"), None);
}
