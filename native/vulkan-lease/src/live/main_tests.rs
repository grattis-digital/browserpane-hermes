// SPDX-License-Identifier: AGPL-3.0-only

use super::{
    CAPTURE_SPACING_MS, IDLE_POLL_MS, SHARED_POLL_MS, capture_spacing_ms, parse_tile_history,
    parse_video_spacing, poll_timeout_ms,
};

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

#[test]
fn the_video_tile_spacing_is_unchanged_unless_a_supported_number_is_set() {
    assert_eq!(parse_video_spacing(None), Some(CAPTURE_SPACING_MS));
    assert_eq!(parse_video_spacing(Some("16")), Some(16.0));
    assert_eq!(parse_video_spacing(Some("150")), Some(150.0));
    assert_eq!(parse_video_spacing(Some("1000")), Some(1000.0));
    for bad in [
        "", "0", "15", "1001", "016", "+50", "-50", "50 ", " 50", "5e1", "50.0", "0x32", "99999",
    ] {
        assert_eq!(parse_video_spacing(Some(bad)), None, "{bad:?}");
    }
}

#[test]
fn only_a_steady_video_region_spaces_tile_captures_out() {
    assert_eq!(capture_spacing_ms(false, 150.0), CAPTURE_SPACING_MS);
    assert_eq!(capture_spacing_ms(true, 150.0), 150.0);
    // The default spacing is the ordinary one, so the setting is inert.
    let unset = parse_video_spacing(None).unwrap();
    assert_eq!(capture_spacing_ms(true, unset), CAPTURE_SPACING_MS);
}

#[test]
fn the_tile_history_is_off_unless_it_is_switched_on() {
    assert_eq!(parse_tile_history(None), Some(false));
    assert_eq!(parse_tile_history(Some("0")), Some(false));
    assert_eq!(parse_tile_history(Some("1")), Some(true));
    for bad in ["", "2", "01", "true", "on", "1 ", " 1", "-1", "?"] {
        assert_eq!(parse_tile_history(Some(bad)), None, "{bad:?}");
    }
}
