// SPDX-License-Identifier: AGPL-3.0-only
//! DRI3: Mesa/glamor own buffer import/export, formats and modifiers; this
//! driver owns only which device file a client receives.

use crate::preinit::open_render_node;
use crate::screen::Screen;
use crate::state::ScreenPrivate;
use crate::sys;
use crate::xorg::{BAD_ALLOC, BAD_MATCH, SUCCESS};
use core::ffi::c_int;
use std::fs::File;
use std::os::fd::IntoRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};

const DRI3_SCREEN_INFO_VERSION: u32 = 2;

/// Whether `opened` is a character device with the same device number as the
/// server's own render node.
fn same_device(opened: &File, server: Option<&File>) -> bool {
    let (Ok(opened), Some(Ok(server))) = (opened.metadata(), server.map(File::metadata)) else {
        return false;
    };
    opened.file_type().is_char_device() && opened.rdev() == server.rdev()
}

unsafe extern "C" fn open_client(
    _client: sys::ClientPtr,
    raw: sys::ScreenPtr,
    provider: sys::RRProviderPtr,
    output: *mut c_int,
) -> c_int {
    if !provider.is_null() {
        return BAD_MATCH;
    }
    // A fresh open gives each DRI3 client a separate DRM file context; dup()
    // would share the server's. Never authenticate a primary/KMS device here.
    let Ok(node) = open_render_node() else {
        return BAD_ALLOC;
    };
    // SAFETY: DRI3 passes this driver's live screen.
    let private = unsafe { Screen::from_raw(raw) }.and_then(Screen::private);
    let matches =
        private.is_some_and(|private| same_device(&node, private.state.borrow().render.as_ref()));
    if !matches {
        return BAD_MATCH;
    }
    // SAFETY: DRI3 passes a writable descriptor slot and takes ownership of it.
    unsafe { *output = node.into_raw_fd() };
    SUCCESS
}

/// The constant DRI3 callback table: glamor's standard implementations plus
/// this driver's `open_client`.
pub(crate) fn info() -> sys::dri3_screen_info_rec {
    sys::dri3_screen_info_rec {
        version: DRI3_SCREEN_INFO_VERSION,
        open_client: Some(open_client),
        pixmap_from_fd: Some(sys::glamor_pixmap_from_fd),
        pixmap_from_fds: Some(sys::glamor_pixmap_from_fds),
        fd_from_pixmap: Some(sys::glamor_fd_from_pixmap),
        fds_from_pixmap: Some(sys::glamor_fds_from_pixmap),
        get_formats: Some(sys::glamor_get_formats),
        get_modifiers: Some(sys::glamor_get_modifiers),
        get_drawable_modifiers: Some(sys::glamor_get_drawable_modifiers),
        ..Default::default()
    }
}

pub(crate) fn init(screen: Screen, private: &ScreenPrivate) -> bool {
    // SAFETY: the screen is live and the table lives in the private, which
    // outlives the screen.
    unsafe { sys::dri3_screen_init(screen.raw(), private.dri3_info()) != 0 }
}
