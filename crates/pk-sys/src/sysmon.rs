//! The Health section's background reader: one thread that looks at the laptop (power plan, CPU speed, battery),
//! checks for the Python PhoneKey, and asks the phone for its thermal status and battery temperature
//! (`adb shell dumpsys`, every 20 s). It never blocks the window: the window only copies the last result.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use pk_base::adb::Adb;
use pk_base::clock;

use crate::health::{self, Laptop, PeakWindow, PhoneHealth};
use crate::instance;
use crate::syspower::{self, CpuMeter, Guid, LoadMeter};

/// Seconds between two looks at the laptop.
pub const POWER_EVERY: f64 = 2.0;
/// Seconds between two looks for the Python PhoneKey.
pub const PYTHON_EVERY: f64 = 10.0;
/// Seconds between two `dumpsys` rounds.
pub const PHONE_EVERY: f64 = 20.0;
/// Longest one `dumpsys` call may take (seconds).
pub const DUMPSYS_TIMEOUT: f64 = 8.0;

/// A phone to ask: the link's adb and the serial it uses.
#[derive(Clone, Debug)]
pub struct PhoneTarget {
    pub adb: Adb,
    pub serial: String,
}

impl PhoneTarget {
    fn same(&self, other: &PhoneTarget) -> bool {
        self.serial == other.serial && self.adb.path == other.adb.path
    }
}

/// What the reader found, as of its last round.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SysData {
    pub laptop: Laptop,
    /// the plan that is active now
    pub active_plan: Option<Guid>,
    /// the best "performance" plan that exists (None: this PC has none)
    pub performance_plan: Option<(Guid, String)>,
    /// a `PhoneKey.exe` that is not this exe runs (the Python version)
    pub python_running: bool,
    /// None until the first read of the connected phone, and while no real phone is connected
    pub phone: Option<PhoneHealth>,
    /// counts the rounds (a test or the window can tell whether something new came)
    pub rounds: u64,
}

struct Shared {
    data: Mutex<SysData>,
    target: Mutex<Option<PhoneTarget>>,
    stop: AtomicBool,
    /// read the laptop again now (after the window switched the power plan)
    refresh: AtomicBool,
    own_exe: PathBuf,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The reader thread's handle.
pub struct SysMon {
    shared: Arc<Shared>,
    thread: Option<Thread>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl SysMon {
    pub fn start(own_exe: PathBuf) -> SysMon {
        let shared = Arc::new(Shared {
            data: Mutex::new(SysData::default()),
            target: Mutex::new(None),
            stop: AtomicBool::new(false),
            refresh: AtomicBool::new(false),
            own_exe,
        });
        let worker = shared.clone();
        let spawned = std::thread::Builder::new().name("health".into()).spawn(move || run(&worker));
        match spawned {
            Ok(h) => SysMon { shared, thread: Some(h.thread().clone()), handle: Mutex::new(Some(h)) },
            Err(e) => {
                log::warn!(target: "phonekey.health", "cannot start the health reader: {e}");
                SysMon { shared, thread: None, handle: Mutex::new(None) }
            }
        }
    }

    /// A copy of the last result.
    pub fn data(&self) -> SysData {
        lock(&self.shared.data).clone()
    }

    /// Which phone to ask (None: no real phone connected, the phone line stays empty).
    pub fn set_phone(&self, target: Option<PhoneTarget>) {
        let mut cur = lock(&self.shared.target);
        let same = match (&*cur, &target) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same(b),
            _ => false,
        };
        if !same {
            *cur = target;
            drop(cur);
            self.wake();
        }
    }

    /// Look at the laptop again at once.
    pub fn refresh(&self) {
        self.shared.refresh.store(true, Ordering::Release);
        self.wake();
    }

    fn wake(&self) {
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }

    /// Stop the thread. It may be in the middle of an adb call; it ends after that (the process does not wait).
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.wake();
        drop(lock(&self.handle).take()); // detach
    }
}

impl Drop for SysMon {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.wake();
    }
}

/// One look at the phone: `dumpsys thermalservice` (status) and `dumpsys battery` (temperature).
pub fn read_phone(t: &PhoneTarget) -> PhoneHealth {
    let run = |what: &str| t.adb.run(&["shell", "dumpsys", what], Some(&t.serial), DUMPSYS_TIMEOUT).ok();
    let thermal = run("thermalservice").and_then(|d| health::parse_thermal_status(&d));
    let battery = run("battery");
    PhoneHealth {
        thermal,
        temp_c: battery.as_deref().and_then(health::parse_battery_temp),
        battery_pct: battery.as_deref().and_then(health::parse_battery_level),
    }
}

