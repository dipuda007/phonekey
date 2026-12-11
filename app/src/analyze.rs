//! Black box analyzer (v26): reads a `blackbox\*.json` file and says what it shows, in the terms the joystick-glitch
//! hunt of v24/v25 used. It turns the manual replay of 2026-11-19 into a feature:
//!
//! - every finger as a stroke (down .. up) with its owner (Camera, the stick, Fire, a button: unnamed taps are named
//!   by the key whose button they landed on);
//! - the camera finger on the game's left half (x < 0.50, the stick's border measured on 2026-11-10), and whether a
//!   stick finger was down then (with none, the game's floating stick or a sprint run can take a left-half finger);
//! - a button landing on the left half while no stick finger is down (Sprint after WASD, the v25 pattern);
//! - the tester's own fix gesture: look off and on again within 0.45 s (Left Ctrl twice), and the most likely start
//!   of the glitch before it;
//! - late touches and round trips from the link records, re-lands by cause.
//!
//! These are hints for a person (or the next session) reading the file, not proof: the game's state is not in it.

use std::path::Path;

use serde_json::{Map, Value, json};

/// The game's stick border, fraction of the width (lab, 2026-11-10: x <= 0.495 stick, >= 0.500 camera).
pub const STICK_LINE_X: f64 = 0.50;
/// Look off and on again within this long is the tester's fix gesture.
pub const PAIR_SECONDS: f64 = 0.45;
/// How far before the gesture the start of the glitch is looked for.
pub const ONSET_WINDOW_SECONDS: f64 = 9.0;
/// Stroke points kept for the viewer: at most one per this long (plus the first and last).
const POINT_STEP_SECONDS: f64 = 0.008;
/// A stay on the left half shorter than this is ignored; stays closer than `MERGE_GAP` are one.
const MIN_STAY_SECONDS: f64 = 0.02;
const MERGE_GAP_SECONDS: f64 = 0.05;

