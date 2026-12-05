// SPDX-License-Identifier: AGPL-3.0-only
//! The only environment reads of the module. Neither variable can select the
//! software fixture or relax the V3D requirement.

use bpane_gpu_dummy::policy::{LeaseLayout, lease_is_enabled};
use std::os::unix::ffi::OsStrExt;

/// `BPANE_GPU_LEASE=1` enables the frame-lease extension.
pub(super) fn enabled() -> bool {
    let value = std::env::var_os("BPANE_GPU_LEASE");
    lease_is_enabled(value.as_deref().map(OsStrExt::as_bytes))
}

/// `BPANE_GPU_LEASE_LAYOUT`: unset or `legacy`, or `uif`; anything else is
/// `None` and fails the acquire instead of silently choosing a layout.
pub(super) fn layout() -> Option<LeaseLayout> {
    let value = std::env::var_os("BPANE_GPU_LEASE_LAYOUT");
    LeaseLayout::parse(value.as_deref().map(OsStrExt::as_bytes))
}
