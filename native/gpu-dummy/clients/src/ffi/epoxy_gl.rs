// SPDX-License-Identifier: AGPL-3.0-only
//! OpenGL ES 3.1 entry points and constants used by the probes, through libepoxy.

use std::ffi::{c_char, c_void};

pub(crate) type GLenum = u32;
pub(crate) type GLuint = u32;
pub(crate) type GLint = i32;
pub(crate) type GLsizei = i32;
pub(crate) type GLbitfield = u32;
pub(crate) type GLsync = *mut c_void;

pub const GL_NO_ERROR: GLenum = 0;
pub const GL_RENDERER: GLenum = 0x1f01;
pub const GL_COLOR_BUFFER_BIT: GLbitfield = 0x4000;
pub const GL_SCISSOR_TEST: GLenum = 0x0c11;
pub const GL_TEXTURE_2D: GLenum = 0x0de1;
pub const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
pub const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
pub const GL_NEAREST: GLint = 0x2600;
pub const GL_FRAMEBUFFER: GLenum = 0x8d40;
pub const GL_COLOR_ATTACHMENT0: GLenum = 0x8ce0;
pub const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8cd5;
pub const GL_RGBA: GLenum = 0x1908;
pub const GL_UNSIGNED_BYTE: GLenum = 0x1401;
pub const GL_COMPUTE_SHADER: GLenum = 0x91b9;
pub const GL_COMPILE_STATUS: GLenum = 0x8b81;
pub const GL_LINK_STATUS: GLenum = 0x8b82;
pub const GL_SHADER_STORAGE_BUFFER: GLenum = 0x90d2;
pub const GL_STREAM_READ: GLenum = 0x88e1;
pub const GL_TEXTURE0: GLenum = 0x84c0;
pub const GL_TEXTURE1: GLenum = 0x84c1;
pub const GL_BUFFER_UPDATE_BARRIER_BIT: GLbitfield = 0x0200;
pub const GL_MAP_READ_BIT: GLbitfield = 0x0001;
pub const GL_SYNC_GPU_COMMANDS_COMPLETE: GLenum = 0x9117;
pub const GL_SYNC_FLUSH_COMMANDS_BIT: GLbitfield = 0x0001;
pub const GL_ALREADY_SIGNALED: GLenum = 0x911a;
pub const GL_CONDITION_SATISFIED: GLenum = 0x911c;

super::epoxy_api! {
    fn glGetError = epoxy_glGetError() -> GLenum;
    fn glGetString = epoxy_glGetString(name: GLenum) -> *const u8;
    fn glViewport = epoxy_glViewport(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
    fn glClearColor = epoxy_glClearColor(red: f32, green: f32, blue: f32, alpha: f32);
    fn glClear = epoxy_glClear(mask: GLbitfield);
    fn glEnable = epoxy_glEnable(capability: GLenum);
    fn glDisable = epoxy_glDisable(capability: GLenum);
    fn glScissor = epoxy_glScissor(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
    fn glFinish = epoxy_glFinish();
    fn glGenTextures = epoxy_glGenTextures(count: GLsizei, textures: *mut GLuint);
    fn glBindTexture = epoxy_glBindTexture(target: GLenum, texture: GLuint);
    fn glDeleteTextures = epoxy_glDeleteTextures(count: GLsizei, textures: *const GLuint);
    fn glTexParameteri = epoxy_glTexParameteri(target: GLenum, name: GLenum, value: GLint);
    fn glEGLImageTargetTexture2DOES = epoxy_glEGLImageTargetTexture2DOES(
        target: GLenum, image: *mut c_void);
    fn glActiveTexture = epoxy_glActiveTexture(unit: GLenum);
    fn glGenFramebuffers = epoxy_glGenFramebuffers(count: GLsizei, framebuffers: *mut GLuint);
    fn glBindFramebuffer = epoxy_glBindFramebuffer(target: GLenum, framebuffer: GLuint);
    fn glDeleteFramebuffers = epoxy_glDeleteFramebuffers(count: GLsizei, framebuffers: *const GLuint);
    fn glFramebufferTexture2D = epoxy_glFramebufferTexture2D(
        target: GLenum, attachment: GLenum, texture_target: GLenum, texture: GLuint, level: GLint);
    fn glCheckFramebufferStatus = epoxy_glCheckFramebufferStatus(target: GLenum) -> GLenum;
    fn glReadPixels = epoxy_glReadPixels(
        x: GLint, y: GLint, width: GLsizei, height: GLsizei, format: GLenum, kind: GLenum,
        pixels: *mut c_void);
    fn glCreateShader = epoxy_glCreateShader(kind: GLenum) -> GLuint;
    fn glShaderSource = epoxy_glShaderSource(
        shader: GLuint, count: GLsizei, strings: *const *const c_char, lengths: *const GLint);
    fn glCompileShader = epoxy_glCompileShader(shader: GLuint);
    fn glGetShaderiv = epoxy_glGetShaderiv(shader: GLuint, name: GLenum, value: *mut GLint);
    fn glGetShaderInfoLog = epoxy_glGetShaderInfoLog(
        shader: GLuint, capacity: GLsizei, length: *mut GLsizei, log: *mut c_char);
    fn glDeleteShader = epoxy_glDeleteShader(shader: GLuint);
    fn glCreateProgram = epoxy_glCreateProgram() -> GLuint;
    fn glAttachShader = epoxy_glAttachShader(program: GLuint, shader: GLuint);
    fn glLinkProgram = epoxy_glLinkProgram(program: GLuint);
    fn glGetProgramiv = epoxy_glGetProgramiv(program: GLuint, name: GLenum, value: *mut GLint);
    fn glUseProgram = epoxy_glUseProgram(program: GLuint);
    fn glDeleteProgram = epoxy_glDeleteProgram(program: GLuint);
    fn glGenBuffers = epoxy_glGenBuffers(count: GLsizei, buffers: *mut GLuint);
    fn glBindBuffer = epoxy_glBindBuffer(target: GLenum, buffer: GLuint);
    fn glBindBufferBase = epoxy_glBindBufferBase(target: GLenum, index: GLuint, buffer: GLuint);
    fn glBufferData = epoxy_glBufferData(
        target: GLenum, size: isize, data: *const c_void, usage: GLenum);
    fn glBufferSubData = epoxy_glBufferSubData(
        target: GLenum, offset: isize, size: isize, data: *const c_void);
    fn glMapBufferRange = epoxy_glMapBufferRange(
        target: GLenum, offset: isize, length: isize, access: GLbitfield) -> *mut c_void;
    fn glUnmapBuffer = epoxy_glUnmapBuffer(target: GLenum) -> u8;
    fn glDeleteBuffers = epoxy_glDeleteBuffers(count: GLsizei, buffers: *const GLuint);
    fn glDispatchCompute = epoxy_glDispatchCompute(x: GLuint, y: GLuint, z: GLuint);
    fn glMemoryBarrier = epoxy_glMemoryBarrier(barriers: GLbitfield);
    fn glFenceSync = epoxy_glFenceSync(condition: GLenum, flags: GLbitfield) -> GLsync;
    fn glClientWaitSync = epoxy_glClientWaitSync(
        sync: GLsync, flags: GLbitfield, timeout: u64) -> GLenum;
    fn glDeleteSync = epoxy_glDeleteSync(sync: GLsync);
}
