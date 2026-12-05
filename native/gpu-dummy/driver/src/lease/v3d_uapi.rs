// SPDX-License-Identifier: MIT
// Copyright © 2014-2018 Broadcom
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the "Software"),
// to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense,
// and/or sell copies of the Software, and to permit persons to whom the
// Software is furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice (including the next
// paragraph) shall be included in all copies or substantial portions of the
// Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
// FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS
// IN THE SOFTWARE.

//! Minimal public allocation UAPI from Mesa mesa-25.0.7,
//! `include/drm-uapi/v3d_drm.h` (`struct drm_v3d_create_bo`); Debian's
//! libdrm-dev omits this V3D header. No command submission, CPU mapping or
//! private Mesa ABI is vendored.
//!
//! This is one of the two hand-written layouts in the module (the other is the
//! project's own lease wire format). The ioctl request code is not written
//! here: clang computes it in `build.rs` from the installed DRM and ioctl
//! macros, and the size it encodes is asserted against this struct.

use crate::sys;
use core::mem::{offset_of, size_of};

/// Argument of `DRM_IOCTL_V3D_CREATE_BO`.
#[repr(C)]
#[derive(Default)]
pub(super) struct CreateBo {
    pub(super) size: u32,
    pub(super) flags: u32,
    /// Returned GEM handle for the new buffer object.
    pub(super) handle: u32,
    /// Returned offset in the V3D address space; unused here.
    pub(super) offset: u32,
}

/// `DRM_IOWR(DRM_COMMAND_BASE + 0x02, struct drm_v3d_create_bo)`.
pub(super) const CREATE_BO: core::ffi::c_ulong = sys::BP_V3D_CREATE_BO;

const _: () = {
    assert!(size_of::<CreateBo>() == 16);
    assert!(size_of::<CreateBo>() == sys::BP_V3D_CREATE_BO_SIZE as usize);
    assert!(align_of::<CreateBo>() == 4);
    assert!(offset_of!(CreateBo, size) == 0);
    assert!(offset_of!(CreateBo, flags) == 4);
    assert!(offset_of!(CreateBo, handle) == 8);
    assert!(offset_of!(CreateBo, offset) == 12);
};
