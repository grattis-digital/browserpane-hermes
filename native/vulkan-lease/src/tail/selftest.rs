// SPDX-License-Identifier: AGPL-3.0-only
//! Decoder self-tests and the receiving-side evidence export.

use std::fs::File;
use std::io::{Seek, Write};

use super::{TailClient, TailPacket, qoi_decode};
use crate::require;

const EXPORT_LIMIT: u64 = 32 * 1024 * 1024;

/// Checks the QOI oracle on a one-pixel image and its malformed variants.
pub fn decoder_tests() {
    let mut black = [
        113, 111, 105, 102, 0, 0, 0, 1, 0, 0, 0, 1, 4, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0, 1,
    ];
    let decoded = qoi_decode(&black);
    require!(decoded.is_some_and(|(pixels, w, h)| (w, h) == (1, 1) && pixels[0] == 0xff00_0000));
    for size in 0..black.len() {
        require!(qoi_decode(&black[..size]).is_none());
    }
    black[14] = 0xc1;
    require!(qoi_decode(&black).is_none()); // run beyond tile
    black[14] = 0xfe;
    require!(qoi_decode(&black).is_none()); // truncated RGB
    black[14] = 0xc0;
    black[22] = 0;
    require!(qoi_decode(&black).is_none());
    black[22] = 1;
    black[7] = 0;
    require!(qoi_decode(&black).is_none());
}

/// Requires that truncated, mis-serialled and corrupted packets are rejected
/// without changing the client.
pub fn client_negative(client: &mut TailClient, bytes: &mut [u8], serial: u32) {
    let before = (client.serial(), client.canvas_identity());
    let size = bytes.len();
    require!(size >= 10 && !client.decode(&bytes[..size - 1], serial));
    require!(!client.decode(bytes, serial + 1));
    let saved = bytes[0];
    bytes[0] = 255;
    require!(!client.decode(bytes, serial));
    bytes[0] = saved;
    require!((client.serial(), client.canvas_identity()) == before);
}

/// Appends one accepted packet to the evidence file.
///
/// Only the final, already encoded stream is exported. Synthetic receiving-
/// side interoperability evidence, outside sender/transport timing.
pub(super) fn export(file: Option<&mut File>, packet: &TailPacket, bytes: &[u8], scenario: u32) {
    let Some(file) = file else { return };
    let position = file.stream_position();
    require!(position.is_ok_and(|at| at + u64::from(packet.size) + 16 <= EXPORT_LIMIT));
    let mut header = [0u8; 16];
    for (index, value) in [packet.size, scenario, packet.serial, 0].iter().enumerate() {
        header[4 * index..][..4].copy_from_slice(&value.to_le_bytes());
    }
    require!(file.write_all(&header).is_ok());
    require!(file.write_all(bytes).is_ok());
}

#[cfg(test)]
#[path = "selftest_tests.rs"]
mod tests;
