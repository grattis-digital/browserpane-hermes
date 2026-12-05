// SPDX-License-Identifier: AGPL-3.0-only
//! Typed spellings of SDK constants, logging, and the header `static inline`
//! functions and macros that have no linkable symbol. Each reimplementation
//! mirrors the definition read in the installed header and uses only layouts
//! from `sys`:
//!
//! - `dixLookupPrivate`, `dixGetPrivate`, `dixGetPrivateAddr` (`privates.h`)
//! - `rrGetScrPriv` (`randrstr.h`, a macro over `dixLookupPrivate`)
//! - `RegionNumRects`, `RegionRects`, `RegionExtents` (`regionstr.h`)
//! - `EGL_NO_DISPLAY`, `EGL_NO_SYNC_KHR` (pointer-cast macros; their values are
//!   captured by clang in `build.rs`, only the comparison is written here)

use crate::sys;
use core::ffi::{CStr, c_int, c_void};
use std::ffi::CString;

pub(crate) const TRUE: sys::Bool = sys::TRUE as sys::Bool;
pub(crate) const FALSE: sys::Bool = sys::FALSE as sys::Bool;
pub(crate) const SUCCESS: c_int = sys::Success as c_int;
pub(crate) const BAD_REQUEST: c_int = sys::BadRequest as c_int;
pub(crate) const BAD_VALUE: c_int = sys::BadValue as c_int;
pub(crate) const BAD_MATCH: c_int = sys::BadMatch as c_int;
pub(crate) const BAD_ACCESS: c_int = sys::BadAccess as c_int;
pub(crate) const BAD_ALLOC: c_int = sys::BadAlloc as c_int;
pub(crate) const BAD_LENGTH: c_int = sys::BadLength as c_int;

/// Largest fragmented damage region walked box by box; beyond it the extents
/// are used so one callback's work stays bounded.
const MAX_DAMAGE_BOXES: usize = 1024;

pub(crate) fn x_bool(value: bool) -> sys::Bool {
    if value { TRUE } else { FALSE }
}

/// `xf86DrvMsg`: one driver log line at the default verbosity.
pub(crate) fn log(screen_index: c_int, kind: sys::MessageType, line: &CStr) {
    // SAFETY: the format consumes exactly the one NUL-terminated string passed;
    // Xorg copies it before returning and is on its main thread (crate invariant).
    unsafe { sys::xf86DrvMsg(screen_index, kind, c"%s\n".as_ptr(), line.as_ptr()) }
}

/// `xf86DrvMsgVerb` at verbosity 0: also reaches stderr with default settings.
pub(crate) fn log_always(screen_index: c_int, kind: sys::MessageType, line: &CStr) {
    // SAFETY: as in `log`.
    unsafe { sys::xf86DrvMsgVerb(screen_index, kind, 0, c"%s\n".as_ptr(), line.as_ptr()) }
}

/// Logs text formatted in Rust; it is passed as data, never as a C format.
pub(crate) fn log_text(screen_index: c_int, kind: sys::MessageType, text: String) {
    if let Ok(line) = CString::new(text) {
        log(screen_index, kind, &line);
    }
}

/// `dixLookupPrivate`. The header asserts `key->initialized`; an uninitialized
/// key yields null here so the caller fails its own initialization instead.
///
/// # Safety
/// `privates` must point to the `devPrivates` field of a live Xorg object and
/// `key` to the registered key for that object type.
pub(crate) unsafe fn lookup_private(
    privates: *mut *mut sys::PrivateRec,
    key: *const sys::DevPrivateKeyRec,
) -> *mut c_void {
    // SAFETY: both pointers are live per the contract; `offset` was assigned by
    // Xorg for this object type, so the address stays inside the private block.
    unsafe {
        if (*key).initialized == 0 {
            return core::ptr::null_mut();
        }
        let address = (*privates).cast::<u8>().offset((*key).offset as isize);
        if (*key).size != 0 {
            address.cast()
        } else {
            *address.cast::<*mut c_void>()
        }
    }
}

/// `rrGetScrPriv`.
///
/// # Safety
/// `screen` must be a live `ScreenRec` after `RRScreenInit` succeeded for it.
pub(crate) unsafe fn rr_screen_private(screen: sys::ScreenPtr) -> *mut sys::rrScrPrivRec {
    // SAFETY: `rrPrivKeyRec` is the RandR extension's screen key exported by the
    // server; the screen is live per the contract.
    unsafe { lookup_private(&raw mut (*screen).devPrivates, &raw const sys::rrPrivKeyRec) }.cast()
}

/// `RegionRects`/`RegionNumRects`, or `RegionExtents` as a single box when the
/// region is fragmented beyond `MAX_DAMAGE_BOXES`.
///
/// # Safety
/// `region` must be a live, well-formed region for the duration of `'a`.
pub(crate) unsafe fn bounded_boxes<'a>(region: sys::RegionPtr) -> &'a [sys::BoxRec] {
    // SAFETY: a region with `data` stores `numRects` boxes directly after the
    // data header; without it the extents are the only box (regionstr.h).
    unsafe {
        let extents = core::slice::from_ref(&(*region).extents);
        let data = (*region).data;
        if data.is_null() {
            return extents;
        }
        match usize::try_from((*data).numRects) {
            Ok(count) if count <= MAX_DAMAGE_BOXES => {
                core::slice::from_raw_parts(data.add(1).cast::<sys::BoxRec>(), count)
            }
            _ => extents,
        }
    }
}

/// `display == EGL_NO_DISPLAY`.
pub(crate) fn is_no_display(display: sys::EGLDisplay) -> bool {
    display.addr() == sys::BP_EGL_NO_DISPLAY
}

/// `sync == EGL_NO_SYNC_KHR`.
pub(crate) fn is_no_sync(sync: sys::EGLSyncKHR) -> bool {
    sync.addr() == sys::BP_EGL_NO_SYNC_KHR
}
