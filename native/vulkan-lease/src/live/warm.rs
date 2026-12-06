// SPDX-License-Identifier: AGPL-3.0-only
//! Opt-in: keep the GPU awake for a while after the last captured frame.
//!
//! A GPU with runtime power management suspends shortly after its last job
//! and the next job then waits for it to resume. With
//! `BPANE_GPU_KEEP_WARM_MS` set, the tile thread submits an empty command
//! buffer at a short interval for that long after each capture, so an input
//! that follows a pause within the window finds the device running. Nothing
//! is read or written by these submissions.

/// Longest accepted window: one minute.
const LONGEST_MS: u32 = 60_000;
/// Idle time after which the next empty submission is due. One loop turn can
/// sleep for 50 ms on top of this, which stays below a 100 ms autosuspend.
const INTERVAL_MS: f64 = 30.0;

/// When the next empty submission is due.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Warm {
    keep_ms: f64,
    until: f64,
    last: f64,
    captures: u32,
    /// Empty submissions made so far.
    pub(crate) jobs: u64,
}

impl Warm {
    /// The window named by the variable's value; `None` for anything but a
    /// plain whole number of milliseconds up to one minute. Unset or `0` is
    /// off.
    pub(crate) fn parse(value: Option<&str>) -> Option<Self> {
        let keep_ms = match value {
            None => 0,
            Some(text) => {
                let plain = !text.is_empty()
                    && text.len() <= 5
                    && text.bytes().all(|byte| byte.is_ascii_digit())
                    && (text == "0" || !text.starts_with('0'));
                let value = text.parse::<u32>().ok().filter(|_| plain)?;
                (value <= LONGEST_MS).then_some(value)?
            }
        };
        Some(Self {
            keep_ms: f64::from(keep_ms),
            ..Self::default()
        })
    }

    /// The configured window in milliseconds; zero when off.
    pub(crate) fn keep_ms(&self) -> f64 {
        self.keep_ms
    }

    /// Whether an empty submission is due at `now`, given the number of
    /// captures made so far. A capture restarts the window and counts as GPU
    /// work itself.
    pub(crate) fn due(&mut self, captures: u32, now: f64) -> bool {
        if self.keep_ms == 0.0 {
            return false;
        }
        if captures != self.captures {
            self.captures = captures;
            self.until = now + self.keep_ms;
            self.last = now;
            return false;
        }
        if now >= self.until || now - self.last < INTERVAL_MS {
            return false;
        }
        self.last = now;
        self.jobs += 1;
        true
    }
}

#[cfg(test)]
#[path = "warm_tests.rs"]
mod tests;
