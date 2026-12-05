//! Exact byte fixtures for the one wire definition shared by driver and clients
//! (the values of the former C `wire-fixture`).

use crate::lease_wire::{
    LeaseReply, LeaseRequest, NAME, REPLY_SIZE, REPLY_UNITS, REQUEST_SIZE, VERSION, opcode,
};

#[cfg(target_endian = "little")]
const REQUEST: [u8; REQUEST_SIZE] = [201, 2, 4, 0, 1, 0, 0, 0, 0x78, 0x56, 0x34, 0x12, 9, 0, 0, 0];
#[cfg(target_endian = "big")]
const REQUEST: [u8; REQUEST_SIZE] = [201, 2, 0, 4, 0, 0, 0, 1, 0x12, 0x34, 0x56, 0x78, 0, 0, 0, 9];

#[cfg(target_endian = "little")]
const REPLY: [(usize, u8); 24] = [
    (0, 1),
    (1, 2),
    (2, 0x56),
    (3, 0x34),
    (4, 24),
    (12, 1),
    (16, 0x78),
    (17, 0x56),
    (18, 0x34),
    (19, 0x12),
    (20, 9),
    (25, 5),
    (28, 0xd0),
    (29, 2),
    (32, 0x41),
    (33, 0x52),
    (34, 0x32),
    (35, 0x34),
    (36, 1),
    (41, 1),
    (45, 2),
    (49, 20),
    (81, 16),
    (84, 1),
];
#[cfg(target_endian = "big")]
const REPLY: [(usize, u8); 24] = [
    (0, 1),
    (1, 2),
    (2, 0x34),
    (3, 0x56),
    (7, 24),
    (15, 1),
    (16, 0x12),
    (17, 0x34),
    (18, 0x56),
    (19, 0x78),
    (23, 9),
    (26, 5),
    (30, 2),
    (31, 0xd0),
    (32, 0x34),
    (33, 0x32),
    (34, 0x52),
    (35, 0x41),
    (39, 1),
    (42, 2),
    (46, 1),
    (50, 20),
    (82, 16),
    (87, 1),
];

fn reply_fixture() -> [u8; REPLY_SIZE] {
    let mut bytes = [0; REPLY_SIZE];
    for (offset, value) in REPLY {
        bytes[offset] = value;
    }
    bytes
}

#[test]
fn request_matches_the_exact_wire_fixture() {
    let request = LeaseRequest::parse(&REQUEST).unwrap();
    assert_eq!(request.to_bytes(), REQUEST);
    assert_eq!(
        request,
        LeaseRequest {
            major: 201,
            minor: opcode::RELEASE,
            length: 4,
            slot: 1,
            lease: 0x1234_5678,
            generation: 9,
        }
    );
    assert_eq!(request.token(), [1, 0x1234_5678, 9]);
}

#[test]
fn reply_matches_the_exact_wire_fixture() {
    let mut reply = LeaseReply::new(1, 0x3456);
    assert_eq!((reply.length, reply.version), (REPLY_UNITS, VERSION));
    reply.nfd = 2;
    reply.slot = 1;
    reply.lease = 0x1234_5678;
    reply.generation = 9;
    reply.width = 1280;
    reply.height = 720;
    reply.fourcc = 0x3432_5241;
    reply.planes = 1;
    reply.modifier = 0x200_0000_0100;
    reply.strides[0] = 5120;
    reply.copied_pixels = 4096;
    assert_eq!(reply.to_bytes(), reply_fixture());
    assert_eq!(LeaseReply::from_bytes(&reply_fixture()), reply);
}

#[test]
fn every_reply_byte_round_trips() {
    let mut bytes = [0; REPLY_SIZE];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = index as u8 + 1;
    }
    assert_eq!(LeaseReply::from_bytes(&bytes).to_bytes(), bytes);
}

#[test]
fn every_reply_field_lands_at_its_own_offset() {
    let mut reply = LeaseReply::new(0, 0);
    reply.length = 0;
    reply.version = 0;
    reply.status = 0x0101_0101;
    reply.offsets = [0x0202_0202; 4];
    reply.reserved = [0x0303_0303; 10];
    let bytes = reply.to_bytes();
    assert!(bytes[8..12].iter().all(|&byte| byte == 1));
    assert!(bytes[64..80].iter().all(|&byte| byte == 2));
    assert!(bytes[88..].iter().all(|&byte| byte == 3));
    let rest = bytes[..8]
        .iter()
        .chain(&bytes[12..64])
        .chain(&bytes[80..88]);
    assert!(rest.copied().all(|byte| byte == 0));
}

#[test]
fn malformed_request_lengths_are_rejected() {
    assert_eq!(LeaseRequest::parse(&[]), None);
    assert_eq!(LeaseRequest::parse(&REQUEST[..REQUEST_SIZE - 1]), None);
    let mut trailing = REQUEST.to_vec();
    trailing.push(0);
    assert_eq!(LeaseRequest::parse(&trailing), None);
    assert_eq!(NAME.to_bytes(), b"BPANE-GPU-LEASE");
}
