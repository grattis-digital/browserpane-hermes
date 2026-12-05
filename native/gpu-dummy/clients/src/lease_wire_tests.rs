// SPDX-License-Identifier: AGPL-3.0-only
//! Exact byte fixtures shared with the driver's wire contract.

use super::*;

fn request() -> LeaseRequest {
    LeaseRequest {
        major: 201,
        minor: 2,
        length: 4,
        slot: 1,
        lease: 0x1234_5678,
        generation: 9,
    }
}

fn reply() -> LeaseReply {
    LeaseReply {
        response_type: 1,
        nfd: 2,
        sequence: 0x3456,
        length: 24,
        slot: 1,
        lease: 0x1234_5678,
        generation: 9,
        width: 1280,
        height: 720,
        fourcc: 0x3432_5241,
        planes: 1,
        modifier: 0x200_0000_0100,
        strides: [5120, 0, 0, 0],
        copied_pixels: 4096,
        version: 1,
        ..LeaseReply::default()
    }
}

fn sparse(values: &[(usize, u8)]) -> [u8; 128] {
    let mut bytes = [0u8; 128];
    for &(index, value) in values {
        bytes[index] = value;
    }
    bytes
}

#[cfg(target_endian = "little")]
fn expected() -> ([u8; 16], [u8; 128]) {
    (
        [201, 2, 4, 0, 1, 0, 0, 0, 0x78, 0x56, 0x34, 0x12, 9, 0, 0, 0],
        sparse(&[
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
        ]),
    )
}

#[cfg(target_endian = "big")]
fn expected() -> ([u8; 16], [u8; 128]) {
    (
        [201, 2, 0, 4, 0, 0, 0, 1, 0x12, 0x34, 0x56, 0x78, 0, 0, 0, 9],
        sparse(&[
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
        ]),
    )
}

#[test]
fn request_and_reply_match_the_exact_wire_fixture() {
    let (request_bytes, reply_bytes) = expected();
    assert_eq!(request().to_bytes(), request_bytes);
    assert_eq!(reply().to_bytes(), reply_bytes);
}

#[test]
fn reply_decodes_from_the_exact_wire_fixture() {
    let (_, reply_bytes) = expected();
    assert_eq!(LeaseReply::from_bytes(&reply_bytes), reply());
}

#[test]
fn opcodes_and_statuses_keep_their_wire_values() {
    assert_eq!((OP_QUERY, OP_ACQUIRE, OP_RELEASE), (0, 1, 2));
    assert_eq!((STATUS_OK, STATUS_BUSY, STATUS_UNAVAILABLE), (0, 1, 2));
    assert_eq!(LEASE_NAME.to_bytes(), b"BPANE-GPU-LEASE");
    assert_eq!(LEASE_VERSION, 1);
}

#[test]
fn v3d_create_bo_matches_the_kernel_uapi() {
    assert_eq!(V3D_IOCTL_CREATE_BO, 0xc010_6442);
    assert_eq!(std::mem::size_of::<V3dCreateBo>(), 16);
}
