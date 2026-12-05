//! Pure accept/reject decisions the driver applies to untrusted or external input.

use crate::geometry::geometry;

/// Largest physical dimension RandR may report, in millimetres.
const MAX_MILLIMETRES: u32 = 32767;

/// Whether a RandR mode is an in-bounds progressive mode refreshing at 59–61 Hz.
/// Arbitrary accepted modelines never change the fixed 60 Hz Present clock.
pub fn mode_is_supported(
    width: u16,
    height: u16,
    h_total: u16,
    v_total: u16,
    dot_clock: u32,
    interlaced_or_doublescan: bool,
) -> bool {
    let period = u64::from(h_total) * u64::from(v_total);
    geometry(u32::from(width), u32::from(height)).is_some()
        && h_total >= width
        && v_total >= height
        && (period * 59..=period * 61).contains(&u64::from(dot_clock))
        && !interlaced_or_doublescan
}

/// Whether a RandR screen-size request has in-bounds pixels and millimetres.
pub fn screen_size_is_supported(width: u16, height: u16, mm_width: u32, mm_height: u32) -> bool {
    geometry(u32::from(width), u32::from(height)).is_some()
        && (1..=MAX_MILLIMETRES).contains(&mm_width)
        && (1..=MAX_MILLIMETRES).contains(&mm_height)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Whether a `GL_RENDERER` string names hardware V3D rather than a software
/// rasterizer. Necessary for the GPU driver, not proof that every draw is GPU-only.
pub fn renderer_is_v3d(renderer: &[u8]) -> bool {
    contains(renderer, b"V3D") && !contains(renderer, b"llvmpipe")
}

/// `BPANE_GPU_LEASE`: the frame-lease extension is enabled only by exactly `1`.
pub fn lease_is_enabled(value: Option<&[u8]>) -> bool {
    value == Some(b"1")
}

/// Snapshot allocation selected by `BPANE_GPU_LEASE_LAYOUT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseLayout {
    /// Ordinary glamor texture; the default when the variable is unset.
    Legacy,
    /// Explicitly negotiated Broadcom UIF buffer with V3DV readahead padding.
    Uif,
}

impl LeaseLayout {
    /// Parses the variable's value; any other spelling is rejected, not defaulted.
    pub fn parse(value: Option<&[u8]>) -> Option<Self> {
        match value {
            None | Some(b"legacy") => Some(Self::Legacy),
            Some(b"uif") => Some(Self::Uif),
            Some(_) => None,
        }
    }
}
