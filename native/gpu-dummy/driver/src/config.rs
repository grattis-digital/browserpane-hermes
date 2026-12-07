// SPDX-License-Identifier: AGPL-3.0-only
//! The only environment reads of the module. No variable can select the
//! software fixture or relax the V3D requirement.

use bpane_gpu_dummy::pacing::{InvalidPacing, PacingConfig};
use bpane_gpu_dummy::policy::{
    InvalidRefresh, LeaseLayout, Refresh, lease_is_enabled, refresh_override,
};
use std::os::unix::ffi::OsStrExt;

/// `BPANE_GPU_LEASE=1` enables the frame-lease extension.
pub(crate) fn lease_enabled() -> bool {
    let value = std::env::var_os("BPANE_GPU_LEASE");
    lease_is_enabled(value.as_deref().map(OsStrExt::as_bytes))
}

/// `BPANE_GPU_LEASE_LAYOUT`: unset or `legacy`, or `uif`; anything else is
/// `None` and fails the acquire instead of silently choosing a layout.
pub(crate) fn lease_layout() -> Option<LeaseLayout> {
    let value = std::env::var_os("BPANE_GPU_LEASE_LAYOUT");
    LeaseLayout::parse(value.as_deref().map(OsStrExt::as_bytes))
}

/// `BPANE_GPU_REFRESH_HZ`: unset or `60` reports modes as requested; a whole
/// rate from 10 to 59 is advertised instead; `auto` advertises 60 Hz up to
/// 1280x720 pixels and 30 Hz above. Anything else fails `PreInit`.
pub(crate) fn refresh() -> Result<Refresh, InvalidRefresh> {
    let value = std::env::var_os("BPANE_GPU_REFRESH_HZ");
    refresh_override(value.as_deref().map(OsStrExt::as_bytes))
}

/// `BPANE_GPU_PRESENT_PACING`: unset or `0` delivers Present events on their
/// ticks; `1` paces them by the lease consumer, holding one for at most
/// `BPANE_GPU_PRESENT_HOLD_MS` (20 to 500, 100 when unset). Anything else
/// fails `PreInit`.
pub(crate) fn pacing() -> Result<Option<PacingConfig>, InvalidPacing> {
    let pacing = std::env::var_os("BPANE_GPU_PRESENT_PACING");
    let hold = std::env::var_os("BPANE_GPU_PRESENT_HOLD_MS");
    PacingConfig::parse(
        pacing.as_deref().map(OsStrExt::as_bytes),
        hold.as_deref().map(OsStrExt::as_bytes),
    )
}
