//! The Health section's logic, with no windows and no Win32: statistic windows, parsers for what the phone
//! prints, and the rules that decide what is worth a warning. (The Win32 calls are in `syspower`, the
//! background reader in `sysmon`, the sidebar and toasts in `app/health.rs`.)
//!
//! Why it exists: v20 felt "super laggy" and the log showed the phone link's round trip spiking to 1.1 s
//! with most touches late, while the laptop sat in its "Silent" power plan (CPU at about 45% of its speed).
//! That looked like an app bug. These lines make such causes visible.

use std::collections::VecDeque;

/// Round trips above this are "stalls" (ms).
pub const STALL_MS: f64 = 50.0;
/// The link statistics cover this many seconds.
pub const WINDOW_SECS: f64 = 10.0;
/// Warn when more than this share of touches was late (percent).
pub const LATE_WARN_PCT: f64 = 20.0;
/// ... but only with at least this many touches in the window (one late touch of two is not a trend).
pub const LATE_MIN_TOUCHES: i64 = 20;
/// Warn when the CPU never gets above this share of its speed (percent).
pub const CPU_WARN_PCT: f64 = 60.0;
/// The CPU speed that counts is the best of this many seconds: an idle CPU rests, a capped one never gets there.
pub const CPU_PEAK_SECS: f64 = 30.0;
/// Phone thermal status at or above this warns (2 = moderate).
pub const THERMAL_WARN: u8 = 2;
/// Phone battery temperature at or above this warns (degrees C).
pub const PHONE_TEMP_WARN: f64 = 42.0;

// ---- statistic windows ---------------------------------------------------------------------------

/// Round trips of the last [`WINDOW_SECS`] seconds: median, worst, and how many stalled in all.
#[derive(Debug, Clone, Default)]
pub struct RttWindow {
    samples: VecDeque<(f64, f64)>,
    last: Option<f64>,
    stalls: u32,
    last_stall: Option<f64>,
}

impl RttWindow {
    /// Look at the link's current round trip. The link refreshes it about once a second (one ping, one pong),
    /// so a value that is exactly the last one is the same pong, not a new sample.
    pub fn observe(&mut self, now: f64, ms: Option<f64>) {
        let Some(ms) = ms else { return };
        if self.last == Some(ms) {
            self.expire(now);
            return;
        }
        self.last = Some(ms);
        self.samples.push_back((now, ms));
        if ms > STALL_MS {
            self.stalls += 1;
            self.last_stall = Some(now);
        }
        self.expire(now);
    }

    fn expire(&mut self, now: f64) {
        while self.samples.front().is_some_and(|(t, _)| now - *t > WINDOW_SECS) {
            self.samples.pop_front();
        }
    }

    /// The link went away: the old numbers mean nothing for the next connection.
    pub fn clear(&mut self) {
        self.samples.clear();
        self.last = None;
    }

    pub fn count(&self) -> usize {
        self.samples.len()
    }

    pub fn median(&self) -> Option<f64> {
        let mut v: Vec<f64> = self.samples.iter().map(|(_, ms)| *ms).collect();
        if v.is_empty() {
            return None;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        let n = v.len();
        Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
    }

    pub fn worst(&self) -> Option<f64> {
        self.samples.iter().map(|(_, ms)| *ms).max_by(|a, b| a.total_cmp(b))
    }

    /// Round trips over [`STALL_MS`] since the connection came up.
    pub fn stalls(&self) -> u32 {
        self.stalls
    }

    /// Seconds since the last stall (None: none yet).
    pub fn since_stall(&self, now: f64) -> Option<f64> {
        self.last_stall.map(|t| now - t)
    }
}

/// The phone's cumulative "late touches / all touches" counters, turned into the share of the last
/// [`WINDOW_SECS`] seconds.
#[derive(Debug, Clone, Default)]
pub struct LateWindow {
    samples: VecDeque<(f64, i64, i64)>,
}

impl LateWindow {
    /// Look at the counters (late touches, all touches). A counter that went down means the phone's counting
    /// started over (a new connection): the window starts over too.
    pub fn observe(&mut self, now: f64, late: i64, total: i64) {
        if self.samples.back().is_some_and(|&(_, l, t)| late < l || total < t) {
            self.samples.clear();
        }
        let n = self.samples.len();
        if n >= 2 {
            let (a, b) = (self.samples[n - 2], self.samples[n - 1]);
            if (a.1, a.2) == (late, total) && (b.1, b.2) == (late, total) {
                // nothing happened for a while: keep the first sample of the quiet run (the baseline) and
                // only move the newest one
                self.samples[n - 1].0 = now;
                self.prune(now);
                return;
            }
        }
        self.samples.push_back((now, late, total));
        self.prune(now);
    }

    /// Keep the newest sample at or before the window's start as the baseline, drop older ones.
    fn prune(&mut self, now: f64) {
        while self.samples.len() >= 2 && self.samples[1].0 <= now - WINDOW_SECS {
            self.samples.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// (late touches, all touches) in the window; None before two readings.
    pub fn delta(&self) -> Option<(i64, i64)> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        Some((last.1 - first.1, last.2 - first.2))
    }

    /// Late touches as a percentage of the window's touches; None when there were none.
    pub fn late_pct(&self) -> Option<f64> {
        let (late, total) = self.delta()?;
        if total <= 0 { None } else { Some(100.0 * late as f64 / total as f64) }
    }
}

/// The best CPU speed (percent of its top speed) of the last [`CPU_PEAK_SECS`] seconds.
#[derive(Debug, Clone, Default)]
pub struct PeakWindow {
    samples: VecDeque<(f64, f64)>,
}

impl PeakWindow {
    pub fn observe(&mut self, now: f64, pct: f64) {
        self.samples.push_back((now, pct));
        while self.samples.front().is_some_and(|(t, _)| now - *t > CPU_PEAK_SECS) {
            self.samples.pop_front();
        }
    }

