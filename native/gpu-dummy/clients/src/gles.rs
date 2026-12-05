// SPDX-License-Identifier: AGPL-3.0-only
//! Safe OpenGL ES calls scoped to a context that is current on this thread.

use std::ffi::{CStr, c_char, c_void};
use std::marker::PhantomData;

use crate::ffi::epoxy_gl as gl;
pub use crate::ffi::epoxy_gl::{
    GL_ALREADY_SIGNALED, GL_BUFFER_UPDATE_BARRIER_BIT, GL_COLOR_ATTACHMENT0, GL_COLOR_BUFFER_BIT,
    GL_COMPUTE_SHADER, GL_CONDITION_SATISFIED, GL_FRAMEBUFFER, GL_FRAMEBUFFER_COMPLETE, GL_NEAREST,
    GL_NO_ERROR, GL_SCISSOR_TEST, GL_SHADER_STORAGE_BUFFER, GL_STREAM_READ, GL_TEXTURE_2D,
    GL_TEXTURE_MAG_FILTER, GL_TEXTURE_MIN_FILTER, GL_TEXTURE0, GL_TEXTURE1,
};

/// Proof that a GLES context is current on the thread that owns this value.
///
/// It is neither `Send` nor `Sync`; the EGL wrappers hand it out only while
/// their context stays current, so methods need no further preconditions.
pub struct Gles {
    _thread_bound: PhantomData<*const ()>,
}

/// Raw EGL image handle accepted by [`Gles::egl_image_target_texture_2d`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EglImageHandle(pub(crate) *mut c_void);

impl Gles {
    /// # Safety
    ///
    /// A GLES context must be current on the calling thread and must stay
    /// current for as long as the returned value is reachable.
    pub(crate) unsafe fn assume_current() -> Self {
        Self {
            _thread_bound: PhantomData,
        }
    }

    pub fn error(&self) -> u32 {
        // SAFETY: a context is current (type invariant); no pointers involved.
        unsafe { gl::glGetError() }
    }

    /// `GL_RENDERER`, if the implementation reports one.
    pub fn renderer(&self) -> Option<String> {
        // SAFETY: a context is current; GL returns NULL or a static NUL-terminated string.
        let text = unsafe { gl::glGetString(gl::GL_RENDERER) };
        if text.is_null() {
            return None;
        }
        // SAFETY: non-null `glGetString` results are NUL-terminated and live as
        // long as the context; the bytes are copied before returning.
        Some(
            unsafe { CStr::from_ptr(text.cast::<c_char>()) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub fn viewport(&self, width: i32, height: i32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glViewport(0, 0, width, height) }
    }

    pub fn clear_color(&self, red: f32, green: f32, blue: f32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glClearColor(red, green, blue, 1.0) }
    }

    pub fn clear_color_buffer(&self) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glClear(gl::GL_COLOR_BUFFER_BIT) }
    }

    pub fn set_scissor_test(&self, enabled: bool) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe {
            if enabled {
                gl::glEnable(gl::GL_SCISSOR_TEST)
            } else {
                gl::glDisable(gl::GL_SCISSOR_TEST)
            }
        }
    }

    pub fn scissor(&self, x: i32, y: i32, width: i32, height: i32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glScissor(x, y, width, height) }
    }

    pub fn finish(&self) {
        // SAFETY: a context is current; no arguments.
        unsafe { gl::glFinish() }
    }

    pub fn gen_texture(&self) -> u32 {
        let mut name = 0;
        // SAFETY: a context is current; `name` is one writable GLuint.
        unsafe { gl::glGenTextures(1, &mut name) };
        name
    }

    pub fn bind_texture_2d(&self, texture: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glBindTexture(gl::GL_TEXTURE_2D, texture) }
    }

    pub fn delete_texture(&self, texture: u32) {
        // SAFETY: a context is current; `texture` is one readable GLuint.
        unsafe { gl::glDeleteTextures(1, &texture) }
    }

    pub fn tex_parameter_2d(&self, name: u32, value: i32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glTexParameteri(gl::GL_TEXTURE_2D, name, value) }
    }

    /// Binds an EGL image to the currently bound 2D texture.
    pub fn egl_image_target_texture_2d(&self, image: EglImageHandle) {
        // SAFETY: a context is current; GL validates the opaque image handle
        // and reports an error for anything that is not a live EGL image.
        unsafe { gl::glEGLImageTargetTexture2DOES(gl::GL_TEXTURE_2D, image.0) }
    }

    pub fn active_texture(&self, unit: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glActiveTexture(unit) }
    }

    pub fn gen_framebuffer(&self) -> u32 {
        let mut name = 0;
        // SAFETY: a context is current; `name` is one writable GLuint.
        unsafe { gl::glGenFramebuffers(1, &mut name) };
        name
    }

    pub fn bind_framebuffer(&self, framebuffer: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glBindFramebuffer(gl::GL_FRAMEBUFFER, framebuffer) }
    }

    pub fn delete_framebuffer(&self, framebuffer: u32) {
        // SAFETY: a context is current; `framebuffer` is one readable GLuint.
        unsafe { gl::glDeleteFramebuffers(1, &framebuffer) }
    }

    pub fn framebuffer_color_texture_2d(&self, texture: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe {
            gl::glFramebufferTexture2D(
                gl::GL_FRAMEBUFFER,
                gl::GL_COLOR_ATTACHMENT0,
                gl::GL_TEXTURE_2D,
                texture,
                0,
            )
        }
    }

    pub fn framebuffer_status(&self) -> u32 {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glCheckFramebufferStatus(gl::GL_FRAMEBUFFER) }
    }

    /// Reads `width`×`height` RGBA8 pixels from the bound framebuffer origin.
    ///
    /// # Panics
    ///
    /// Panics if `pixels` is shorter than `width * height * 4` bytes.
    pub fn read_pixels_rgba(&self, width: u32, height: u32, pixels: &mut [u8]) {
        assert!(pixels.len() as u64 >= u64::from(width) * u64::from(height) * 4);
        // SAFETY: a context is current; the default pack alignment of 4 never
        // pads RGBA8 rows, so GL writes exactly width*height*4 bytes into the
        // slice whose length was checked above.
        unsafe {
            gl::glReadPixels(
                0,
                0,
                width as i32,
                height as i32,
                gl::GL_RGBA,
                gl::GL_UNSIGNED_BYTE,
                pixels.as_mut_ptr().cast(),
            )
        }
    }

    pub fn dispatch_compute(&self, x: u32, y: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glDispatchCompute(x, y, 1) }
    }

    pub fn memory_barrier(&self, barriers: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glMemoryBarrier(barriers) }
    }

    /// Flushes and waits for all submitted GPU commands, up to `timeout_ns`.
    ///
    /// Returns `None` if no fence could be created, otherwise the
    /// `glClientWaitSync` status.
    pub fn wait_commands_complete(&self, timeout_ns: u64) -> Option<u32> {
        // SAFETY: a context is current; the sync object is created, waited on
        // and deleted here without escaping.
        unsafe {
            let fence = gl::glFenceSync(gl::GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            if fence.is_null() {
                return None;
            }
            let status = gl::glClientWaitSync(fence, gl::GL_SYNC_FLUSH_COMMANDS_BIT, timeout_ns);
            gl::glDeleteSync(fence);
            Some(status)
        }
    }
}
