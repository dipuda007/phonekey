//! Rust-version-only process tuning: no power throttling, above-normal priority, and the input thread in
//! the MMCSS "Games" class. None of it changes a tuning value; it only keeps Windows from slowing PhoneKey down.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentThread, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
    SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(task_name: *const u16, task_index: *mut u32) -> HANDLE;
}

/// What `tune_process` managed (for the log).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tuned {
    pub power_throttling_off: bool,
    pub above_normal: bool,
}

/// Turn off Windows power throttling for this process (execution speed and timer resolution are then left
/// alone even when PhoneKey is in the background or the laptop is on battery) and run it at above-normal
/// priority. Failures are only reported, never fatal.
pub fn tune_process() -> Tuned {
    // SAFETY: plain Win32 calls on the current process with a correctly sized, initialized struct.
    unsafe {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: 0,
        };
        let power = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        ) != 0;
        if !power {
            log::warn!(target: "phonekey.app", "power throttling could not be turned off (error {})", GetLastError());
        }
        let prio = SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) != 0;
        if !prio {
            log::warn!(target: "phonekey.app", "process priority could not be raised (error {})", GetLastError());
        }
        Tuned { power_throttling_off: power, above_normal: prio }
    }
}

/// Called by the native input thread when it starts: top thread priority, and the MMCSS "Games" class
/// (Windows then schedules it ahead of ordinary threads). Failure is ignored (and logged).
pub fn prepare_input_thread() {
    // SAFETY: Win32 calls on the current thread; the task name is a NUL-terminated UTF-16 string.
    unsafe {
        let prio = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) != 0;
        let name: Vec<u16> = "Games\0".encode_utf16().collect();
        let mut index = 0u32;
        let h = AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut index);
        let mmcss = !h.is_null();
        log::info!(target: "phonekey.app", "native input thread: time-critical priority {}, MMCSS Games {}",
                   if prio { "ok" } else { "failed" }, if mmcss { "ok" } else { "failed" });
    }
}
