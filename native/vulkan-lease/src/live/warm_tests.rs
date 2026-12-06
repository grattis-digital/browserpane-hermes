// SPDX-License-Identifier: AGPL-3.0-only

use super::Warm;

#[test]
fn unset_and_zero_are_off_and_never_due() {
    for value in [None, Some("0")] {
        let mut warm = Warm::parse(value).unwrap();
        assert_eq!(warm.keep_ms(), 0.0);
        assert!(!warm.due(1, 10.0));
        assert!(!warm.due(1, 1000.0));
        assert_eq!(warm.jobs, 0);
    }
}

#[test]
fn only_plain_whole_milliseconds_up_to_a_minute_are_accepted() {
    assert_eq!(Warm::parse(Some("3000")).unwrap().keep_ms(), 3000.0);
    assert_eq!(Warm::parse(Some("60000")).unwrap().keep_ms(), 60000.0);
    for value in [
        "", " 1", "1 ", "+1", "-1", "01", "00", "1.0", "1e3", "60001", "100000", "on",
    ] {
        assert!(Warm::parse(Some(value)).is_none(), "{value:?}");
    }
}

#[test]
fn nothing_is_due_before_the_first_capture() {
    let mut warm = Warm::parse(Some("1000")).unwrap();
    assert!(!warm.due(0, 0.0));
    assert!(!warm.due(0, 500.0));
    assert_eq!(warm.jobs, 0);
}

#[test]
fn a_capture_opens_the_window_and_submissions_keep_their_interval() {
    let mut warm = Warm::parse(Some("200")).unwrap();
    assert!(!warm.due(1, 100.0)); // the capture itself was GPU work
    assert!(!warm.due(1, 129.9));
    assert!(warm.due(1, 130.0));
    assert!(!warm.due(1, 131.0));
    assert!(!warm.due(1, 159.0));
    assert!(warm.due(1, 180.0));
    assert!(warm.due(1, 299.9));
    assert!(!warm.due(1, 300.0)); // the window closed
    assert!(!warm.due(1, 10_000.0));
    assert_eq!(warm.jobs, 3);
}

#[test]
fn a_later_capture_restarts_the_window() {
    let mut warm = Warm::parse(Some("100")).unwrap();
    assert!(!warm.due(1, 0.0));
    assert!(!warm.due(1, 500.0));
    assert!(!warm.due(2, 600.0));
    assert!(warm.due(2, 640.0));
    assert!(!warm.due(3, 650.0));
    assert!(!warm.due(3, 679.0));
    assert!(warm.due(3, 680.0));
}
