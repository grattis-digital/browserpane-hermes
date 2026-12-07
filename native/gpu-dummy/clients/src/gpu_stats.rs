// SPDX-License-Identifier: AGPL-3.0-only
//! Reads the kernel's per-queue V3D counters to recognise a device whose job
//! queues stopped completing work.
//!
//! The V3D driver publishes `gpu_stats` beside its DRM device in sysfs: one
//! line per queue with a clock reading, the completed job count and the time
//! the queue has been busy. For a running job the busy time includes the span
//! from its start to that same clock reading. A queue whose job never finishes
//! therefore reports an unchanged job count and a busy time that grows by
//! exactly the elapsed time, sample after sample. That state does not end by
//! itself when the kernel's timeout handling is itself blocked; only a host
//! reboot clears it, and every further client pins more device memory.
//!
//! This is evidence about the kernel queue, not a pixel or performance check.
//! A missing or unreadable file means "no evidence", never "stalled".

use std::fmt;

/// Longest text accepted from the sysfs attribute (one page).
pub const MAX_STATS_BYTES: usize = 4096;
/// Shortest observation that can support a stall verdict, in nanoseconds.
pub const MIN_WINDOW_NS: u64 = 2_000_000_000;
/// A stuck queue's busy time may trail the clock by at most this share.
const BUSY_TOLERANCE_PERCENT: u64 = 1;

/// One queue line of `gpu_stats`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueSample {
    pub name: String,
    pub timestamp_ns: u64,
    pub jobs: u64,
    pub runtime_ns: u64,
}

/// Why a `gpu_stats` text was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatsError {
    TooLong,
    Header,
    Line,
    Empty,
}

impl fmt::Display for StatsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::TooLong => "statistics exceed one page",
            Self::Header => "unexpected statistics header",
            Self::Line => "malformed queue line",
            Self::Empty => "no queue lines",
        })
    }
}

/// Major and minor number of a Linux device number as `stat` reports it in
/// `st_rdev`: twelve low major bits above eight low minor bits, the remaining
/// minor bits above those and the remaining major bits from bit 32. This is
/// the kernel's user-space encoding, the one `major(3)` and `minor(3)` decode.
/// Only the standard library is used, so the check also builds without Cargo.
pub fn device_numbers(rdev: u64) -> (u64, u64) {
    let major = ((rdev >> 32) & 0xffff_f000) | ((rdev >> 8) & 0xfff);
    let minor = ((rdev >> 12) & 0xffff_ff00) | (rdev & 0xff);
    (major, minor)
}

/// Parses the complete attribute text. Unknown queue names are kept: newer
/// kernels add queues, and the verdict does not depend on a fixed set.
pub fn parse(text: &str) -> Result<Vec<QueueSample>, StatsError> {
    if text.len() > MAX_STATS_BYTES {
        return Err(StatsError::TooLong);
    }
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    if header != ["queue", "timestamp", "jobs", "runtime"] {
        return Err(StatsError::Header);
    }
    let queues = lines.map(parse_line).collect::<Result<Vec<_>, _>>()?;
    if queues.is_empty() {
        return Err(StatsError::Empty);
    }
    Ok(queues)
}

fn parse_line(line: &str) -> Result<QueueSample, StatsError> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [name, timestamp, jobs, runtime] = fields[..] else {
        return Err(StatsError::Line);
    };
    let number = |text: &str| text.parse::<u64>().map_err(|_| StatsError::Line);
    Ok(QueueSample {
        name: name.to_owned(),
        timestamp_ns: number(timestamp)?,
        jobs: number(jobs)?,
        runtime_ns: number(runtime)?,
    })
}

/// True when `after` shows the same unfinished job occupying the queue for
/// the whole interval since `before`.
fn busy_without_completion(before: &QueueSample, after: &QueueSample) -> bool {
    let Some(elapsed) = after.timestamp_ns.checked_sub(before.timestamp_ns) else {
        return false;
    };
    let Some(busy) = after.runtime_ns.checked_sub(before.runtime_ns) else {
        return false;
    };
    let required = elapsed - elapsed / 100 * BUSY_TOLERANCE_PERCENT;
    elapsed > 0 && after.jobs == before.jobs && busy >= required
}

/// Names of the queues that stayed busy without completing a job across every
/// consecutive pair of `samples`, provided the samples span [`MIN_WINDOW_NS`].
///
/// An empty result means "not stalled, or not enough evidence". A queue that
/// is missing from any sample, completes a job, or is idle for part of the
/// window is never reported.
pub fn stalled_queues(samples: &[Vec<QueueSample>]) -> Vec<String> {
    let Some(first) = samples.first() else {
        return Vec::new();
    };
    first
        .iter()
        .filter(|queue| queue_stalled(&queue.name, samples))
        .map(|queue| queue.name.clone())
        .collect()
}

fn queue_stalled(name: &str, samples: &[Vec<QueueSample>]) -> bool {
    let series: Option<Vec<&QueueSample>> = samples
        .iter()
        .map(|sample| sample.iter().find(|queue| queue.name == name))
        .collect();
    let Some(series) = series else {
        return false;
    };
    let (Some(start), Some(end)) = (series.first(), series.last()) else {
        return false;
    };
    let window = end.timestamp_ns.saturating_sub(start.timestamp_ns);
    window >= MIN_WINDOW_NS
        && series
            .windows(2)
            .all(|pair| busy_without_completion(pair[0], pair[1]))
}

#[cfg(test)]
#[path = "gpu_stats_tests.rs"]
mod tests;
