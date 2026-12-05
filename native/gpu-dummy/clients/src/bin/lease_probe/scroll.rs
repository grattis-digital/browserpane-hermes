// SPDX-License-Identifier: AGPL-3.0-only
//! Scroll consistency: coalesced CopyArea scrolls against exact row oracles.

use bpane_gpu_clients::lease::{LeaseFrame, lease_diff, read_frame_rgba, rgb_at};
use bpane_gpu_clients::painter::RootPainter;

use super::Probe;

fn row_color(row: u32) -> u32 {
    ((row * 17 % 255) << 16) | ((row * 31 % 255) << 8) | (row * 7 % 255)
}

fn exposed(painter: &RootPainter<'_>, offset: u32, top: i32, bottom: i32) {
    for y in top..bottom {
        painter.paint(
            row_color(offset.wrapping_add_signed(y)),
            0,
            y as u32,
            1280,
            1,
        );
    }
}

fn scroll(painter: &RootPainter<'_>, offset: &mut u32, delta: i32) {
    assert!(delta > -720 && delta < 720 && *offset as i32 + delta >= 0);
    if delta == 0 {
        return;
    }
    let (source, destination) = (delta.max(0), (-delta).max(0));
    painter.copy_area(
        (0, source as i16),
        (0, destination as i16),
        1280,
        (720 - delta.abs()) as u16,
    );
    *offset = offset.wrapping_add_signed(delta);
    let (top, bottom) = if delta > 0 {
        (720 - delta, 720)
    } else {
        (0, -delta)
    };
    exposed(painter, *offset, top, bottom);
}

fn oracle(probe: &Probe<'_>, frame: &LeaseFrame, offset: u32) {
    assert!(frame.wire.width == 1280 && frame.wire.height == 720);
    let pixels = read_frame_rgba(probe.gpu.gl(), frame);
    for y in 0..720u32 {
        for x in 0..1280u32 {
            if rgb_at(&pixels, (y * 1280 + x) as usize) != row_color(offset + y) {
                eprintln!("scroll lease pixel mismatch at {x},{y} offset={offset}");
                std::process::abort();
            }
        }
    }
}

pub fn lease_scroll_checks(probe: &Probe<'_>) {
    const DELTAS: [i32; 12] = [1, 7, 32, -17, -64, 64, 3, -3, 127, -126, 0, 13];
    let mut offset = 1024;
    exposed(&probe.painter, offset, 0, 720);
    let mut previous = probe.acquire_imported();
    oracle(probe, &previous, offset);
    for (tick, delta) in DELTAS.into_iter().enumerate() {
        let old_offset = offset;
        scroll(&probe.painter, &mut offset, delta);
        if tick % 3 == 0 {
            // Coalesced input frames: no capture between forward and reverse.
            scroll(&probe.painter, &mut offset, 9);
            scroll(&probe.painter, &mut offset, -5);
        }
        let current = probe.acquire_imported();
        assert!(current.wire.generation == previous.wire.generation);
        assert!(current.wire.lease > previous.wire.lease);
        let expected = if offset == old_offset { 0 } else { 240 };
        lease_diff(probe.gpu.gl(), &current, &previous, expected);
        oracle(probe, &current, offset);
        oracle(probe, &previous, old_offset); // Source still belongs to the preceding frame.
        probe.finish(std::mem::replace(&mut previous, current));
    }
    probe.finish(previous);
}
