// SPDX-License-Identifier: AGPL-3.0-only
//! The verified V3D render node with a surfaceless GLES 3.1 context.

use std::ffi::CStr;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::ptr::NonNull;

use crate::egl::{
    EGL_CONTEXT_MAJOR_VERSION, EGL_CONTEXT_MINOR_VERSION, EGL_NONE, EglDisplay, EglSession,
};
use crate::ffi::drm;
use crate::ffi::epoxy_egl::EGL_PLATFORM_GBM_KHR;
use crate::gles::Gles;

/// Path of the single render node granted to the display container.
const RENDER_NODE: &str = "/dev/bpane-render";

struct GbmDevice(NonNull<drm::GbmDevice>);

impl Drop for GbmDevice {
    fn drop(&mut self) {
        // SAFETY: the device was created by `gbm_create_device`, destroyed once.
        unsafe { drm::gbm_device_destroy(self.0.as_ptr()) };
    }
}

/// GLES consumer state. Fields drop in declaration order: the EGL session
/// first, then the GBM device it was created from, then the render node.
pub struct LeaseGpu {
    session: EglSession<'static>,
    _gbm: GbmDevice,
    _node: File,
}

fn is_v3d_render_node(node: &File) -> bool {
    // SAFETY: the descriptor is open; libdrm returns null or a version it
    // allocated, whose NUL-terminated name is read before it is freed.
    unsafe {
        if drm::drmGetNodeTypeFromFd(node.as_raw_fd()) != drm::DRM_NODE_RENDER {
            return false;
        }
        let version = drm::drmGetVersion(node.as_raw_fd());
        if version.is_null() || (*version).name.is_null() {
            return false;
        }
        let matches = CStr::from_ptr((*version).name) == c"v3d";
        drm::drmFreeVersion(version);
        matches
    }
}

impl LeaseGpu {
    /// Opens `/dev/bpane-render`, requires the kernel `v3d` driver and a V3D
    /// GLES 3.1 context with DMA-BUF modifier import and native fences.
    ///
    /// # Panics
    ///
    /// Panics (aborting the probe) when any requirement is not met; there is
    /// no software fallback.
    pub fn open() -> Self {
        let node = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(RENDER_NODE);
        assert!(
            node.as_ref().is_ok_and(is_v3d_render_node),
            "gpu.fd >= 0 && drmGetNodeTypeFromFd(gpu.fd) == DRM_NODE_RENDER && v3d"
        );
        let node = node.expect("checked above");
        // SAFETY: the descriptor stays open in `_node` for the device's life.
        let gbm = NonNull::new(unsafe { drm::gbm_create_device(node.as_raw_fd()) }).map(GbmDevice);
        let gbm = gbm.expect("gbm_create_device");
        // SAFETY: `gbm` is a live GBM device. The `'static` display is stored
        // in `session`, which is declared before `_gbm` and therefore dropped
        // (terminated) before the device is destroyed.
        let display: Option<EglDisplay<'static>> =
            unsafe { EglDisplay::initialize(Some(EGL_PLATFORM_GBM_KHR), gbm.0.as_ptr().cast()) };
        let display = display.expect("eglGetPlatformDisplayEXT && eglInitialize");
        assert!(display.has_extension(c"EGL_EXT_image_dma_buf_import_modifiers"));
        assert!(display.has_extension(c"EGL_ANDROID_native_fence_sync"));
        assert!(display.has_extension(c"EGL_KHR_wait_sync"));
        assert!(display.bind_gles_api());
        let attributes = [
            EGL_CONTEXT_MAJOR_VERSION,
            3,
            EGL_CONTEXT_MINOR_VERSION,
            1,
            EGL_NONE,
        ];
        let session = display
            .make_current(None, &attributes, None)
            .expect("eglMakeCurrent");
        let renderer = session.gl().renderer();
        assert!(
            renderer
                .as_deref()
                .is_some_and(|name| name.contains("V3D") && !name.contains("llvmpipe"))
        );
        eprintln!("lease consumer renderer={}", renderer.unwrap_or_default());
        Self {
            session,
            _gbm: gbm,
            _node: node,
        }
    }

    pub fn gl(&self) -> &Gles {
        self.session.gl()
    }

    pub(crate) fn display(&self) -> &EglDisplay<'static> {
        self.session.display()
    }
}
