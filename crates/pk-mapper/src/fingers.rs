//! `Fingers`: pointer ids 0..9 and where each finger is.

use std::ops::Index;

use pk_base::protocol as P;

use crate::MAX_FINGERS;

/// Python `TouchSender`: `link.touch(action, pointer, nx, ny)` (nx, ny: fractions of the screen).
pub type TouchSender = Box<dyn FnMut(u8, u8, f64, f64) + Send>;
/// Python `KeySender`: `link.key(action, keycode)` (meta state 0).
pub type KeySender = Box<dyn FnMut(u8, i32) + Send>;
/// Sees every touch right after it is sent: (action, pointer, nx, ny, owner), the tester being the name of the control
/// the finger belongs to. For a flight recorder: it must not block.
pub type TouchObserver = Box<dyn FnMut(u8, u8, f64, f64, &str) + Send>;

/// A `dict[int, V]` that keeps its insertion order like a Python dict (updating a key keeps its place,
/// removing and adding it again moves it to the end). Fingers are few (at most 10), so a vector is plenty.
#[derive(Debug, Clone, PartialEq)]
pub struct PidMap<V> {
    items: Vec<(usize, V)>,
}

impl<V> Default for PidMap<V> {
    fn default() -> Self {
        PidMap { items: Vec::new() }
    }
}

impl<V> PidMap<V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, pid: usize) -> Option<&V> {
        self.items.iter().find(|(k, _)| *k == pid).map(|(_, v)| v)
    }

    pub fn contains_key(&self, pid: usize) -> bool {
        self.items.iter().any(|(k, _)| *k == pid)
    }

    pub fn insert(&mut self, pid: usize, value: V) {
        match self.items.iter_mut().find(|(k, _)| *k == pid) {
            Some(slot) => slot.1 = value,
            None => self.items.push((pid, value)),
        }
    }

    pub fn remove(&mut self, pid: usize) -> Option<V> {
        let at = self.items.iter().position(|(k, _)| *k == pid)?;
        Some(self.items.remove(at).1)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// `(pid, value)` in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &V)> {
        self.items.iter().map(|(k, v)| (*k, v))
    }

    /// The pids in insertion order (a copy: `list(d)`).
    pub fn keys(&self) -> Vec<usize> {
        self.items.iter().map(|(k, _)| *k).collect()
    }
}

impl<V> Index<usize> for PidMap<V> {
    type Output = V;

    fn index(&self, pid: usize) -> &V {
        self.get(pid).unwrap_or_else(|| panic!("no finger {pid}"))
    }
}

/// Pointer ids kept for the movement stick's fingers (`Fingers::down_stick`); every other finger uses the ids above.
pub const STICK_IDS: usize = 2;
/// A finger that lands does not get any of this many ids lifted last (other than the stick's).
const KEEP_LIFTED: usize = 2;

/// Allocates pointer ids 0..9 and remembers where each finger is.
///
/// The ids look like a hand's on a real touch screen, where Android numbers fingers from 0, each new one taking the
/// lowest free number, and lists them in that order in every touch event:
/// - the movement stick's finger gets id 0 or 1 (the one lifted longer ago), which no other finger uses: it is always
///   the lowest id down, the first finger of every touch event, like a thumb that holds the stick through a fight;
/// - any other finger gets the lowest free id from 2 up that is not one of the two lifted last, so the ids stay small
///   (2, 3, 4 in a fight) and a finger that lands as another lifts (the fire finger as the camera finger lifts, and
///   back) gets an id of its own: the game sees a new touch, not one touch jumping across the screen.
///
/// Until v25.0 every new finger got the id released longest ago, so the ids went round 0..9 and a Fire press or release
/// landed the camera or fire finger below the stick about half the time, moving the stick's place in the touch events
/// (22 times in a 12 s fight). The tester's "the mouse suddenly controls the joystick when I fire and use WASD"
/// (2026-11-19) fits a game that keeps the stick by that place; all the lab tests that found nothing had the stick on
/// the lowest id (v24/lab exp_stick.py: stick 3, others 7 and 9). Not yet confirmed on the phone.
///
/// (Python's `before_down` and `listener` hooks live in [`crate::Mapper`]: its `finger_down`,
/// `finger_move` and `finger_up` call the "before a new finger lands" step and the macro recorder
/// around these methods. A Rust struct cannot call back into the mapper that owns it.)
pub struct Fingers {
    send: TouchSender,
    observer: Option<TouchObserver>,
    pub w: f64,
    pub h: f64,
    pub pos: PidMap<(f64, f64)>,
    pub owner: PidMap<String>,
    released: [i64; MAX_FINGERS],
    seq: i64,
    /// fingers that are down for PhoneKey but land on the phone later: (pid, time); see `down_later`
    later: Vec<(usize, f64)>,
}

impl Fingers {
    pub fn new(send: TouchSender) -> Fingers {
        Fingers {
            send,
            observer: None,
            w: 2400.0,
            h: 1080.0,
            pos: PidMap::new(),
            owner: PidMap::new(),
            released: [-1; MAX_FINGERS],
            seq: 0,
            later: Vec::new(),
        }
    }

