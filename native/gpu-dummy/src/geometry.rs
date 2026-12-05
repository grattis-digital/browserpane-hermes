//! Root-pixmap bounds shared by mode validation, resize and allocation.

/// Returns `(stride, bytes)` for a 32-bit root of exactly `width`×`height`, or
/// `None` outside 32–8192 pixels per axis or above the 64 MiB allocation
/// ceiling. Dimensions can be exact, not CVT-rounded.
pub fn geometry(width: u32, height: u32) -> Option<(u32, u64)> {
    if !(32..=8192).contains(&width) || !(32..=8192).contains(&height) {
        return None;
    }
    let stride = width.checked_mul(4)?;
    let bytes = u64::from(stride).checked_mul(u64::from(height))?;
    (bytes <= 64 * 1024 * 1024).then_some((stride, bytes))
}
