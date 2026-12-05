// SPDX-License-Identifier: AGPL-3.0-only
//! Default-off Vulkan compute consumer for BrowserPane GPU frame leases.
//!
//! The `vulkan-probe` binary (installed as `bpane-vulkan-probe`) is built from
//! these modules: the diff/compact/gather pipeline and its stack audit, the
//! GPU tail encoder with its receiving-side oracle, the live listener and
//! worker, and the optional hardware video region.
//!
//! Only the llvmpipe (`--software`) paths and the process supervision are
//! exercised by the build; every V3D, DMA-BUF lease and V4L2 path needs
//! Raspberry Pi hardware.

pub mod audit;
pub mod fixture;
pub mod live;
pub mod macros;
pub mod oracle;
pub mod pipeline;
pub mod tail;
pub mod video;
