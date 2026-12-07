// SPDX-License-Identifier: AGPL-3.0-only
//! A small change between two screenshots: what the changed tiles cost as
//! whole tiles, as an XOR against the tile the viewer already shows, and as
//! the changed rectangle inside the tile.

use crate::frame::{Frame, Tile};
use crate::report::Report;
use crate::{gpuqoi, palette};

pub fn study(name: &str, before: &Frame, after: &Frame, report: &mut Report) {
    report.text("name", name);
    let old = before.tiles(64);
    let new = after.tiles(64);
    let mut totals = [0usize; 8];
    let mut changed = 0;
    let mut changed_pixels = 0;
    for (index, (a, b)) in old.iter().zip(&new).enumerate() {
        if a.rgba == b.rgba {
            continue;
        }
        changed += 1;
        let xor = Tile {
            width: b.width,
            height: b.height,
            rgba: a.rgba.iter().zip(&b.rgba).enumerate()
                .map(|(i, (x, y))| if i % 4 == 3 { 255 } else { x ^ y })
                .collect(),
        };
        let (x0, y0, x1, y1) = bounds(a, b);
        changed_pixels += (x1 - x0) * (y1 - y0);
        let origin = ((index % before.width.div_ceil(64)) * 64, (index / before.width.div_ceil(64)) * 64);
        let sub = after.tile(origin.0 + x0, origin.1 + y0, x1 - x0, y1 - y0);
        let rgb: Vec<u8> = xor.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let costs = [
            22 + cpu(b),
            22 + gpuqoi::encode(b).len(),
            22 + cpu(&xor),
            22 + gpuqoi::encode(&xor).len(),
            22 + zstd::bulk::compress(&rgb, 1).unwrap().len(),
            30 + cpu(&sub),
            30 + gpuqoi::encode(&sub).len(),
            30 + palette::encode(&sub).map_or(usize::MAX / 64, |p| p.len()).min(cpu(&sub)),
        ];
        for (total, cost) in totals.iter_mut().zip(costs) {
            *total += cost;
        }
    }
    report.int("changed_tiles", changed);
    report.int("changed_bbox_pixels", changed_pixels);
    let names = ["cpu-qoi", "gpu-qoi", "xor-cpu-qoi", "xor-gpu-qoi", "xor-zstd1", "rect-cpu-qoi", "rect-gpu-qoi", "rect-pal-or-qoi"];
    for (name, total) in names.iter().zip(totals) {
        // Every batch ends with a ten-byte BatchEnd.
        report.int(&format!("{name}.bytes"), total + 10);
    }
}

fn cpu(tile: &Tile) -> usize {
    qoi::encode_to_vec(&tile.rgba, tile.width as u32, tile.height as u32).unwrap().len()
}

/// The smallest rectangle inside the tile holding every changed pixel.
fn bounds(a: &Tile, b: &Tile) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..a.height {
        for x in 0..a.width {
            let at = (y * a.width + x) * 4;
            if a.rgba[at..at + 4] != b.rgba[at..at + 4] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x0, y0, x1, y1)
}
