//! The one clock of PhoneKey.
//!
//! Times are `f64` seconds from QueryPerformanceCounter divided by its frequency: the same clock as
//! Python's `time.perf_counter()` and as the timestamps of the raw mouse input reports, so they can be
//! compared and subtracted freely.

use std::sync::OnceLock;

use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// QueryPerformanceCounter ticks per second (fixed at boot, so it is read once).
pub fn qpc_freq() -> i64 {
    static FREQ: OnceLock<i64> = OnceLock::new();
    *FREQ.get_or_init(|| {
        let mut f: i64 = 0;
        // SAFETY: `f` is a valid out pointer for the call.
        unsafe { QueryPerformanceFrequency(&mut f) };
        if f > 0 { f } else { 1 }
    })
}

/// The raw QueryPerformanceCounter value.
pub fn qpc() -> i64 {
    let mut c: i64 = 0;
    // SAFETY: `c` is a valid out pointer for the call.
    unsafe { QueryPerformanceCounter(&mut c) };
    c
}

/// Seconds for a QueryPerformanceCounter value (e.g. the `qpc` stamp of a raw input report).
pub fn qpc_to_secs(qpc: i64) -> f64 {
    qpc as f64 / qpc_freq() as f64
}

/// Seconds now, on the `time.perf_counter()` clock.
pub fn now() -> f64 {
    qpc_to_secs(qpc())
}

/// Nanoseconds now (`time.perf_counter_ns()`).
pub fn now_ns() -> i64 {
    (qpc() as i128 * 1_000_000_000 / qpc_freq() as i128) as i64
}

/// Microseconds now (`time.perf_counter_ns() // 1000`), the stamp the touch protocol carries.
pub fn now_us() -> i64 {
    now_ns() / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_is_positive() {
        assert!(qpc_freq() > 0);
    }

    #[test]
    fn now_is_monotonic_and_moves() {
        let a = now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = now();
        assert!(b > a);
        assert!(b - a < 5.0);
    }

    #[test]
    fn qpc_converts_to_the_same_scale_as_now() {
        let t = now();
        let u = qpc_to_secs(qpc());
        assert!((u - t).abs() < 1.0);
        assert!((qpc_to_secs(qpc_freq()) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn integer_clocks_agree_with_now() {
        let s = now();
        let us = now_us();
        assert!((us as f64 / 1e6 - s).abs() < 0.5);
        assert!(now_ns() / 1000 >= us);
    }
}
