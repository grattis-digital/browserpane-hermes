// SPDX-License-Identifier: AGPL-3.0-only

use bpane_gpu_clients::clock::now_ms;

use super::super::{VideoControl, VideoShared, locked};
use super::next_frame;
use crate::video::VideoRect;

fn authorized() -> VideoControl {
    VideoControl {
        rect: VideoRect {
            x: 0,
            y: 0,
            w: 64,
            h: 64,
        },
        width: 1280,
        height: 720,
        hint_at: now_ms(),
        authorized: true,
        ..VideoControl::default()
    }
}

#[test]
fn a_due_frame_marks_the_worker_as_using_the_connection() {
    let shared = VideoShared::default();
    *locked(&shared.control) = authorized();
    let frame = next_frame(&shared, 0.0);
    assert!(!frame.stop && frame.authorized);
    assert!(locked(&shared.control).leasing);
}

#[test]
fn a_stopped_worker_takes_no_frame() {
    let shared = VideoShared::default();
    *locked(&shared.control) = VideoControl {
        stop: true,
        ..authorized()
    };
    assert!(next_frame(&shared, 0.0).stop);
    assert!(!locked(&shared.control).leasing);
}