    pub fn peak(&self) -> Option<f64> {
        self.samples.iter().map(|(_, p)| *p).max_by(|a, b| a.total_cmp(b))
    }

    /// How many seconds the window covers (a peak over 3 s says little about a cap).
    pub fn span(&self) -> f64 {
        match (self.samples.front(), self.samples.back()) {
            (Some(a), Some(b)) => b.0 - a.0,
            _ => 0.0,
        }
    }
}

// ---- parsers for what the phone prints -----------------------------------------------------------------

/// Names of Android's thermal status levels (`PowerManager.THERMAL_STATUS_*`), 0 to 6.
pub fn thermal_name(status: u8) -> &'static str {
    match status {
        0 => "none",
        1 => "light",
        2 => "moderate",
        3 => "severe",
        4 => "critical",
        5 => "emergency",
        6 => "shutdown",
        _ => "?",
    }
}

/// `Thermal Status: 0` from `dumpsys thermalservice`.
pub fn parse_thermal_status(dump: &str) -> Option<u8> {
    for line in dump.lines() {
        if let Some(rest) = line.trim().strip_prefix("Thermal Status:") {
            let digits: String = rest.trim().chars().take_while(char::is_ascii_digit).collect();
            return digits.parse::<u8>().ok().filter(|s| *s <= 6);
        }
    }
    None
}

/// The value of a `name: 123` line of `dumpsys battery`.
fn battery_field(dump: &str, name: &str) -> Option<i64> {
    for line in dump.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(name).and_then(|r| r.strip_prefix(':')) {
            let rest = rest.trim();
            let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '-')).unwrap_or(rest.len());
            return rest[..end].parse().ok();
        }
    }
    None
}

/// `temperature: 345` (tenths of a degree) from `dumpsys battery`, in degrees C.
pub fn parse_battery_temp(dump: &str) -> Option<f64> {
    battery_field(dump, "temperature").map(|t| t as f64 / 10.0)
}

/// `level: 85` from `dumpsys battery`.
pub fn parse_battery_level(dump: &str) -> Option<u8> {
    battery_field(dump, "level").and_then(|l| u8::try_from(l).ok()).filter(|l| *l <= 100)
}

// ---- what the readers deliver ------------------------------------------------------------------

/// The phone, as `dumpsys` last said.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PhoneHealth {
    pub thermal: Option<u8>,
    pub temp_c: Option<f64>,
    pub battery_pct: Option<u8>,
}

/// The laptop: power plan, CPU speed, charger.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Laptop {
    pub plan: Option<String>,
    /// the CPU's speed right now, percent of its top speed (can pass 100 while it boosts)
    pub cpu_now_pct: Option<f64>,
    /// the best of the last [`CPU_PEAK_SECS`] seconds
    pub cpu_peak_pct: Option<f64>,
    /// how many seconds the peak covers
    pub cpu_peak_span: f64,
    pub cpu_max_mhz: Option<f64>,
    /// how busy the CPU is, percent
    pub cpu_load_pct: Option<f64>,
    pub has_battery: bool,
    pub on_battery: bool,
    pub battery_pct: Option<u8>,
    pub battery_saver: bool,
}

/// The mirror, as the Health section shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MirrorInfo {
    /// the mirror setting is on and scrcpy runs
    pub on: bool,
    pub fps: Option<i32>,
    /// scrcpy's decoder: "d3d11va" (GPU) or "software" (CPU); empty when not known
    pub decoder: String,
    /// "720p", "1080p" or "native"
    pub quality: String,
}

/// Everything the rules need.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// play mode with the phone connected
    pub playing: bool,
    /// a phone (not the demo device) is connected: only then does the phone line mean anything
    pub real_phone: bool,
    pub laptop: Laptop,
    pub rtt_median: Option<f64>,
    pub rtt_worst: Option<f64>,
    pub rtt_stalls: u32,
    pub late_pct: Option<f64>,
    pub late_touches: i64,
    /// v29: the phone holds touches 0 ms (`phone_buffer_ms` 0, auto buffer off): every touch plays the moment it arrives,
    /// and the phone counts as "late" every touch whose USB trip was slower than the fastest one so far, which is about
    /// half of them by design (tester's v28 log: 40-83 %). Not a fault then: no warning, the line says why.
    pub no_buffer: bool,
    pub mirror: MirrorInfo,
    pub phone: Option<PhoneHealth>,
}

// ---- rules ---------------------------------------------------------------------------------------------

/// A plan whose name says it saves power or keeps quiet: "Silent", "Quiet", "Power saver", "Eco".
/// ("eco" must start a word: "Recommended" is not an eco plan.)
pub fn slow_plan(name: &str) -> bool {
    let lower = name.to_lowercase();
    if ["silent", "quiet", "saver"].iter().any(|w| lower.contains(w)) {
        return true;
    }
    lower.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with("eco"))
}

/// How good a plan name is as the one to game with: 3 "Ultimate Performance", 2 "High performance", 1 any
/// other name with "performance" in it, 0 not a performance plan.
pub fn performance_rank(name: &str) -> u8 {
    let lower = name.to_lowercase();
    if !lower.contains("performance") {
        0
    } else if lower.contains("ultimate") {
        3
    } else if lower.contains("high") {
        2
    } else {
        1
    }
}

