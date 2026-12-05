// SPDX-License-Identifier: AGPL-3.0-only

use super::{VideoRect, rect_equal, rect_valid};

fn rect(x: u32, y: u32, w: u32, h: u32) -> VideoRect {
    VideoRect { x, y, w, h }
}

#[test]
fn empty_rect_is_valid_only_at_the_origin() {
    assert!(rect_valid(VideoRect::default(), 1280, 720));
    assert!(!rect_valid(rect(2, 0, 0, 0), 1280, 720));
    assert!(!rect_valid(rect(0, 0, 0, 64), 1280, 720));
}

#[test]
fn regions_must_be_even_large_enough_and_inside() {
    assert!(rect_valid(rect(130, 66, 642, 362), 1280, 720));
    assert!(rect_valid(rect(1216, 656, 64, 64), 1280, 720));
    assert!(!rect_valid(rect(u32::MAX, 0, 64, 64), 1280, 720));
    assert!(!rect_valid(rect(0, 0, 65, 64), 1280, 720));
    assert!(!rect_valid(rect(0, 0, 62, 64), 1280, 720));
    assert!(!rect_valid(rect(1218, 656, 64, 64), 1280, 720));
    assert!(!rect_valid(rect(0, 0, 64, 64), 1922, 720));
    assert!(!rect_valid(rect(0, 0, 64, 64), 1280, 1082));
}

#[test]
fn equality_is_field_wise() {
    assert!(rect_equal(rect(2, 4, 64, 66), rect(2, 4, 64, 66)));
    assert!(!rect_equal(rect(2, 4, 64, 66), rect(2, 4, 64, 68)));
}
