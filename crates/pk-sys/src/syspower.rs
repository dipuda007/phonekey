//! What Windows says about the laptop's power: the active power plan, the CPU speed, the battery.
//! Small safe wrappers around powrprof.dll and kernel32 (declared here: the workspace's windows-sys features
//! do not include them). Nothing here touches the phone or PhoneKey's own state.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

/// Windows' GUID, field for field (a power plan is named by one).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Guid {
    pub d1: u32,
    pub d2: u16,
    pub d3: u16,
    pub d4: [u8; 8],
}

impl Guid {
    /// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`, the way `powercfg /list` writes it.
    pub fn text(&self) -> String {
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.d1, self.d2, self.d3, self.d4[0], self.d4[1], self.d4[2], self.d4[3], self.d4[4], self.d4[5], self.d4[6], self.d4[7]
        )
    }
}

/// One Windows power plan.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PowerPlan {
    pub guid: Guid,
    pub name: String,
}

/// `PROCESSOR_POWER_INFORMATION` (one per logical processor).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorPowerInformation {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

/// `SYSTEM_POWER_STATUS`
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[link(name = "powrprof")]
unsafe extern "system" {
    fn PowerGetActiveScheme(root: *mut c_void, scheme: *mut *mut Guid) -> u32;
    fn PowerSetActiveScheme(root: *mut c_void, scheme: *const Guid) -> u32;
    fn PowerReadFriendlyName(
        root: *mut c_void,
        scheme: *const Guid,
        subgroup: *const Guid,
        setting: *const Guid,
        buffer: *mut u8,
        size: *mut u32,
    ) -> u32;
    fn PowerEnumerate(
        root: *mut c_void,
        scheme: *const Guid,
        subgroup: *const Guid,
        access: u32,
        index: u32,
        buffer: *mut u8,
        size: *mut u32,
    ) -> u32;
    fn CallNtPowerInformation(level: i32, input: *mut c_void, input_len: u32, output: *mut c_void, output_len: u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
}

/// `FILETIME`
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    low: u32,
    high: u32,
}

impl FileTime {
    fn ticks(self) -> u64 {
        (u64::from(self.high) << 32) | u64::from(self.low)
    }
}

/// `PDH_FMT_COUNTERVALUE` for a double.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PdhValue {
    status: u32,
    value: f64,
}

#[link(name = "pdh")]
unsafe extern "system" {
    fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut isize) -> i32;
    fn PdhAddEnglishCounterW(query: isize, path: *const u16, user: usize, counter: *mut isize) -> i32;
    fn PdhCollectQueryData(query: isize) -> i32;
    fn PdhGetFormattedCounterValue(counter: isize, format: u32, kind: *mut u32, value: *mut PdhValue) -> i32;
    fn PdhCloseQuery(query: isize) -> i32;
}

const PDH_FMT_DOUBLE: u32 = 0x200;

const ERROR_SUCCESS: u32 = 0;
const ERROR_NO_MORE_ITEMS: u32 = 259;
/// `POWER_DATA_ACCESSOR::ACCESS_SCHEME`
const ACCESS_SCHEME: u32 = 16;
/// `POWER_INFORMATION_LEVEL::ProcessorInformation`
const PROCESSOR_INFORMATION: i32 = 11;

/// UTF-16 bytes (little endian) up to the first NUL, as text.
pub fn utf16_bytes_to_string(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// The friendly name of a plan ("Balanced", "Silent" ...).
fn plan_name(guid: &Guid) -> Option<String> {
    // SAFETY: the first call only asks for the size; the second gets a buffer of exactly that size.
    unsafe {
        let mut size: u32 = 0;
        if PowerReadFriendlyName(null_mut(), guid, null(), null(), null_mut(), &mut size) != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if PowerReadFriendlyName(null_mut(), guid, null(), null(), buf.as_mut_ptr(), &mut size) != ERROR_SUCCESS {
            return None;
        }
        let name = utf16_bytes_to_string(&buf[..(size as usize).min(buf.len())]);
        if name.is_empty() { None } else { Some(name) }
    }
}

/// The plan that is active now.
pub fn active_plan() -> Option<PowerPlan> {
    // SAFETY: PowerGetActiveScheme hands back a LocalAlloc'd GUID, which is copied and freed.
    unsafe {
        let mut p: *mut Guid = null_mut();
        if PowerGetActiveScheme(null_mut(), &mut p) != ERROR_SUCCESS || p.is_null() {
            return None;
        }
        let guid = *p;
        LocalFree(p.cast());
        Some(PowerPlan { guid, name: plan_name(&guid).unwrap_or_else(|| guid.text()) })
    }
}

/// Every plan Windows has (the ones `powercfg /list` shows).
pub fn list_plans() -> Vec<PowerPlan> {
    let mut plans = Vec::new();
    // SAFETY: the buffer is a GUID and its size is passed in; PowerEnumerate says when the list ends.
    unsafe {
        for index in 0..64u32 {
            let mut guid = Guid::default();
            let mut size = std::mem::size_of::<Guid>() as u32;
            let r = PowerEnumerate(null_mut(), null(), null(), ACCESS_SCHEME, index, (&mut guid as *mut Guid).cast(), &mut size);
            if r == ERROR_NO_MORE_ITEMS {
                break;
            }
            if r != ERROR_SUCCESS {
                continue;
            }
            plans.push(PowerPlan { guid, name: plan_name(&guid).unwrap_or_else(|| guid.text()) });
        }
    }
    plans
}

/// Make `guid` the active plan. Err: the Win32 error code.
pub fn set_active_plan(guid: &Guid) -> Result<(), u32> {
    // SAFETY: plain call with a valid GUID.
    let r = unsafe { PowerSetActiveScheme(null_mut(), guid) };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(r) }
}

