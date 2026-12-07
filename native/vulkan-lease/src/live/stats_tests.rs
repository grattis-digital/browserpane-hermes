// SPDX-License-Identifier: AGPL-3.0-only

use super::{LiveStats, REPORT_INTERVAL_MS, Span};

#[test]
fn a_span_counts_sums_and_buckets_its_samples() {
    let mut span = Span::default();
    for ms in [0.0, 3.9, 4.0, 20.0, 127.9, 128.0, 5000.0] {
        span.add(ms);
    }
    assert_eq!(span.count, 7);
    assert_eq!(span.max_ms, 5000.0);
    assert_eq!(span.buckets, [2, 1, 0, 1, 0, 1, 2]);
    assert!((span.sum_ms - 5283.8).abs() < 1e-9);
}

#[test]
fn values_that_are_not_durations_are_not_samples() {
    let mut span = Span::default();
    for ms in [-0.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        span.add(ms);
    }
    assert_eq!(span, Span::default());
}

#[test]
fn a_summary_needs_activity_and_an_interval() {
    let mut stats = LiveStats::default();
    assert!(!stats.due(REPORT_INTERVAL_MS * 10.0), "nothing to report");
    stats.unchanged = 1;
    assert!(stats.due(REPORT_INTERVAL_MS));
    let _ = stats.report(1000.0);
    stats.sent = 1;
    assert!(!stats.due(1000.0 + REPORT_INTERVAL_MS - 1.0));
    assert!(stats.due(1000.0 + REPORT_INTERVAL_MS));
}

#[test]
fn the_summary_line_is_complete_and_starts_a_fresh_interval() {
    let mut stats = LiveStats {
        sent: 2,
        unchanged: 1,
        bytes: 300,
        ..LiveStats::default()
    };
    stats.source.add(5.0);
    stats.encode.add(10.0);
    stats.encode.add(21.0);
    stats.ack.add(3.5);
    assert_eq!(
        stats.report(7.0),
        "GPU tail stats: sent=2 unchanged=1 bytes=300 bucketsMs=4|8|16|32|64|128|more \
         wait=0/0.00/0.00/0|0|0|0|0|0|0 acquire=0/0.00/0.00/0|0|0|0|0|0|0 \
         source=1/5.00/5.00/0|1|0|0|0|0|0 \
         encode=2/15.50/21.00/0|0|1|1|0|0|0 write=0/0.00/0.00/0|0|0|0|0|0|0 \
         ack=1/3.50/3.50/1|0|0|0|0|0|0"
    );
    assert_eq!(
        stats,
        LiveStats {
            reported_at: 7.0,
            ..LiveStats::default()
        }
    );
}

#[test]
fn the_overlap_counter_is_reported_only_where_it_is_counted() {
    let mut stats = LiveStats {
        sent: 5,
        overlapped: Some(3),
        ..LiveStats::default()
    };
    let line = stats.report(9.0);
    assert!(line.ends_with(" ack=0/0.00/0.00/0|0|0|0|0|0|0 overlapped=3"));
    // The next interval counts from zero and stays reported.
    assert_eq!(
        stats,
        LiveStats {
            reported_at: 9.0,
            overlapped: Some(0),
            ..LiveStats::default()
        }
    );
    stats.sent = 1;
    assert!(stats.report(10.0).ends_with(" overlapped=0"));
    // Without it the line is the one a window of one has always written.
    let mut plain = LiveStats {
        sent: 1,
        ..LiveStats::default()
    };
    assert!(
        plain
            .report(9.0)
            .ends_with(" ack=0/0.00/0.00/0|0|0|0|0|0|0")
    );
}

#[test]
fn the_history_counters_are_reported_only_where_they_are_counted() {
    let mut stats = LiveStats::new(2, true);
    assert_eq!((stats.overlapped, stats.history), (Some(0), Some((0, 0))));
    stats.sent = 3;
    stats.history = Some((240, 17));
    let line = stats.report(9.0);
    assert!(line.ends_with(" overlapped=0 references=240 retired=17"));
    // The next interval counts from zero and stays reported.
    assert_eq!(stats.history, Some((0, 0)));
    stats.sent = 1;
    assert!(stats.report(10.0).ends_with(" references=0 retired=0"));
    // Without a history the line is the one it has always been.
    let mut plain = LiveStats::new(1, false);
    assert_eq!((plain.overlapped, plain.history), (None, None));
    plain.sent = 1;
    assert!(
        plain
            .report(9.0)
            .ends_with(" ack=0/0.00/0.00/0|0|0|0|0|0|0")
    );
}
