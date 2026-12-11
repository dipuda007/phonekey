//! `Control`: what a profile control becomes while the mapper runs.

use serde_json::Value;

use crate::jv::control_name;
use crate::{AndroidKey, Joystick, Look, Macro, Mapper, Tap};

/// The five control types (Python's `Control` base class and its subclasses). A control is addressed by
/// its index in `Mapper::controls`; the methods that need the mapper are associated functions taking
/// `(m, i, ..)`.
pub enum Control {
    Tap(Tap),
    Joystick(Joystick),
    Look(Look),
    AndroidKey(AndroidKey),
    Macro(Macro),
}

impl Control {
    /// `CONTROL_CLASSES[d["type"]](d)`; `None` for a control of an unknown type.
    pub fn from_profile(d: &Value, profile_index: usize) -> Option<Control> {
        let d = d.clone();
        Some(match d.get("type").and_then(Value::as_str)? {
            "tap" => Control::Tap(Tap::new(d, profile_index)),
            "joystick" => Control::Joystick(Joystick::new(d, profile_index)),
            "look" => Control::Look(Look::new(d, profile_index)),
            "android_key" => Control::AndroidKey(AndroidKey::new(d, profile_index)),
            "macro" => Control::Macro(Macro::new(d, profile_index)),
            _ => return None,
        })
    }

    /// The control's settings (Python `self.d`): a copy of the profile's control, read live by the mapper.
    pub fn d(&self) -> &Value {
        match self {
            Control::Tap(c) => &c.d,
            Control::Joystick(c) => &c.d,
            Control::Look(c) => &c.d,
            Control::AndroidKey(c) => &c.d,
            Control::Macro(c) => &c.d,
        }
    }

    pub fn d_mut(&mut self) -> &mut Value {
        match self {
            Control::Tap(c) => &mut c.d,
            Control::Joystick(c) => &mut c.d,
            Control::Look(c) => &mut c.d,
            Control::AndroidKey(c) => &mut c.d,
            Control::Macro(c) => &mut c.d,
        }
    }

    /// Where this control sits in the profile's `controls` list.
    pub fn profile_index(&self) -> usize {
        match self {
            Control::Tap(c) => c.profile_index,
            Control::Joystick(c) => c.profile_index,
            Control::Look(c) => c.profile_index,
            Control::AndroidKey(c) => c.profile_index,
            Control::Macro(c) => c.profile_index,
        }
    }

    /// `self.d.get("label") or self.d["type"]`
    pub fn name(&self) -> String {
        control_name(self.d())
    }

    pub fn bound_keys(&self) -> Vec<String> {
        match self {
            Control::Tap(c) => c.bound_keys(),
            Control::Joystick(c) => c.bound_keys(),
            Control::Look(_) => Vec::new(),
            Control::AndroidKey(c) => c.bound_keys(),
            Control::Macro(c) => c.bound_keys(),
        }
    }

    /// True while the control has timed work pending (the main loop then ticks faster).
    pub fn busy(&self) -> bool {
        match self {
            Control::Tap(c) => c.busy(),
            Control::Joystick(c) => c.busy(),
            Control::Look(c) => c.busy(),
            Control::AndroidKey(_) => false,
            Control::Macro(c) => c.busy(),
        }
    }

    /// The pointer id of the control's finger (Python `.pid` of Tap, Joystick and Look).
    pub fn pid(&self) -> Option<usize> {
        match self {
            Control::Tap(c) => c.pid(),
            Control::Joystick(c) => c.pid,
            Control::Look(c) => c.pid(),
            Control::AndroidKey(_) | Control::Macro(_) => None,
        }
    }

    pub fn center(&self, m: &Mapper) -> (f64, f64) {
        let d = self.d();
        // d["x"], d["y"]: a normalized profile always has them
        m.to_px(crate::jv::float(d, "x", 0.0), crate::jv::float(d, "y", 0.0))
    }

    pub fn on_key(m: &mut Mapper, i: usize, key: &str, down: bool, now: f64) {
        match &m.controls[i] {
            Control::Tap(_) => Tap::on_key(m, i, key, down, now),
            Control::Joystick(_) => Joystick::on_key(m, i, key, down, now),
            Control::Look(_) => {}
            Control::AndroidKey(_) => AndroidKey::on_key(m, i, key, down, now),
            Control::Macro(_) => Macro::on_key(m, i, key, down, now),
        }
    }

    pub fn tick(m: &mut Mapper, i: usize, now: f64) {
        match &m.controls[i] {
            Control::Tap(_) => Tap::tick(m, i, now),
            Control::Joystick(_) => Joystick::tick(m, i, now),
            Control::Look(_) => Look::tick(m, i, now),
            Control::AndroidKey(_) => {}
            Control::Macro(_) => Macro::tick(m, i, now),
        }
    }

    pub fn release(m: &mut Mapper, i: usize) {
        match &m.controls[i] {
            Control::Tap(_) => Tap::release(m, i),
            Control::Joystick(_) => Joystick::release(m, i),
            Control::Look(_) => Look::disengage(m, i),
            Control::AndroidKey(_) => AndroidKey::release(m, i),
            Control::Macro(_) => Macro::release(m, i),
        }
    }
}
