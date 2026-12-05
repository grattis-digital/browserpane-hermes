// SPDX-License-Identifier: AGPL-3.0-only

use super::has_slice;

#[test]
fn slice_detection_needs_a_start_code_and_a_slice_type() {
    assert!(has_slice(&[0, 0, 1, 0x65]));
    assert!(has_slice(&[9, 0, 0, 0, 1, 0x41, 7]));
    // Parameter sets alone (SPS 7, PPS 8) are not a frame.
    assert!(!has_slice(&[0, 0, 0, 1, 0x67, 0, 0, 0, 1, 0x68]));
    assert!(!has_slice(&[0, 0, 1]));
    assert!(!has_slice(&[]));
}
