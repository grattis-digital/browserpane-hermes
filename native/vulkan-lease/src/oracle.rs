// SPDX-License-Identifier: AGPL-3.0-only
//! CPU oracle for the diff/compact/gather output.

use crate::fixture::fixture_color;
use crate::pipeline::{CAPACITY, HEADER_WORDS, Params, Pipeline, TILE_WORDS};
use crate::require;

/// Per-tile expectations: bit 0 changed, bit 1 not flat; first-pixel color;
/// and the changed-tile bit mask.
pub struct Oracle {
    pub flags: [u32; CAPACITY as usize],
    pub colors: [u32; CAPACITY as usize],
    pub mask: [u32; 16],
}

fn rgba(color: u32) -> u32 {
    0xff00_0000 | (color >> 16) | ((color & 0xff) << 16) | (color & 0xff00)
}

impl Oracle {
    /// Evaluates the fixture on the CPU for every 64x64 tile.
    pub fn build(params: Params) -> Self {
        let mut oracle = Self {
            flags: [0; 512],
            colors: [0; 512],
            mask: [0; 16],
        };
        let Params {
            width,
            height,
            scenario,
            ..
        } = params;
        let (columns, rows) = (width.div_ceil(64), height.div_ceil(64));
        for ty in 0..rows {
            for tx in 0..columns {
                let tile = (ty * columns + tx) as usize;
                let first = fixture_color(tx * 64, ty * 64, width, height, scenario);
                for y in ty * 64..((ty + 1) * 64).min(height) {
                    for x in tx * 64..((tx + 1) * 64).min(width) {
                        let value = fixture_color(x, y, width, height, scenario);
                        if value != fixture_color(x, y, width, height, 0) {
                            oracle.flags[tile] |= 1;
                        }
                        if value != first {
                            oracle.flags[tile] |= 2;
                        }
                    }
                }
                oracle.colors[tile] = rgba(first);
                if oracle.flags[tile] & 1 != 0 {
                    oracle.mask[tile / 32] |= 1 << (tile % 32);
                }
            }
        }
        oracle
    }
}

fn payload_check(pixels: &[u32], tile: u32, columns: u32, params: Params) {
    for dy in 0..64 {
        for dx in 0..64 {
            let (x, y) = ((tile % columns) * 64 + dx, (tile / columns) * 64 + dy);
            let expected = if x < params.width && y < params.height {
                rgba(fixture_color(
                    x,
                    y,
                    params.width,
                    params.height,
                    params.scenario,
                ))
            } else {
                0
            };
            let actual = pixels[(dy * 64 + dx) as usize];
            if actual != expected {
                eprintln!(
                    "payload mismatch tile={tile} x={x} y={y} actual={actual:08x} expected={expected:08x}"
                );
                require!(false);
            }
        }
    }
}

/// Checks the copied pipeline result against the oracle, pixel for pixel.
pub fn result_check(pipeline: &Pipeline, params: Params, oracle: &Oracle, empty: bool) {
    let out = &pipeline.result;
    let columns = params.width.div_ceil(64);
    let tiles = columns * params.height.div_ceil(64);
    require!(out[2] == tiles && out[3] == 1);
    if empty {
        require!(out[0] == 0 && out[1] == 0);
        return;
    }
    let (mut commands, mut raw) = (0u32, 0u32);
    for tile in 0..tiles {
        let flags = oracle.flags[tile as usize];
        if flags & 1 == 0 {
            continue;
        }
        require!(commands < out[0]);
        let cmd = &out[(4 + 4 * commands) as usize..][..4];
        commands += 1;
        require!(cmd[0] == tile && cmd[2] == oracle.colors[tile as usize]);
        if flags & 2 == 0 {
            require!(cmd[1] == 1 && cmd[3] == 0);
            continue;
        }
        require!(cmd[1] == 2 && cmd[3] == raw && raw < out[1]);
        let pixels = &out[(HEADER_WORDS + raw * TILE_WORDS) as usize..][..TILE_WORDS as usize];
        raw += 1;
        payload_check(pixels, tile, columns, params);
    }
    require!(commands == out[0] && raw == out[1]);
}
