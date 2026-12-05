// SPDX-License-Identifier: AGPL-3.0-only
//! Padded UIF buffer objects for the opt-in tiled snapshot layout.
//!
//! Mesa 25 V3DV adds TFU readahead padding even when importing a storage-only
//! image. Gallium's image allocation need not have that trailing page. Ask GBM
//! for the exact UIF layout, then allocate a fresh BO with one extra page via
//! the public render-node UAPI. This is allocation only: no pixels are mapped,
//! read or copied. Never change dimensions to fake padding (UIF layout depends
//! on height). The template is discarded and the new texture is cleared before
//! any lease export. Normal/legacy snapshots never use this module.

use super::v3d_uapi::{CREATE_BO, CreateBo};
use crate::sys;
use core::ffi::c_int;
use core::ptr::NonNull;
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

const UIF: u64 = sys::BP_DRM_FORMAT_MOD_BROADCOM_UIF;
const ARGB8888: u32 = sys::BP_GBM_FORMAT_ARGB8888;
const PAGE: u64 = 4096;
const MAX_TEMPLATE_BYTES: u64 = 32 * 1024 * 1024;

/// An owned GBM buffer-object reference, destroyed on drop.
pub(super) struct Bo(NonNull<sys::gbm_bo>);

impl Bo {
    /// # Safety
    /// `raw` must be null or a GBM buffer object whose reference the caller
    /// owns and transfers to the returned value.
    pub(super) unsafe fn from_raw(raw: *mut sys::gbm_bo) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }

    pub(super) fn as_ptr(&self) -> *mut sys::gbm_bo {
        self.0.as_ptr()
    }

    pub(super) fn modifier(&self) -> u64 {
        // SAFETY: `self` owns a live buffer object.
        unsafe { sys::gbm_bo_get_modifier(self.as_ptr()) }
    }

    pub(super) fn plane_count(&self) -> c_int {
        // SAFETY: `self` owns a live buffer object.
        unsafe { sys::gbm_bo_get_plane_count(self.as_ptr()) }
    }

    pub(super) fn stride(&self) -> u32 {
        // SAFETY: `self` owns a live buffer object.
        unsafe { sys::gbm_bo_get_stride(self.as_ptr()) }
    }

    pub(super) fn format(&self) -> u32 {
        // SAFETY: `self` owns a live buffer object.
        unsafe { sys::gbm_bo_get_format(self.as_ptr()) }
    }

    /// Whether GBM produced exactly the single-plane UIF layout requested.
    pub(super) fn is_single_plane_uif(&self) -> bool {
        self.modifier() == UIF && self.plane_count() == 1
    }
}

impl Drop for Bo {
    fn drop(&mut self) {
        // SAFETY: `self` owns this reference and gives it up exactly once.
        unsafe { sys::gbm_bo_destroy(self.as_ptr()) };
    }
}

/// Takes ownership of a descriptor a C API returned; `None` for its `-1`.
pub(super) fn owned_fd(raw: c_int) -> Option<OwnedFd> {
    // SAFETY: callers pass a descriptor that was just returned to them as a new,
    // otherwise unowned descriptor (or a negative failure value).
    (raw >= 0).then(|| unsafe { OwnedFd::from_raw_fd(raw) })
}

/// The template's DMA-BUF and its size plus one page, if the size is a sane
/// whole number of pages. The descriptor is only ever measured, never mapped.
fn padded_size(layout: &Bo) -> Option<(File, u32)> {
    // SAFETY: `layout` is live; GBM returns a new descriptor or -1.
    let mut template = File::from(owned_fd(unsafe { sys::gbm_bo_get_fd(layout.as_ptr()) })?);
    let size = template.seek(SeekFrom::End(0)).ok()?;
    let sane = size > 0 && size <= MAX_TEMPLATE_BYTES && size % PAGE == 0;
    let padded = sane.then(|| u32::try_from(size + PAGE).ok()).flatten()?;
    Some((template, padded))
}

/// Allocates `bytes` on the render node and returns the buffer as a DMA-BUF.
///
/// # Safety
/// `render` must be the open V3D render-node descriptor of the GBM device.
unsafe fn allocate_dmabuf(render: c_int, bytes: u32) -> Option<OwnedFd> {
    let mut request = CreateBo {
        size: bytes,
        ..CreateBo::default()
    };
    let mut prime = -1;
    // SAFETY: `request` is the 16-byte argument `CREATE_BO` encodes (asserted in
    // `v3d_uapi`) and `prime` is a writable descriptor slot.
    let (exported, closed) = unsafe {
        if sys::drmIoctl(render, CREATE_BO, (&raw mut request).cast()) != 0 {
            return None;
        }
        let flags = sys::BP_DRM_PRIME_FLAGS;
        let exported = sys::drmPrimeHandleToFD(render, request.handle, flags, &mut prime);
        // The fresh handle is not known to Mesa. Close it BEFORE GBM imports the
        // FD, so we never close a handle subsequently owned/cached by Gallium.
        (exported, sys::drmCloseBufferHandle(render, request.handle))
    };
    let prime = owned_fd(prime);
    if exported != 0 || closed != 0 {
        return None;
    }
    prime
}

/// A single-plane UIF `ARGB8888` buffer of exactly `width` by `height` with one
/// trailing page of padding, or `None` if any step is refused.
///
/// # Safety
/// `gbm` must be the live GBM device of the glamor EGL screen.
pub(super) unsafe fn padded_bo(gbm: *mut sys::gbm_device, width: u32, height: u32) -> Option<Bo> {
    let usage = sys::GBM_BO_USE_RENDERING;
    // SAFETY: `gbm` is live per the contract; one modifier is passed by pointer.
    let (layout, render) = unsafe {
        let layout =
            sys::gbm_bo_create_with_modifiers2(gbm, width, height, ARGB8888, &UIF, 1, usage);
        (Bo::from_raw(layout)?, sys::gbm_device_get_fd(gbm))
    };
    if !layout.is_single_plane_uif() {
        return None;
    }
    let (_template, bytes) = padded_size(&layout)?;
    // SAFETY: `render` is the GBM device's own render-node descriptor.
    let padded = unsafe { allocate_dmabuf(render, bytes) }?;
    let mut data = sys::gbm_import_fd_modifier_data {
        width,
        height,
        format: ARGB8888,
        num_fds: 1,
        modifier: UIF,
        ..Default::default()
    };
    data.fds[0] = padded.as_raw_fd();
    data.strides[0] = c_int::try_from(layout.stride()).ok()?;
    // SAFETY: `layout` is live; GBM duplicates the descriptor during import, so
    // `padded` may be closed afterwards. A non-null result is a new reference.
    unsafe {
        data.offsets[0] = c_int::try_from(sys::gbm_bo_get_offset(layout.as_ptr(), 0)).ok()?;
        let kind = sys::GBM_BO_IMPORT_FD_MODIFIER;
        Bo::from_raw(sys::gbm_bo_import(gbm, kind, (&raw mut data).cast(), usage))
    }
}
