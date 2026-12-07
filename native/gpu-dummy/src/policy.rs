//! Pure accept/reject decisions the driver applies to untrusted or external input.

use crate::geometry::geometry;

/// Largest physical dimension RandR may report, in millimetres.
const MAX_MILLIMETRES: u32 = 32767;

/// The refresh the driver advertises unless `BPANE_GPU_REFRESH_HZ` lowers it.
pub const NATIVE_REFRESH_HZ: u32 = 60;
/// Lowest refresh the override accepts, in hertz.
const MIN_REFRESH_HZ: u32 = 10;

/// Whether a mode's active size, totals and scan type are acceptable.
fn mode_shape_is_supported(
    width: u16,
    height: u16,
    h_total: u16,
    v_total: u16,
    interlaced_or_doublescan: bool,
) -> bool {
    geometry(u32::from(width), u32::from(height)).is_some()
        && h_total >= width
        && v_total >= height
        && !interlaced_or_doublescan
}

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
    mode_shape_is_supported(width, height, h_total, v_total, interlaced_or_doublescan)
        && (period * 59..=period * 61).contains(&u64::from(dot_clock))
}

/// `BPANE_GPU_REFRESH_HZ` is neither `auto` nor a whole rate from 10 to 60.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidRefresh;

/// With `auto`, the largest mode in pixels still advertised at 60 Hz.
pub const AUTO_FULL_RATE_MAX_PIXELS: u32 = 1280 * 720;
/// With `auto`, the rate advertised for every larger mode.
pub const AUTO_LARGE_MODE_HZ: u32 = 30;

/// Refresh the driver advertises, selected by `BPANE_GPU_REFRESH_HZ`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Refresh {
    /// Unset or `60`: modes are reported exactly as requested.
    #[default]
    Native,
    /// A whole rate from 10 to 59: every mode is reported retimed to it.
    Fixed(u32),
    /// `auto`: every mode is reported retimed, to 60 Hz up to
    /// [`AUTO_FULL_RATE_MAX_PIXELS`] and to [`AUTO_LARGE_MODE_HZ`] above.
    BySize,
}

impl Refresh {
    /// The rate a mode of this active size is reported at, or `None` if it
    /// is reported as requested.
    ///
    /// `auto` retimes a 60 Hz mode too: the driver's copy then replaces the
    /// output's mode list, which is what tells clients to read the rate again.
    pub fn for_size(self, width: u16, height: u16) -> Option<u32> {
        match self {
            Self::Native => None,
            Self::Fixed(hz) => Some(hz),
            Self::BySize if u32::from(width) * u32::from(height) > AUTO_FULL_RATE_MAX_PIXELS => {
                Some(AUTO_LARGE_MODE_HZ)
            }
            Self::BySize => Some(NATIVE_REFRESH_HZ),
        }
    }
}

/// Advertised refresh selected by `BPANE_GPU_REFRESH_HZ`.
///
/// Unset or `60` is [`Refresh::Native`], a whole rate from 10 to 59
/// [`Refresh::Fixed`] and `auto` [`Refresh::BySize`].
///
/// # Errors
/// Any other spelling is rejected, not defaulted.
pub fn refresh_override(value: Option<&[u8]>) -> Result<Refresh, InvalidRefresh> {
    // Exactly two decimal digits: no sign, space, leading zero or suffix.
    let rate = match value {
        None => return Ok(Refresh::Native),
        Some(b"auto") => return Ok(Refresh::BySize),
        Some([tens @ b'1'..=b'9', ones @ b'0'..=b'9']) => {
            u32::from(tens - b'0') * 10 + u32::from(ones - b'0')
        }
        Some(_) => return Err(InvalidRefresh),
    };
    if !(MIN_REFRESH_HZ..=NATIVE_REFRESH_HZ).contains(&rate) {
        return Err(InvalidRefresh);
    }
    Ok(if rate == NATIVE_REFRESH_HZ {
        Refresh::Native
    } else {
        Refresh::Fixed(rate)
    })
}

/// Dot clock at which a mode with these totals refreshes at exactly `hz`.
pub fn retimed_dot_clock(h_total: u16, v_total: u16, hz: u32) -> Option<u32> {
    (u32::from(h_total) * u32::from(v_total))
        .checked_mul(hz)
        .filter(|clock| *clock != 0)
}

/// Whether a RandR mode is the driver's own copy of an acceptable mode,
/// retimed to refresh at exactly `hz`.
pub fn mode_is_retimed(
    width: u16,
    height: u16,
    h_total: u16,
    v_total: u16,
    dot_clock: u32,
    interlaced_or_doublescan: bool,
    hz: u32,
) -> bool {
    mode_shape_is_supported(width, height, h_total, v_total, interlaced_or_doublescan)
        && retimed_dot_clock(h_total, v_total, hz) == Some(dot_clock)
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
