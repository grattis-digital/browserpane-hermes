// SPDX-License-Identifier: AGPL-3.0-only
//! Experimental Xorg DDX module `bpane_drv.so` for Xorg video ABI 25: one
//! render-node virtual display without DRM master, KMS or hardware input.
//!
//! This crate is the thin callback-facing shell. Policy (geometry, the Present
//! clock, lease slots, the lease wire format) lives in the dependency-free
//! `bpane-gpu-dummy` crate and is used through its safe API.
//!
//! Invariants every `unsafe` block here relies on:
//!
//! - Xorg invokes all module entry points and callbacks on its single main
//!   thread; this crate starts no thread and has no signal handler.
//! - Xorg structure layouts and constants come only from `sys`, generated at
//!   build time from the installed SDK headers. The few header inlines that had
//!   to be reimplemented are in `xorg` and say which definition they mirror.
//! - Rust-owned state is reached through opaque pointers that Xorg stores. It is
//!   allocated in `PreInit`, released in `FreeScreen`, and its `RefCell` borrows
//!   never span a call into Xorg, so reentrant callbacks cannot alias it.

mod config;
mod dri3;
mod lease;
mod module;
mod preinit;
mod present;
mod randr;
mod root;
mod screen;
mod state;
mod surface;
mod sys;
mod xorg;

/// Selects the software fixture. It is a Cargo feature, so the real driver has
/// no environment variable, option or file that could enable it at run time.
pub(crate) const TEST_SOFTWARE: bool = cfg!(feature = "test-software");

/// Fixed container alias; deliberately not an arbitrary option or file path.
pub(crate) const RENDER_NODE: &str = "/dev/bpane-render";
