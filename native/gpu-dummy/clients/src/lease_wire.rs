// SPDX-License-Identifier: AGPL-3.0-only
//! Client-facing names for the `BPANE-GPU-LEASE` wire format.
//!
//! The layout itself has one definition, `bpane_gpu_dummy::lease_wire`, shared
//! with the Xorg driver; nothing is redeclared here. Experimental,
//! native-endian, local X11 only: every request is exactly 16 bytes and every
//! reply exactly 128 bytes.

pub use bpane_gpu_dummy::lease_wire::{
    LeaseReply, LeaseRequest, NAME as LEASE_NAME, VERSION as LEASE_VERSION,
};

/// Minor opcode: report capabilities without taking a slot.
pub const OP_QUERY: u8 = bpane_gpu_dummy::lease_wire::opcode::QUERY;
/// Minor opcode: export the next immutable snapshot with its DMA-BUF and fence.
pub const OP_ACQUIRE: u8 = bpane_gpu_dummy::lease_wire::opcode::ACQUIRE;
/// Minor opcode: return a previously acquired slot.
pub const OP_RELEASE: u8 = bpane_gpu_dummy::lease_wire::opcode::RELEASE;

/// Reply status: a frame was exported.
pub const STATUS_OK: u32 = bpane_gpu_dummy::lease_wire::status::OK;
/// Reply status: every slot of the requested class is still held.
pub const STATUS_BUSY: u32 = bpane_gpu_dummy::lease_wire::status::BUSY;
/// Reply status: leases are not available on this display.
pub const STATUS_UNAVAILABLE: u32 = bpane_gpu_dummy::lease_wire::status::UNAVAILABLE;

#[cfg(test)]
#[path = "lease_wire_tests.rs"]
mod tests;
