//! `AndroidKey`: a real Android key event (BACK, HOME, volume...).

use pk_base::keys;
use pk_base::protocol as P;
use serde_json::Value;

use crate::Mapper;
use crate::jv::{key_name, string};

/// Sends a real Android key event (BACK, HOME, volume...).
pub struct AndroidKey {
    pub d: Value,
    pub profile_index: usize,
    pub is_down: bool,
}

impl AndroidKey {
    pub fn new(d: Value, profile_index: usize) -> AndroidKey {
        AndroidKey { d, profile_index, is_down: false }
    }

    pub fn bound_keys(&self) -> Vec<String> {
        key_name(&self.d, "key").into_iter().collect()
    }

    pub fn on_key(m: &mut Mapper, i: usize, _key: &str, down: bool, _now: f64) {
        let a = m.android_key_mut(i);
        let Some(code) = keys::android_key(string(&a.d, "android_key", "")) else { return };
        if down && !a.is_down {
            a.is_down = true;
            m.send_key(P::DOWN, code);
        } else if !down && a.is_down {
            a.is_down = false;
            m.send_key(P::UP, code);
        }
    }

    pub fn release(m: &mut Mapper, i: usize) {
        if m.android_key_mut(i).is_down {
            AndroidKey::on_key(m, i, "", false, 0.0);
        }
    }
}
