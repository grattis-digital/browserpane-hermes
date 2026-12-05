// SPDX-License-Identifier: AGPL-3.0-only
//! Immutable frame pairs for the comparison benchmark and their CPU oracle.

use crate::gles::Gles;
use crate::lease::{LeaseConnection, LeaseFrame, LeaseGpu, read_frame_rgba, rgb_at};
use crate::lease_wire::STATUS_OK;
use crate::painter::RootPainter;

/// Paints and acquires the unchanged frame, then the scenario frame.
///
/// # Panics
///
/// Panics (aborting the probe) if acquisition, import or geometry checks fail.
pub fn compare_fixture(
    gpu: &LeaseGpu,
    connection: &LeaseConnection,
    painter: &RootPainter<'_>,
    (width, height): (u32, u32),
    scenario: u32,
) -> [LeaseFrame; 2] {
    painter.paint(0x123456, 0, 0, width, height);
    let mut first = connection.acquire(STATUS_OK);
    gpu.import(&mut first);
    match scenario {
        1 => painter.paint(0xabcdef, 4, 8, 24, 24),
        2 => painter.paint(0xfedcba, 0, 0, width, height),
        3 => painter.paint(0xabcdef, width - 1, height - 1, 1, 1),
        _ => {}
    }
    let mut second = connection.acquire(STATUS_OK);
    gpu.import(&mut second);
    assert!(second.wire.width == width && second.wire.height == height);
    assert!(second.wire.generation == first.wire.generation);
    [first, second]
}

/// Expected `0xRRGGBB` of one pixel in a comparison scenario.
pub fn scenario_color(x: u32, y: u32, width: u32, height: u32, scenario: u32) -> u32 {
    let mut color = if scenario == 2 { 0xfedcba } else { 0x123456 };
    if scenario == 1 && (4..28).contains(&x) && (8..32).contains(&y) {
        color = 0xabcdef;
    }
    if scenario == 3 && x == width - 1 && y == height - 1 {
        color = 0xabcdef;
    }
    color
}

/// Full CPU readback oracle of one imported comparison frame.
///
/// # Panics
///
/// Aborts the probe on the first mismatching pixel.
pub fn compare_oracle(gl: &Gles, frame: &LeaseFrame, scenario: u32) {
    let (width, height) = (frame.wire.width, frame.wire.height);
    let pixels = read_frame_rgba(gl, frame);
    for y in 0..height {
        for x in 0..width {
            let actual = rgb_at(&pixels, (y * width + x) as usize);
            if actual != scenario_color(x, y, width, height, scenario) {
                eprintln!("Comparison frame pixel mismatch {x},{y}");
                std::process::abort();
            }
        }
    }
}
