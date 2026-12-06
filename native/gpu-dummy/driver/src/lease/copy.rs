// SPDX-License-Identifier: AGPL-3.0-only
//! Snapshot export: copy accumulated damage from the root into a leased slot
//! on the GPU and describe the slot as DMA-BUF planes plus a completion fence.
//! No `glFinish`, CPU map or pixel readback.

use super::buffer::{Bo, owned_fd};
use super::{CaptureCell, tiled};
use crate::screen::{Screen, pixmap_size};
use crate::xorg::{self, FALSE};
use crate::{config, sys};
use bpane_gpu_dummy::lease_wire::{LeaseReply, MAX_PLANES};
use bpane_gpu_dummy::policy::LeaseLayout;
use core::ffi::{c_int, c_uint};
use core::ptr::null_mut;
use std::os::fd::OwnedFd;

/// Plane descriptors followed by one completion fence.
pub(super) type ExportFds = [Option<OwnedFd>; MAX_PLANES + 1];

/// Allocates and clears a snapshot pixmap matching `root`.
///
/// # Safety
/// `root` must be the live root pixmap of `screen`.
unsafe fn create_snapshot(screen: Screen, root: sys::PixmapPtr) -> sys::PixmapPtr {
    let Some(layout) = config::lease_layout() else {
        return null_mut();
    };
    // SAFETY: live per the contract.
    let (width, height) = unsafe { pixmap_size(root) };
    let pixmap = match layout {
        LeaseLayout::Uif => tiled::tiled_pixmap(screen, width, height),
        LeaseLayout::Legacy => screen.create_pixmap(width, height, sys::GLAMOR_CREATE_NO_LARGE),
    };
    if pixmap.is_null() {
        return null_mut();
    }
    // SAFETY: `pixmap` was just created for this glamor screen and is owned here.
    unsafe {
        // Imported DRM textures deliberately return zero from this accessor.
        if layout == LeaseLayout::Legacy && sys::glamor_get_pixmap_texture(pixmap) == 0 {
            screen.destroy_pixmap(pixmap);
            return null_mut();
        }
        // Export may allocate an exportable BO and GPU-copy this texture once.
        // Clear first: allocation/export must never expose recycled pixels.
        sys::glamor_clear_pixmap(pixmap);
    }
    pixmap
}

/// The slot's snapshot pixmap, recreated when the root size changed.
fn snapshot(capture: &CaptureCell, index: usize) -> sys::PixmapPtr {
    let (screen, existing) = {
        let capture = capture.borrow();
        (capture.screen, capture.slots.get(index).copied())
    };
    let (Some(mut slot), root) = (existing, screen.root_pixmap()) else {
        return null_mut();
    };
    if root.is_null() {
        return null_mut();
    }
    // SAFETY: `root` is the live root; a non-null slot is a pixmap this capture
    // created and still owns.
    unsafe {
        if !slot.is_null() && pixmap_size(slot) != pixmap_size(root) {
            screen.destroy_pixmap(slot);
            slot = null_mut();
            capture.borrow_mut().slots[index] = slot;
        }
        if slot.is_null() {
            slot = create_snapshot(screen, root);
            capture.borrow_mut().slots[index] = slot;
        }
    }
    slot
}

/// Copies every dirty run of the reply's slot from the root into `target`.
///
/// # Safety
/// `target` must be the live snapshot pixmap of the reply's slot.
unsafe fn copy_damage(
    capture: &CaptureCell,
    target: sys::PixmapPtr,
    reply: &mut LeaseReply,
) -> bool {
    let screen = capture.borrow().screen;
    let root = screen.root_pixmap();
    if root.is_null() {
        return false;
    }
    // SAFETY: both pixmaps are live and distinct; the scratch GC is validated
    // for `target` and freed on every path. No capture borrow is held across a
    // drawing call, which may report damage back into this capture.
    unsafe {
        let gc = sys::GetScratchGC(c_uint::from(screen.root_depth()), screen.raw());
        if gc.is_null() {
            return false;
        }
        let mut exposures = sys::ChangeGCVal {
            val: FALSE as sys::CARD32,
        };
        sys::ChangeGC(null_mut(), gc, sys::GCGraphicsExposures, &mut exposures);
        let (source, target) = (&raw mut (*root).drawable, &raw mut (*target).drawable);
        sys::ValidateGC(target, gc);
        // Read the ops only now: layers such as damage install theirs when a
        // GC is first validated.
        let Some(copy) = (*(*gc).ops).CopyArea else {
            sys::FreeScratchGC(gc);
            return false;
        };
        let mut cursor = 0;
        loop {
            let run = capture.borrow().pool.rectangle(reply.slot, &mut cursor);
            let Some([x, y, width, height]) = run else {
                break;
            };
            // Runs are clipped to at most 1920 by 1080, so these casts are exact.
            let (x, y) = (x as c_int, y as c_int);
            copy(
                source,
                target,
                gc,
                x,
                y,
                width as c_int,
                height as c_int,
                x,
                y,
            );
            reply.copied_pixels = reply.copied_pixels.wrapping_add(width.wrapping_mul(height));
        }
        sys::FreeScratchGC(gc);
    }
    true
}

