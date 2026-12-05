// SPDX-License-Identifier: AGPL-3.0-only

use super::super::VideoControl;
use super::video_header;
use crate::video::VideoRect;

#[test]
fn video_header_layout_is_stable() {
    let frame = VideoControl {
        rect: VideoRect {
            x: 130,
            y: 66,
            w: 642,
            h: 362,
        },
        width: 1280,
        height: 720,
        ..VideoControl::default()
    };
    let header = video_header(1000, frame, 0x0102_0304_0506_0708);
    assert_eq!(header[0], 0x80);
    assert_eq!(header[1..5], 1024u32.to_le_bytes());
    assert_eq!(header[5..7], [2, 0]);
    let fields: Vec<u16> = header[7..19]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    assert_eq!(fields, [130, 66, 642, 362, 1280, 720]);
    assert_eq!(header[19..27], [8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(header[27..], [0, 0]);
}
