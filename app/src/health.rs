//! Health: is anything slowing the game down? (power plan, CPU speed, the USB link, late touches, the mirror,
//! phone heat). The checks and their thresholds are v21/v22's (`pk_sys::health`); this file samples the
//! link, keeps the background reader going and turns the report into JSON for the UI.
//!
//! v28: the phone server reports its own health (S_PHONE: thermal status, battery temperature and level, a CPU
//! temperature) every 5 s. While that is fresh the background reader gets no phone to ask, so it runs no
//! `adb shell dumpsys` over the USB link the touches use (it did every 20 s: two adb processes and two binder dumps
//! on the phone). Older servers do not send S_PHONE: after `PHONE_STATS_GRACE` without one, dumpsys is used again.

use std::collections::HashSet;

use pk_sys::health::{self as hl, Inputs, Kind, LateWindow, Level, MirrorInfo, PhoneHealth, Report, RttWindow};
use pk_sys::sysmon::{PhoneTarget, SysData, SysMon};
use pk_sys::syspower;
use pk_link::DeviceLink;
use serde_json::{Value, json};

pub const TICK: f64 = 0.5;
pub const LOG_EVERY: f64 = 10.0;
/// v28: seconds after connecting that the app waits for the first S_PHONE before it asks the phone with dumpsys
/// (the server sends one at once when asked, then every 5 s).
pub const PHONE_STATS_GRACE: f64 = 12.0;

/// v28: the link numbers of this connection, for the X-ray and the session report (the same windows the Health
/// section shows).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LinkStats {
    /// round trip median and worst of the last 10 s (ms)
    pub rtt_median: Option<f64>,
    pub rtt_worst: Option<f64>,
    /// round trips over 50 ms since this connection came up
    pub stalls: u32,
    /// late touches in the last 10 s (percent of that window's touches)
    pub late_pct: Option<f64>,
}

/// v28: the phone's health from wherever it came (S_PHONE, or else the last dumpsys round).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PhoneNow {
    pub thermal: Option<u8>,
    pub battery_temp_c: Option<f64>,
    pub battery_pct: Option<u8>,
    pub cpu_temp_c: Option<f64>,
    /// true: from the phone server (S_PHONE); false: from `adb shell dumpsys`
    pub from_server: bool,
}

#[derive(Default)]
pub struct Health {
    mon: Option<SysMon>,
    pub sys: SysData,
    rtt: RttWindow,
    late: LateWindow,
    pub report: Report,
    warned: HashSet<Kind>,
    next_tick: f64,
    next_log: f64,
    was_connected: bool,
    /// v28: when this connection came up, the stall count then, the phone server's last health report
    connected_at: f64,
    stalls_base: u32,
    phone_stats: Option<crate::contract::PhoneStats>,
    /// v28: whether the last tick let the reader ask the phone with dumpsys (logged when it changes)
    adb_asked: bool,
}

/// What the app tells the health check about the mirror and the mode.
pub struct Context<'a> {
    pub playing: bool,
    pub mirror_on: bool,
    pub mirror_fps: Option<i32>,
    pub mirror_decoder: String,
    pub mirror_quality: &'a str,
    /// v29: `phone_buffer_ms` is 0 and auto buffer is off (`hl::Inputs::no_buffer`)
    pub no_buffer: bool,
}

impl Health {
    pub fn start(&mut self) {
        if self.mon.is_none() {
            let exe = std::env::current_exe().unwrap_or_default();
            self.mon = Some(SysMon::start(exe));
        }
    }

    pub fn stop(&mut self) {
        if let Some(m) = self.mon.take() {
            m.stop();
        }
    }

    /// Look again (twice a second at most). Returns warnings that are new this session (for toasts).
    pub fn tick(&mut self, now: f64, link: &DeviceLink, ctx: &Context) -> Vec<String> {
        if now < self.next_tick {
            return Vec::new();
        }
        self.next_tick = now + TICK;
        let connected = link.connected();
        if connected && !self.was_connected {
            self.connected_at = now;
            self.stalls_base = self.rtt.stalls();
        }
        self.phone_stats = if connected { crate::contract::phone_stats(link) } else { None };
        // v28: no dumpsys while the server reports its own health, nor while its first report may still come
        let waiting = self.phone_stats.is_none() && now - self.connected_at < PHONE_STATS_GRACE;
        let ask_adb = connected && !link.demo() && self.phone_stats.is_none() && !waiting;
        if ask_adb != self.adb_asked {
            log::info!(target: "pk32.health", "phone health: {}", if ask_adb {
                "no report from the phone server: asking with adb shell dumpsys every 20 s"
            } else if connected {
                "from the phone server (no adb shell dumpsys)"
            } else {
                "phone gone"
            });
        }
        self.adb_asked = ask_adb;
        if let Some(mon) = &self.mon {
            let target = if ask_adb {
                match (link.adb(), link.serial()) {
                    (Some(adb), Some(serial)) if !serial.is_empty() => Some(PhoneTarget { adb, serial }),
                    _ => None,
                }
            } else {
                None
            };
            mon.set_phone(target);
            self.sys = mon.data();
        }
        if connected {
            self.rtt.observe(now, link.latency_ms());
            self.late.observe(now, i64::from(link.late_events()), i64::from(link.touch_events()));
            if !self.was_connected {
                self.next_log = now + 3.0;
            }
        } else if self.was_connected {
            self.rtt.clear();
            self.late.clear();
        }
        self.was_connected = connected;
        let inputs = self.inputs(connected, link.demo(), ctx);
        let report = hl::evaluate(&inputs);
        let mut texts = Vec::new();
        for w in &report.warnings {
            if self.warned.insert(w.kind) {
                texts.push(w.text.clone());
            }
        }
        if self.sys.python_running && self.warned.insert(Kind::PythonRunning) {
            texts.push("Another PhoneKey (an older version) is running too: close it, or both will fight over the phone.".into());
        }
        self.report = report;
        if connected && now >= self.next_log {
            self.next_log = now + LOG_EVERY;
            log::info!(target: "pk32.health", "{}", hl::log_line(&inputs));
        }
        texts
    }

