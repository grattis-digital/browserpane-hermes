//! `BPANE-GPU-LEASE` X11 extension wire format, version 1.
//!
//! Experimental, native-endian, local X11 only; every request has exact size.
//! The layouts are this project's own contract and must stay byte-identical to
//! `abi/lease-wire.h` (`BpLeaseRequest` 16 bytes, `BpLeaseReply` 128 bytes), which
//! the client probes still include. The assertions below pin every offset.

use core::ffi::CStr;
use core::mem::{offset_of, size_of};

/// Extension name registered with the X server.
pub const NAME: &CStr = c"BPANE-GPU-LEASE";
/// Reported in [`LeaseReply::version`].
pub const VERSION: u32 = 1;
/// Slots advertised in `reserved[0]` of a query reply. Older drivers report 0.
pub const QUERY_SLOTS: u32 = 3;
/// Most DMA-BUF planes a reply can describe; one completion fence follows them.
pub const MAX_PLANES: usize = 4;
/// X11 fixed reply header; `length` counts the 4-byte units after it.
const REPLY_HEADER: usize = 32;

/// Minor opcodes carried in [`LeaseRequest::minor`].
pub mod opcode {
    pub const QUERY: u8 = 0;
    pub const ACQUIRE: u8 = 1;
    pub const RELEASE: u8 = 2;
}

/// Values of [`LeaseReply::status`].
pub mod status {
    pub const OK: u32 = 0;
    pub const BUSY: u32 = 1;
    pub const UNAVAILABLE: u32 = 2;
}

/// `BpLeaseRequest`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseRequest {
    pub major: u8,
    pub minor: u8,
    pub length: u16,
    pub slot: u32,
    pub lease: u32,
    pub generation: u32,
}

/// `BpLeaseReply`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseReply {
    pub kind: u8,
    pub nfd: u8,
    pub sequence: u16,
    pub length: u32,
    pub status: u32,
    pub slot: u32,
    pub lease: u32,
    pub generation: u32,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub planes: u32,
    pub modifier: u64,
    pub strides: [u32; MAX_PLANES],
    pub offsets: [u32; MAX_PLANES],
    pub copied_pixels: u32,
    pub version: u32,
    pub reserved: [u32; 10],
}

/// Request size in bytes.
pub const REQUEST_SIZE: usize = size_of::<LeaseRequest>();
/// Reply size in bytes.
pub const REPLY_SIZE: usize = size_of::<LeaseReply>();
/// Exact `req_len` (4-byte units) of every request.
pub const REQUEST_UNITS: u32 = (REQUEST_SIZE / 4) as u32;
/// `length` field of every reply.
pub const REPLY_UNITS: u32 = ((REPLY_SIZE - REPLY_HEADER) / 4) as u32;

const _: () = {
    assert!(REQUEST_SIZE == 16 && align_of::<LeaseRequest>() == 4);
    assert!(offset_of!(LeaseRequest, major) == 0);
    assert!(offset_of!(LeaseRequest, minor) == 1);
    assert!(offset_of!(LeaseRequest, length) == 2);
    assert!(offset_of!(LeaseRequest, slot) == 4);
    assert!(offset_of!(LeaseRequest, lease) == 8);
    assert!(offset_of!(LeaseRequest, generation) == 12);
    assert!(REPLY_SIZE == 128 && align_of::<LeaseReply>() == 8);
    assert!(offset_of!(LeaseReply, kind) == 0);
    assert!(offset_of!(LeaseReply, nfd) == 1);
    assert!(offset_of!(LeaseReply, sequence) == 2);
    assert!(offset_of!(LeaseReply, length) == 4);
    assert!(offset_of!(LeaseReply, status) == 8);
    assert!(offset_of!(LeaseReply, slot) == 12);
    assert!(offset_of!(LeaseReply, lease) == 16);
    assert!(offset_of!(LeaseReply, generation) == 20);
    assert!(offset_of!(LeaseReply, width) == 24);
    assert!(offset_of!(LeaseReply, height) == 28);
    assert!(offset_of!(LeaseReply, fourcc) == 32);
    assert!(offset_of!(LeaseReply, planes) == 36);
    assert!(offset_of!(LeaseReply, modifier) == 40);
    assert!(offset_of!(LeaseReply, strides) == 48);
    assert!(offset_of!(LeaseReply, offsets) == 64);
    assert!(offset_of!(LeaseReply, copied_pixels) == 80);
    assert!(offset_of!(LeaseReply, version) == 84);
    assert!(offset_of!(LeaseReply, reserved) == 88);
    assert!(REQUEST_UNITS == 4 && REPLY_UNITS == 24);
};

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[offset..offset + 4]);
    u32::from_ne_bytes(word)
}

impl LeaseRequest {
    /// Decodes a native-endian request; `None` unless `bytes` is exactly 16 long.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        (bytes.len() == REQUEST_SIZE).then(|| Self {
            major: bytes[0],
            minor: bytes[1],
            length: u16::from_ne_bytes([bytes[2], bytes[3]]),
            slot: u32_at(bytes, 4),
            lease: u32_at(bytes, 8),
            generation: u32_at(bytes, 12),
        })
    }

    /// The `[slot, lease, generation]` token this request names.
    pub fn token(&self) -> [u32; 3] {
        [self.slot, self.lease, self.generation]
    }
}

impl LeaseReply {
    /// An X11 reply header for `sequence` with the protocol version filled in.
    pub fn new(reply_type: u8, sequence: u16) -> Self {
        Self {
            kind: reply_type,
            sequence,
            length: REPLY_UNITS,
            version: VERSION,
            ..Self::default()
        }
    }

    /// Encodes the reply exactly as the C struct lies in memory (native-endian).
    pub fn to_bytes(&self) -> [u8; REPLY_SIZE] {
        let mut bytes = [0; REPLY_SIZE];
        bytes[0] = self.kind;
        bytes[1] = self.nfd;
        bytes[2..4].copy_from_slice(&self.sequence.to_ne_bytes());
        let words = [
            self.length,
            self.status,
            self.slot,
            self.lease,
            self.generation,
            self.width,
            self.height,
            self.fourcc,
            self.planes,
        ];
        let tail = self.strides.iter().chain(&self.offsets);
        let tail = tail.chain([&self.copied_pixels, &self.version]);
        let mut offset = 4;
        for word in &words {
            bytes[offset..offset + 4].copy_from_slice(&word.to_ne_bytes());
            offset += 4;
        }
        bytes[offset..offset + 8].copy_from_slice(&self.modifier.to_ne_bytes());
        offset += 8;
        for word in tail.chain(&self.reserved) {
            bytes[offset..offset + 4].copy_from_slice(&word.to_ne_bytes());
            offset += 4;
        }
        bytes
    }
}
