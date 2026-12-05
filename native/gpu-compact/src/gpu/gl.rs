// SPDX-License-Identifier: AGPL-3.0-only
//! Minimal hand-declared GLES 3.1 bindings through libepoxy.
//!
//! libepoxy does not export GL entry points as functions. Each `epoxy_glFoo` is
//! a writable function-pointer variable that starts at a resolver thunk and is
//! rewritten on first use, so every call reads the variable by value. Types,
//! signatures and constants below are transcribed from libepoxy 1.5.10
//! `epoxy/gl_generated.h` and were compared with that header in the build image.
use std::{
    ffi::{c_char, c_void},
    marker::PhantomData,
};

pub(crate) type GLenum = u32;
pub(crate) type GLbitfield = u32;
pub(crate) type GLboolean = u8;
pub(crate) type GLint = i32;
pub(crate) type GLuint = u32;
pub(crate) type GLsizei = i32;
pub(crate) type GLchar = c_char;
pub(crate) type GLubyte = u8;
pub(crate) type GLintptr = isize;
pub(crate) type GLsizeiptr = isize;
pub(crate) type GLuint64 = u64;

pub(crate) const NO_ERROR: GLenum = 0;
pub(crate) const FALSE: GLboolean = 0;
pub(crate) const TRUE: GLboolean = 1;
pub(crate) const UNSIGNED_BYTE: GLenum = 0x1401;
pub(crate) const RGBA: GLenum = 0x1908;
pub(crate) const RENDERER: GLenum = 0x1F01;
pub(crate) const VERSION: GLenum = 0x1F02;
pub(crate) const NEAREST: GLint = 0x2600;
pub(crate) const TEXTURE_MAG_FILTER: GLenum = 0x2800;
pub(crate) const TEXTURE_MIN_FILTER: GLenum = 0x2801;
pub(crate) const TEXTURE_2D: GLenum = 0x0DE1;
pub(crate) const RGBA8: GLenum = 0x8058;
pub(crate) const R32UI: GLenum = 0x8236;
pub(crate) const QUERY_COUNTER_BITS_EXT: GLenum = 0x8864;
pub(crate) const QUERY_RESULT_EXT: GLenum = 0x8866;
pub(crate) const QUERY_RESULT_AVAILABLE_EXT: GLenum = 0x8867;
pub(crate) const READ_ONLY: GLenum = 0x88B8;
pub(crate) const WRITE_ONLY: GLenum = 0x88B9;
pub(crate) const TIME_ELAPSED_EXT: GLenum = 0x88BF;
pub(crate) const DYNAMIC_READ: GLenum = 0x88E9;
pub(crate) const DYNAMIC_COPY: GLenum = 0x88EA;
pub(crate) const COMPILE_STATUS: GLenum = 0x8B81;
pub(crate) const LINK_STATUS: GLenum = 0x8B82;
pub(crate) const FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
pub(crate) const COLOR_ATTACHMENT0: GLenum = 0x8CE0;
pub(crate) const FRAMEBUFFER: GLenum = 0x8D40;
pub(crate) const GPU_DISJOINT_EXT: GLenum = 0x8FBB;
pub(crate) const IMAGE_FORMAT_COMPATIBILITY_TYPE: GLenum = 0x90C7;
pub(crate) const IMAGE_FORMAT_COMPATIBILITY_BY_SIZE: GLint = 0x90C8;
pub(crate) const SHADER_STORAGE_BUFFER: GLenum = 0x90D2;
pub(crate) const COMPUTE_SHADER: GLenum = 0x91B9;
pub(crate) const MAP_READ_BIT: GLbitfield = 0x0001;
pub(crate) const SHADER_IMAGE_ACCESS_BARRIER_BIT: GLbitfield = 0x0020;
pub(crate) const BUFFER_UPDATE_BARRIER_BIT: GLbitfield = 0x0200;
pub(crate) const FRAMEBUFFER_BARRIER_BIT: GLbitfield = 0x0400;
pub(crate) const SHADER_STORAGE_BARRIER_BIT: GLbitfield = 0x2000;

/// Proof that the owning [`super::context::Context`] is current on this thread.
///
/// Only `Context::gl` creates it. The borrow keeps the context alive, and the
/// raw-pointer marker keeps the token on the thread that made it current.
#[derive(Clone, Copy)]
pub(crate) struct Gl<'context> {
    _current: PhantomData<(&'context (), *const ())>,
}

