// SPDX-License-Identifier: AGPL-3.0-only
//! EGL entry points and constants used by the probes, through libepoxy.

use std::ffi::{c_char, c_ulong, c_void};

pub(crate) type EGLDisplay = *mut c_void;
pub(crate) type EGLContext = *mut c_void;
pub(crate) type EGLSurface = *mut c_void;
pub(crate) type EGLConfig = *mut c_void;
pub(crate) type EGLImageKHR = *mut c_void;
pub(crate) type EGLSyncKHR = *mut c_void;
pub(crate) type EGLint = i32;
pub(crate) type EGLenum = u32;
pub(crate) type EGLBoolean = u32;

pub const EGL_NONE: EGLint = 0x3038;
pub const EGL_SURFACE_TYPE: EGLint = 0x3033;
pub const EGL_WINDOW_BIT: EGLint = 0x0004;
pub const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
pub const EGL_OPENGL_ES2_BIT: EGLint = 0x0004;
pub const EGL_RED_SIZE: EGLint = 0x3024;
pub const EGL_GREEN_SIZE: EGLint = 0x3023;
pub const EGL_BLUE_SIZE: EGLint = 0x3022;
pub const EGL_NATIVE_VISUAL_ID: EGLint = 0x302e;
pub const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
pub const EGL_CONTEXT_MAJOR_VERSION: EGLint = 0x3098;
pub const EGL_CONTEXT_MINOR_VERSION: EGLint = 0x30fb;
pub const EGL_EXTENSIONS: EGLint = 0x3055;
pub const EGL_CORE_NATIVE_ENGINE: EGLint = 0x305b;
pub const EGL_WIDTH: EGLint = 0x3057;
pub const EGL_HEIGHT: EGLint = 0x3056;
pub const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
pub const EGL_SYNC_NATIVE_FENCE_FD_ANDROID: EGLint = 0x3145;
pub(crate) const EGL_OPENGL_ES_API: EGLenum = 0x30a0;
pub(crate) const EGL_PLATFORM_GBM_KHR: EGLenum = 0x31d7;
pub(crate) const EGL_LINUX_DMA_BUF_EXT: EGLenum = 0x3270;
pub(crate) const EGL_SYNC_NATIVE_FENCE_ANDROID: EGLenum = 0x3144;

/// Per-plane DMA-BUF import keys: FD, offset, pitch, modifier low, modifier high.
pub const EGL_DMA_BUF_PLANE_KEYS: [[EGLint; 5]; 4] = [
    [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
    [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
    [0x3278, 0x3279, 0x327a, 0x3447, 0x3448],
    [0x3440, 0x3441, 0x3442, 0x3449, 0x344a],
];

super::epoxy_api! {
    fn eglGetDisplay = epoxy_eglGetDisplay(native: *mut c_void) -> EGLDisplay;
    fn eglGetPlatformDisplayEXT = epoxy_eglGetPlatformDisplayEXT(
        platform: EGLenum, native: *mut c_void, attributes: *const EGLint) -> EGLDisplay;
    fn eglInitialize = epoxy_eglInitialize(
        display: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn eglTerminate = epoxy_eglTerminate(display: EGLDisplay) -> EGLBoolean;
    fn eglBindAPI = epoxy_eglBindAPI(api: EGLenum) -> EGLBoolean;
    fn eglChooseConfig = epoxy_eglChooseConfig(
        display: EGLDisplay, attributes: *const EGLint, configs: *mut EGLConfig,
        size: EGLint, count: *mut EGLint) -> EGLBoolean;
    fn eglGetConfigAttrib = epoxy_eglGetConfigAttrib(
        display: EGLDisplay, config: EGLConfig, attribute: EGLint, value: *mut EGLint) -> EGLBoolean;
    fn eglCreateContext = epoxy_eglCreateContext(
        display: EGLDisplay, config: EGLConfig, share: EGLContext,
        attributes: *const EGLint) -> EGLContext;
    fn eglDestroyContext = epoxy_eglDestroyContext(
        display: EGLDisplay, context: EGLContext) -> EGLBoolean;
    fn eglCreateWindowSurface = epoxy_eglCreateWindowSurface(
        display: EGLDisplay, config: EGLConfig, window: c_ulong,
        attributes: *const EGLint) -> EGLSurface;
    fn eglDestroySurface = epoxy_eglDestroySurface(
        display: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglMakeCurrent = epoxy_eglMakeCurrent(
        display: EGLDisplay, draw: EGLSurface, read: EGLSurface, context: EGLContext) -> EGLBoolean;
    fn eglSwapInterval = epoxy_eglSwapInterval(display: EGLDisplay, interval: EGLint) -> EGLBoolean;
    fn eglSwapBuffers = epoxy_eglSwapBuffers(display: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglSwapBuffersWithDamageKHR = epoxy_eglSwapBuffersWithDamageKHR(
        display: EGLDisplay, surface: EGLSurface, rects: *mut EGLint, count: EGLint) -> EGLBoolean;
    fn eglWaitClient = epoxy_eglWaitClient() -> EGLBoolean;
    fn eglWaitNative = epoxy_eglWaitNative(engine: EGLint) -> EGLBoolean;
    fn eglQueryString = epoxy_eglQueryString(display: EGLDisplay, name: EGLint) -> *const c_char;
    fn eglGetError = epoxy_eglGetError() -> EGLint;
    fn eglCreateImageKHR = epoxy_eglCreateImageKHR(
        display: EGLDisplay, context: EGLContext, target: EGLenum, buffer: *mut c_void,
        attributes: *const EGLint) -> EGLImageKHR;
    fn eglDestroyImageKHR = epoxy_eglDestroyImageKHR(
        display: EGLDisplay, image: EGLImageKHR) -> EGLBoolean;
    fn eglCreateSyncKHR = epoxy_eglCreateSyncKHR(
        display: EGLDisplay, kind: EGLenum, attributes: *const EGLint) -> EGLSyncKHR;
    fn eglWaitSyncKHR = epoxy_eglWaitSyncKHR(
        display: EGLDisplay, sync: EGLSyncKHR, flags: EGLint) -> EGLint;
    fn eglDestroySyncKHR = epoxy_eglDestroySyncKHR(
        display: EGLDisplay, sync: EGLSyncKHR) -> EGLBoolean;
}

#[link(name = "epoxy")]
unsafe extern "C" {
    pub(crate) fn epoxy_has_egl_extension(display: EGLDisplay, extension: *const c_char) -> bool;
}
