// SPDX-License-Identifier: AGPL-3.0-only
//! RAII wrappers for the EGL displays, contexts and images used by the probes.

use std::ffi::{CStr, c_ulong, c_void};
use std::marker::PhantomData;
use std::os::fd::{IntoRawFd, OwnedFd};

use crate::ffi::epoxy_egl as egl;
pub use crate::ffi::epoxy_egl::{
    EGL_BLUE_SIZE, EGL_CONTEXT_CLIENT_VERSION, EGL_CONTEXT_MAJOR_VERSION,
    EGL_CONTEXT_MINOR_VERSION, EGL_DMA_BUF_PLANE_KEYS, EGL_GREEN_SIZE, EGL_HEIGHT,
    EGL_LINUX_DRM_FOURCC_EXT, EGL_NATIVE_VISUAL_ID, EGL_NONE, EGL_OPENGL_ES2_BIT, EGL_RED_SIZE,
    EGL_RENDERABLE_TYPE, EGL_SURFACE_TYPE, EGL_WIDTH, EGL_WINDOW_BIT,
};
use crate::gles::{EglImageHandle, Gles};

/// An initialized EGL display connection; terminated on drop.
///
/// `'n` is the borrow of the native display (Xlib connection or GBM device)
/// it was created from, which therefore outlives it.
pub struct EglDisplay<'n> {
    raw: egl::EGLDisplay,
    _native: PhantomData<&'n ()>,
}

/// A frame-buffer configuration chosen on an [`EglDisplay`].
#[derive(Clone, Copy)]
pub struct EglConfig(egl::EGLConfig);

/// Outcome of handing a native fence to EGL and waiting on the GPU side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceWait {
    Completed,
    CreateFailed,
    WaitFailed,
    DestroyFailed,
}

fn terminated(attributes: &[i32]) -> bool {
    attributes.last() == Some(&EGL_NONE)
}

