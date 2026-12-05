// SPDX-License-Identifier: AGPL-3.0-only
//! Exercise the real wait wrapper without a GPU, wall-clock sleeps or retries.

use std::cell::Cell;

use ash::vk;

use super::{HARDWARE_DEADLINE_NS, SOFTWARE_FIXTURE_DEADLINE_NS, wait_with};

fn check(software: bool, live: bool, timeout: u64, result: vk::Result) {
    let calls = Cell::new(0u32);
    let returned = wait_with(software, live, |requested| {
        assert_eq!(requested, timeout);
        assert!(requested < u64::MAX);
        calls.set(calls.get() + 1);
        result
    });
    assert_eq!(returned, result);
    assert_eq!(calls.get(), 1);
}

#[test]
fn fence_policy() {
    for result in [
        vk::Result::SUCCESS,
        vk::Result::TIMEOUT,
        vk::Result::ERROR_DEVICE_LOST,
    ] {
        check(false, false, HARDWARE_DEADLINE_NS, result);
        check(false, true, HARDWARE_DEADLINE_NS, result);
        check(true, false, SOFTWARE_FIXTURE_DEADLINE_NS, result);
        // Even inconsistent live/software state cannot extend a live deadline.
        check(true, true, HARDWARE_DEADLINE_NS, result);
    }
    println!(
        "Vulkan fence policy: finite software-only allowance, hardware deadline and exact result propagation passed"
    );
}

#[test]
fn deadlines_are_two_and_thirty_seconds() {
    assert_eq!(HARDWARE_DEADLINE_NS, 2_000_000_000);
    assert_eq!(SOFTWARE_FIXTURE_DEADLINE_NS, 30_000_000_000);
}