    /// Land a finger that the phone only sees from time `at` on (`land_due` sends its DOWN). Until then it has its
    /// id and its place like any finger, moves only change where it will land, and lifting it sends nothing. For a
    /// finger that takes over a button from one that has just lifted: the game must see the lift and the new press
    /// in different frames (FIRE_RELAND_GAP_SECONDS explains it).
    pub(crate) fn down_later(&mut self, x: f64, y: f64, owner: &str, at: f64) -> Option<usize> {
        let pid = self.free_pid(false)?;
        let (x, y) = self.clamp(x, y);
        self.pos.insert(pid, (x, y));
        self.owner.insert(pid, owner.to_string());
        self.later.push((pid, at));
        Some(pid)
    }

    /// Send the DOWN of every finger whose time has come; returns them as (pid, x, y).
    pub(crate) fn land_due(&mut self, now: f64) -> Vec<(usize, f64, f64)> {
        if self.later.is_empty() {
            return Vec::new();
        }
        let due: Vec<usize> = self.later.iter().filter(|l| l.1 <= now).map(|l| l.0).collect();
        self.later.retain(|l| l.1 > now);
        let mut landed = Vec::new();
        for pid in due {
            if let Some(&(x, y)) = self.pos.get(pid) {
                self.emit(P::DOWN, pid, x, y);
                landed.push((pid, x, y));
            }
        }
        landed
    }

    /// A finger is waiting to land (`down_later`).
    pub fn landing_later(&self) -> bool {
        !self.later.is_empty()
    }

    /// The id for a finger that lands (the struct's comment explains the choice); when its own ids are all down, any
    /// free id, the one released longest ago.
    fn free_pid(&self, stick: bool) -> Option<usize> {
        let free = |p: &usize| !self.pos.contains_key(*p);
        let longest_ago = |ids: std::ops::Range<usize>| ids.filter(free).min_by_key(|&i| (self.released[i], i));
        let own = if stick {
            longest_ago(0..STICK_IDS)
        } else {
            let mut lifted = [(-1_i64, usize::MAX); KEEP_LIFTED]; // (when, id), lifted last first
            for i in STICK_IDS..MAX_FINGERS {
                let when = self.released[i];
                if let Some(at) = lifted.iter().position(|l| when > l.0) {
                    lifted.copy_within(at..KEEP_LIFTED - 1, at + 1);
                    lifted[at] = (when, i);
                }
            }
            (STICK_IDS..MAX_FINGERS)
                .filter(free)
                .find(|p| !lifted.iter().any(|l| l.1 == *p))
                .or_else(|| longest_ago(STICK_IDS..MAX_FINGERS))
        };
        own.or_else(|| longest_ago(0..MAX_FINGERS))
    }

    /// Land a finger; `None` when all ten are down.
    pub(crate) fn down(&mut self, x: f64, y: f64, owner: &str) -> Option<usize> {
        self.land(x, y, owner, false)
    }

    /// Land a finger of the movement stick (on an id of its own, `STICK_IDS`); `None` when all ten are down.
    pub(crate) fn down_stick(&mut self, x: f64, y: f64, owner: &str) -> Option<usize> {
        self.land(x, y, owner, true)
    }

    fn land(&mut self, x: f64, y: f64, owner: &str, stick: bool) -> Option<usize> {
        let pid = self.free_pid(stick)?;
        let (x, y) = self.clamp(x, y); // a finger always lands on the screen
        self.pos.insert(pid, (x, y));
        self.owner.insert(pid, owner.to_string());
        self.emit(P::DOWN, pid, x, y);
        Some(pid)
    }

    /// Move a finger that is down (false when `pid` is not). `clamp` false lets a finger that is already
    /// down slide past the screen edge.
    pub(crate) fn move_to(&mut self, pid: usize, x: f64, y: f64, clamp: bool) -> bool {
        if !self.pos.contains_key(pid) {
            return false;
        }
        let (x, y) = if clamp { self.clamp(x, y) } else { (x, y) };
        self.pos.insert(pid, (x, y));
        if !self.later.iter().any(|l| l.0 == pid) {
            self.emit(P::MOVE, pid, x, y);
        }
        true
    }

    /// Lift a finger (false when `pid` was not down).
    pub(crate) fn up(&mut self, pid: usize) -> bool {
        let Some((x, y)) = self.pos.remove(pid) else {
            self.owner.remove(pid);
            return false;
        };
        self.seq += 1;
        self.released[pid] = self.seq;
        if let Some(at) = self.later.iter().position(|l| l.0 == pid) {
            // lifted before the phone ever saw it land: nothing to send
            self.later.remove(at);
            self.owner.remove(pid);
            return false;
        }
        self.emit(P::UP, pid, x, y); // (the tester is still known here, for the observer)
        self.owner.remove(pid);
        true
    }

    /// Watch every touch from now on (`None` stops).
    pub fn set_observer(&mut self, observer: Option<TouchObserver>) {
        self.observer = observer;
    }

    fn clamp(&self, x: f64, y: f64) -> (f64, f64) {
        (x.max(0.0).min(self.w - 1.0), y.max(0.0).min(self.h - 1.0))
    }

    fn emit(&mut self, action: u8, pid: usize, x: f64, y: f64) {
        let (nx, ny) = (x / (self.w - 1.0), y / (self.h - 1.0));
        (self.send)(action, pid as u8, nx, ny);
        if let Some(observe) = self.observer.as_mut() {
            let owner = self.owner.get(pid).map_or("", String::as_str);
            observe(action, pid as u8, nx, ny, owner);
        }
    }
}