fn read_laptop(cpu: &mut Option<CpuMeter>, load: &mut LoadMeter, peak: &mut PeakWindow, plan: Option<String>, now: f64) -> Laptop {
    let speed = syspower::cpu_speed();
    // the real speed from the performance counter; the base-speed call is the fallback
    let now_pct = cpu
        .as_mut()
        .and_then(CpuMeter::sample)
        .or_else(|| speed.filter(|s| s.max_mhz > 0.0).map(|s| 100.0 * s.current_mhz / s.max_mhz));
    if let Some(p) = now_pct {
        peak.observe(now, p);
    }
    let battery = syspower::battery().unwrap_or_default();
    Laptop {
        plan,
        cpu_now_pct: now_pct,
        cpu_peak_pct: peak.peak(),
        cpu_peak_span: peak.span(),
        cpu_max_mhz: speed.map(|s| s.max_mhz),
        cpu_load_pct: load.sample(),
        has_battery: battery.has_battery,
        on_battery: battery.on_battery,
        battery_pct: battery.percent,
        battery_saver: battery.saver,
    }
}

fn run(sh: &Shared) {
    let mut cpu = CpuMeter::new();
    let mut load = LoadMeter::default();
    let mut peak = PeakWindow::default();
    let (mut next_power, mut next_python, mut next_phone) = (0.0, 0.0, 0.0);
    let mut phone_for: Option<PhoneTarget> = None;
    let mut rounds = 0u64;
    while !sh.stop.load(Ordering::Acquire) {
        let now = clock::now();
        let mut changed = false;
        if now >= next_power || sh.refresh.swap(false, Ordering::AcqRel) {
            next_power = now + POWER_EVERY;
            let active_plan = syspower::active_plan();
            let active = active_plan.as_ref().map(|p| p.guid);
            let laptop = read_laptop(&mut cpu, &mut load, &mut peak, active_plan.map(|p| p.name), now);
            let plans = syspower::list_plans();
            let names: Vec<&str> = plans.iter().map(|p| p.name.as_str()).collect();
            let best = health::best_performance_plan(&names).map(|i| (plans[i].guid, plans[i].name.clone()));
            let mut d = lock(&sh.data);
            d.laptop = laptop;
            d.active_plan = active;
            d.performance_plan = best;
            changed = true;
            drop(d);
        }
        if now >= next_python {
            next_python = now + PYTHON_EVERY;
            let found = !instance::other_phonekey_processes(&sh.own_exe).is_empty();
            lock(&sh.data).python_running = found;
            changed = true;
        }
        let target = lock(&sh.target).clone();
        match target {
            None => {
                if phone_for.take().is_some() || lock(&sh.data).phone.is_some() {
                    lock(&sh.data).phone = None;
                    changed = true;
                }
            }
            Some(t) => {
                let new_phone = phone_for.as_ref().is_none_or(|p| !p.same(&t));
                if new_phone || now >= next_phone {
                    next_phone = clock::now() + PHONE_EVERY;
                    if new_phone {
                        lock(&sh.data).phone = None; // the old phone's numbers are not this one's
                    }
                    let read = read_phone(&t);
                    // (the phone may have been unplugged while adb ran: then it is not "this" one any more)
                    if !sh.stop.load(Ordering::Acquire) {
                        lock(&sh.data).phone = Some(read);
                        phone_for = Some(t);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            rounds += 1;
            lock(&sh.data).rounds = rounds;
        }
        std::thread::park_timeout(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reader_fills_in_the_laptop_and_stops() {
        let mon = SysMon::start(std::env::current_exe().unwrap());
        let mut data = mon.data();
        for _ in 0..100 {
            if data.rounds > 0 && data.laptop.plan.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            data = mon.data();
        }
        assert!(data.rounds > 0, "a round happened");
        assert!(data.laptop.plan.is_some(), "the active plan: {data:?}");
        assert!(data.phone.is_none(), "no phone was set");
        assert!(!data.python_running || !instance::other_phonekey_processes(&std::env::current_exe().unwrap()).is_empty());
        // asking again after a plan switch
        mon.refresh();
        mon.stop();
    }

    #[test]
    fn a_phone_that_adb_cannot_reach_reads_as_unknown_not_as_a_crash() {
        let t = PhoneTarget { adb: Adb::new("C:\\no\\such\\adb.exe"), serial: "nope".into() };
        let p = read_phone(&t);
        assert_eq!(p, PhoneHealth::default());
    }
}
