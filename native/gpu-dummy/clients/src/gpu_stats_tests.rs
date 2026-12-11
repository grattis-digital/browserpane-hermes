// SPDX-License-Identifier: AGPL-3.0-only
//! The stall verdict against the attribute text of a Raspberry Pi 4 whose
//! binner and render queues had stopped completing jobs, and against healthy
//! and incomplete observations.

use super::{MAX_STATS_BYTES, QueueSample, StatsError, device_numbers, parse, stalled_queues};

/// Two readings 1.032 s apart from a device in that state: `bin` and `render`
/// keep their job counts while their busy time follows the clock exactly.
const STUCK: [&str; 2] = [
    "queue\ttimestamp\tjobs\truntime\n\
     bin\t3961799064636844\t4652\t3961527236463815\n\
     render\t3961799064636844\t4644\t3961500134236756\n\
     tfu\t3961799064636844\t176\t340160886\n\
     csd\t3961799064636844\t0\t0\n\
     cache_clean\t3961799064636844\t0\t0\n\
     cpu\t3961799064636844\t176\t7263326\n",
    "queue\ttimestamp\tjobs\truntime\n\
     bin\t3961800096731858\t4652\t3961528268558829\n\
     render\t3961800096731858\t4644\t3961501166331770\n\
     tfu\t3961800096731858\t176\t340160886\n\
     csd\t3961800096731858\t0\t0\n\
     cache_clean\t3961800096731858\t0\t0\n\
     cpu\t3961800096731858\t176\t7263326\n",
];

fn queue(name: &str, timestamp_ns: u64, jobs: u64, runtime_ns: u64) -> QueueSample {
    QueueSample {
        name: name.to_owned(),
        timestamp_ns,
        jobs,
        runtime_ns,
    }
}

/// `count` readings of one queue, `step_ns` apart, built by `at(index, time)`.
fn series(count: u64, step_ns: u64, at: impl Fn(u64, u64) -> QueueSample) -> Vec<Vec<QueueSample>> {
    (0..count)
        .map(|index| vec![at(index, 1_000 + index * step_ns)])
        .collect()
}

#[test]
fn device_numbers_follow_the_kernel_encoding() {
    // DRM render nodes are character devices 226:128 and up.
    assert_eq!(device_numbers((226 << 8) | 128), (226, 128));
    assert_eq!(device_numbers((226 << 8) | 129), (226, 129));
    assert_eq!(device_numbers((1 << 8) | 3), (1, 3));
    assert_eq!(device_numbers(0), (0, 0));
    // Minor numbers above 255 continue at bit 20, major numbers above 4095 at bit 32.
    assert_eq!(device_numbers((81 << 8) | (1 << 20) | 11), (81, 256 + 11));
    assert_eq!(device_numbers((1 << 44) | (511 << 8) | 7), (4096 + 511, 7));
    assert_eq!(
        device_numbers(u64::MAX),
        (0xffff_ffff, 0xffff_ffff),
        "32 bits each"
    );
}

#[test]
fn parses_the_recorded_attribute() {
    let queues = parse(STUCK[0]).expect("recorded text");
    assert_eq!(queues.len(), 6);
    assert_eq!(
        queues[0],
        queue("bin", 3_961_799_064_636_844, 4652, 3_961_527_236_463_815)
    );
    assert_eq!(queues[5].name, "cpu");
}

#[test]
fn rejects_text_that_is_not_the_attribute() {
    assert_eq!(parse(""), Err(StatsError::Header));
    assert_eq!(parse("queue\ttimestamp\tjobs\n"), Err(StatsError::Header));
    assert_eq!(
        parse("queue\ttimestamp\tjobs\truntime\n"),
        Err(StatsError::Empty)
    );
    for line in [
        "bin\t1\t2",
        "bin\t1\t2\t3\t4",
        "bin\t-1\t2\t3",
        "bin\t1\tx\t3",
    ] {
        let text = format!("queue\ttimestamp\tjobs\truntime\n{line}\n");
        assert_eq!(parse(&text), Err(StatsError::Line), "{line}");
    }
    let long = format!(
        "queue\ttimestamp\tjobs\truntime\n{}",
        "x".repeat(MAX_STATS_BYTES)
    );
    assert_eq!(parse(&long), Err(StatsError::TooLong));
}

#[test]
fn recorded_pair_is_too_short_alone_but_stalled_over_the_window() {
    let first = parse(STUCK[0]).expect("first");
    let second = parse(STUCK[1]).expect("second");
    assert!(stalled_queues(&[first.clone(), second.clone()]).is_empty());
    // The same device one further second on: the clock and both busy times
    // advance together, as they did in the recorded readings.
    let third: Vec<QueueSample> = second
        .iter()
        .map(|sample| {
            let stuck = matches!(sample.name.as_str(), "bin" | "render");
            QueueSample {
                timestamp_ns: sample.timestamp_ns + 1_033_484_774,
                runtime_ns: sample.runtime_ns + if stuck { 1_033_484_774 } else { 0 },
                ..sample.clone()
            }
        })
        .collect();
    assert_eq!(stalled_queues(&[first, second, third]), ["bin", "render"]);
}

#[test]
fn a_completed_job_or_an_idle_gap_is_not_a_stall() {
    let second = 1_000_000_000;
    let busy = |index, time| queue("render", time, 10, 500 + index * second);
    assert_eq!(stalled_queues(&series(4, second, busy)), ["render"]);
    let completes = |index, time| {
        queue(
            "render",
            time,
            10 + u64::from(index == 3),
            500 + index * second,
        )
    };
    assert!(stalled_queues(&series(4, second, completes)).is_empty());
    let idle_part = |index, time| queue("render", time, 10, 500 + index * (second / 2));
    assert!(stalled_queues(&series(4, second, idle_part)).is_empty());
    let idle = |_, time| queue("render", time, 10, 500);
    assert!(stalled_queues(&series(4, second, idle)).is_empty());
}

#[test]
fn incomplete_or_inconsistent_evidence_is_not_a_stall() {
    let second = 1_000_000_000;
    let busy = |index, time| queue("bin", time, 7, index * second);
    assert!(stalled_queues(&[]).is_empty());
    assert!(stalled_queues(&series(1, second, busy)).is_empty());
    // The queue disappears from one reading.
    let mut missing = series(4, second, busy);
    missing[2].clear();
    assert!(stalled_queues(&missing).is_empty());
    // The clock or the counters run backwards, as after a driver reload.
    let mut reversed = series(4, second, busy);
    reversed.swap(1, 2);
    assert!(stalled_queues(&reversed).is_empty());
    // Busy for the whole of a window that is shorter than the minimum.
    assert!(
        stalled_queues(&series(4, second / 2, |index, time| {
            queue("bin", time, 7, index * (second / 2))
        }))
        .is_empty()
    );
}

#[test]
fn busy_time_may_trail_the_clock_only_slightly() {
    let second = 1_000_000_000;
    let trailing = |percent: u64| {
        series(4, second, move |index, time| {
            queue("bin", time, 7, index * (second - second / 100 * percent))
        })
    };
    assert_eq!(stalled_queues(&trailing(1)), ["bin"]);
    assert!(stalled_queues(&trailing(2)).is_empty());
}
