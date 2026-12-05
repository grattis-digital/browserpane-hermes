// SPDX-License-Identifier: AGPL-3.0-only
//! Minimal hand-declared EGL (through libepoxy) and GBM device bindings.
//!
//! As with GL, libepoxy exports each `epoxy_eglFoo` as a writable
//! function-pointer variable that is read by value for every call. Types,
//! signatures and constants are transcribed from libepoxy 1.5.10
//! `epoxy/egl_generated.h` and Mesa `gbm.h`, and were compared with those
//! headers in the build image. Handles stay opaque; no EGL or GBM structure
//! layout is declared here.
use std::ffi::{c_int, c_uint, c_void};

pub(crate) type EGLDisplay = *mut c_void;
pub(crate) type EGLConfig = *mut c_void;
pub(crate) type EGLContext = *mut c_void;
pub(crate) type EGLSurface = *mut c_void;
pub(crate) type EGLBoolean = c_uint;
pub(crate) type EGLenum = c_uint;
pub(crate) type EGLint = i32;

pub(crate) const NO_DISPLAY: EGLDisplay = std::ptr::null_mut();
pub(crate) const NO_CONTEXT: EGLContext = std::ptr::null_mut();
pub(crate) const NO_SURFACE: EGLSurface = std::ptr::null_mut();
pub(crate) const BLUE_SIZE: EGLint = 0x3022;
pub(crate) const GREEN_SIZE: EGLint = 0x3023;
pub(crate) const RED_SIZE: EGLint = 0x3024;
pub(crate) const SURFACE_TYPE: EGLint = 0x3033;
pub(crate) const NONE: EGLint = 0x3038;
pub(crate) const RENDERABLE_TYPE: EGLint = 0x3040;
pub(crate) const OPENGL_ES3_BIT: EGLint = 0x0040;
pub(crate) const CONTEXT_MAJOR_VERSION: EGLint = 0x3098;
pub(crate) const CONTEXT_MINOR_VERSION: EGLint = 0x30FB;
pub(crate) const OPENGL_ES_API: EGLenum = 0x30A0;
pub(crate) const PLATFORM_GBM_KHR: EGLenum = 0x31D7;
pub(crate) const PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;

/// Opaque `struct gbm_device`.
#[repr(C)]
pub(crate) struct GbmDevice {
    _opaque: [u8; 0],
}

#[link(name = "gbm")]
unsafe extern "C" {
    /// Does not take ownership of `fd`, which must outlive the device.
    pub(crate) fn gbm_create_device(fd: c_int) -> *mut GbmDevice;
    pub(crate) fn gbm_device_destroy(device: *mut GbmDevice);
}

/// Declares libepoxy EGL dispatch variables and thin functions calling them.
macro_rules! egl_calls {
    ($(fn $name:ident = $symbol:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
        #[link(name = "epoxy")]
        #[allow(non_upper_case_globals)]
        unsafe extern "C" {
            $(static mut $symbol: unsafe extern "C" fn($($ty),*) -> $ret;)*
        }

        $(
            /// # Safety
            /// Handles must be `NO_*` or live handles from this EGL
            /// implementation, and pointers must be valid for what EGL reads
            /// or writes. Only the thread owning the context may call.
            pub(crate) unsafe fn $name($($arg: $ty),*) -> $ret {
                // SAFETY: libepoxy initializes the variable to a valid entry
                // point; the caller upholds the EGL contract stated above.
                unsafe { $symbol($($arg),*) }
            }
        )*
    };
}

egl_calls! {
    fn get_platform_display_ext = epoxy_eglGetPlatformDisplayEXT(
        platform: EGLenum, native_display: *mut c_void, attributes: *const EGLint) -> EGLDisplay;
    fn initialize = epoxy_eglInitialize(
        display: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn bind_api = epoxy_eglBindAPI(api: EGLenum) -> EGLBoolean;
    fn choose_config = epoxy_eglChooseConfig(
        display: EGLDisplay, attributes: *const EGLint, configs: *mut EGLConfig, capacity: EGLint,
        count: *mut EGLint) -> EGLBoolean;
    fn create_context = epoxy_eglCreateContext(
        display: EGLDisplay, config: EGLConfig, share: EGLContext, attributes: *const EGLint)
        -> EGLContext;
    fn make_current = epoxy_eglMakeCurrent(
        display: EGLDisplay, draw: EGLSurface, read: EGLSurface, context: EGLContext) -> EGLBoolean;
    fn get_current_context = epoxy_eglGetCurrentContext() -> EGLContext;
    fn destroy_context = epoxy_eglDestroyContext(
        display: EGLDisplay, context: EGLContext) -> EGLBoolean;
    fn terminate = epoxy_eglTerminate(display: EGLDisplay) -> EGLBoolean;
    fn get_error = epoxy_eglGetError() -> EGLint;
}