    fn inputs(&self, connected: bool, demo: bool, ctx: &Context) -> Inputs {
        Inputs {
            playing: ctx.playing && connected,
            real_phone: connected && !demo,
            laptop: self.sys.laptop.clone(),
            rtt_median: self.rtt.median(),
            rtt_worst: self.rtt.worst(),
            rtt_stalls: self.rtt.stalls(),
            late_pct: self.late.late_pct(),
            late_touches: self.late.delta().map_or(0, |d| d.1),
            no_buffer: ctx.no_buffer,
            mirror: MirrorInfo {
                on: ctx.mirror_on,
                fps: ctx.mirror_fps,
                decoder: ctx.mirror_decoder.clone(),
                quality: ctx.mirror_quality.to_string(),
            },
            phone: self.phone().map(|p| PhoneHealth { thermal: p.thermal, temp_c: p.battery_temp_c, battery_pct: p.battery_pct }),
        }
    }

    /// v28: the phone's health: the server's report while it is fresh, else the last dumpsys round (None: neither).
    pub fn phone(&self) -> Option<PhoneNow> {
        if let Some(p) = self.phone_stats {
            return Some(PhoneNow {
                thermal: p.thermal,
                battery_temp_c: p.battery_temp_c,
                battery_pct: p.battery_pct,
                cpu_temp_c: p.cpu_temp_c,
                from_server: true,
            });
        }
        self.sys.phone.map(|p| PhoneNow {
            thermal: p.thermal,
            battery_temp_c: p.temp_c,
            battery_pct: p.battery_pct,
            cpu_temp_c: None,
            from_server: false,
        })
    }

    /// v28: the link numbers of this connection (the windows the Health section uses).
    pub fn link_stats(&self) -> LinkStats {
        LinkStats {
            rtt_median: self.rtt.median(),
            rtt_worst: self.rtt.worst(),
            stalls: self.rtt.stalls().saturating_sub(self.stalls_base),
            late_pct: self.late.late_pct(),
        }
    }

    /// The best Performance plan, when it exists and is not the active one.
    pub fn performance_target(&self) -> Option<(syspower::Guid, String)> {
        let (guid, name) = self.sys.performance_plan.clone()?;
        if self.sys.active_plan == Some(guid) { None } else { Some((guid, name)) }
    }

    /// Switch to the Performance power plan. Ok(name) or Err(message).
    pub fn use_performance_plan(&mut self) -> Result<String, String> {
        let Some((guid, name)) = self.performance_target() else {
            return Err("No other Performance power plan on this PC".into());
        };
        match syspower::set_active_plan(&guid) {
            Ok(()) => {
                log::info!(target: "pk32.health", "power plan switched to {name} ({})", guid.text());
                self.sys.active_plan = Some(guid);
                self.sys.laptop.plan = Some(name.clone());
                self.next_tick = 0.0;
                if let Some(m) = &self.mon {
                    m.refresh();
                }
                Ok(name)
            }
            Err(code) => Err(format!("Could not switch the power plan (Windows error {code})")),
        }
    }

    pub fn to_json(&self) -> Value {
        let lines: Vec<Value> = self
            .report
            .lines
            .iter()
            .map(|l| {
                json!({
                    "label": l.label,
                    "value": l.value,
                    "level": match l.level { Level::Good => "good", Level::Warn => "warn", Level::Muted => "muted" },
                })
            })
            .collect();
        let warnings: Vec<Value> = self.report.warnings.iter().map(|w| json!(w.text)).collect();
        json!({
            "lines": lines,
            "notes": self.report.notes,
            "warnings": warnings,
            "laptopWarn": self.report.laptop_warn,
            "performancePlan": self.performance_target().map(|(_, n)| n),
            "pythonRunning": self.sys.python_running,
        })
    }
}