/// CPU speed averaged over the logical processors, in MHz.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CpuSpeed {
    pub cores: u32,
    /// what the processors run at now
    pub current_mhz: f64,
    /// what they can run at
    pub max_mhz: f64,
    /// what the power plan lets them run at (its maximum processor state)
    pub limit_mhz: f64,
}

/// `CallNtPowerInformation(ProcessorInformation)`, averaged over the cores.
pub fn cpu_speed() -> Option<CpuSpeed> {
    // SAFETY: the output buffer has room for one entry per logical processor.
    unsafe {
        let n = std::thread::available_parallelism().map_or(1, |n| n.get()).min(256);
        let mut info = vec![ProcessorPowerInformation::default(); n];
        let bytes = (info.len() * std::mem::size_of::<ProcessorPowerInformation>()) as u32;
        let status = CallNtPowerInformation(PROCESSOR_INFORMATION, null_mut(), 0, info.as_mut_ptr().cast(), bytes);
        if status != 0 {
            return None;
        }
        let used: Vec<&ProcessorPowerInformation> = info.iter().filter(|i| i.max_mhz > 0).collect();
        if used.is_empty() {
            return None;
        }
        let avg = |f: fn(&ProcessorPowerInformation) -> u32| used.iter().map(|i| f64::from(f(i))).sum::<f64>() / used.len() as f64;
        Some(CpuSpeed {
            cores: used.len() as u32,
            current_mhz: avg(|i| i.current_mhz),
            max_mhz: avg(|i| i.max_mhz),
            limit_mhz: avg(|i| i.mhz_limit),
        })
    }
}

/// The CPU's real speed, from the performance counter Task Manager's "Speed" uses (`% Processor
/// Performance`: the frequency now as a share of the base frequency, above 100 while it boosts).
/// `CallNtPowerInformation` only reports the base speed on many laptops, so a power plan that holds the CPU
/// back (an "Silent" mode in the firmware) does not show there. The counter needs two readings: [`CpuMeter::sample`]
/// gives the average since the previous call.
pub struct CpuMeter {
    query: isize,
    counter: isize,
}

impl CpuMeter {
    pub fn new() -> Option<CpuMeter> {
        let path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Performance\0".encode_utf16().collect();
        // SAFETY: the handles are written by PDH; the path is NUL-terminated and outlives the call.
        unsafe {
            let mut query = 0isize;
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            let mut counter = 0isize;
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            PdhCollectQueryData(query); // the first reading is only a starting point
            Some(CpuMeter { query, counter })
        }
    }

    /// Average speed (percent of the base frequency) since the last call; None when PDH has nothing yet.
    pub fn sample(&mut self) -> Option<f64> {
        // SAFETY: the handles are ours; the value struct is filled by PDH.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let mut kind = 0u32;
            let mut v = PdhValue::default();
            if PdhGetFormattedCounterValue(self.counter, PDH_FMT_DOUBLE, &mut kind, &mut v) != 0 || v.status != 0 {
                return None;
            }
            if v.value.is_finite() && v.value >= 0.0 { Some(v.value) } else { None }
        }
    }
}

