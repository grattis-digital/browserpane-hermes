// SPDX-License-Identifier: AGPL-3.0-only
//! The single fence-wait policy used by every submission.

use ash::vk;

use super::Pipeline;

/// Hardware and live deadline in nanoseconds.
pub const HARDWARE_DEADLINE_NS: u64 = 2_000_000_000;
/// Software-fixture allowance in nanoseconds.
pub const SOFTWARE_FIXTURE_DEADLINE_NS: u64 = 30_000_000_000;

/// Waits through `wait` with the deadline for this mode and reports a failure.
///
/// Explicit llvmpipe fixtures can include cold LLVM compilation on CI CPUs.
/// Device selection verifies that mode; live and hardware paths stay at 2s.
/// This is a maximum wait, not a delay, retry or relaxed correctness check.
pub fn wait_with(software: bool, live: bool, wait: impl FnOnce(u64) -> vk::Result) -> vk::Result {
    let fixture = software && !live;
    let timeout = if fixture {
        SOFTWARE_FIXTURE_DEADLINE_NS
    } else {
        HARDWARE_DEADLINE_NS
    };
    let result = wait(timeout);
    if result != vk::Result::SUCCESS {
        eprintln!(
            "Vulkan fence wait failed: mode={} deadlineMs={} result={}",
            if fixture {
                "software-fixture"
            } else {
                "hardware"
            },
            timeout / 1_000_000,
            result.as_raw()
        );
    }
    result
}

impl Pipeline {
    /// Waits for the pipeline's fence within the mode's finite deadline.
    pub fn wait(&self) -> Result<(), vk::Result> {
        let result = wait_with(self.software, self.live, |timeout| {
            // SAFETY: the fence belongs to this device and was passed to the
            // submission being waited for.
            let waited = unsafe { self.device.wait_for_fences(&[self.fence], true, timeout) };
            waited.err().unwrap_or(vk::Result::SUCCESS)
        });
        if result == vk::Result::SUCCESS {
            Ok(())
        } else {
            Err(result)
        }
    }
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
