// SPDX-License-Identifier: AGPL-3.0-only
//! Shader, program and storage-buffer calls for the GLES compute kernels.

use std::ffi::c_char;

use crate::ffi::epoxy_gl as gl;
use crate::gles::Gles;

impl Gles {
    /// Compiles a compute shader from concatenated source parts.
    ///
    /// Returns the shader name and whether compilation succeeded.
    pub fn compile_compute_shader(&self, parts: &[&str]) -> (u32, bool) {
        let pointers: Vec<*const c_char> = parts.iter().map(|part| part.as_ptr().cast()).collect();
        let lengths: Vec<i32> = parts.iter().map(|part| part.len() as i32).collect();
        let mut compiled = 0;
        // SAFETY: a context is current; both arrays have `parts.len()` entries
        // and every pointer is valid for its explicit length while `parts` is
        // borrowed; `compiled` is one writable GLint.
        let shader = unsafe {
            let shader = gl::glCreateShader(gl::GL_COMPUTE_SHADER);
            gl::glShaderSource(
                shader,
                pointers.len() as i32,
                pointers.as_ptr(),
                lengths.as_ptr(),
            );
            gl::glCompileShader(shader);
            gl::glGetShaderiv(shader, gl::GL_COMPILE_STATUS, &mut compiled);
            shader
        };
        (shader, compiled != 0)
    }

    /// Compiler diagnostics, truncated to `capacity` bytes like the C buffer.
    pub fn shader_info_log(&self, shader: u32, capacity: usize) -> String {
        let mut log = vec![0u8; capacity];
        let mut length = 0;
        // SAFETY: a context is current; GL writes at most `capacity` bytes
        // including the terminator into `log` and the length into `length`.
        unsafe {
            gl::glGetShaderInfoLog(
                shader,
                capacity as i32,
                &mut length,
                log.as_mut_ptr().cast(),
            );
        }
        log.truncate(length.clamp(0, capacity as i32) as usize);
        String::from_utf8_lossy(&log).into_owned()
    }

    /// Links a program from one shader; returns the name and link status.
    pub fn link_program(&self, shader: u32) -> (u32, bool) {
        let mut linked = 0;
        // SAFETY: a context is current; `linked` is one writable GLint.
        let program = unsafe {
            let program = gl::glCreateProgram();
            gl::glAttachShader(program, shader);
            gl::glLinkProgram(program);
            gl::glGetProgramiv(program, gl::GL_LINK_STATUS, &mut linked);
            program
        };
        (program, linked != 0)
    }

    pub fn delete_shader(&self, shader: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glDeleteShader(shader) }
    }

    pub fn use_program(&self, program: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glUseProgram(program) }
    }

    pub fn delete_program(&self, program: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glDeleteProgram(program) }
    }

    pub fn gen_buffer(&self) -> u32 {
        let mut name = 0;
        // SAFETY: a context is current; `name` is one writable GLuint.
        unsafe { gl::glGenBuffers(1, &mut name) };
        name
    }

    pub fn bind_storage_buffer(&self, buffer: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glBindBuffer(gl::GL_SHADER_STORAGE_BUFFER, buffer) }
    }

    pub fn bind_storage_buffer_base(&self, index: u32, buffer: u32) {
        // SAFETY: a context is current; scalar arguments only.
        unsafe { gl::glBindBufferBase(gl::GL_SHADER_STORAGE_BUFFER, index, buffer) }
    }

    /// Allocates the bound storage buffer as `GL_STREAM_READ`, optionally initialized.
    ///
    /// # Panics
    ///
    /// Panics if `data` is present with a length other than `size`.
    pub fn storage_buffer_data(&self, size: usize, data: Option<&[u8]>) {
        assert!(data.is_none_or(|bytes| bytes.len() == size));
        let pointer = data.map_or(std::ptr::null(), |bytes| bytes.as_ptr().cast());
        // SAFETY: a context is current; `pointer` is null or valid for `size`
        // readable bytes (checked above).
        unsafe {
            gl::glBufferData(
                gl::GL_SHADER_STORAGE_BUFFER,
                size as isize,
                pointer,
                gl::GL_STREAM_READ,
            )
        }
    }

    pub fn storage_buffer_sub_data(&self, data: &[u8]) {
        // SAFETY: a context is current; `data` is valid for its length.
        unsafe {
            gl::glBufferSubData(
                gl::GL_SHADER_STORAGE_BUFFER,
                0,
                data.len() as isize,
                data.as_ptr().cast(),
            )
        }
    }

    /// Maps the bound storage buffer read-only, copies its prefix and unmaps.
    ///
    /// Returns `false` if mapping failed or the unmap reported corruption.
    pub fn read_storage_buffer(&self, out: &mut [u8]) -> bool {
        // SAFETY: a context is current; a non-null mapping covers `out.len()`
        // readable bytes until the unmap below, and cannot alias `out`.
        unsafe {
            let mapped = gl::glMapBufferRange(
                gl::GL_SHADER_STORAGE_BUFFER,
                0,
                out.len() as isize,
                gl::GL_MAP_READ_BIT,
            );
            if mapped.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(mapped.cast::<u8>(), out.as_mut_ptr(), out.len());
            gl::glUnmapBuffer(gl::GL_SHADER_STORAGE_BUFFER) != 0
        }
    }

    pub fn delete_buffer(&self, buffer: u32) {
        // SAFETY: a context is current; `buffer` is one readable GLuint.
        unsafe { gl::glDeleteBuffers(1, &buffer) }
    }
}
