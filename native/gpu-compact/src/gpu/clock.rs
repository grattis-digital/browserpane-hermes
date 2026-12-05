// SPDX-License-Identifier: AGPL-3.0-only
//! Monotonic wall and calling-thread CPU clocks for the measured spans.
use std::ffi::{c_int, c_long};

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
compile_error!("Timespec below is declared for 64-bit Linux only");

/// `struct timespec` on 64-bit Linux, where `time_t` and `long` are both the
/// 64-bit `long`. Size 16 and offsets 0/8 were compared with `<time.h>` in the
/// build image.
#[repr(C)]
struct Timespec {
    tv_sec: c_long,
    tv_nsec: c_long,
}

/// Linux `clockid_t` values from `<time.h>`.
#[derive(Clone, Copy)]
pub(crate) enum Clock {
    Monotonic = 1,
    ThreadCpu = 3,
}

unsafe extern "C" {
    fn clock_gettime(clock: c_int, value: *mut Timespec) -> c_int;
}

/// Nanoseconds on `clock`, or zero if the clock cannot be read.
pub(crate) fn now_ns(clock: Clock) -> u64 {
    let mut value = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `value` is an exclusively borrowed timespec with this target's
    // libc layout; the call writes only that structure and retains nothing.
    if unsafe { clock_gettime(clock as c_int, &mut value) } != 0 {
        return 0;
    }
    // Both clocks are non-negative; unsigned wrapping keeps the arithmetic
    // total instead of panicking on an impossible value.
    (value.tv_sec as u64)
        .wrapping_mul(1_000_000_000)
        .wrapping_add(value.tv_nsec as u64)
}

/// Elapsed nanoseconds since `start` on the same clock.
pub(crate) fn elapsed_ns(clock: Clock, start: u64) -> u64 {
    now_ns(clock).wrapping_sub(start)
}

#[cfg(test)]
mod tests {
    use super::{Clock, elapsed_ns, now_ns};

    #[test]
    fn clocks_are_readable_and_do_not_run_backwards() {
        assert!(now_ns(Clock::Monotonic) > 0);
        for clock in [Clock::Monotonic, Clock::ThreadCpu] {
            let start = now_ns(clock);
            assert!(elapsed_ns(clock, start) < 60_000_000_000);
        }
    }
}
