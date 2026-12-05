// SPDX-License-Identifier: AGPL-3.0-only
//! The few libdrm and GBM entry points needed to identify and open the render node.

use std::ffi::{c_char, c_int};
use std::mem::{offset_of, size_of};

pub(crate) const DRM_NODE_RENDER: c_int = 2;

/// `drmVersion` from `xf86drm.h`.
#[repr(C)]
pub(crate) struct DrmVersion {
    pub version_major: c_int,
    pub version_minor: c_int,
    pub version_patchlevel: c_int,
    pub name_len: c_int,
    pub name: *mut c_char,
    pub date_len: c_int,
    pub date: *mut c_char,
    pub desc_len: c_int,
    pub desc: *mut c_char,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<DrmVersion>() == 56 && offset_of!(DrmVersion, name) == 16);

/// Opaque `struct gbm_device`.
#[repr(C)]
pub(crate) struct GbmDevice {
    _opaque: [u8; 0],
}

#[link(name = "drm")]
unsafe extern "C" {
    pub(crate) fn drmGetNodeTypeFromFd(fd: c_int) -> c_int;
    pub(crate) fn drmGetVersion(fd: c_int) -> *mut DrmVersion;
    pub(crate) fn drmFreeVersion(version: *mut DrmVersion);
}

#[link(name = "gbm")]
unsafe extern "C" {
    pub(crate) fn gbm_create_device(fd: c_int) -> *mut GbmDevice;
    pub(crate) fn gbm_device_destroy(device: *mut GbmDevice);
}
