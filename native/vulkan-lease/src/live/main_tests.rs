// SPDX-License-Identifier: AGPL-3.0-only

use super::{CAPTURE_SPACING_MS, IDLE_POLL_MS, SHARED_POLL_MS, poll_timeout_ms};

#[test]
fn an_idle_loop_without_video_sleeps_its_full_interval() {
    assert_eq!(poll_timeout_ms(None, false), IDLE_POLL_MS);
    assert_eq!(IDLE_POLL_MS, 50);
}

#[test]
fn a_shared_connection_bounds_the_sleep_without_spinning() {
    assert_eq!(poll_timeout_ms(None, true), SHARED_POLL_MS);
    assert!((1..IDLE_POLL_MS).contains(&SHARED_POLL_MS));
}

#[test]
fn a_due_capture_sleeps_for_the_rest_of_its_spacing_in_one_piece() {
    for worker in [false, true] {
        assert_eq!(poll_timeout_ms(Some(16.0), worker), 16);
        assert_eq!(poll_timeout_ms(Some(9.2), worker), 10);
        assert_eq!(poll_timeout_ms(Some(1.0), worker), 1);
    }
}

#[test]
fn a_due_capture_never_spins_and_never_oversleeps() {
    let longest = CAPTURE_SPACING_MS as i32;
    for left in [0.0, 0.01, -5.0, f64::NAN, f64::NEG_INFINITY] {
        assert_eq!(poll_timeout_ms(Some(left), false), 1, "{left}");
    }
    for left in [16.5, 5000.0, f64::INFINITY] {
        assert_eq!(poll_timeout_ms(Some(left), false), longest, "{left}");
    }
}
