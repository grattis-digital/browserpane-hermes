// SPDX-License-Identifier: AGPL-3.0-only

use super::{IDLE_POLL_MS, SHARED_POLL_MS, SPACING_POLL_MS, poll_timeout_ms};

#[test]
fn an_idle_loop_without_video_sleeps_its_full_interval() {
    assert_eq!(poll_timeout_ms(false, false), IDLE_POLL_MS);
    assert_eq!(IDLE_POLL_MS, 50);
}

#[test]
fn a_shared_connection_bounds_the_sleep_without_spinning() {
    assert_eq!(poll_timeout_ms(false, true), SHARED_POLL_MS);
    assert!((1..IDLE_POLL_MS).contains(&SHARED_POLL_MS));
}

#[test]
fn a_due_capture_only_waits_for_its_spacing() {
    assert_eq!(poll_timeout_ms(true, false), SPACING_POLL_MS);
    assert_eq!(poll_timeout_ms(true, true), SPACING_POLL_MS);
}
