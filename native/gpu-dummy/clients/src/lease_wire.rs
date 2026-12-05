// SPDX-License-Identifier: AGPL-3.0-only
//! Client-side copy of the `BPANE-GPU-LEASE` wire layout and the V3D buffer UAPI.
//!
//! Experimental, native-endian, local X11 only. The Xorg driver owns the
//! authoritative definition (`abi/lease-wire.h`, `abi/v3d-buffer-uapi.h`);
//! these structs must keep identical sizes and field offsets. Every request is
//! exactly 16 bytes and every reply exactly 128 bytes.

use std::ffi::CStr;
use std::mem::{offset_of, size_of};

/// X11 extension name announced by the driver.
pub const LEASE_NAME: &CStr = c"BPANE-GPU-LEASE";
/// Protocol version carried in every reply.
pub const LEASE_VERSION: u32 = 1;

/// Minor opcode: report capabilities without taking a slot.
pub const OP_QUERY: u8 = 0;
/// Minor opcode: export the next immutable snapshot with its DMA-BUF and fence.
pub const OP_ACQUIRE: u8 = 1;
/// Minor opcode: return a previously acquired slot.
pub const OP_RELEASE: u8 = 2;

/// Reply status: a frame was exported.
pub const STATUS_OK: u32 = 0;
/// Reply status: every slot of the requested class is still held.
pub const STATUS_BUSY: u32 = 1;
/// Reply status: leases are not available on this display.
pub const STATUS_UNAVAILABLE: u32 = 2;

/// Fixed 16-byte extension request.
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

/// Fixed 128-byte extension reply.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseReply {
    pub response_type: u8,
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
    pub strides: [u32; 4],
    pub offsets: [u32; 4],
    pub copied_pixels: u32,
    pub version: u32,
    pub reserved: [u32; 10],
}

const _: () = assert!(size_of::<LeaseRequest>() == 16, "request ABI");
const _: () = assert!(size_of::<LeaseReply>() == 128, "reply ABI");
const _: () = assert!(offset_of!(LeaseRequest, slot) == 4);
const _: () = assert!(offset_of!(LeaseRequest, generation) == 12);
const _: () = assert!(offset_of!(LeaseReply, status) == 8);
const _: () = assert!(offset_of!(LeaseReply, fourcc) == 32);
const _: () = assert!(offset_of!(LeaseReply, modifier) == 40, "modifier offset");
const _: () = assert!(offset_of!(LeaseReply, strides) == 48);
const _: () = assert!(offset_of!(LeaseReply, offsets) == 64);
const _: () = assert!(
    offset_of!(LeaseReply, copied_pixels) == 80,
    "copy count offset"
);
const _: () = assert!(offset_of!(LeaseReply, reserved) == 88, "reserved offset");

impl LeaseRequest {
    /// Native-endian wire bytes.
    pub fn to_bytes(&self) -> [u8; 16] {
        // SAFETY: `LeaseRequest` is `repr(C)`, 16 bytes of plain integers with
        // no padding (asserted above), so every byte is initialized.
        unsafe { std::mem::transmute::<Self, [u8; 16]>(*self) }
    }
}

impl LeaseReply {
    /// Native-endian wire bytes.
    pub fn to_bytes(&self) -> [u8; 128] {
        // SAFETY: `LeaseReply` is `repr(C)`, 128 bytes of plain integers with
        // no padding (asserted above), so every byte is initialized.
        unsafe { std::mem::transmute::<Self, [u8; 128]>(*self) }
    }

    /// Decodes a complete native-endian reply.
    pub fn from_bytes(bytes: &[u8; 128]) -> Self {
        // SAFETY: every bit pattern is a valid `LeaseReply`; sizes are equal.
        unsafe { std::mem::transmute::<[u8; 128], Self>(*bytes) }
    }
}

/// Minimal public V3D allocation UAPI (`struct drm_v3d_create_bo`).
///
/// Derived from Mesa 25.0.7 `include/drm-uapi/v3d_drm.h`, Copyright © 2014-2018
/// Broadcom, MIT licensed; see `abi/v3d-buffer-uapi.h` for the retained notice.
/// No command submission, CPU mapping or private Mesa ABI is described here.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct V3dCreateBo {
    pub size: u32,
    pub flags: u32,
    pub handle: u32,
    pub offset: u32,
}

const _: () = assert!(size_of::<V3dCreateBo>() == 16, "V3D BO UAPI size");
const _: () = assert!(offset_of!(V3dCreateBo, handle) == 8, "V3D BO UAPI handle");

/// `DRM_IOWR(DRM_COMMAND_BASE + 0x02, struct drm_v3d_create_bo)`.
pub const V3D_IOCTL_CREATE_BO: u64 = (3 << 30) | (16 << 16) | (0x64 << 8) | (0x40 + 0x02);

const _: () = assert!(V3D_IOCTL_CREATE_BO == 0xc010_6442);

#[cfg(test)]
#[path = "lease_wire_tests.rs"]
mod tests;
