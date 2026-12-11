// SPDX-License-Identifier: AGPL-3.0-only
//! Few-colour tiles as a palette and packed indices: one byte for the colour
//! count less one, three bytes a colour, then each row's indices at 1, 2 or
//! 4 bits, most significant first, every row starting on a byte.

use crate::frame::Tile;

pub fn bits(colours: usize) -> usize {
    match colours {
        0..=2 => 1,
        3..=4 => 2,
        _ => 4,
    }
}

/// `None` for a tile with more than sixteen colours.
pub fn encode(tile: &Tile) -> Option<Vec<u8>> {
    let palette = tile.colours(16);
    if palette.len() > 16 {
        return None;
    }
    let bits = bits(palette.len());
    let row_bytes = (tile.width * bits).div_ceil(8);
    let mut out = Vec::with_capacity(1 + 3 * palette.len() + row_bytes * tile.height);
    out.push((palette.len() - 1) as u8);
    for colour in &palette {
        out.extend_from_slice(&colour.to_le_bytes()[..3]);
    }
    for y in 0..tile.height {
        let mut row = vec![0u8; row_bytes];
        for x in 0..tile.width {
            let rgb = tile.rgb(y * tile.width + x);
            let value = u32::from_le_bytes([rgb[0], rgb[1], rgb[2], 0]);
            let index = palette.iter().position(|c| *c == value)? as u8;
            let bit = x * bits;
            row[bit / 8] |= index << (8 - bits - bit % 8);
        }
        out.extend_from_slice(&row);
    }
    Some(out)
}

pub fn decode(data: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    let count = usize::from(*data.first()?) + 1;
    let bits = bits(count);
    let row_bytes = (width * bits).div_ceil(8);
    let colours = data.get(1..1 + 3 * count)?;
    let indices = data.get(1 + 3 * count..)?;
    if indices.len() != row_bytes * height {
        return None;
    }
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let bit = x * bits;
            let byte = indices[y * row_bytes + bit / 8];
            let index = usize::from(byte >> (8 - bits - bit % 8)) & ((1 << bits) - 1);
            let colour = colours.get(index * 3..index * 3 + 3)?;
            out.extend_from_slice(&[colour[0], colour[1], colour[2], 255]);
        }
    }
    Some(out)
}
