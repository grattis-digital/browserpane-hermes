// SPDX-License-Identifier: AGPL-3.0-only
//! Client-side support for the experimental BrowserPane GPU virtual display.
//!
//! This crate holds the frame-lease client (XCB extension requests, GLES
//! DMA-BUF import, exact comparison kernels) and thin RAII wrappers over the
//! X11/EGL calls used by the finite probes in `src/bin`. The Vulkan consumer
//! in `native/vulkan-lease` links the same library.
//!
//! The probes are test peers for a disposable display, not a stable API:
//! like their C predecessors they abort on the first failed check, and most
//! functions document those checks under `# Panics`. The release profile uses
//! `panic = "abort"` so a failed check ends the process with `SIGABRT`.

pub mod clock;
pub mod compare;
pub mod egl;
mod ffi;
pub mod gles;
mod gles_compute;
pub mod gpu_stats;
pub mod lease;
pub mod lease_wire;
pub mod painter;
pub mod process;
pub mod xcb_damage;
pub mod xdisplay;
pub mod xdraw;
pub mod ximage;
pub mod xpresent;

/// X11 core protocol error codes checked by the negative lease requests.
pub mod xerror {
    pub const REQUEST: u8 = 1;
    pub const VALUE: u8 = 2;
    pub const ACCESS: u8 = 10;
    pub const LENGTH: u8 = 16;
}
