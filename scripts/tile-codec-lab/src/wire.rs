// SPDX-License-Identifier: AGPL-3.0-only
//! The framed bytes a batch puts on the reliable stream: a five-byte frame
//! header (channel, length) before every tile command payload.

const TILES: u8 = 0x0B;

pub fn frame(out: &mut Vec<u8>, payload: &[u8]) {
    out.push(TILES);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}

/// QOI (0x04), or any image command with the same layout: tag, column, row,
/// cache key, length-prefixed data. 22 framed bytes before the data.
pub fn image(out: &mut Vec<u8>, tag: u8, index: usize, key: u64, data: &[u8]) {
    let mut payload = Vec::with_capacity(17 + data.len());
    payload.push(tag);
    payload.extend_from_slice(&(index as u16 % 20).to_le_bytes());
    payload.extend_from_slice(&(index as u16 / 20).to_le_bytes());
    payload.extend_from_slice(&key.to_le_bytes());
    payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
    payload.extend_from_slice(data);
    frame(out, &payload);
}

pub fn fill(out: &mut Vec<u8>, index: usize, rgba: [u8; 4]) {
    let mut payload = vec![0x03];
    payload.extend_from_slice(&(index as u16 % 20).to_le_bytes());
    payload.extend_from_slice(&(index as u16 / 20).to_le_bytes());
    payload.extend_from_slice(&rgba);
    frame(out, &payload);
}

pub fn cache_hit(out: &mut Vec<u8>, index: usize, key: u64) {
    let mut payload = vec![0x02];
    payload.extend_from_slice(&(index as u16 % 20).to_le_bytes());
    payload.extend_from_slice(&(index as u16 / 20).to_le_bytes());
    payload.extend_from_slice(&key.to_le_bytes());
    frame(out, &payload);
}

pub fn batch_end(out: &mut Vec<u8>) {
    frame(out, &[0x06, 1, 0, 0, 0]);
}

/// FNV-1a of a tile's bytes, standing in for the 64-bit cache key.
pub fn key(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}
