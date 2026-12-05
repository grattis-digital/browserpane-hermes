// SPDX-License-Identifier: AGPL-3.0-only
//! Optional hardware video region: GPU NV12 conversion into the encoder's
//! exported DMA-BUF and the `bcm2835-codec` H.264 encoder behind it.

mod buffer;
mod codec;
mod convert;
mod queue;
mod selftest;
mod tile_tests;
mod v4l2;

use crate::pipeline::PushConstants;

pub use buffer::VideoGpu;
pub use codec::VideoCodec;
pub use selftest::{video_gpu_test, video_probe};
pub use tile_tests::video_tile_tests;

/// Largest accepted access unit.
pub const VIDEO_MAX_BYTES: usize = 1024 * 1024;
/// Most compressed-output buffers the encoder may hand out.
pub const VIDEO_CAPTURE_BUFFERS: u32 = 4;

/// A video region in frame pixels; all zero means none.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Push constants of the NV12 conversion program.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoParams {
    pub rect: VideoRect,
    pub stride: u32,
    pub rows: u32,
}

// SAFETY: `repr(C)` with six `u32` fields in total.
unsafe impl PushConstants for VideoParams {}

/// Whether `r` is empty or an even, at least 64x64 region inside `w` x `h`.
pub fn rect_valid(r: VideoRect, w: u32, h: u32) -> bool {
    if r.w == 0 && r.h == 0 {
        return r.x == 0 && r.y == 0;
    }
    r.w >= 64
        && r.h >= 64
        && (r.x | r.y | r.w | r.h) & 1 == 0
        && w <= 1920
        && h <= 1080
        && r.x <= w
        && r.y <= h
        && r.w <= w - r.x
        && r.h <= h - r.y
}

/// Field-wise equality, as the C `video_rect_equal`.
pub fn rect_equal(a: VideoRect, b: VideoRect) -> bool {
    a == b
}

#[cfg(test)]
#[path = "rect_tests.rs"]
mod rect_tests;
