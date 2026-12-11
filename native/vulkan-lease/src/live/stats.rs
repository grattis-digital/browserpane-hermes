// SPDX-License-Identifier: AGPL-3.0-only
//! Where a live frame spends its time, as bounded summary lines.
//!
//! The spans are wall-clock intervals of the tile thread only. They include
//! scheduling and, for `encode`, the wait for the GPU; none of them is shader
//! execution time, and the video worker is not covered.

use std::fmt::Write as _;

/// Upper bounds of the duration buckets in milliseconds; a last bucket is open.
const BUCKETS_MS: [f64; 6] = [4.0, 8.0, 16.0, 32.0, 64.0, 128.0];
/// Summary lines are at least this far apart.
const REPORT_INTERVAL_MS: f64 = 60_000.0;

/// Count, total, maximum and bucketed distribution of one span.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Span {
    count: u32,
    sum_ms: f64,
    max_ms: f64,
    buckets: [u32; BUCKETS_MS.len() + 1],
}

impl Span {
    /// Records one duration; a negative or non-finite value is not a sample.
    pub(crate) fn add(&mut self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        self.count = self.count.saturating_add(1);
        self.sum_ms += ms;
        self.max_ms = self.max_ms.max(ms);
        let bucket = BUCKETS_MS
            .iter()
            .position(|limit| ms < *limit)
            .unwrap_or(BUCKETS_MS.len());
        self.buckets[bucket] = self.buckets[bucket].saturating_add(1);
    }

    fn write(&self, line: &mut String, name: &str) {
        let mean = if self.count == 0 {
            0.0
        } else {
            self.sum_ms / f64::from(self.count)
        };
        let buckets = self.buckets.map(|count| count.to_string()).join("|");
        // Writing to a String cannot fail.
        let _ = write!(
            line,
            " {name}={}/{mean:.2}/{:.2}/{buckets}",
            self.count, self.max_ms
        );
    }
}

/// Counters of the tile thread since the last summary line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LiveStats {
    /// A change was noticed until its capture began: pacing and the ACK gate.
    pub(crate) wait: Span,
    /// Lease acquisition and image import.
    pub(crate) acquire: Span,
    /// Part of `encode`: recording was done until the display's copy into the
    /// leased frame completed.
    pub(crate) source: Span,
    /// Recording, submission and the wait for GPU completion.
    pub(crate) encode: Span,
    /// The packet's socket write.
    pub(crate) write: Span,
    /// The packet was written until its acknowledgement was read.
    pub(crate) ack: Span,
    /// Packets written to the receiver.
    pub(crate) sent: u32,
    /// Encoded frames that changed nothing and were not sent.
    pub(crate) unchanged: u32,
    /// Encoded bytes written to the receiver.
    pub(crate) bytes: u64,
    /// Packets written while an older one was unacknowledged. Counted and
    /// reported only with an acknowledgement window above one.
    pub(crate) overlapped: Option<u32>,
    /// Tiles written as cache references and acknowledged tiles copied into
    /// the history. Counted and reported only with the tile history.
    pub(crate) history: Option<(u32, u32)>,
    reported_at: f64,
}

impl LiveStats {
    /// Counters for a worker with the acknowledgement window `window`, with
    /// or without the tile history.
    pub(crate) fn new(window: usize, history: bool) -> Self {
        Self {
            overlapped: (window > 1).then_some(0),
            history: history.then_some((0, 0)),
            ..Self::default()
        }
    }

    /// Whether a summary is due at `now`: there is something to report and
    /// the previous line is old enough.
    pub(crate) fn due(&self, now: f64) -> bool {
        (self.sent > 0 || self.unchanged > 0) && now - self.reported_at >= REPORT_INTERVAL_MS
    }

    /// The summary line, each span as `count/mean/max/buckets`, and a fresh
    /// set of counters starting at `now`. `ack` is per packet: with two in
    /// flight the newer one's span includes the wait behind the older one.
    pub(crate) fn report(&mut self, now: f64) -> String {
        let mut line = format!(
            "GPU tail stats: sent={} unchanged={} bytes={} bucketsMs=4|8|16|32|64|128|more",
            self.sent, self.unchanged, self.bytes
        );
        for (name, span) in [
            ("wait", &self.wait),
            ("acquire", &self.acquire),
            ("source", &self.source),
            ("encode", &self.encode),
            ("write", &self.write),
            ("ack", &self.ack),
        ] {
            span.write(&mut line, name);
        }
        if let Some(overlapped) = self.overlapped {
            // Writing to a String cannot fail.
            let _ = write!(line, " overlapped={overlapped}");
        }
        if let Some((references, retired)) = self.history {
            // Writing to a String cannot fail.
            let _ = write!(line, " references={references} retired={retired}");
        }
        *self = Self {
            reported_at: now,
            overlapped: self.overlapped.map(|_| 0),
            history: self.history.map(|_| (0, 0)),
            ..Self::default()
        };
        line
    }
}

#[cfg(test)]
#[path = "stats_tests.rs"]
mod tests;
