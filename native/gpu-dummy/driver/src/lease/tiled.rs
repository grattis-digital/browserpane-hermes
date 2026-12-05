// SPDX-License-Identifier: AGPL-3.0-only
//! Opt-in UIF snapshot pixmaps.
//!
//! Headless capture is not scanout. A generic scanout allocation can force a
//! linear BO on V3D and a full shadow-texture refresh on every sampler dispatch.
//! This path explicitly negotiates UIF without any scanout/master device. No
//! private Xorg layouts or Mesa allocation internals are accessed.

use super::buffer::padded_bo;
use crate::screen::Screen;
use crate::sys;
use crate::xorg::{self, TRUE};
use core::ffi::{CStr, c_int};
use core::ptr::null_mut;

const BITS_PER_PIXEL: c_int = 32;

fn fail(screen: Screen, line: &CStr) -> sys::PixmapPtr {
    xorg::log(screen.index(), sys::X_ERROR, line);
    null_mut()
}

/// A cleared-by-caller pixmap of `width` by `height` backed by a padded UIF
/// buffer, or null with a `BPANE_UIF_ALLOC` diagnostic.
pub(super) fn tiled_pixmap(screen: Screen, width: u32, height: u32) -> sys::PixmapPtr {
    // SAFETY: the live glamor screen yields null or its live GBM device.
    let gbm = unsafe { sys::glamor_egl_get_gbm_device(screen.raw()) };
    if gbm.is_null() {
        return fail(screen, c"BPANE_UIF_ALLOC no GBM device");
    }
    // SAFETY: `gbm` is the screen's live GBM device.
    let Some(bo) = (unsafe { padded_bo(gbm, width, height) }) else {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        let text = format!("BPANE_UIF_ALLOC GBM failed errno={errno}");
        xorg::log_text(screen.index(), sys::X_ERROR, text);
        return null_mut();
    };
    if !bo.is_single_plane_uif() {
        let (modifier, planes) = (bo.modifier(), bo.plane_count());
        let text = format!("BPANE_UIF_ALLOC unexpected modifier={modifier:016x} planes={planes}");
        xorg::log_text(screen.index(), sys::X_ERROR, text);
        return null_mut();
    }
    let (Ok(width), Ok(height), Ok(stride)) = (
        c_int::try_from(width),
        c_int::try_from(height),
        c_int::try_from(bo.stride()),
    ) else {
        return fail(screen, c"BPANE_UIF_ALLOC pixmap header/import failed");
    };
    let pixmap = screen.create_pixmap(0, 0, 0);
    if pixmap.is_null() {
        return fail(screen, c"BPANE_UIF_ALLOC pixmap failed");
    }
    let depth = c_int::from(screen.root_depth());
    // glamor_get_pixmap_texture only admits GLAMOR_TEXTURE_ONLY; it returns zero
    // for a valid imported GLAMOR_TEXTURE_DRM pixmap. Trust the public
    // textured-import result here, not that internal-texture accessor.
    // SAFETY: `pixmap` is a fresh header-only pixmap of this screen and `bo` is
    // live for the call; this function's own reference is dropped on return.
    let imported = unsafe {
        (*screen.raw()).ModifyPixmapHeader.is_some_and(|modify| {
            modify(
                pixmap,
                width,
                height,
                depth,
                BITS_PER_PIXEL,
                stride,
                null_mut(),
            ) != 0
        }) && sys::glamor_egl_create_textured_pixmap_from_gbm_bo(pixmap, bo.as_ptr(), TRUE) != 0
    };
    if !imported {
        // SAFETY: `pixmap` was created above and is owned here.
        unsafe { screen.destroy_pixmap(pixmap) };
        return fail(screen, c"BPANE_UIF_ALLOC pixmap header/import failed");
    }
    pixmap
}