impl Drop for CpuMeter {
    fn drop(&mut self) {
        // SAFETY: the query was opened in `new` and is closed once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// How busy the CPU was between two calls (percent, `GetSystemTimes`).
#[derive(Default)]
pub struct LoadMeter {
    last: Option<(u64, u64, u64)>,
}

impl LoadMeter {
    /// Busy percent since the previous call (None on the first).
    pub fn sample(&mut self) -> Option<f64> {
        // SAFETY: GetSystemTimes fills three FILETIMEs.
        let now = unsafe {
            let (mut idle, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default());
            if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
                return None;
            }
            (idle.ticks(), kernel.ticks(), user.ticks())
        };
        let prev = self.last.replace(now)?;
        busy_percent(prev, now)
    }
}

/// (idle, kernel, user) tick counts at two moments -> busy percent (kernel time includes idle time).
pub fn busy_percent(prev: (u64, u64, u64), now: (u64, u64, u64)) -> Option<f64> {
    let idle = now.0.checked_sub(prev.0)?;
    let total = now.1.checked_sub(prev.1)?.checked_add(now.2.checked_sub(prev.2)?)?;
    if total == 0 {
        return None;
    }
    Some((100.0 * (1.0 - idle as f64 / total as f64)).clamp(0.0, 100.0))
}

/// The battery and the charger.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Battery {
    /// false: a desktop PC (or Windows does not know)
    pub has_battery: bool,
    /// running on the battery, no charger
    pub on_battery: bool,
    pub percent: Option<u8>,
    /// Windows' battery saver is on
    pub saver: bool,
}

pub fn battery() -> Option<Battery> {
    // SAFETY: GetSystemPowerStatus fills the struct.
    let st = unsafe {
        let mut st = SystemPowerStatus::default();
        if GetSystemPowerStatus(&mut st) == 0 {
            return None;
        }
        st
    };
    Some(Battery {
        has_battery: st.battery_flag != 128 && st.battery_flag != 255,
        on_battery: st.ac_line_status == 0,
        percent: if st.battery_life_percent <= 100 { Some(st.battery_life_percent) } else { None },
        saver: st.system_status_flag == 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_buffers_stop_at_the_nul() {
        let bytes: Vec<u8> = "Silent\0junk".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(utf16_bytes_to_string(&bytes), "Silent");
        assert_eq!(utf16_bytes_to_string(&[]), "");
        assert_eq!(utf16_bytes_to_string(&[0x41]), ""); // half a unit is ignored
    }

    #[test]
    fn guids_print_like_powercfg() {
        // the "Balanced" plan
        let g = Guid { d1: 0x381b4222, d2: 0xf694, d3: 0x41f0, d4: [0x96, 0x85, 0xff, 0x5b, 0xb2, 0x60, 0xdf, 0x2e] };
        assert_eq!(g.text(), "381b4222-f694-41f0-9685-ff5bb260df2e");
    }

    #[test]
    fn busy_share_comes_from_the_tick_deltas() {
        // 100 ticks passed in kernel + user, 25 of them idle: 75% busy
        assert_eq!(busy_percent((10, 50, 50), (35, 100, 100)), Some(75.0));
        assert_eq!(busy_percent((0, 0, 0), (100, 100, 0)), Some(0.0));
        assert_eq!(busy_percent((0, 0, 0), (0, 10, 10)), Some(100.0));
        assert_eq!(busy_percent((5, 5, 5), (5, 5, 5)), None, "no time passed");
        assert_eq!(busy_percent((9, 9, 9), (1, 1, 1)), None, "counters went back");
    }

    #[test]
    fn this_pc_answers() {
        // The calls work on any Windows PC: a plan with a name, plans listed (the active one among them) and a
        // power status. (Values differ per machine, so only the shape is checked.)
        let active = active_plan().expect("an active plan");
        assert!(!active.name.is_empty());
        let plans = list_plans();
        assert!(plans.iter().any(|p| p.guid == active.guid), "the active plan is in the list: {plans:?}");
        assert!(battery().is_some());
        if let Some(c) = cpu_speed() {
            assert!(c.max_mhz > 0.0 && c.cores >= 1);
        }
        // the speed counter (two readings; it may be missing on a PC with the counters turned off)
        if let Some(mut m) = CpuMeter::new() {
            std::thread::sleep(std::time::Duration::from_millis(300));
            if let Some(v) = m.sample() {
                assert!((0.0..1000.0).contains(&v), "{v}");
            }
        }
        let mut load = LoadMeter::default();
        assert_eq!(load.sample(), None);
        std::thread::sleep(std::time::Duration::from_millis(200));
        if let Some(v) = load.sample() {
            assert!((0.0..=100.0).contains(&v));
        }
    }
}