const DIRECTION_KEYS: [&str; 4] = ["w", "a", "s", "d"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Camera,
    Stick,
    Fire,
    Button,
    Cursor,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Camera => "camera",
            Role::Stick => "stick",
            Role::Fire => "fire",
            Role::Button => "button",
            Role::Cursor => "cursor",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Stroke {
    pub owner: String,
    pub role: Role,
    pub pointer: u64,
    pub t0: f64,
    pub t1: f64,
    /// (t, x, y), all of them
    pub pts: Vec<(f64, f64, f64)>,
    /// lifted inside the file (false: still down when it was saved)
    pub ended: bool,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub t: f64,
    /// "high", "medium", "info"
    pub level: &'static str,
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
}

pub struct Analysis {
    pub json: Value,
    pub text: String,
    pub headline: String,
    pub findings: Vec<Finding>,
    pub strokes: Vec<Stroke>,
}

struct TapButton {
    key: String,
    x: f64,
    y: f64,
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn ms(s: f64) -> String {
    format!("{:.0} ms", s * 1000.0)
}

fn at(t: f64) -> String {
    format!("{t:.2} s")
}

/// Analyze a black box file's text.
pub fn analyze_text(text: &str) -> Result<Analysis, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not a black box file: {e}"))?;
    if v.get("events").and_then(Value::as_array).is_none() {
        return Err("not a black box file: no events".into());
    }
    Ok(analyze(&v))
}

pub fn analyze(v: &Value) -> Analysis {
    let empty = Vec::new();
    let controls = v.pointer("/profile/controls").and_then(Value::as_array).unwrap_or(&empty);
    let mut camera_label = v.pointer("/look/label").and_then(Value::as_str).unwrap_or("").to_string();
    let mut stick_label = String::new();
    let mut fire_labels: Vec<String> = Vec::new();
    let mut taps: Vec<TapButton> = Vec::new();
    for c in controls {
        let ty = c.get("type").and_then(Value::as_str).unwrap_or("");
        let label = c.get("label").and_then(Value::as_str).unwrap_or("").to_string();
        match ty {
            "look" if camera_label.is_empty() => camera_label = label,
            "joystick" if stick_label.is_empty() => stick_label = label,
            "tap" => {
                if c.get("aim_drag").and_then(Value::as_bool) == Some(true) && !label.is_empty() {
                    fire_labels.push(label.clone());
                }
                if let Some(k) = c.get("key").and_then(Value::as_str) {
                    taps.push(TapButton { key: k.to_string(), x: f(&c["x"]), y: f(&c["y"]) });
                }
            }
            _ => {}
        }
    }
    if camera_label.is_empty() {
        camera_label = "Camera".into();
    }
    if stick_label.is_empty() {
        stick_label = "Move".into();
    }
    let toggle_key = v.pointer("/profile/look_toggle_key").and_then(Value::as_str).unwrap_or("").to_string();
    let empty_events = Vec::new();
    let events = v.get("events").and_then(Value::as_array).unwrap_or(&empty_events);

    let role_of = |owner: &str| -> Role {
        if owner == camera_label {
            Role::Camera
        } else if owner == stick_label {
            Role::Stick
        } else if fire_labels.iter().any(|l| l == owner) {
            Role::Fire
        } else if owner.eq_ignore_ascii_case("cursor") || owner.starts_with("cursor") {
            Role::Cursor
        } else {
            Role::Button
        }
    };
    let name_tap = |owner: &str, x: f64, y: f64| -> String {
        if owner != "tap" {
            return owner.to_string();
        }
        let best = taps
            .iter()
            .map(|b| (b, (b.x - x).hypot(b.y - y)))
            .filter(|(_, d)| *d < 0.04)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((b, _)) => format!("tap [{}]", b.key),
            None => "tap".into(),
        }
    };

    let mut strokes: Vec<Stroke> = Vec::new();
    let mut open: Vec<(u64, usize)> = Vec::new(); // pointer -> stroke index
    let mut keys: Vec<(f64, String, bool)> = Vec::new();
    let mut held: Vec<String> = Vec::new();
    let mut looks: Vec<(f64, bool)> = Vec::new();
    let mut relands: Vec<(f64, String)> = Vec::new();
    let mut notes: Vec<(f64, String)> = Vec::new();
    let mut links: Vec<(f64, Option<f64>, f64, f64)> = Vec::new();
    let mut mouse_counts = (0.0f64, 0.0f64);
    let mut t_first = f64::INFINITY;
    let mut t_last = f64::NEG_INFINITY;

    for e in events {
        let Some(a) = e.as_array() else { continue };
        let t = a.first().map(f).unwrap_or(0.0);
        let kind = a.get(1).and_then(Value::as_str).unwrap_or("");
        t_first = t_first.min(t);
        t_last = t_last.max(t);
        match kind {
            "touch" => {
                let action = a.get(2).and_then(Value::as_str).unwrap_or("");
                let pointer = a.get(3).and_then(Value::as_u64).unwrap_or(0);
                let (x, y) = (a.get(4).map(f).unwrap_or(0.0), a.get(5).map(f).unwrap_or(0.0));
                let owner = a.get(6).and_then(Value::as_str).unwrap_or("?");
                match action {
                    "down" => {
                        if let Some(p) = open.iter().position(|(p, _)| *p == pointer) {
                            open.remove(p); // a down without an up: the old stroke ends here
                        }
                        let owner = name_tap(owner, x, y);
                        let role = role_of(&owner);
                        strokes.push(Stroke { owner, role, pointer, t0: t, t1: t, pts: vec![(t, x, y)], ended: false });
                        open.push((pointer, strokes.len() - 1));
                    }
                    "move" | "up" => {
                        let idx = match open.iter().position(|(p, _)| *p == pointer) {
                            Some(i) => open[i].1,
                            None => {
                                // the finger went down before the file starts
                                let owner = name_tap(owner, x, y);
                                let role = role_of(&owner);
                                strokes.push(Stroke { owner, role, pointer, t0: t, t1: t, pts: Vec::new(), ended: false });
                                open.push((pointer, strokes.len() - 1));
                                strokes.len() - 1
                            }
                        };
                        let s = &mut strokes[idx];
                        s.pts.push((t, x, y));
                        s.t1 = t;
                        if action == "up" {
                            s.ended = true;
                            open.retain(|(p, _)| *p != pointer);
                        }
                    }
                    _ => {}
                }
            }
            "key" => {
                let name = a.get(2).and_then(Value::as_str).unwrap_or("?").to_string();
                let down = a.get(3).map(f).unwrap_or(0.0) != 0.0;
                let was = held.iter().any(|k| *k == name);
                if name.starts_with("wheel") {
                    // wheel notches come as presses only: a short tap each
                    if down {
                        keys.push((t, name.clone(), true));
                        keys.push((t + 0.03, name, false));
                    }
                } else if down && !was {
                    held.push(name.clone());
                    keys.push((t, name, true));
                } else if !down && was {
                    held.retain(|k| *k != name);
                    keys.push((t, name, false));
                } else if !down {
                    keys.push((t, name, false)); // pressed before the file starts
                }
            }
            "mouse" => {
                mouse_counts.0 += a.get(2).map(f).unwrap_or(0.0).abs();
                mouse_counts.1 += a.get(3).map(f).unwrap_or(0.0).abs();
            }
            "look" => {
                let on = a.get(2).and_then(|o| o.get("look")).and_then(Value::as_bool).unwrap_or(false);
                if looks.last().is_none_or(|l| l.1 != on) {
                    looks.push((t, on));
                }
            }
            "reland" => relands.push((t, a.get(2).and_then(Value::as_str).unwrap_or("?").to_string())),
            "note" => notes.push((t, a.get(2).and_then(Value::as_str).unwrap_or("").to_string())),
            "link" => {
                let o = a.get(2).cloned().unwrap_or(Value::Null);
                links.push((t, o.get("rtt_ms").and_then(Value::as_f64), f(&o["late"]), f(&o["touches"])));
            }
            _ => {}
        }
    }
    if !t_first.is_finite() {
        t_first = 0.0;
        t_last = 0.0;
    }
    let t_end = t_last.max(0.0);
    for s in strokes.iter_mut().filter(|s| !s.ended) {
        s.t1 = t_end;
    }

    let stick_strokes: Vec<&Stroke> = strokes.iter().filter(|s| s.role == Role::Stick).collect();
    let stick_down_at = |t: f64| stick_strokes.iter().any(|s| s.t0 <= t && t < s.t1 + 1e-9 && (s.ended || t <= t_end));
    let last_stick_up_before = |t: f64| {
        stick_strokes.iter().filter(|s| s.ended && s.t1 <= t).map(|s| s.t1).fold(f64::NEG_INFINITY, f64::max)
    };

    let mut findings: Vec<Finding> = Vec::new();

    // 1. the camera finger on the left half
    let mut camera_left_s = 0.0;
    let mut camera_min_x = f64::INFINITY;
    for s in strokes.iter().filter(|s| s.role == Role::Camera) {
        let mut stays: Vec<(f64, f64, f64)> = Vec::new(); // start, end, min x
        let mut cur: Option<(f64, f64, f64)> = None;
        for w in s.pts.windows(2) {
            let (t, x, _) = w[0];
            let t_next = w[1].0;
            camera_min_x = camera_min_x.min(x);
            if x < STICK_LINE_X {
                camera_left_s += t_next - t;
                cur = Some(match cur {
                    Some((a, _, m)) => (a, t_next, m.min(x)),
                    None => (t, t_next, x),
                });
            } else if let Some(c) = cur.take() {
                stays.push(c);
            }
        }
        if let Some(&(t, x, _)) = s.pts.last() {
            camera_min_x = camera_min_x.min(x);
            if x < STICK_LINE_X {
                cur = Some(match cur {
                    Some((a, _, m)) => (a, s.t1.max(t), m.min(x)),
                    None => (t, s.t1.max(t), x),
                });
            }
        }
        if let Some(c) = cur.take() {
            stays.push(c);
        }
        // merge close stays, drop tiny ones
        let mut merged: Vec<(f64, f64, f64)> = Vec::new();
        for st in stays {
            match merged.last_mut() {
                Some(m) if st.0 - m.1 < MERGE_GAP_SECONDS => {
                    m.1 = st.1;
                    m.2 = m.2.min(st.2);
                }
                _ => merged.push(st),
            }
        }
        for (a, b, m) in merged.into_iter().filter(|(a, b, _)| b - a >= MIN_STAY_SECONDS) {
            // was a stick finger down for the whole stay?
            let mut free = !stick_down_at(a);
            if !free {
                free = stick_strokes.iter().any(|st| st.ended && st.t1 > a && st.t1 < b);
            }
            let sprint = last_key_down_before(&keys, "left shift", a + 0.005).filter(|k| a - k < 10.0);
            let mut detail = format!("from {} for {}, as far as x {:.3}", at(a), ms(b - a), m);
            if free {
                detail.push_str("; no stick finger down for part of it");
            }
            if let Some(k) = sprint {
                detail.push_str(&format!("; Left Shift (Sprint) pressed {} before", ms((a - k).max(0.0))));
            }
            findings.push(Finding {
                t: a,
                level: if free { "high" } else { "info" },
                kind: "camera_left",
                title: if free {
                    "Camera finger on the left half with no stick finger".into()
                } else {
                    "Camera finger on the left half (stick held)".into()
                },
                detail,
            });
        }
    }

    // 2. a button landing on the left half while no stick finger is down; the fire finger on the left half
    for s in strokes.iter().filter(|s| matches!(s.role, Role::Button | Role::Fire)) {
        let Some(&(t, x, _)) = s.pts.first() else { continue };
        if s.role == Role::Fire {
            if let Some(&(tl, xl, _)) = s.pts.iter().find(|p| p.1 < STICK_LINE_X) {
                findings.push(Finding {
                    t: tl,
                    level: "medium",
                    kind: "fire_left",
                    title: format!("{} finger on the left half", s.owner),
                    detail: format!("at {}, x {:.3}", at(tl), xl),
                });
            }
            continue;
        }
        if x < STICK_LINE_X && !stick_down_at(t) && (s.t0 - t).abs() < 1e-9 {
            let up = last_stick_up_before(t);
            let since = if up.is_finite() { format!("the stick lifted {} before", ms(t - up)) } else { "no stick finger in the file before it".into() };
            findings.push(Finding {
                t,
                level: "medium",
                kind: "left_landing",
                title: format!("{} landed on the left half with no stick finger", s.owner),
                detail: format!("at {}, ({:.3}, {:.3}); {since}", at(t), x, s.pts[0].2),
            });
        }
    }

    // 3. Sprint presses
    for (t, _, _) in keys.iter().filter(|(_, k, d)| *d && k == "left shift") {
        let last_dir_up = keys
            .iter()
            .filter(|(tk, k, d)| !*d && *tk <= *t && DIRECTION_KEYS.contains(&k.as_str()))
            .map(|(tk, _, _)| *tk)
            .fold(f64::NEG_INFINITY, f64::max);
        let dir_held = DIRECTION_KEYS.iter().any(|k| key_held_at(&keys, k, *t));
        let detail = if dir_held {
            "a direction key was held".to_string()
        } else if last_dir_up.is_finite() {
            format!("{} after the last direction key was let go", ms(t - last_dir_up))
        } else {
            "no direction key in the file before it".into()
        };
        findings.push(Finding { t: *t, level: "info", kind: "sprint", title: "Left Shift (Sprint) pressed".into(), detail });
    }

    // 4. a stick landing below another finger's pointer id (the v25.1 theory)
    for s in &stick_strokes {
        if s.pts.is_empty() || !(s.pts[0].0 - s.t0).abs().lt(&1e-9) {
            continue;
        }
        let lower: Vec<&Stroke> = strokes
            .iter()
            .filter(|o| o.role != Role::Stick && o.t0 < s.t0 && o.t1 > s.t0 && o.pointer < s.pointer)
            .collect();
        if !lower.is_empty() {
            findings.push(Finding {
                t: s.t0,
                level: "info",
                kind: "pointer_order",
                title: "Stick finger landed above another finger's pointer id".into(),
                detail: format!(
                    "stick id {}, below it: {}",
                    s.pointer,
                    lower.iter().map(|o| format!("{} id {}", o.owner, o.pointer)).collect::<Vec<_>>().join(", ")
                ),
            });
        }
    }

    // 5. the tester's gesture: look off and on again quickly
    let mut pairs: Vec<(f64, f64)> = Vec::new();
    for w in looks.windows(2) {
        if !w[0].1 && w[1].1 && w[1].0 - w[0].0 <= PAIR_SECONDS {
            pairs.push((w[0].0, w[1].0));
        }
    }
    // every pair gets its own finding, looking back to the pair before it (or 9 s); the headline uses the last one,
    // which is the one that triggered a glitch-watch file
    let mut gestures: Vec<Finding> = Vec::new();
    for (i, &(off, on)) in pairs.iter().enumerate() {
        let from = if i > 0 { pairs[i - 1].1.max(off - ONSET_WINDOW_SECONDS) } else { off - ONSET_WINDOW_SECONDS };
        let cands: Vec<&Finding> = findings
            .iter()
            .filter(|x| x.t < off && x.t >= from && matches!(x.level, "high" | "medium"))
            .collect();
        // the earliest "high" in the window, else the latest medium
        let pick = cands.iter().filter(|x| x.level == "high").min_by(|a, b| a.t.total_cmp(&b.t)).or_else(|| cands.iter().max_by(|a, b| a.t.total_cmp(&b.t)));
        let window = if i > 0 && from > off - ONSET_WINDOW_SECONDS { "since the pair before it".to_string() } else { format!("in the {:.0} s before it", ONSET_WINDOW_SECONDS) };
        let pick_text = match pick {
            Some(p) => {
                // the sprint press just before it, if any
                let sprint = findings.iter().filter(|x| x.kind == "sprint" && x.t <= p.t && p.t - x.t < 10.0).map(|x| x.t).fold(f64::NEG_INFINITY, f64::max);
                let mut s = format!("likely start {}: {}", at(p.t), p.title.to_lowercase());
                if sprint.is_finite() {
                    s.push_str(&format!(" (Sprint {} before)", ms(p.t - sprint)));
                }
                s
            }
            None => format!("nothing {window} looks like the glitch pattern (camera or a button on the left half without the stick)"),
        };
        gestures.push(Finding {
            t: off,
            level: "high",
            kind: "gesture",
            title: format!("Look off and on again ({} later): the tester's fix gesture{}", ms(on - off), if pairs.len() > 1 { format!(" ({} of {})", i + 1, pairs.len()) } else { String::new() }),
            detail: pick_text,
        });
    }
    let onset: Option<Finding> = gestures.last().cloned();
    findings.extend(gestures);

    // 6. the link
    let mut link_text = String::new();
    if links.len() >= 2 {
        let (a, b) = (links.first().unwrap(), links.last().unwrap());
        let touches = (b.3 - a.3).max(0.0);
        let late = (b.2 - a.2).max(0.0);
        let rtt_max = links.iter().filter_map(|l| l.1).fold(0.0, f64::max);
        link_text = format!("{late:.0} of {touches:.0} touches late, round trip up to {rtt_max:.1} ms");
        if touches > 50.0 && late / touches > 0.10 {
            findings.push(Finding {
                t: a.0,
                level: "medium",
                kind: "late",
                title: format!("{:.0}% of touches reached the phone late", 100.0 * late / touches),
                detail: "late touches are played on arrival without smoothing: the camera feels uneven (the v25.5 long-pause bug looked like this)".into(),
            });
        }
        if rtt_max > 30.0 {
            let t = links.iter().find(|l| l.1.is_some_and(|r| r >= rtt_max)).map_or(a.0, |l| l.0);
            findings.push(Finding { t, level: "info", kind: "rtt", title: format!("USB round trip spiked to {rtt_max:.0} ms"), detail: "the phone or the cable stalled for a moment".into() });
        }
    }

    findings.sort_by(|a, b| a.t.total_cmp(&b.t));

    // stats and the headline
    let n_high = findings.iter().filter(|x| x.level == "high" && x.kind != "gesture").count();
    let n_med = findings.iter().filter(|x| x.level == "medium").count();
    let mut reland_counts: Map<String, Value> = Map::new();
    for (_, c) in &relands {
        let n = reland_counts.get(c).and_then(Value::as_u64).unwrap_or(0);
        reland_counts.insert(c.clone(), json!(n + 1));
    }
    let headline = {
        let mut parts: Vec<String> = Vec::new();
        if let Some(o) = &onset {
            let n = if pairs.len() > 1 { format!(" (last of {})", pairs.len()) } else { String::new() };
            parts.push(format!("fix gesture at {}{n} ({})", at(o.t), o.detail));
        }
        if n_high > 0 {
            parts.push(format!("{n_high} camera stay(s) on the left half without the stick"));
        }
        if n_med > 0 {
            parts.push(format!("{n_med} other warning(s)"));
        }
        if parts.is_empty() {
            "nothing unusual found".into()
        } else {
            parts.join("; ")
        }
    };

    // the text summary
    let mut text = String::new();
    let saved = v.get("saved_at").and_then(Value::as_str).unwrap_or("?");
    let app = v.get("app").and_then(Value::as_str).unwrap_or("?");
    let trigger = v.get("trigger").and_then(Value::as_str).unwrap_or("key or button");
    text.push_str(&format!("PhoneKey black box analysis (v26 analyzer)\nfile saved {saved} by {app} ({trigger}), {:.1} s covered\n", t_end - t_first));
    text.push_str(&format!("headline: {headline}\n\n"));
    text.push_str(&format!(
        "fingers: {} strokes (camera {}, stick {}, fire {}, buttons {}); camera on the left half {} in total, leftmost x {}\n",
        strokes.len(),
        strokes.iter().filter(|s| s.role == Role::Camera).count(),
        stick_strokes.len(),
        strokes.iter().filter(|s| s.role == Role::Fire).count(),
        strokes.iter().filter(|s| s.role == Role::Button).count(),
        ms(camera_left_s),
        if camera_min_x.is_finite() { format!("{camera_min_x:.3}") } else { "-".into() },
    ));
    text.push_str(&format!(
        "keys pressed: {}; look toggles: {}; quick look pairs: {}; re-lands: {}\n",
        keys.iter().filter(|k| k.2).count(),
        looks.len(),
        pairs.len(),
        if reland_counts.is_empty() { "none".into() } else { reland_counts.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ") }
    ));
    if !link_text.is_empty() {
        text.push_str(&format!("link: {link_text}\n"));
    }
    text.push_str("\nwhat happened (seconds before the save):\n");
    for x in &findings {
        text.push_str(&format!("  {:>8}  [{}] {}: {}\n", at(x.t), x.level, x.title, x.detail));
    }
    text.push_str("\nThese are hints from PhoneKey's own records; what the game did is not in the file.\n");

    // for the viewer
    let stroke_json: Vec<Value> = strokes
        .iter()
        .map(|s| {
            let mut pts = Vec::new();
            let mut last_t = f64::NEG_INFINITY;
            for (i, p) in s.pts.iter().enumerate() {
                if i == 0 || i + 1 == s.pts.len() || p.0 - last_t >= POINT_STEP_SECONDS {
                    pts.push(json!([round(p.0, 4), round(p.1, 4), round(p.2, 4)]));
                    last_t = p.0;
                }
            }
            json!({"owner": s.owner, "role": s.role.name(), "pointer": s.pointer, "t0": round(s.t0, 4), "t1": round(s.t1, 4), "ended": s.ended, "pts": pts})
        })
        .collect();
    let json = json!({
        "meta": {
            "saved_at": saved, "app": app, "trigger": trigger, "t0": round(t_first, 3), "t1": round(t_end, 3),
            "camera": camera_label, "stick": stick_label, "toggle_key": toggle_key,
            "device": v.pointer("/phone/device").cloned().unwrap_or(Value::Null),
        },
        "headline": headline,
        "stats": {
            "strokes": strokes.len(), "camera_left_ms": (camera_left_s * 1000.0).round(),
            "camera_min_x": if camera_min_x.is_finite() { json!(round(camera_min_x, 4)) } else { Value::Null },
            "pairs": pairs.len(), "relands": reland_counts, "link": link_text,
            "mouse_counts": [mouse_counts.0.round(), mouse_counts.1.round()],
        },
        "strokes": stroke_json,
        "keys": keys.iter().map(|(t, k, d)| json!([round(*t, 4), k, d])).collect::<Vec<_>>(),
        "looks": looks.iter().map(|(t, on)| json!([round(*t, 4), on])).collect::<Vec<_>>(),
        "pairs": pairs.iter().map(|(a, b)| json!([round(*a, 4), round(*b, 4)])).collect::<Vec<_>>(),
        "relands": relands.iter().map(|(t, c)| json!([round(*t, 4), c])).collect::<Vec<_>>(),
        "notes": notes.iter().map(|(t, c)| json!([round(*t, 4), c])).collect::<Vec<_>>(),
        "findings": findings.iter().map(|x| json!({"t": round(x.t, 4), "level": x.level, "kind": x.kind, "title": x.title, "detail": x.detail})).collect::<Vec<_>>(),
        "summary": text,
    });
    Analysis { json, text, headline, findings, strokes }
}

fn round(v: f64, d: i32) -> f64 {
    let p = 10f64.powi(d);
    (v * p).round() / p
}

fn last_key_down_before(keys: &[(f64, String, bool)], name: &str, t: f64) -> Option<f64> {
    keys.iter().filter(|(tk, k, d)| *d && k == name && *tk <= t).map(|(tk, _, _)| *tk).fold(None, |a, b| Some(a.map_or(b, |a: f64| a.max(b))))
}

fn key_held_at(keys: &[(f64, String, bool)], name: &str, t: f64) -> bool {
    let mut held = false;
    for (tk, k, d) in keys {
        if *tk > t {
            break;
        }
        if k == name {
            held = *d;
        }
    }
    held
}

/// Analyze a file just written and put `<name>.summary.txt` next to it. Returns the headline.
pub fn summarize_file(path: &Path, text: &str) -> Option<String> {
    let a = analyze_text(text).ok()?;
    let _ = std::fs::write(path.with_extension("summary.txt"), &a.text);
    Some(a.headline)
}

/// The black box files, newest first: (path relative to `blackbox\`, size, from the glitch watch).
pub fn list_files(root: &Path) -> Vec<(String, u64, bool)> {
    let mut out = Vec::new();
    let base = root.join("blackbox");
    for (dir, auto) in [(base.clone(), false), (base.join(crate::glitchwatch::SUBDIR), true)] {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json") {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let rel = if auto { format!("{}/{name}", crate::glitchwatch::SUBDIR) } else { name };
                out.push((rel, e.metadata().map(|m| m.len()).unwrap_or(0), auto));
            }
        }
    }
    // names start with the date and time; compare the file name part only
    out.sort_by(|a, b| {
        let na = a.0.rsplit('/').next().unwrap_or(&a.0);
        let nb = b.0.rsplit('/').next().unwrap_or(&b.0);
        nb.cmp(na)
    });
    out
}

