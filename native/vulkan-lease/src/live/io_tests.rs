// SPDX-License-Identifier: AGPL-3.0-only

use super::{begin_frame, live_u32, live_u64};

#[test]
fn integers_are_little_endian() {
    assert_eq!(live_u32(&[0x78, 0x56, 0x34, 0x12]), 0x1234_5678);
    assert_eq!(live_u64(&[1, 2, 3, 4, 5, 6, 7, 8]), 0x0807_0605_0403_0201);
}

#[test]
fn begin_frame_layout_is_stable() {
    let frame = begin_frame(0x1122_3344_5566_7788, 0xaabb_ccdd);
    assert_eq!(frame[..7], [11, 14, 0, 0, 0, 0x0d, 1]);
    assert_eq!(
        frame[7..15],
        [0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]
    );
    assert_eq!(frame[15..], [0xdd, 0xcc, 0xbb, 0xaa]);
}
