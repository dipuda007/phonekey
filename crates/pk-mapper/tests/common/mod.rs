//! Shared test helpers: a fake link that records touches and keys (the Python tests' `Recorder`).
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use pk_base::profiles;
use pk_mapper::{KeySender, Mapper, TouchSender};
use serde_json::{Value, json};

/// (action, pointer id, nx, ny)
pub type Touch = (u8, u8, f64, f64);

#[derive(Clone, Default)]
pub struct Rec {
    touches: Arc<Mutex<Vec<Touch>>>,
    keys: Arc<Mutex<Vec<(u8, i32)>>>,
}

impl Rec {
    pub fn new() -> Rec {
        Rec::default()
    }

    pub fn touch_fn(&self) -> TouchSender {
        let touches = Arc::clone(&self.touches);
        Box::new(move |action, pid, nx, ny| touches.lock().unwrap().push((action, pid, nx, ny)))
    }

    pub fn key_fn(&self) -> KeySender {
        let keys = Arc::clone(&self.keys);
        Box::new(move |action, code| keys.lock().unwrap().push((action, code)))
    }

    /// `Mapper(self.r.touch, self.r.key, look_rate_hz=.., recenter_ms=..)`
    pub fn mapper(&self, look_rate_hz: f64, recenter_ms: f64) -> Mapper {
        Mapper::new(self.touch_fn(), self.key_fn(), look_rate_hz, recenter_ms)
    }

    /// `Mapper(self.r.touch, self.r.key)`
    pub fn default_mapper(&self) -> Mapper {
        Mapper::with_defaults(self.touch_fn(), self.key_fn())
    }

    pub fn touches(&self) -> Vec<Touch> {
        self.touches.lock().unwrap().clone()
    }

    pub fn len(&self) -> usize {
        self.touches.lock().unwrap().len()
    }

    pub fn last(&self) -> Touch {
        *self.touches.lock().unwrap().last().expect("no touch yet")
    }

    pub fn clear(&self) {
        self.touches.lock().unwrap().clear();
    }

    pub fn keys(&self) -> Vec<(u8, i32)> {
        self.keys.lock().unwrap().clone()
    }

    /// The actions of all touches: `[t[0] for t in touches]`.
    pub fn actions(&self) -> Vec<u8> {
        self.actions_from(0)
    }

    /// `[t[0] for t in touches[n:]]`
    pub fn actions_from(&self, n: usize) -> Vec<u8> {
        self.touches.lock().unwrap().iter().skip(n).map(|t| t.0).collect()
    }

    /// `touches[n:]`
    pub fn from(&self, n: usize) -> Vec<Touch> {
        self.touches.lock().unwrap().iter().skip(n).copied().collect()
    }

    /// The touches with nx, ny rounded to `places` decimals, like the Python recorders of the macro tests.
    pub fn rounded(&self, places: usize) -> Vec<Touch> {
        self.touches().into_iter().map(|(a, p, x, y)| (a, p, round_to(x, places), round_to(y, places))).collect()
    }
}

/// Python `round(x, places)`.
pub fn round_to(x: f64, places: usize) -> f64 {
    format!("{x:.places$}").parse().unwrap()
}

/// `assertAlmostEqual(a, b, delta=delta)`
#[track_caller]
pub fn almost(a: f64, b: f64, delta: f64) {
    assert!(a == b || (a - b).abs() <= delta, "{a} != {b} within {delta}");
}

/// `assertAlmostEqual(a, b)` (7 places)
#[track_caller]
pub fn almost7(a: f64, b: f64) {
    assert!((a - b).abs() < 5e-8, "{a} != {b} to 7 places");
}

/// `{**base, **extra}`
pub fn merge(base: Value, extra: Value) -> Value {
    let mut base = base;
    update(&mut base, extra);
    base
}

/// `d.update(extra)`
pub fn update(d: &mut Value, extra: Value) {
    let obj = d.as_object_mut().expect("an object");
    for (k, v) in extra.as_object().expect("an object").iter() {
        obj.insert(k.clone(), v.clone());
    }
}

/// `{**profiles.new_control(kind, x, y), **extra}`
pub fn ctl(kind: &str, x: Option<f64>, y: Option<f64>, extra: Value) -> Value {
    merge(profiles::new_control(kind, x, y), extra)
}

/// `profiles.normalize({"name": "t"})` with the given controls.
pub fn profile_with(controls: Vec<Value>) -> Value {
    let mut p = profiles::normalize(&json!({"name": "t"}));
    p["controls"] = Value::Array(controls);
    p
}

/// `next(c for c in p["controls"] if c["type"] == kind)`
pub fn control_of<'a>(p: &'a mut Value, kind: &str) -> &'a mut Value {
    p["controls"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["type"] == kind)
        .unwrap_or_else(|| panic!("no {kind} control"))
}

/// `next(c for c in p["controls"] if c.get("key") == key)`
pub fn control_with_key<'a>(p: &'a mut Value, key: &str) -> &'a mut Value {
    p["controls"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c.get("key").and_then(Value::as_str) == Some(key))
        .unwrap_or_else(|| panic!("no control with key {key}"))
}
