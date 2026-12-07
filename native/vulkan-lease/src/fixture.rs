// SPDX-License-Identifier: AGPL-3.0-only
//! The synthetic frame pair: its CPU definition, its X11 construction on the
//! leased display and the full-image check of a leased frame.

use bpane_gpu_clients::gles::Gles;
use bpane_gpu_clients::lease::{LeaseFrame, read_frame_rgba};
use bpane_gpu_clients::painter::RootPainter;

use crate::{require, require_never};

fn original_color(x: u32, y: u32) -> u32 {
    let mut color = 0x123456;
    if y % 37 < 17 {
        color = 0x315779;
    }
    if x % 83 < 11 {
        color = 0x84a2c6;
    }
    if y < 48 {
        color = 0x223344;
    }
    color
}

/// Row pitch of the block fixtures' hash: more than any frame has blocks.
const BLOCK_PITCH: u32 = 4099;
/// Rows at the top of the tile-scroll fixtures that do not move, as a
/// browser's own interface above a scrolled page does not.
const STATIC_BAND: u32 = 120;
/// The page fixtures: block frames that share no tile with one another or
/// with the other fixtures, as different pages of a site do not.
pub const PAGES: std::ops::RangeInclusive<u32> = 16..=31;
/// Block rows between two page fixtures: more than any frame has.
const PAGE_PITCH: u32 = 1024;

fn in_patch(x: u32, y: u32) -> bool {
    (128..192).contains(&x) && (128..192).contains(&y)
}

fn noise(x: u32, y: u32, width: u32) -> u32 {
    let mut v = x.wrapping_add(y.wrapping_mul(width));
    v ^= v >> 16;
    v = v.wrapping_mul(0x7feb_352d);
    v ^= v >> 15;
    v = v.wrapping_mul(0x846c_a68b);
    (v ^ (v >> 16)) & 0xff_ffff
}

/// The 0xRRGGBB color of one pixel of `scenario` (scenario 0 is the base frame).
pub fn fixture_color(x: u32, y: u32, width: u32, height: u32, scenario: u32) -> u32 {
    let color = original_color(x, y);
    let last = x == width.wrapping_sub(1) && y == height.wrapping_sub(1);
    match scenario {
        0 => color,
        1 if (4..28).contains(&x) && (8..32).contains(&y) => 0xabcdef,
        2 => 0xfedcba,
        3 if last => color ^ 1,
        4 if y >= 48 => {
            if (100..132).contains(&x) && (100..132).contains(&y) {
                0xaccdef
            } else if y + 13 < height {
                original_color(x, y + 13)
            } else {
                0x365478
            }
        }
        5 if in_patch(x, y) => original_color(x - 64, y),
        6 if in_patch(x, y) => noise(x, y, width),
        7 if in_patch(x, y) => ((x - 128) << 16) | ((y - 128) << 8) | (x + y - 256),
        8 => 0xfedcba ^ u32::from(last),
        11 => noise(x >> 3, 0, width),
        12 => noise(x >> 5, y >> 3, BLOCK_PITCH),
        13 => noise(
            x >> 5,
            (y + if y < STATIC_BAND { 0 } else { 64 }) >> 3,
            BLOCK_PITCH,
        ),
        page if PAGES.contains(&page) => {
            noise(x >> 5, (y >> 3) + PAGE_PITCH * (page - 15), BLOCK_PITCH)
        }
        1 | 3..=7 => color,
        _ => require_never!("Unknown fixture"),
    }
}

/// Draws `scenario` onto the root window: scenario 0 paints the base frame,
/// the others modify it in place.
pub fn fixture_x11(painter: &RootPainter<'_>, width: u32, height: u32, scenario: u32) {
    match scenario {
        0 => {
            painter.paint(0x123456, 0, 0, width, height);
            for y in (0..height).step_by(37) {
                painter.paint(0x315779, 0, y, width, (height - y).min(17));
            }
            for x in (0..width).step_by(83) {
                painter.paint(0x84a2c6, x, 0, (width - x).min(11), height);
            }
            painter.paint(0x223344, 0, 0, width, 48);
        }
        1 => painter.paint(0xabcdef, 4, 8, 24, 24),
        2 => painter.paint(0xfedcba, 0, 0, width, height),
        3 => painter.paint(
            original_color(width - 1, height - 1) ^ 1,
            width - 1,
            height - 1,
            1,
            1,
        ),
        4 => {
            // Keep header fixed, scroll by 13 (not a tile multiple), move an overlay.
            painter.copy_area((0, 61), (0, 48), width as u16, (height - 61) as u16);
            painter.paint(0x365478, 0, height - 13, width, 13);
            painter.paint(0xaccdef, 100, 100, 32, 32);
        }
        5 => painter.copy_area((64, 128), (128, 128), 64, 64),
        6 | 7 => {
            // Synthetic fixture construction is outside candidate timing.
            for y in 128..192 {
                for x in 128..192 {
                    painter.paint(fixture_color(x, y, width, height, scenario), x, y, 1, 1);
                }
            }
        }
        8 => {
            painter.paint(0xfedcba, 0, 0, width, height);
            painter.paint(0xfedcba ^ 1, width - 1, height - 1, 1, 1);
        }
        11 => {
            // Eight-pixel columns of unrelated colours: every tile changes
            // and none is uniform.
            for x in (0..width).step_by(8) {
                painter.paint(noise(x >> 3, 0, width), x, 0, (width - x).min(8), height);
            }
        }
        12 | 13 | 16..=31 => {
            // Blocks of unrelated colours; 13 is 12 with everything below
            // the static band moved up by exactly one tile, and 16 to 31
            // are other pages of the same kind.
            for y in (0..height).step_by(8) {
                for x in (0..width).step_by(32) {
                    let color = fixture_color(x, y, width, height, scenario);
                    painter.paint(color, x, y, (width - x).min(32), (height - y).min(8));
                }
            }
        }
        _ => require_never!("Unknown X11 fixture"),
    }
}

/// Reads the whole leased frame back through GL and compares every pixel.
pub fn frame_check(gl: &Gles, frame: &LeaseFrame, scenario: u32) {
    let (width, height) = (frame.wire.width, frame.wire.height);
    let pixels = read_frame_rgba(gl, frame);
    for y in 0..height {
        for x in 0..width {
            let q = &pixels[((y * width + x) * 4) as usize..][..4];
            let actual = (u32::from(q[0]) << 16) | (u32::from(q[1]) << 8) | u32::from(q[2]);
            let expected = fixture_color(x, y, width, height, scenario);
            if actual != expected {
                eprintln!(
                    "source mismatch scenario={scenario} x={x} y={y} actual={actual:06x} expected={expected:06x}"
                );
                require!(false);
            }
        }
    }
}

#[cfg(test)]
#[path = "fixture_tests.rs"]
mod tests;
