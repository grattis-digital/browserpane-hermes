// SPDX-License-Identifier: AGPL-3.0-only
//! Monotonic and CPU clocks in fractional milliseconds, as the C probes read them.

/// Reads `clock` in milliseconds, or `None` if the kernel rejects it.
pub fn clock_ms(clock: libc::clockid_t) -> Option<f64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a writable timespec; the kernel validates the clock id.
    if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
        return None;
    }
    Some(time.tv_sec as f64 * 1000.0 + time.tv_nsec as f64 / 1_000_000.0)
}

/// Absolute `CLOCK_MONOTONIC` milliseconds (not relative to process start).
///
/// # Panics
///
/// Panics if the monotonic clock is unavailable.
pub fn now_ms() -> f64 {
    clock_ms(libc::CLOCK_MONOTONIC).expect("CLOCK_MONOTONIC")
}

/// Sleeps for `milliseconds` without being shortened by signals' side effects.
pub fn pause_ms(milliseconds: u64) {
    std::thread::sleep(std::time::Duration::from_millis(milliseconds));
}
