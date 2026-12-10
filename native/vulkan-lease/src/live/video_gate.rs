// SPDX-License-Identifier: AGPL-3.0-only
//! Where a hinted video region stops short of the encoder, as one line a
//! minute and one at the end of a session with `BPANE_VIDEO_STATS=1`.
//!
//! The host sends a hint command ten times a second. A region it names is
//! used for a capture only when the worker may encode video, the encoder has
//! not failed for it, the hint is recent and names the size of the captured
//! frame, and the region fits that frame; the counters say which of these
//! stopped it. Encoding starts once the receiver acknowledged a packet with
//! the region; the worker's own counters follow at the end of a session.

use std::fmt::Write as _;

use super::VideoStats;
use super::video::Refusal;

/// Summary lines are at least this far apart.
const REPORT_INTERVAL_MS: f64 = 60_000.0;

/// Counters since the last line; all zero and silent unless enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct VideoGate {
    enabled: bool,
    /// Hint commands that named a region, and that named none.
    hints: u32,
    cleared: u32,
    /// Captures while a region was wanted: used, or refused by reason, in
    /// the order of [`Refusal`].
    used: u32,
    refused: [u32; 5],
    /// Acknowledgements that authorized the encoder for a region.
    authorized: u32,
    reported_at: f64,
}

impl VideoGate {
    /// Enabled by `BPANE_VIDEO_STATS=1`; any other value leaves it off.
    pub(crate) fn from_env() -> Self {
        Self::new(std::env::var_os("BPANE_VIDEO_STATS").is_some_and(|value| value == "1"))
    }

    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    /// A hint command, with or without a region.
    pub(crate) fn hint(&mut self, region: bool) {
        if region {
            self.hints = self.hints.saturating_add(1);
        } else {
            self.cleared = self.cleared.saturating_add(1);
        }
    }

    /// A capture: whether a region was wanted, and why it was not used.
    pub(crate) fn capture(&mut self, wanted: bool, refusal: Option<Refusal>) {
        if !wanted {
            return;
        }
        match refusal {
            None => self.used = self.used.saturating_add(1),
            Some(reason) => {
                let count = &mut self.refused[reason as usize];
                *count = count.saturating_add(1);
            }
        }
    }

    /// The encoder was authorized for a region it was not authorized for.
    pub(crate) fn authorized(&mut self) {
        self.authorized = self.authorized.saturating_add(1);
    }

    /// Whether a line is due at `now`: enabled, something to report, and
    /// the previous line old enough.
    pub(crate) fn due(&self, now: f64) -> bool {
        self.enabled
            && self.hints.saturating_add(self.cleared) > 0
            && now - self.reported_at >= REPORT_INTERVAL_MS
    }

    /// The line, and fresh counters from `now`.
    pub(crate) fn report(&mut self, now: f64) -> String {
        let [disabled, failed, stale, size, bounds] = self.refused;
        let line = format!(
            "GPU video gate: hints={} cleared={} used={} disabled={disabled} failed={failed} stale={stale} size={size} bounds={bounds} authorized={}",
            self.hints, self.cleared, self.used, self.authorized
        );
        *self = Self {
            enabled: self.enabled,
            reported_at: now,
            ..Self::default()
        };
        line
    }

    /// The rest of the session's counters and the video worker's, or
    /// nothing unless enabled.
    pub(crate) fn closing(&mut self, now: f64, worker: &VideoStats) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let mut line = self.report(now);
        // Writing to a String cannot fail.
        let _ = write!(
            line,
            " encoderOpens={} encoderFailures={} frames={} discarded={} closing=true",
            worker.opens, worker.failures, worker.frames, worker.discarded
        );
        Some(line)
    }
}

#[cfg(test)]
#[path = "video_gate_tests.rs"]
mod tests;