/// A native fence that signals when the copies submitted so far complete.
fn completion_fence(screen: Screen) -> Option<OwnedFd> {
    // SAFETY: glamor's public entry point selects its own context on this
    // thread (never call glFinish here); afterwards libepoxy's EGL/GL dispatch
    // pointers act on that current context. The sync object is destroyed on
    // every path and the duplicated descriptor is owned by the result.
    unsafe {
        sys::glamor_block_handler(screen.raw());
        let display = sys::epoxy_eglGetCurrentDisplay?();
        let extension = c"EGL_ANDROID_native_fence_sync";
        if xorg::is_no_display(display)
            || !sys::epoxy_has_egl_extension(display, extension.as_ptr())
        {
            return None;
        }
        let kind = sys::EGL_SYNC_NATIVE_FENCE_ANDROID;
        let sync = sys::epoxy_eglCreateSyncKHR?(display, kind, core::ptr::null());
        if xorg::is_no_sync(sync) {
            return None;
        }
        if let Some(flush) = sys::epoxy_glFlush {
            flush();
        }
        let fence = sys::epoxy_eglDupNativeFenceFDANDROID.map_or(-1, |dup| dup(display, sync));
        if let Some(destroy) = sys::epoxy_eglDestroySyncKHR {
            destroy(display, sync);
        }
        owned_fd(fence)
    }
}

/// Describes `pixmap` in `reply` and collects its plane descriptors.
///
/// # Safety
/// `pixmap` must be a live glamor pixmap of `screen`.
unsafe fn export_planes(
    screen: Screen,
    pixmap: sys::PixmapPtr,
    reply: &mut LeaseReply,
    fds: &mut ExportFds,
) -> Option<usize> {
    // Ask the allocator for format; never guess ARGB/XRGB or a linear modifier.
    // SAFETY: live per the contract; a non-null result is an owned reference.
    let Some(bo) = (unsafe { Bo::from_raw(sys::glamor_gbm_bo_from_pixmap(screen.raw(), pixmap)) })
    else {
        xorg::log(
            screen.index(),
            sys::X_ERROR,
            c"BPANE_LEASE_EXPORT GBM failed",
        );
        return None;
    };
    reply.fourcc = bo.format();
    drop(bo);
    let mut raw = [-1; MAX_PLANES];
    // SAFETY: glamor writes at most four descriptors, strides and offsets, the
    // capacity of each array, and one modifier.
    let planes = unsafe {
        let (strides, offsets) = (reply.strides.as_mut_ptr(), reply.offsets.as_mut_ptr());
        let fds = raw.as_mut_ptr();
        sys::glamor_fds_from_pixmap(
            screen.raw(),
            pixmap,
            fds,
            strides,
            offsets,
            &mut reply.modifier,
        )
    };
    for (slot, raw) in fds.iter_mut().zip(raw) {
        *slot = owned_fd(raw);
    }
    match usize::try_from(planes) {
        Ok(count) if (1..=MAX_PLANES).contains(&count) => Some(count),
        _ => {
            let text = format!("BPANE_LEASE_EXPORT planes={planes}");
            xorg::log_text(screen.index(), sys::X_ERROR, text);
            None
        }
    }
}

/// Fills `reply` and `fds` for the slot named in `reply`. On failure the
/// caller drops `fds`, closing whatever was collected.
pub(super) fn export(capture: &CaptureCell, reply: &mut LeaseReply, fds: &mut ExportFds) -> bool {
    let Ok(index) = usize::try_from(reply.slot) else {
        return false;
    };
    let pixmap = snapshot(capture, index);
    if pixmap.is_null() {
        return false;
    }
    let screen = capture.borrow().screen;
    // SAFETY: `pixmap` is the live snapshot of this slot on the glamor screen.
    let exported = unsafe {
        let Some(planes) = export_planes(screen, pixmap, reply, fds) else {
            return false;
        };
        reply.planes = planes as u32;
        (reply.width, reply.height) = pixmap_size(pixmap);
        copy_damage(capture, pixmap, reply).then_some(planes)
    };
    let Some(planes) = exported else {
        return false;
    };
    fds[planes] = completion_fence(screen);
    if fds[planes].is_none() {
        return false;
    }
    reply.nfd = planes as u8 + 1;
    true
}
