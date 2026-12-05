// SPDX-License-Identifier: AGPL-3.0-only
//! Root pixmap replacement for initial publication and RandR resize. Glamor owns
//! allocation and modifiers and submits copies on its own context; the root is
//! never mapped through a CPU shadow and this is not a scanout flip.

use crate::screen::{Screen, pixmap_size};
use crate::xorg::FALSE;
use crate::{TEST_SOFTWARE, lease, sys};
use bpane_gpu_dummy::geometry::geometry;
use core::ffi::{c_int, c_uint, c_void};
use core::ptr::null_mut;

unsafe extern "C" fn replace_window(window: sys::WindowPtr, old: *mut c_void) -> c_int {
    // SAFETY: TraverseTree passes each live window of the root's tree; its
    // screen is live and the hooks are that screen's own.
    unsafe {
        let screen = (*window).drawable.pScreen;
        if let (Some(get), Some(set), Some(root)) = (
            (*screen).GetWindowPixmap,
            (*screen).SetWindowPixmap,
            (*screen).GetScreenPixmap,
        ) {
            if get(window) == old.cast() {
                set(window, root(screen));
            }
        }
    }
    sys::WT_WALKCHILDREN as c_int
}

/// Clears `fresh` and copies the overlapping area of `old` into it.
///
/// # Safety
/// `fresh` must be a live, unpublished pixmap of `screen` at least `width` by
/// `height` large; `old` must be null or the live current root pixmap.
unsafe fn clear_and_copy(
    screen: Screen,
    old: sys::PixmapPtr,
    fresh: sys::PixmapPtr,
    width: u16,
    height: u16,
) -> bool {
    // SAFETY: the scratch GC is validated against `fresh` before use and freed on
    // every path; both drawables are live per the contract and are disjoint.
    unsafe {
        let gc = sys::GetScratchGC(c_uint::from(screen.root_depth()), screen.raw());
        if gc.is_null() {
            return false;
        }
        let mut values = [
            sys::ChangeGCVal { val: 0 },
            sys::ChangeGCVal {
                val: FALSE as sys::CARD32,
            },
        ];
        let mask = sys::GCForeground | sys::GCGraphicsExposures;
        sys::ChangeGC(null_mut(), gc, mask, values.as_mut_ptr());
        let target = &raw mut (*fresh).drawable;
        sys::ValidateGC(target, gc);
        // Read the ops only now: layers such as damage install theirs when a
        // GC is first validated.
        let (Some(fill), Some(copy)) = ((*(*gc).ops).PolyFillRect, (*(*gc).ops).CopyArea) else {
            sys::FreeScratchGC(gc);
            return false;
        };
        // Clear before publication; never reveal recycled GPU memory after resize.
        let mut everything = sys::xRectangle {
            x: 0,
            y: 0,
            width,
            height,
        };
        fill(target, gc, 1, &mut everything);
        if !screen.root_window().is_null() && !old.is_null() {
            let (old_width, old_height) = pixmap_size(old);
            let copy_width = old_width.min(u32::from(width)) as c_int;
            let copy_height = old_height.min(u32::from(height)) as c_int;
            let source = &raw mut (*old).drawable;
            copy(source, target, gc, 0, 0, copy_width, copy_height, 0, 0);
        }
        sys::FreeScratchGC(gc);
    }
    true
}

/// Replaces the root pixmap with a cleared one of exactly `width` by `height`,
/// preserving the overlapping area. On failure the current root is untouched.
pub(crate) fn replace_root(screen: Screen, width: u32, height: u32) -> bool {
    let (Some(_), Ok(width16), Ok(height16)) = (
        geometry(width, height),
        u16::try_from(width),
        u16::try_from(height),
    ) else {
        return false;
    };
    let old = screen.root_pixmap();
    let usage = if TEST_SOFTWARE {
        0
    } else {
        sys::GLAMOR_CREATE_NO_LARGE
    };
    let fresh = screen.create_pixmap(width, height, usage);
    if fresh.is_null() {
        return false;
    }
    // SAFETY: `fresh` was just created for this screen and is owned here until
    // published; `old` is null or the live root. On failure `fresh` is destroyed
    // and the published root has not been touched.
    unsafe {
        let textured = TEST_SOFTWARE || sys::glamor_get_pixmap_texture(fresh) != 0;
        if !textured || !clear_and_copy(screen, old, fresh, width16, height16) {
            screen.destroy_pixmap(fresh);
            return false;
        }
        let Some(publish) = (*screen.raw()).SetScreenPixmap else {
            screen.destroy_pixmap(fresh);
            return false;
        };
        publish(fresh);
        let root = screen.root_window();
        if !root.is_null() {
            sys::TraverseTree(root, Some(replace_window), old.cast());
        }
    }
    // SAFETY: `fresh` is now the published root. The screen and its windows
    // reference it, so the screen's former reference to `old` is dropped.
    unsafe {
        lease::root_replaced(screen, fresh);
        if !old.is_null() {
            screen.destroy_pixmap(old);
        }
    }
    true
}