impl<'n> EglDisplay<'n> {
    /// # Safety
    ///
    /// `native` must be a live native display of the kind `platform` names
    /// (`None`: an Xlib `Display*`) and must stay alive for `'n`.
    pub(crate) unsafe fn initialize(platform: Option<u32>, native: *mut c_void) -> Option<Self> {
        // SAFETY: the caller guarantees `native` matches the platform; EGL
        // accepts null version and attribute pointers.
        let raw = unsafe {
            match platform {
                Some(platform) => egl::eglGetPlatformDisplayEXT(platform, native, std::ptr::null()),
                None => egl::eglGetDisplay(native),
            }
        };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` is a display handle just returned by EGL.
        let ready = unsafe { egl::eglInitialize(raw, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ready != 0).then_some(Self {
            raw,
            _native: PhantomData,
        })
    }

    pub fn has_extension(&self, name: &CStr) -> bool {
        // SAFETY: the display is initialized and `name` is NUL-terminated.
        unsafe { egl::epoxy_has_egl_extension(self.raw, name.as_ptr()) }
    }

    /// The display's `EGL_EXTENSIONS` string.
    pub fn extensions(&self) -> Option<String> {
        // SAFETY: the display is initialized; EGL returns NULL or a static string.
        let text = unsafe { egl::eglQueryString(self.raw, EGL_EXTENSIONS_NAME) };
        if text.is_null() {
            return None;
        }
        // SAFETY: non-null `eglQueryString` results are NUL-terminated statics.
        Some(
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub fn bind_gles_api(&self) -> bool {
        // SAFETY: scalar argument; the display wrapper proves EGL is loaded.
        unsafe { egl::eglBindAPI(egl::EGL_OPENGL_ES_API) != 0 }
    }

    /// Chooses exactly one matching configuration.
    ///
    /// # Panics
    ///
    /// Panics if `attributes` is not `EGL_NONE`-terminated.
    pub fn choose_single_config(&self, attributes: &[i32]) -> Option<EglConfig> {
        assert!(terminated(attributes));
        let mut config = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: the attribute list is terminated; EGL writes at most one
        // config and one count into the provided locals.
        let chosen = unsafe {
            egl::eglChooseConfig(self.raw, attributes.as_ptr(), &mut config, 1, &mut count)
        };
        (chosen != 0 && count == 1).then_some(EglConfig(config))
    }

    pub fn config_attribute(&self, config: EglConfig, attribute: i32) -> Option<i32> {
        let mut value = 0;
        // SAFETY: `config` came from this display; `value` is one writable EGLint.
        let found = unsafe { egl::eglGetConfigAttrib(self.raw, config.0, attribute, &mut value) };
        (found != 0).then_some(value)
    }

    /// Creates a context (and optional X11 window surface) and makes it current.
    ///
    /// # Panics
    ///
    /// Panics if `attributes` is not `EGL_NONE`-terminated.
    pub fn make_current(
        self,
        config: Option<EglConfig>,
        attributes: &[i32],
        window: Option<c_ulong>,
    ) -> Option<EglSession<'n>> {
        assert!(terminated(attributes));
        let config = config.map_or(std::ptr::null_mut(), |config| config.0);
        // SAFETY: the display is initialized, the attribute list is terminated
        // and the X server validates the window id; failed creations return
        // null handles which are checked before use.
        unsafe {
            let context =
                egl::eglCreateContext(self.raw, config, std::ptr::null_mut(), attributes.as_ptr());
            let surface = match window {
                Some(window) => {
                    egl::eglCreateWindowSurface(self.raw, config, window, std::ptr::null())
                }
                None => std::ptr::null_mut(),
            };
            if context.is_null() || (window.is_some() && surface.is_null()) {
                return None;
            }
            if egl::eglMakeCurrent(self.raw, surface, surface, context) == 0 {
                return None;
            }
            Some(EglSession {
                display: self,
                context,
                surface,
                gl: Gles::assume_current(),
            })
        }
    }

    /// Imports a DMA-BUF as an `EGLImage`.
    ///
    /// # Panics
    ///
    /// Panics if `attributes` is not `EGL_NONE`-terminated.
    pub fn create_dma_buf_image(&self, attributes: &[i32]) -> Option<EglImageHandle> {
        assert!(terminated(attributes));
        // SAFETY: the display is initialized and the attribute list is
        // terminated; EGL validates the descriptors named inside it.
        let image = unsafe {
            egl::eglCreateImageKHR(
                self.raw,
                std::ptr::null_mut(),
                egl::EGL_LINUX_DMA_BUF_EXT,
                std::ptr::null_mut(),
                attributes.as_ptr(),
            )
        };
        (!image.is_null()).then_some(EglImageHandle(image))
    }

    pub fn destroy_image(&self, image: EglImageHandle) -> bool {
        // SAFETY: EGL validates the handle against this display.
        unsafe { egl::eglDestroyImageKHR(self.raw, image.0) != 0 }
    }

    /// Last EGL error code of the calling thread.
    pub fn last_error(&self) -> i32 {
        // SAFETY: no arguments; the display wrapper proves EGL is loaded.
        unsafe { egl::eglGetError() }
    }

    /// Transfers a `sync_file` to EGL and waits for it on the GPU side
    /// (`eglWaitSyncKHR`, not `glFinish`).
    pub fn wait_native_fence(&self, fence: OwnedFd) -> FenceWait {
        let attributes = [
            egl::EGL_SYNC_NATIVE_FENCE_FD_ANDROID,
            fence.into_raw_fd(),
            EGL_NONE,
        ];
        // SAFETY: the display is initialized and the attribute list is
        // terminated; EGL validates the descriptor, takes ownership of it on
        // success, and the sync object does not escape this block.
        unsafe {
            let sync = egl::eglCreateSyncKHR(
                self.raw,
                egl::EGL_SYNC_NATIVE_FENCE_ANDROID,
                attributes.as_ptr(),
            );
            if sync.is_null() {
                return FenceWait::CreateFailed;
            }
            if egl::eglWaitSyncKHR(self.raw, sync, 0) == 0 {
                return FenceWait::WaitFailed;
            }
            if egl::eglDestroySyncKHR(self.raw, sync) == 0 {
                return FenceWait::DestroyFailed;
            }
        }
        FenceWait::Completed
    }
}

const EGL_EXTENSIONS_NAME: i32 = egl::EGL_EXTENSIONS;

impl Drop for EglDisplay<'_> {
    fn drop(&mut self) {
        // SAFETY: `raw` was initialized by `initialize` and is terminated once.
        unsafe { egl::eglTerminate(self.raw) };
    }
}

/// A display with a context (and optional window surface) current on the
/// creating thread. Drop unbinds and destroys them, then terminates EGL.
pub struct EglSession<'n> {
    display: EglDisplay<'n>,
    context: egl::EGLContext,
    surface: egl::EGLSurface,
    gl: Gles,
}

impl<'n> EglSession<'n> {
    pub fn gl(&self) -> &Gles {
        &self.gl
    }

    pub fn display(&self) -> &EglDisplay<'n> {
        &self.display
    }

    pub fn swap_interval(&self, interval: i32) -> bool {
        // SAFETY: this context is current on the display.
        unsafe { egl::eglSwapInterval(self.display.raw, interval) != 0 }
    }

    pub fn swap_buffers(&self) -> bool {
        // SAFETY: the surface belongs to this display and is current.
        unsafe { egl::eglSwapBuffers(self.display.raw, self.surface) != 0 }
    }

    /// Swaps with one surface-damage rectangle (`x, y, width, height`).
    pub fn swap_buffers_with_damage(&self, mut rectangle: [i32; 4]) -> bool {
        // SAFETY: the surface is current and `rectangle` holds one rectangle.
        unsafe {
            egl::eglSwapBuffersWithDamageKHR(
                self.display.raw,
                self.surface,
                rectangle.as_mut_ptr(),
                1,
            ) != 0
        }
    }

    pub fn wait_client(&self) -> bool {
        // SAFETY: this context is current; no pointer arguments.
        unsafe { egl::eglWaitClient() != 0 }
    }

    pub fn wait_native(&self) -> bool {
        // SAFETY: this context is current; scalar argument only.
        unsafe { egl::eglWaitNative(egl::EGL_CORE_NATIVE_ENGINE) != 0 }
    }
}

impl Drop for EglSession<'_> {
    fn drop(&mut self) {
        // SAFETY: handles were created on this display by `make_current` and
        // are released exactly once, after unbinding them from the thread.
        unsafe {
            let released = egl::eglMakeCurrent(
                self.display.raw,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            assert!(released != 0, "eglMakeCurrent(EGL_NO_CONTEXT)");
            if !self.surface.is_null() {
                egl::eglDestroySurface(self.display.raw, self.surface);
            }
            egl::eglDestroyContext(self.display.raw, self.context);
        }
    }
}