/// The index of the best performance plan among `names` (the first of the best rank); None when there is none.
pub fn best_performance_plan(names: &[&str]) -> Option<usize> {
    let mut best: Option<(u8, usize)> = None;
    for (i, name) in names.iter().enumerate() {
        let rank = performance_rank(name);
        if rank > 0 && best.is_none_or(|(r, _)| rank > r) {
            best = Some((rank, i));
        }
    }
    best.map(|(_, i)| i)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Level {
    Good,
    Warn,
    /// not known, or nothing to say
    Muted,
}

/// One row of the section: label, value, colour.
#[derive(Clone, PartialEq, Debug)]
pub struct Line {
    pub label: &'static str,
    pub value: String,
    pub level: Level,
}

/// What a warning is about (one toast per kind and session).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    PowerPlan,
    CpuSlow,
    OnBattery,
    LinkStall,
    LateTouches,
    MirrorQuality,
    PhoneThermal,
    PhoneHot,
    PythonRunning,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Warning {
    pub kind: Kind,
    /// the toast
    pub text: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Report {
    pub lines: Vec<Line>,
    /// small hints under the lines (why something is orange)
    pub notes: Vec<String>,
    pub warnings: Vec<Warning>,
    /// the laptop lines warn: the "Use Performance power plan" button belongs here
    pub laptop_warn: bool,
}

fn pct(v: f64) -> String {
    format!("{v:.0}%")
}

/// Is the CPU held back? Needs the peak to cover a while: right after the start only the speed now is known, and
/// an idle CPU rests, so a low speed then proves nothing. Returns the best speed it reached.
fn cpu_slow(l: &Laptop, playing: bool) -> Option<f64> {
    if !playing || l.cpu_peak_span < 10.0 {
        return None;
    }
    l.cpu_peak_pct.filter(|p| *p < CPU_WARN_PCT)
}

/// Lines, notes and warnings for the given readings.
pub fn evaluate(i: &Inputs) -> Report {
    let mut r = Report::default();
    let l = &i.laptop;

    // ---- laptop
    let slow_name = l.plan.as_deref().is_some_and(slow_plan);
    let cpu_for_text = l.cpu_peak_pct.or(l.cpu_now_pct);
    let slow_cpu = cpu_slow(l, i.playing);
    r.lines.push(Line {
        label: "Power plan",
        value: l.plan.clone().unwrap_or_else(|| "--".to_string()),
        level: match (&l.plan, slow_name) {
            (None, _) => Level::Muted,
            (_, true) => Level::Warn,
            _ => Level::Good,
        },
    });
    if let Some(now) = l.cpu_now_pct {
        let mhz = l.cpu_max_mhz.map(|m| format!(" of {m:.0} MHz")).unwrap_or_default();
        let peak = match l.cpu_peak_pct {
            Some(p) if l.cpu_peak_span >= 2.0 => format!(" \u{b7} best {}", pct(p)),
            _ => String::new(),
        };
        let load = l.cpu_load_pct.map(|v| format!(" \u{b7} busy {}", pct(v))).unwrap_or_default();
        r.lines.push(Line {
            label: "CPU speed",
            value: format!("{}{mhz}{peak}{load}", pct(now)),
            level: if slow_cpu.is_some() { Level::Warn } else { Level::Good },
        });
    }
    if l.has_battery || l.on_battery {
        let mut v = if l.on_battery { "on battery".to_string() } else { "plugged in".to_string() };
        if let Some(p) = l.battery_pct {
            v.push_str(&format!(" {p}%"));
        }
        if l.battery_saver {
            v.push_str(" \u{b7} battery saver");
        }
        r.lines.push(Line { label: "Power", value: v, level: if l.on_battery || l.battery_saver { Level::Warn } else { Level::Good } });
    }
    if slow_name {
        let plan = l.plan.clone().unwrap_or_default();
        let cpu = cpu_for_text.map(|p| format!(": CPU at {}", pct(p))).unwrap_or_default();
        r.warnings.push(Warning {
            kind: Kind::PowerPlan,
            text: format!("Laptop is in {plan} power mode{cpu}. Use Performance for gaming (Health section)."),
        });
    } else if let Some(p) = slow_cpu {
        r.warnings.push(Warning {
            kind: Kind::CpuSlow,
            text: format!("Laptop CPU runs at only {} of its speed. Use Performance power mode (Health section).", pct(p)),
        });
    }
    if l.on_battery {
        r.warnings.push(Warning {
            kind: Kind::OnBattery,
            text: "Laptop is on battery: it may slow down. Plug in the charger (Health section).".to_string(),
        });
    }
    r.laptop_warn = slow_name || slow_cpu.is_some() || l.on_battery || l.battery_saver;

    // ---- link
    let rtt_bad = i.rtt_worst.is_some_and(|w| w > STALL_MS);
    let late_bad = !i.no_buffer && i.late_pct.is_some_and(|p| p > LATE_WARN_PCT) && i.late_touches >= LATE_MIN_TOUCHES;
    let rtt_value = match (i.rtt_median, i.rtt_worst) {
        (Some(m), Some(w)) => format!("median {m:.1} / worst {w:.1} ms"),
        _ => "...".to_string(),
    };
    r.lines.push(Line {
        label: "Round trip",
        value: rtt_value,
        level: if i.rtt_median.is_none() { Level::Muted } else if rtt_bad { Level::Warn } else { Level::Good },
    });
    let late_value = match i.late_pct {
        Some(p) if i.late_touches > 0 && i.no_buffer => format!("{p:.0}% of {} (10 s; buffer 0 ms: played on arrival)", i.late_touches),
        Some(p) if i.late_touches > 0 => format!("{p:.0}% of {} (10 s)", i.late_touches),
        _ => "no touches (10 s)".to_string(),
    };
    r.lines.push(Line {
        label: "Late touches",
        value: late_value,
        level: if i.late_pct.is_none() || i.no_buffer { Level::Muted } else if late_bad { Level::Warn } else { Level::Good },
    });
    r.lines.push(Line {
        label: "Stalls (>50 ms)",
        value: if i.rtt_stalls == 0 { "none".to_string() } else { format!("{}", i.rtt_stalls) },
        level: if rtt_bad { Level::Warn } else if i.rtt_stalls == 0 { Level::Good } else { Level::Muted },
    });
    if rtt_bad {
        r.warnings.push(Warning {
            kind: Kind::LinkStall,
            text: format!(
                "Phone link stalls: round trip up to {:.0} ms. Check the USB cable and port (Health section).",
                i.rtt_worst.unwrap_or(0.0)
            ),
        });
    }
    if late_bad {
        r.warnings.push(Warning {
            kind: Kind::LateTouches,
            text: format!(
                "{} of touches reached the phone late in the last 10 s (Health section).",
                pct(i.late_pct.unwrap_or(0.0))
            ),
        });
    }

    // ---- mirror
    let mirror_hint = i.mirror.on && i.mirror.quality != "720p" && late_bad;
    if i.mirror.on {
        let fps = i.mirror.fps.filter(|f| *f != 0).map_or_else(|| "-- fps".to_string(), |f| format!("{f} fps"));
        let decoder = match i.mirror.decoder.as_str() {
            "" => "decoder ?".to_string(),
            "software" => "CPU".to_string(),
            d => format!("GPU {d}"),
        };
        r.lines.push(Line {
            label: "Mirror",
            value: format!("{fps} \u{b7} {decoder} \u{b7} {}", i.mirror.quality),
            level: if mirror_hint { Level::Warn } else if i.mirror.decoder == "software" { Level::Muted } else { Level::Good },
        });
    } else {
        r.lines.push(Line { label: "Mirror", value: "off".to_string(), level: Level::Muted });
    }
    if mirror_hint {
        r.notes.push("Lower mirror quality to 720p: touches share the USB link.".to_string());
        r.warnings.push(Warning {
            kind: Kind::MirrorQuality,
            text: "Lower mirror quality to 720p: touches share the USB link.".to_string(),
        });
    }

    // ---- phone
    if i.real_phone {
        match &i.phone {
            None => r.lines.push(Line { label: "Phone", value: "reading...".to_string(), level: Level::Muted }),
            Some(p) => {
                let hot_status = p.thermal.is_some_and(|t| t >= THERMAL_WARN);
                let hot_temp = p.temp_c.is_some_and(|t| t >= PHONE_TEMP_WARN);
                let thermal = p.thermal.map_or("thermal ?".to_string(), |t| format!("thermal {}", thermal_name(t)));
                let temp = p.temp_c.map(|t| format!(" \u{b7} {t:.1} \u{b0}C")).unwrap_or_default();
                r.lines.push(Line {
                    label: "Phone",
                    value: format!("{thermal}{temp}"),
                    level: if hot_status || hot_temp {
                        Level::Warn
                    } else if p.thermal.is_none() && p.temp_c.is_none() {
                        Level::Muted
                    } else {
                        Level::Good
                    },
                });
                if let Some(t) = p.thermal.filter(|t| *t >= THERMAL_WARN) {
                    r.warnings.push(Warning {
                        kind: Kind::PhoneThermal,
                        text: format!("Phone is hot (thermal {}): it may slow the game. Let it cool (Health section).", thermal_name(t)),
                    });
                }
                if let Some(t) = p.temp_c.filter(|t| *t >= PHONE_TEMP_WARN) {
                    r.warnings.push(Warning {
                        kind: Kind::PhoneHot,
                        text: format!("Phone battery is {t:.1} \u{b0}C: it may slow the game. Let it cool (Health section)."),
                    });
                }
            }
        }
    }
    r
}

/// One line for the log: everything the Health section shows, for diagnosing a bad session afterwards.
pub fn log_line(i: &Inputs) -> String {
    let l = &i.laptop;
    let cpu = match (l.cpu_now_pct, l.cpu_peak_pct) {
        (Some(n), Some(p)) => format!("{n:.0}% now / {p:.0}% best of {:.0} s", l.cpu_peak_span.min(CPU_PEAK_SECS)),
        (Some(n), None) => format!("{n:.0}% now"),
        _ => "?".to_string(),
    };
    let load = l.cpu_load_pct.map_or(String::new(), |v| format!(", busy {v:.0}%"));
    let power = if l.on_battery {
        format!("battery {}", l.battery_pct.map_or("?".to_string(), |p| format!("{p}%")))
    } else if l.has_battery {
        format!("AC {}", l.battery_pct.map_or("?".to_string(), |p| format!("{p}%")))
    } else {
        "AC".to_string()
    };
    let rtt = match (i.rtt_median, i.rtt_worst) {
        (Some(m), Some(w)) => format!("median {m:.1} / worst {w:.1} ms, {} stalls", i.rtt_stalls),
        _ => "no round trip yet".to_string(),
    };
    let late = match i.late_pct {
        Some(p) if i.no_buffer => format!("{p:.1}% of {} (buffer 0 ms: by design)", i.late_touches),
        Some(p) => format!("{p:.1}% of {}", i.late_touches),
        None => "no touches".to_string(),
    };
    let mirror = if i.mirror.on {
        format!(
            "{} fps {} {}",
            i.mirror.fps.unwrap_or(0),
            if i.mirror.decoder.is_empty() { "?" } else { i.mirror.decoder.as_str() },
            i.mirror.quality
        )
    } else {
        "off".to_string()
    };
    let phone = match (&i.phone, i.real_phone) {
        (_, false) => "n/a".to_string(),
        (None, true) => "not read yet".to_string(),
        (Some(p), true) => format!(
            "thermal {} {}{}",
            p.thermal.map_or("?", thermal_name),
            p.temp_c.map_or("? C".to_string(), |t| format!("{t:.1} C")),
            p.battery_pct.map_or(String::new(), |b| format!(", battery {b}%"))
        ),
    };
    format!(
        "health: plan {}, cpu {cpu}{load}, {power}; link round trip {rtt}; late touches {late} (10 s); mirror {mirror}; phone {phone}",
        l.plan.as_deref().unwrap_or("?")
    )
}

/// A cheap fingerprint of what the section shows (so the window redraws when it changes).
pub fn report_signature(r: &Report) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for l in &r.lines {
        l.label.hash(&mut h);
        l.value.hash(&mut h);
        l.level.hash(&mut h);
    }
    r.notes.hash(&mut h);
    r.laptop_warn.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- windows

    #[test]
    fn rtt_median_and_worst_cover_ten_seconds() {
        let mut w = RttWindow::default();
        assert_eq!(w.median(), None);
        for (t, ms) in [(0.0, 5.0), (1.0, 3.0), (2.0, 4.0), (3.0, 90.0), (4.0, 2.0)] {
            w.observe(t, Some(ms));
        }
        assert_eq!(w.median(), Some(4.0));
        assert_eq!(w.worst(), Some(90.0));
        assert_eq!(w.count(), 5);
        // at 12 s the first two samples (0 s and 1 s) are older than 10 s
        w.observe(12.0, Some(6.0));
        assert_eq!(w.count(), 4);
        assert_eq!(w.worst(), Some(90.0));
        // at 14 s the 90 ms one (3 s) has left the window: it is not "worst" any more
        w.observe(14.0, Some(7.0));
        assert_eq!(w.worst(), Some(7.0));
        assert_eq!(w.median(), Some(6.0)); // the window holds 2 (4 s), 6 and 7
    }

    #[test]
    fn rtt_even_count_median_is_the_middle_pair_mean() {
        let mut w = RttWindow::default();
        for (t, ms) in [(0.0, 1.0), (1.0, 2.0), (2.0, 3.0), (3.0, 10.0)] {
            w.observe(t, Some(ms));
        }
        assert_eq!(w.median(), Some(2.5));
    }

    #[test]
    fn the_same_round_trip_twice_is_one_pong() {
        let mut w = RttWindow::default();
        w.observe(0.0, Some(4.25));
        w.observe(0.3, Some(4.25));
        w.observe(0.6, Some(4.25));
        assert_eq!(w.count(), 1);
        w.observe(1.0, Some(4.5));
        assert_eq!(w.count(), 2);
        w.observe(1.1, None); // before the first pong, or after a disconnect
        assert_eq!(w.count(), 2);
    }

    #[test]
    fn stalls_are_counted_once_each_and_survive_the_window() {
        let mut w = RttWindow::default();
        w.observe(0.0, Some(3.0));
        w.observe(1.0, Some(50.0)); // 50 is not over 50
        assert_eq!(w.stalls(), 0);
        w.observe(2.0, Some(51.0));
        w.observe(2.1, Some(51.0)); // same pong
        w.observe(3.0, Some(1100.0));
        assert_eq!(w.stalls(), 2);
        assert_eq!(w.since_stall(5.0), Some(2.0));
        w.observe(30.0, Some(3.0));
        assert_eq!(w.stalls(), 2, "the count is for the whole connection");
        assert_eq!(w.worst(), Some(3.0));
    }

    #[test]
    fn a_new_connection_starts_the_round_trip_window_over() {
        let mut w = RttWindow::default();
        w.observe(0.0, Some(9.0));
        w.clear();
        assert_eq!(w.count(), 0);
        w.observe(1.0, Some(9.0)); // the same number again is a new pong now
        assert_eq!(w.count(), 1);
    }

    #[test]
    fn late_share_is_the_delta_over_ten_seconds() {
        let mut w = LateWindow::default();
        assert_eq!(w.late_pct(), None);
        w.observe(0.0, 0, 0);
        assert_eq!(w.late_pct(), None, "no touches yet");
        w.observe(1.0, 10, 100);
        assert_eq!(w.delta(), Some((10, 100)));
        assert_eq!(w.late_pct(), Some(10.0));
        w.observe(5.0, 30, 200);
        assert_eq!(w.late_pct(), Some(15.0));
        // 12 s: the window is 2..12, the baseline is the newest sample at or before 2 s (the 1 s one)
        w.observe(12.0, 30, 400);
        assert_eq!(w.delta(), Some((20, 300)));
        // 30 s: nothing for a long time -> the baseline moves up, only newer touches count
        w.observe(30.0, 30, 400);
        w.observe(31.0, 30, 500);
        assert_eq!(w.delta(), Some((0, 100)));
    }

    #[test]
    fn late_counters_that_go_down_start_the_window_over() {
        let mut w = LateWindow::default();
        w.observe(0.0, 5, 50);
        w.observe(1.0, 10, 100);
        w.observe(2.0, 0, 3); // the phone server restarted
        assert_eq!(w.delta(), Some((0, 0)));
        w.observe(3.0, 1, 13);
        assert_eq!(w.delta(), Some((1, 10)));
        assert_eq!(w.late_pct(), Some(10.0));
    }

    #[test]
    fn a_quiet_minute_keeps_a_baseline() {
        let mut w = LateWindow::default();
        w.observe(0.0, 0, 0);
        w.observe(1.0, 4, 40);
        for t in 2..60 {
            w.observe(f64::from(t), 4, 40);
        }
        // nothing new for a minute: the window shows no new touches (not the old 10%)
        assert_eq!(w.delta().map(|d| d.1), Some(0));
        assert_eq!(w.late_pct(), None);
        w.observe(60.0, 9, 60);
        assert_eq!(w.delta(), Some((5, 20)));
    }

    #[test]
    fn cpu_peak_is_the_best_of_thirty_seconds() {
        let mut w = PeakWindow::default();
        assert_eq!(w.peak(), None);
        w.observe(0.0, 40.0);
        w.observe(10.0, 100.0);
        w.observe(20.0, 30.0);
        assert_eq!(w.peak(), Some(100.0));
        assert_eq!(w.span(), 20.0);
        w.observe(41.0, 35.0); // the 100 at 10 s is now 31 s old
        assert_eq!(w.peak(), Some(35.0));
        assert_eq!(w.span(), 21.0);
    }

    // ---- parsers

    const THERMAL_DUMP: &str = "IsStatusOverride: false\nThermalEventListeners:\n\tcallbacks: 1\nThermalStatusListeners:\n\tcallbacks: 2\nThermal Status: 2\nCached temperatures:\n\tTemperature{mValue=34.5, mType=3, mName=battery, mStatus=0}\nHAL Ready: true\n";

    #[test]
    fn thermal_status_is_read_from_the_dump() {
        assert_eq!(parse_thermal_status(THERMAL_DUMP), Some(2));
        assert_eq!(parse_thermal_status("Thermal Status: 0\n"), Some(0));
        assert_eq!(parse_thermal_status("  Thermal Status: 6 \r\n"), Some(6));
        assert_eq!(parse_thermal_status("Thermal Status: 9"), None, "not a status");
        assert_eq!(parse_thermal_status("Thermal Status: x"), None);
        assert_eq!(parse_thermal_status("IsStatusOverride: false"), None);
        assert_eq!(parse_thermal_status(""), None);
    }

    #[test]
    fn thermal_names_run_from_none_to_shutdown() {
        let names: Vec<&str> = (0..=6).map(thermal_name).collect();
        assert_eq!(names, ["none", "light", "moderate", "severe", "critical", "emergency", "shutdown"]);
        assert_eq!(thermal_name(7), "?");
    }

    const BATTERY_DUMP: &str = "Current Battery Service state:\n  AC powered: false\n  USB powered: true\n  Wireless powered: false\n  Max charging current: 500000\n  status: 2\n  health: 2\n  present: true\n  level: 85\n  scale: 100\n  voltage: 4123\n  temperature: 345\n  technology: Li-poly\n";

    #[test]
    fn battery_temperature_is_tenths_of_a_degree() {
        assert_eq!(parse_battery_temp(BATTERY_DUMP), Some(34.5));
        assert_eq!(parse_battery_temp("  temperature: 421\n"), Some(42.1));
        assert_eq!(parse_battery_temp("temperature: -50"), Some(-5.0));
        assert_eq!(parse_battery_temp("  temperature: warm"), None);
        assert_eq!(parse_battery_temp("  voltage: 4123"), None);
        assert_eq!(parse_battery_level(BATTERY_DUMP), Some(85));
        assert_eq!(parse_battery_level("level: 250"), None);
    }

    // ---- rules

    #[test]
    fn slow_plans_are_found_by_name() {
        for name in ["Silent", "silent mode", "QUIET", "Power saver", "Battery Saver", "Eco", "ECO mode", "Economy", "My eco plan"] {
            assert!(slow_plan(name), "{name}");
        }
        for name in ["Balanced", "Performance", "High performance", "Ultimate Performance", "My Custom Plan 1", "Recommended", "Second"] {
            assert!(!slow_plan(name), "{name}");
        }
    }

    #[test]
    fn performance_plans_rank_ultimate_then_high_then_performance() {
        assert_eq!(performance_rank("Ultimate Performance"), 3);
        assert_eq!(performance_rank("High performance"), 2);
        assert_eq!(performance_rank("Performance"), 1);
        assert_eq!(performance_rank("Balanced"), 0);
        let names = ["Balanced", "Performance", "Silent", "High performance"];
        assert_eq!(best_performance_plan(&names), Some(3));
        let names = ["Balanced", "High performance", "Ultimate Performance", "Performance"];
        assert_eq!(best_performance_plan(&names), Some(2));
        assert_eq!(best_performance_plan(&["Balanced", "Silent"]), None);
        assert_eq!(best_performance_plan(&[]), None);
        assert_eq!(best_performance_plan(&["Performance", "performance two"]), Some(0), "the first of the best rank");
    }

    fn calm() -> Inputs {
        Inputs {
            playing: true,
            real_phone: true,
            laptop: Laptop {
                plan: Some("Balanced".into()),
                cpu_now_pct: Some(100.0),
                cpu_peak_pct: Some(120.0),
                cpu_peak_span: 30.0,
                cpu_max_mhz: Some(2496.0),
                cpu_load_pct: Some(20.0),
                has_battery: true,
                on_battery: false,
                battery_pct: Some(100),
                battery_saver: false,
            },
            rtt_median: Some(4.0),
            rtt_worst: Some(8.0),
            rtt_stalls: 0,
            late_pct: Some(2.0),
            late_touches: 300,
            no_buffer: false,
            mirror: MirrorInfo { on: true, fps: Some(60), decoder: "d3d11va".into(), quality: "720p".into() },
            phone: Some(PhoneHealth { thermal: Some(0), temp_c: Some(34.5), battery_pct: Some(80) }),
        }
    }

    fn kinds(r: &Report) -> Vec<Kind> {
        r.warnings.iter().map(|w| w.kind).collect()
    }

    fn line<'a>(r: &'a Report, label: &str) -> &'a Line {
        r.lines.iter().find(|l| l.label == label).unwrap_or_else(|| panic!("no line {label}: {:?}", r.lines))
    }

    #[test]
    fn a_calm_session_has_no_warnings_and_every_line_is_good() {
        let r = evaluate(&calm());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(!r.laptop_warn);
        assert!(r.notes.is_empty());
        for l in &r.lines {
            assert_eq!(l.level, Level::Good, "{l:?}");
        }
        assert_eq!(line(&r, "Power plan").value, "Balanced");
        assert_eq!(line(&r, "CPU speed").value, "100% of 2496 MHz \u{b7} best 120% \u{b7} busy 20%");
        assert_eq!(line(&r, "Power").value, "plugged in 100%");
        assert_eq!(line(&r, "Round trip").value, "median 4.0 / worst 8.0 ms");
        assert_eq!(line(&r, "Late touches").value, "2% of 300 (10 s)");
        assert_eq!(line(&r, "Stalls (>50 ms)").value, "none");
        assert_eq!(line(&r, "Mirror").value, "60 fps \u{b7} GPU d3d11va \u{b7} 720p");
        assert_eq!(line(&r, "Phone").value, "thermal none \u{b7} 34.5 \u{b0}C");
    }

    #[test]
    fn the_silent_plan_warns_with_the_cpu_speed_in_the_text() {
        let mut i = calm();
        i.laptop.plan = Some("Silent".into());
        i.laptop.cpu_now_pct = Some(45.0);
        i.laptop.cpu_peak_pct = Some(47.0);
        let r = evaluate(&i);
        assert_eq!(line(&r, "Power plan").level, Level::Warn);
        assert_eq!(line(&r, "CPU speed").level, Level::Warn);
        assert!(r.laptop_warn);
        // one toast for plan and CPU together
        assert_eq!(kinds(&r), vec![Kind::PowerPlan]);
        assert_eq!(
            r.warnings[0].text,
            "Laptop is in Silent power mode: CPU at 47%. Use Performance for gaming (Health section)."
        );
    }

    #[test]
    fn a_slow_cpu_under_a_normal_plan_warns_only_after_the_peak_covers_a_while() {
        let mut i = calm();
        i.laptop.cpu_now_pct = Some(45.0);
        i.laptop.cpu_peak_pct = Some(48.0);
        i.laptop.cpu_peak_span = 30.0;
        let r = evaluate(&i);
        assert_eq!(kinds(&r), vec![Kind::CpuSlow]);
        assert!(r.laptop_warn);
        assert_eq!(line(&r, "CPU speed").level, Level::Warn);
        // only 4 s of readings: not enough to call it a cap (an idle CPU rests)
        i.laptop.cpu_peak_span = 4.0;
        let r = evaluate(&i);
        assert!(r.warnings.is_empty());
        assert_eq!(line(&r, "CPU speed").level, Level::Good);
        // an idle CPU that bursts to full speed now and then is fine: the peak is what counts
        i.laptop.cpu_now_pct = Some(30.0);
        i.laptop.cpu_peak_pct = Some(100.0);
        i.laptop.cpu_peak_span = 30.0;
        assert!(evaluate(&i).warnings.is_empty());
        // not playing: no CPU warning
        i.laptop.cpu_peak_pct = Some(40.0);
        i.playing = false;
        assert!(evaluate(&i).warnings.is_empty());
    }

    #[test]
    fn running_on_battery_warns() {
        let mut i = calm();
        i.laptop.on_battery = true;
        i.laptop.battery_pct = Some(63);
        let r = evaluate(&i);
        assert_eq!(kinds(&r), vec![Kind::OnBattery]);
        assert_eq!(line(&r, "Power").value, "on battery 63%");
        assert_eq!(line(&r, "Power").level, Level::Warn);
        assert!(r.laptop_warn);
        i.laptop.battery_saver = true;
        assert_eq!(line(&evaluate(&i), "Power").value, "on battery 63% \u{b7} battery saver");
    }

    #[test]
    fn a_desktop_has_no_power_line() {
        let mut i = calm();
        i.laptop.has_battery = false;
        i.laptop.on_battery = false;
        assert!(evaluate(&i).lines.iter().all(|l| l.label != "Power"));
    }

    #[test]
    fn the_link_warns_on_a_stall_or_many_late_touches() {
        let mut i = calm();
        i.rtt_worst = Some(1100.0);
        i.rtt_stalls = 3;
        let r = evaluate(&i);
        assert_eq!(kinds(&r), vec![Kind::LinkStall]);
        assert_eq!(line(&r, "Round trip").level, Level::Warn);
        assert_eq!(line(&r, "Stalls (>50 ms)").level, Level::Warn);
        assert_eq!(line(&r, "Stalls (>50 ms)").value, "3");
        assert!(r.warnings[0].text.contains("up to 1100 ms"), "{}", r.warnings[0].text);
        assert!(!r.laptop_warn, "the link has nothing to do with the power plan");
        // exactly 50 ms is still fine
        i.rtt_worst = Some(50.0);
        assert!(evaluate(&i).warnings.is_empty());
        // late touches: over 20%
        let mut i = calm();
        i.late_pct = Some(35.0);
        i.late_touches = 200;
        let r = evaluate(&i);
        assert_eq!(kinds(&r), vec![Kind::LateTouches]);
        assert_eq!(line(&r, "Late touches").value, "35% of 200 (10 s)");
        assert_eq!(line(&r, "Late touches").level, Level::Warn);
        i.late_pct = Some(20.0); // not over
        assert!(evaluate(&i).warnings.is_empty());
    }

    #[test]
    fn late_touches_at_a_0_ms_buffer_are_not_a_warning() {
        // v29: the tester's v28 log, buffer 0 ms: 40-83 % "late" every 10 s, which is what 0 ms means (played on arrival)
        let mut i = calm();
        i.late_pct = Some(55.0);
        i.late_touches = 2000;
        i.no_buffer = true;
        let r = evaluate(&i);
        assert!(r.warnings.is_empty(), "{:?}", kinds(&r));
        assert_eq!(line(&r, "Late touches").level, Level::Muted);
        assert!(line(&r, "Late touches").value.contains("played on arrival"));
        assert!(log_line(&i).contains("by design"));
    }

    #[test]
    fn a_few_late_touches_are_not_a_trend() {
        let mut i = calm();
        i.late_pct = Some(50.0);
        i.late_touches = 4;
        let r = evaluate(&i);
        assert!(r.warnings.is_empty());
        assert_eq!(line(&r, "Late touches").level, Level::Good);
    }

    #[test]
    fn no_touches_and_no_round_trip_yet_are_muted_not_warnings() {
        let mut i = calm();
        i.rtt_median = None;
        i.rtt_worst = None;
        i.late_pct = None;
        i.late_touches = 0;
        let r = evaluate(&i);
        assert!(r.warnings.is_empty());
        assert_eq!(line(&r, "Round trip").value, "...");
        assert_eq!(line(&r, "Round trip").level, Level::Muted);
        assert_eq!(line(&r, "Late touches").value, "no touches (10 s)");
        assert_eq!(line(&r, "Late touches").level, Level::Muted);
    }

    #[test]
    fn mirror_quality_warns_only_with_late_touches() {
        let mut i = calm();
        i.mirror.quality = "native".into();
        // native but touches are fine: no warning
        let r = evaluate(&i);
        assert!(r.warnings.is_empty() && r.notes.is_empty());
        assert_eq!(line(&r, "Mirror").level, Level::Good);
        // late touches with 720p: the cause is not the mirror
        let mut j = calm();
        j.late_pct = Some(40.0);
        let r = evaluate(&j);
        assert_eq!(kinds(&r), vec![Kind::LateTouches]);
        assert!(r.notes.is_empty());
        // native AND late: say so
        i.late_pct = Some(40.0);
        let r = evaluate(&i);
        assert_eq!(kinds(&r), vec![Kind::LateTouches, Kind::MirrorQuality]);
        assert_eq!(r.notes, vec!["Lower mirror quality to 720p: touches share the USB link."]);
        assert_eq!(line(&r, "Mirror").level, Level::Warn);
        assert_eq!(r.warnings[1].text, "Lower mirror quality to 720p: touches share the USB link.");
        // 1080p counts too; mirror off does not
        i.mirror.quality = "1080p".into();
        assert!(kinds(&evaluate(&i)).contains(&Kind::MirrorQuality));
        i.mirror.on = false;
        let r = evaluate(&i);
        assert!(!kinds(&r).contains(&Kind::MirrorQuality));
        assert_eq!(line(&r, "Mirror").value, "off");
    }

    #[test]
    fn mirror_line_names_the_decoder() {
        let mut i = calm();
        i.mirror.decoder = "software".into();
        assert_eq!(line(&evaluate(&i), "Mirror").value, "60 fps \u{b7} CPU \u{b7} 720p");
        i.mirror.decoder = String::new();
        i.mirror.fps = None;
        assert_eq!(line(&evaluate(&i), "Mirror").value, "-- fps \u{b7} decoder ? \u{b7} 720p");
    }

    #[test]
    fn a_hot_phone_warns_by_status_or_temperature() {
        let mut i = calm();
        i.phone = Some(PhoneHealth { thermal: Some(2), temp_c: Some(38.0), battery_pct: Some(50) });
        let r = evaluate(&i);
        assert_eq!(kinds(&r), vec![Kind::PhoneThermal]);
        assert_eq!(line(&r, "Phone").value, "thermal moderate \u{b7} 38.0 \u{b0}C");
        assert_eq!(line(&r, "Phone").level, Level::Warn);
        i.phone = Some(PhoneHealth { thermal: Some(1), temp_c: Some(42.0), battery_pct: None });
        assert_eq!(kinds(&evaluate(&i)), vec![Kind::PhoneHot]);
        i.phone = Some(PhoneHealth { thermal: Some(1), temp_c: Some(41.9), battery_pct: None });
        assert!(evaluate(&i).warnings.is_empty());
        i.phone = Some(PhoneHealth { thermal: Some(4), temp_c: Some(46.0), battery_pct: None });
        assert_eq!(kinds(&evaluate(&i)), vec![Kind::PhoneThermal, Kind::PhoneHot]);
    }

    #[test]
    fn the_phone_line_is_only_for_a_real_phone() {
        let mut i = calm();
        i.real_phone = false;
        assert!(evaluate(&i).lines.iter().all(|l| l.label != "Phone"));
        i.real_phone = true;
        i.phone = None;
        assert_eq!(line(&evaluate(&i), "Phone").value, "reading...");
        i.phone = Some(PhoneHealth::default());
        let r = evaluate(&i);
        assert_eq!(line(&r, "Phone").value, "thermal ?");
        assert_eq!(line(&r, "Phone").level, Level::Muted);
    }

    #[test]
    fn the_log_line_has_everything() {
        let line = log_line(&calm());
        assert_eq!(
            line,
            "health: plan Balanced, cpu 100% now / 120% best of 30 s, busy 20%, AC 100%; link round trip median 4.0 / worst 8.0 ms, 0 stalls; late touches 2.0% of 300 (10 s); mirror 60 fps d3d11va 720p; phone thermal none 34.5 C, battery 80%"
        );
        let mut i = calm();
        i.real_phone = false;
        i.mirror.on = false;
        i.rtt_median = None;
        i.rtt_worst = None;
        i.late_pct = None;
        i.laptop.on_battery = true;
        i.laptop.battery_pct = Some(40);
        let line = log_line(&i);
        assert!(line.contains("battery 40%"), "{line}");
        assert!(line.contains("no round trip yet"), "{line}");
        assert!(line.contains("late touches no touches"), "{line}");
        assert!(line.contains("mirror off; phone n/a"), "{line}");
    }

    #[test]
    fn the_signature_follows_what_is_shown() {
        let a = evaluate(&calm());
        let mut i = calm();
        assert_eq!(report_signature(&a), report_signature(&evaluate(&i)));
        i.rtt_median = Some(4.1);
        assert_ne!(report_signature(&a), report_signature(&evaluate(&i)));
        let mut i = calm();
        i.late_pct = Some(30.0);
        i.late_touches = 100;
        assert_ne!(report_signature(&a), report_signature(&evaluate(&i)));
    }
}
