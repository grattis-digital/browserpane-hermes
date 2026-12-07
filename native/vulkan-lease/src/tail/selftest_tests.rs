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

/// A 64x32 QOI image of one grey: an explicit pixel and runs of it.
fn qoi(shade: u8) -> Vec<u8> {
    let mut data = b"qoif".to_vec();
    data.extend([0, 0, 0, 64, 0, 0, 0, 32, 4, 0, 0xfe, shade, shade, shade]);
    let mut left = 64 * 32 - 1;
    while left > 0 {
        let run = left.min(62);
        data.push(0xc0 | (run - 1) as u8);
        left -= run;
    }
    data.extend([0, 0, 0, 0, 0, 0, 0, 1]);
    data
}

fn grey(shade: u8) -> u32 {
    0xff00_0000 | (u32::from(shade) * 0x01_0101)
}

/// The reset of a 64x32 canvas, as a full refresh opens.
fn grid() -> Vec<u8> {
    element(&[1, 64, 0, 1, 0, 1, 0, 64, 0, 32, 0])
}

/// An encoded tile that enters the cache as `token`, in the grey `token`.
fn define(token: u64) -> Vec<u8> {
    let image = qoi(token as u8);
    let mut body = vec![4, 0, 0, 0, 0];
    body.extend(token.to_le_bytes());
    body.extend((image.len() as u32).to_le_bytes());
    body.extend(image);
    element(&body)
}

/// A cache reference to `token`.
fn reference(token: u64) -> Vec<u8> {
    let mut body = vec![2, 0, 0, 0, 0];
    body.extend(token.to_le_bytes());
    element(&body)
}

fn end(serial: u32) -> Vec<u8> {
    let mut body = vec![6];
    body.extend(serial.to_le_bytes());
    element(&body)
}

/// A client with a cache of `capacity` tiles after a refresh that defined
/// the tokens 1 to `tokens`, in that order.
fn cached(capacity: usize, tokens: u64) -> TailClient {
    let mut client = TailClient::with_cache(capacity);
    let mut bytes = grid();
    for token in 1..=tokens {
        bytes.extend(define(token));
    }
    bytes.extend(end(1));
    assert!(client.decode(&bytes, 1));
    client
}

fn applies(client: &mut TailClient, serial: u32, elements: &[Vec<u8>]) -> bool {
    let mut bytes = elements.concat();
    bytes.extend(end(serial));
    client.decode(&bytes, serial)
}

#[test]
fn the_cache_drops_the_tile_used_longest_ago() {
    // Three tiles in a cache of three; a fourth drops the first.
    let mut client = cached(3, 3);
    assert_eq!(client.cached(), 3);
    assert!(applies(&mut client, 2, &[define(4)]));
    assert_eq!(client.cached(), 3);
    assert!(!applies(&mut client, 3, &[reference(1)]));
    assert!(applies(&mut client, 3, &[reference(2)]));
    assert!(client.pixels().iter().all(|pixel| *pixel == grey(2)));
    // The reference made 2 the freshest: two more tiles drop 3 and 4.
    assert!(applies(&mut client, 4, &[define(5), define(6)]));
    for token in [3, 4] {
        assert!(!applies(&mut client, 5, &[reference(token)]), "{token}");
    }
    for (serial, token) in [(5, 2), (6, 5), (7, 6)] {
        assert!(applies(&mut client, serial, &[reference(token)]), "{token}");
    }
}

#[test]
fn the_cache_changes_element_by_element_inside_a_packet() {
    // A reference to a tile that an earlier element of the same packet
    // pushed out is a miss, as it is in the viewer.
    let mut client = cached(2, 2);
    assert!(!applies(&mut client, 2, &[define(3), reference(1)]));
    // The rejected packet changed nothing: 1 and 2 are still cached.
    assert_eq!(client.cached(), 2);
    assert!(applies(&mut client, 2, &[reference(1), define(3)]));
    // That dropped 2, the stalest after the reference to 1.
    assert!(!applies(&mut client, 3, &[reference(2)]));
    assert!(applies(&mut client, 3, &[reference(1), reference(3)]));
    // A tile of the packet itself can be referenced by a later element.
    assert!(applies(&mut client, 4, &[define(44), reference(44)]));
    assert!(client.pixels().iter().all(|pixel| *pixel == grey(44)));
    // A token still cached cannot be defined again; a dropped one can.
    assert!(!applies(&mut client, 5, &[define(3)]));
    assert!(applies(&mut client, 5, &[define(2)]));
}

#[test]
fn a_refresh_empties_the_cache() {
    let mut client = cached(8, 4);
    let mut refresh = grid();
    refresh.extend(define(9));
    refresh.extend(end(2));
    assert!(client.decode(&refresh, 2));
    assert_eq!(client.cached(), 1);
    for token in 1..=4 {
        assert!(!applies(&mut client, 3, &[reference(token)]), "{token}");
    }
    assert!(applies(&mut client, 3, &[reference(9)]));
    // A refresh cannot reference what it drops.
    let mut stale = grid();
    stale.extend(reference(9));
    stale.extend(end(4));
    assert!(!client.decode(&stale, 4));
    assert_eq!(client.cached(), 1);
}

#[test]
fn the_default_cache_is_the_viewers_size() {
    let mut client = TailClient::default();
    let mut serial = 1;
    let mut bytes = grid();
    // More tiles than the viewer keeps, 500 a packet.
    for token in 1..=8200u64 {
        bytes.extend(define(token));
        if token % 500 == 0 || token == 8200 {
            bytes.extend(end(serial));
            assert!(client.decode(&bytes, serial));
            (serial, bytes) = (serial + 1, Vec::new());
        }
    }
    assert_eq!(client.cached(), 8192);
    for token in [1, 8] {
        assert!(
            !applies(&mut client, serial, &[reference(token)]),
            "{token}"
        );
    }
    assert!(applies(&mut client, serial, &[reference(9)]));
}