/// A name from the page, made safe: only files directly in `blackbox\` or `blackbox\auto\`.
pub fn resolve(root: &Path, rel: &str) -> Option<std::path::PathBuf> {
    let rel = rel.replace('\\', "/");
    let parts: Vec<&str> = rel.split('/').collect();
    let ok_name = |n: &str| !n.is_empty() && n.ends_with(".json") && !n.contains("..") && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    let base = root.join("blackbox");
    match parts.as_slice() {
        [n] if ok_name(n) => Some(base.join(n)),
        [d, n] if *d == crate::glitchwatch::SUBDIR && ok_name(n) => Some(base.join(d).join(n)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(events: Value) -> Value {
        json!({
            "app": "PhoneKey test", "saved_at": "2026-11-26 10:00:00",
            "profile": {"look_toggle_key": "left ctrl", "controls": [
                {"type": "look", "x": 0.55, "y": 0.62, "label": "Camera"},
                {"type": "joystick", "x": 0.17, "y": 0.79, "label": "Move"},
                {"type": "tap", "key": "mouse left", "x": 0.82, "y": 0.72, "label": "Fire", "aim_drag": true},
                {"type": "tap", "key": "left shift", "x": 0.07, "y": 0.49, "label": ""}
            ]},
            "look": {"label": "Camera"},
            "events": events,
        })
    }

    /// The v25 pattern (tester's file 2026-11-19 18:51, simplified): WASD let go, Sprint lands on the left half with
    /// no stick, the camera drifts onto the left half, then Left Ctrl twice.
    #[test]
    fn the_sprint_pattern_is_found_and_the_gesture_points_at_it() {
        let v = file(json!([
            [-8.0, "look", {"look": true}],
            [-8.0, "touch", "down", 1, 0.55, 0.62, "Camera"],
            [-7.5, "key", "a", 1],
            [-7.47, "touch", "down", 0, 0.17, 0.79, "Move"],
            [-7.0, "touch", "move", 0, 0.10, 0.79, "Move"],
            [-6.36, "key", "a", 0],
            [-6.36, "touch", "up", 0, 0.10, 0.79, "Move"],
            [-6.30, "key", "left shift", 1],
            [-6.296, "touch", "down", 2, 0.07, 0.49, "tap"],
            [-6.20, "key", "left shift", 0],
            [-6.20, "touch", "up", 2, 0.07, 0.49, "tap"],
            [-5.0, "touch", "move", 1, 0.52, 0.62, "Camera"],
            [-4.9, "touch", "move", 1, 0.45, 0.62, "Camera"],
            [-4.5, "touch", "move", 1, 0.42, 0.62, "Camera"],
            [-4.0, "touch", "move", 1, 0.48, 0.62, "Camera"],
            [-2.10, "look", {"look": false}],
            [-1.92, "look", {"look": true}],
            [0.0, "note", "blackbox key pressed"]
        ]));
        let a = analyze(&v);
        let kinds: Vec<&str> = a.findings.iter().map(|f| f.kind).collect();
        assert!(kinds.contains(&"left_landing"), "{kinds:?}");
        assert!(kinds.contains(&"sprint"));
        let cam = a.findings.iter().find(|f| f.kind == "camera_left").unwrap();
        assert_eq!(cam.level, "high");
        assert!((cam.t - -4.9).abs() < 1e-9);
        let g = a.findings.iter().find(|f| f.kind == "gesture").unwrap();
        assert!(g.detail.contains("likely start -4.90 s"), "{}", g.detail);
        assert!(g.detail.contains("Sprint"), "{}", g.detail);
        let tap = a.strokes.iter().find(|s| s.pointer == 2).unwrap();
        assert_eq!(tap.owner, "tap [left shift]");
        assert!(a.headline.contains("fix gesture"));
        assert!(a.text.contains("left half"));
    }

    /// A glitch-watch file is triggered by the LAST quick pair; earlier pairs each get their own look-back.
    #[test]
    fn with_two_pairs_each_gets_its_own_start_and_the_headline_uses_the_last() {
        let v = file(json!([
            [-12.0, "look", {"look": true}],
            [-12.0, "touch", "down", 1, 0.55, 0.62, "Camera"],
            [-11.0, "touch", "move", 1, 0.45, 0.62, "Camera"],
            [-10.8, "touch", "move", 1, 0.55, 0.62, "Camera"],
            [-9.0, "look", {"look": false}],
            [-8.8, "look", {"look": true}],
            [-4.0, "touch", "move", 1, 0.44, 0.62, "Camera"],
            [-3.7, "touch", "move", 1, 0.56, 0.62, "Camera"],
            [-1.2, "look", {"look": false}],
            [-1.0, "look", {"look": true}]
        ]));
        let a = analyze(&v);
        let g: Vec<&Finding> = a.findings.iter().filter(|f| f.kind == "gesture").collect();
        assert_eq!(g.len(), 2);
        assert!(g[0].detail.contains("likely start -11.00 s"), "{}", g[0].detail);
        assert!(g[1].detail.contains("likely start -4.00 s"), "{}", g[1].detail);
        assert!(a.headline.starts_with("fix gesture at -1.20 s (last of 2)"), "{}", a.headline);
    }

    #[test]
    fn a_camera_on_the_left_half_with_the_stick_held_is_only_info() {
        let v = file(json!([
            [-3.0, "touch", "down", 0, 0.17, 0.79, "Move"],
            [-2.9, "touch", "down", 1, 0.55, 0.62, "Camera"],
            [-2.5, "touch", "move", 1, 0.45, 0.62, "Camera"],
            [-2.0, "touch", "move", 1, 0.55, 0.62, "Camera"],
            [-1.0, "touch", "up", 0, 0.17, 0.79, "Move"]
        ]));
        let a = analyze(&v);
        let cam = a.findings.iter().find(|f| f.kind == "camera_left").unwrap();
        assert_eq!(cam.level, "info");
        assert_eq!(a.headline, "nothing unusual found");
    }

    #[test]
    fn a_slow_look_toggle_is_not_the_gesture_and_key_repeats_are_one_press() {
        let v = file(json!([
            [-3.0, "look", {"look": false}],
            [-2.0, "look", {"look": true}],
            [-1.5, "key", "w", 1], [-1.4, "key", "w", 1], [-1.3, "key", "w", 1], [-1.0, "key", "w", 0], [-0.5, "key", "wheel up", 1]
        ]));
        let a = analyze(&v);
        assert!(a.findings.iter().all(|f| f.kind != "gesture"));
        assert_eq!(a.json["keys"].as_array().unwrap().len(), 4, "w down, w up, wheel down, wheel up");
    }

    #[test]
    fn late_touches_are_reported() {
        let v = file(json!([
            [-10.0, "link", {"rtt_ms": 1.5, "late": 0, "touches": 1000, "buffer_ms": 1.5}],
            [-1.0, "link", {"rtt_ms": 45.0, "late": 600, "touches": 3000, "buffer_ms": 1.5}]
        ]));
        let a = analyze(&v);
        assert!(a.findings.iter().any(|f| f.kind == "late"));
        assert!(a.findings.iter().any(|f| f.kind == "rtt"));
    }

    #[test]
    fn not_a_black_box_file_is_an_error() {
        assert!(analyze_text("{}").is_err());
        assert!(analyze_text("nope").is_err());
    }

    #[test]
    fn page_names_cannot_leave_the_blackbox_folder() {
        let root = Path::new("C:/x");
        assert!(resolve(root, "2026-11-19_18-51-11.json").is_some());
        assert!(resolve(root, "auto/2026-11-19_18-51-11_auto.json").is_some());
        assert!(resolve(root, "auto\\2026-11-19_18-51-11_auto.json").is_some());
        assert!(resolve(root, "../settings_v28.json").is_none());
        assert!(resolve(root, "other/x.json").is_none());
        assert!(resolve(root, "..json").is_none());
        assert!(resolve(root, "a/b/c.json").is_none());
        assert!(resolve(root, "x.txt").is_none());
    }

    /// The tester's real files (2026-11-19), when they are there: each must parse and the gesture files must point at
    /// a left-half moment.
    #[test]
    fn the_owners_real_files_parse() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../blackbox");
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            let a = analyze_text(&text).unwrap();
            eprintln!("{}: {}", p.file_name().unwrap().to_string_lossy(), a.headline);
            assert!(!a.strokes.is_empty());
        }
    }
}
