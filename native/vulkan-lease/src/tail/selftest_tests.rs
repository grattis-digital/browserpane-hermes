// SPDX-License-Identifier: AGPL-3.0-only
//! The decoder self-tests as a cargo test, plus hand-built client streams.

use super::super::{TailClient, qoi_decode};
use super::decoder_tests;

fn element(body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![11];
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    bytes
}

/// A full-refresh stream for a 64x32 canvas: reset, one fill tile, end.
fn refresh(serial: u32, color: u32) -> Vec<u8> {
    let mut bytes = element(&[1, 64, 0, 1, 0, 1, 0, 64, 0, 32, 0]);
    let mut fill = vec![3, 0, 0, 0, 0];
    fill.extend(color.to_le_bytes());
    bytes.extend(element(&fill));
    let mut end = vec![6];
    end.extend(serial.to_le_bytes());
    bytes.extend(element(&end));
    bytes
}

#[test]
fn qoi_oracle_self_tests_pass() {
    decoder_tests();
}

#[test]
fn qoi_run_and_index_decode() {
    // 2x1: explicit RGB pixel, then a one-pixel run of it.
    let mut data = b"qoif".to_vec();
    data.extend([0, 0, 0, 2, 0, 0, 0, 1, 4, 0, 0xfe, 1, 2, 3, 0xc0]);
    data.extend([0, 0, 0, 0, 0, 0, 0, 1]);
    let (pixels, w, h) = qoi_decode(&data).expect("valid QOI");
    assert_eq!((w, h), (2, 1));
    assert_eq!(pixels, [0xff03_0201, 0xff03_0201]);
}

#[test]
fn client_applies_only_complete_newer_streams() {
    let mut client = TailClient::default();
    let first = refresh(1, 0xff11_2233);
    assert!(!client.decode(&first[..first.len() - 1], 1));
    assert!(!client.decode(&first, 2));
    assert!(client.decode(&first, 1));
    assert_eq!(client.serial(), 1);
    assert!(client.pixels().iter().all(|pixel| *pixel == 0xff11_2233));
    // A replayed serial is rejected and leaves the canvas untouched.
    assert!(!client.decode(&refresh(1, 0xff00_0000), 1));
    assert!(client.pixels().iter().all(|pixel| *pixel == 0xff11_2233));
    assert!(client.decode(&refresh(2, 0xff44_5566), 2));
    assert!(client.pixels().iter().all(|pixel| *pixel == 0xff44_5566));
}

#[test]
fn client_rejects_unknown_cache_references() {
    let mut client = TailClient::default();
    assert!(client.decode(&refresh(1, 0xff00_0000), 1));
    let mut reference = vec![2, 0, 0, 0, 0];
    reference.extend(7u64.to_le_bytes());
    let mut bytes = element(&reference);
    bytes.extend(element(&[6, 2, 0, 0, 0]));
    assert!(!client.decode(&bytes, 2));
    assert_eq!(client.serial(), 1);
}