impl Gl<'_> {
    /// # Safety
    /// A GLES 3.1 context must be current on the calling thread and must stay
    /// current, on this thread only, for the whole lifetime of the token.
    pub(super) unsafe fn assume_current() -> Self {
        Self {
            _current: PhantomData,
        }
    }

    /// Whether the current context advertises `extension`.
    pub(crate) fn has_extension(self, extension: &std::ffi::CStr) -> bool {
        // SAFETY: the token proves a current context, and `extension` is a live
        // NUL-terminated string that libepoxy only reads during the call.
        unsafe { epoxy_has_gl_extension(extension.as_ptr()) }
    }
}

#[link(name = "epoxy")]
unsafe extern "C" {
    fn epoxy_has_gl_extension(extension: *const c_char) -> bool;
}

/// Declares libepoxy dispatch variables and the `Gl` methods calling them.
///
/// `safe` entries take only scalars: with a current context GL reports misuse
/// as a GL error, or libepoxy aborts when the entry point does not exist.
/// `unsafe` entries take pointers or run shaders, so the caller owes more.
macro_rules! gl_calls {
    ($($kind:tt fn $name:ident = $symbol:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        #[link(name = "epoxy")]
        #[allow(non_upper_case_globals)]
        unsafe extern "C" {
            $(static mut $symbol: unsafe extern "C" fn($($ty),*) $(-> $ret)?;)*
        }

        #[allow(clippy::too_many_arguments)]
        impl Gl<'_> {
            $(gl_calls!(@method $kind $name $symbol($($arg: $ty),*) $(-> $ret)?);)*
        }
    };
    (@method safe $name:ident $symbol:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        pub(crate) fn $name(self, $($arg: $ty),*) $(-> $ret)? {
            // SAFETY: libepoxy initializes the variable to a valid entry point
            // and rewrites it only inside calls. A token exists on one thread
            // at a time, so that rewrite never races this by-value read. The
            // token also proves a current context, and scalar arguments
            // cannot violate memory safety.
            unsafe { $symbol($($arg),*) }
        }
    };
    (@method unsafe $name:ident $symbol:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        /// # Safety
        /// Pointer arguments must be valid for what GL reads or writes for the
        /// given arguments, and a dispatched shader must stay inside the
        /// images and buffers bound for it.
        pub(crate) unsafe fn $name(self, $($arg: $ty),*) $(-> $ret)? {
            // SAFETY: the dispatch variable is valid as for scalar calls; the
            // caller upholds the pointer and shader contract stated above.
            unsafe { $symbol($($arg),*) }
        }
    };
}

/// Declares slice-based object-name generation and deletion.
macro_rules! gl_name_calls {
    ($($name:ident = $symbol:ident($slice:ty, $pointer:ty, $as_pointer:ident);)*) => {
        #[link(name = "epoxy")]
        #[allow(non_upper_case_globals)]
        unsafe extern "C" {
            $(static mut $symbol: unsafe extern "C" fn(GLsizei, $pointer);)*
        }

        impl Gl<'_> {
            $(pub(crate) fn $name(self, names: $slice) {
                // A count that does not fit is a programmer error; zero makes
                // GL touch nothing instead of trusting a truncated length.
                let count = GLsizei::try_from(names.len()).unwrap_or(0);
                // SAFETY: valid dispatch variable and current context as above;
                // GL reads or writes exactly `count` names, which `names` holds.
                unsafe { $symbol(count, names.$as_pointer()) }
            })*
        }
    };
}

