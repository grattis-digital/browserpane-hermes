// SPDX-License-Identifier: AGPL-3.0-only
//! A CPU model of the GPU worker's QOI (`tail-qoi.comp`/`tail-segments.comp`):
//! 256 lanes of sixteen pixels, each starting from the pixel before it, with
//! RGB, DIFF, LUMA and RUN only. Differences are taken without wrapping, as
//! the shader takes them. The bytes are standard QOI and decode with any
//! QOI decoder; `main` checks that for every tile it encodes.

use crate::frame::Tile;

const LANE_PIXELS: usize = 16;

pub fn encode(tile: &Tile) -> Vec<u8> {
    let n = tile.pixels();
    let mut out = Vec::with_capacity(22 + n);
    out.extend_from_slice(b"qoif");
    out.extend_from_slice(&(tile.width as u32).to_be_bytes());
    out.extend_from_slice(&(tile.height as u32).to_be_bytes());
    out.extend_from_slice(&[4, 0]);
    for begin in (0..n).step_by(LANE_PIXELS) {
        let mut previous = if begin > 0 { tile.rgb(begin - 1) } else { [0; 3] };
        let mut run = 0u8;
        for index in begin..(begin + LANE_PIXELS).min(n) {
            let value = tile.rgb(index);
            if value == previous {
                run += 1;
                continue;
            }
            if run > 0 {
                out.push(0xc0 + run - 1);
                run = 0;
            }
            op(&mut out, previous, value);
            previous = value;
        }
        if run > 0 {
            out.push(0xc0 + run - 1);
        }
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

fn op(out: &mut Vec<u8>, previous: [u8; 3], value: [u8; 3]) {
    let d = [0, 1, 2].map(|c| i32::from(value[c]) - i32::from(previous[c]));
    let (dg, dr, db) = (d[1], d[0] - d[1], d[2] - d[1]);
    if d.iter().all(|v| (-2..=1).contains(v)) {
        out.push(0x40 | ((d[0] + 2) as u8) << 4 | ((d[1] + 2) as u8) << 2 | (d[2] + 2) as u8);
    } else if (-32..=31).contains(&dg) && (-8..=7).contains(&dr) && (-8..=7).contains(&db) {
        out.push(0x80 | (dg + 32) as u8);
        out.push(((dr + 8) as u8) << 4 | (db + 8) as u8);
    } else {
        out.extend_from_slice(&[0xfe, value[0], value[1], value[2]]);
    }
}