gl_calls! {
    safe fn get_error = epoxy_glGetError() -> GLenum;
    safe fn get_string = epoxy_glGetString(name: GLenum) -> *const GLubyte;
    safe fn finish = epoxy_glFinish();
    safe fn create_shader = epoxy_glCreateShader(kind: GLenum) -> GLuint;
    safe fn compile_shader = epoxy_glCompileShader(shader: GLuint);
    safe fn delete_shader = epoxy_glDeleteShader(shader: GLuint);
    safe fn create_program = epoxy_glCreateProgram() -> GLuint;
    safe fn attach_shader = epoxy_glAttachShader(program: GLuint, shader: GLuint);
    safe fn link_program = epoxy_glLinkProgram(program: GLuint);
    safe fn delete_program = epoxy_glDeleteProgram(program: GLuint);
    safe fn use_program = epoxy_glUseProgram(program: GLuint);
    safe fn uniform_1i = epoxy_glUniform1i(location: GLint, v0: GLint);
    safe fn uniform_2i = epoxy_glUniform2i(location: GLint, v0: GLint, v1: GLint);
    safe fn bind_texture = epoxy_glBindTexture(target: GLenum, texture: GLuint);
    safe fn tex_parameter_i = epoxy_glTexParameteri(target: GLenum, pname: GLenum, param: GLint);
    safe fn tex_storage_2d = epoxy_glTexStorage2D(
        target: GLenum, levels: GLsizei, format: GLenum, width: GLsizei, height: GLsizei);
    safe fn bind_image_texture = epoxy_glBindImageTexture(
        unit: GLuint, texture: GLuint, level: GLint, layered: GLboolean, layer: GLint,
        access: GLenum, format: GLenum);
    safe fn bind_buffer = epoxy_glBindBuffer(target: GLenum, buffer: GLuint);
    safe fn bind_buffer_base = epoxy_glBindBufferBase(target: GLenum, index: GLuint, buffer: GLuint);
    safe fn memory_barrier = epoxy_glMemoryBarrier(barriers: GLbitfield);
    safe fn bind_framebuffer = epoxy_glBindFramebuffer(target: GLenum, framebuffer: GLuint);
    safe fn framebuffer_texture_2d = epoxy_glFramebufferTexture2D(
        target: GLenum, attachment: GLenum, textarget: GLenum, texture: GLuint, level: GLint);
    safe fn check_framebuffer_status = epoxy_glCheckFramebufferStatus(target: GLenum) -> GLenum;
    safe fn map_buffer_range = epoxy_glMapBufferRange(
        target: GLenum, offset: GLintptr, length: GLsizeiptr, access: GLbitfield) -> *mut c_void;
    safe fn begin_query_ext = epoxy_glBeginQueryEXT(target: GLenum, id: GLuint);
    safe fn end_query_ext = epoxy_glEndQueryEXT(target: GLenum);

    unsafe fn shader_source = epoxy_glShaderSource(
        shader: GLuint, count: GLsizei, strings: *const *const GLchar, lengths: *const GLint);
    unsafe fn get_shader_iv = epoxy_glGetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint);
    unsafe fn get_shader_info_log = epoxy_glGetShaderInfoLog(
        shader: GLuint, capacity: GLsizei, length: *mut GLsizei, log: *mut GLchar);
    unsafe fn get_program_iv = epoxy_glGetProgramiv(
        program: GLuint, pname: GLenum, params: *mut GLint);
    unsafe fn get_uniform_location = epoxy_glGetUniformLocation(
        program: GLuint, name: *const GLchar) -> GLint;
    unsafe fn get_integer_v = epoxy_glGetIntegerv(pname: GLenum, data: *mut GLint);
    unsafe fn get_tex_parameter_iv = epoxy_glGetTexParameteriv(
        target: GLenum, pname: GLenum, params: *mut GLint);
    unsafe fn buffer_data = epoxy_glBufferData(
        target: GLenum, size: GLsizeiptr, data: *const c_void, usage: GLenum);
    unsafe fn buffer_sub_data = epoxy_glBufferSubData(
        target: GLenum, offset: GLintptr, size: GLsizeiptr, data: *const c_void);
    unsafe fn unmap_buffer = epoxy_glUnmapBuffer(target: GLenum) -> GLboolean;
    unsafe fn dispatch_compute = epoxy_glDispatchCompute(x: GLuint, y: GLuint, z: GLuint);
    unsafe fn read_pixels = epoxy_glReadPixels(
        x: GLint, y: GLint, width: GLsizei, height: GLsizei, format: GLenum, kind: GLenum,
        pixels: *mut c_void);
    unsafe fn get_query_iv_ext = epoxy_glGetQueryivEXT(
        target: GLenum, pname: GLenum, params: *mut GLint);
    unsafe fn get_query_object_uiv_ext = epoxy_glGetQueryObjectuivEXT(
        id: GLuint, pname: GLenum, params: *mut GLuint);
    unsafe fn get_query_object_ui64v_ext = epoxy_glGetQueryObjectui64vEXT(
        id: GLuint, pname: GLenum, params: *mut GLuint64);
}

gl_name_calls! {
    gen_textures = epoxy_glGenTextures(&mut [GLuint], *mut GLuint, as_mut_ptr);
    gen_buffers = epoxy_glGenBuffers(&mut [GLuint], *mut GLuint, as_mut_ptr);
    gen_framebuffers = epoxy_glGenFramebuffers(&mut [GLuint], *mut GLuint, as_mut_ptr);
    gen_queries_ext = epoxy_glGenQueriesEXT(&mut [GLuint], *mut GLuint, as_mut_ptr);
    delete_textures = epoxy_glDeleteTextures(&[GLuint], *const GLuint, as_ptr);
    delete_buffers = epoxy_glDeleteBuffers(&[GLuint], *const GLuint, as_ptr);
    delete_framebuffers = epoxy_glDeleteFramebuffers(&[GLuint], *const GLuint, as_ptr);
    delete_queries_ext = epoxy_glDeleteQueriesEXT(&[GLuint], *const GLuint, as_ptr);
}
