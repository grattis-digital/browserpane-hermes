// SPDX-License-Identifier: AGPL-3.0-only
//! Owned EGL/GBM/GLES resources of the probe, driven through libepoxy.
//!
//! `Gpu` owns the context, programs, textures and buffers; the submodules hold
//! the measured capture paths, the content index passes and the FFI surface.
mod capture;
mod clock;
mod context;
mod egl;
mod gl;
mod motion;
mod profile;
mod program;

use crate::{config::Config, geometry::Geometry};
use context::Context;
use gl::{GLenum, GLint, GLsizei, GLsizeiptr, GLuint, Gl};
use profile::StageQueries;
use std::{cell::Cell, ffi::CStr, io::Write, ptr};

/// Fixture, verify/gather, row fingerprint, lookup and index-clear sources.
const SHADERS: [&str; 5] = [
    include_str!("../shaders/fixture.comp"),
    include_str!("../shaders/compact.comp"),
    include_str!("../shaders/rows.comp"),
    include_str!("../shaders/motion.comp"),
    include_str!("../shaders/index-clear.comp"),
];

#[derive(Default)]
pub(crate) struct Times {
    pub wall_ns: u64,
    pub cpu_ns: u64,
    pub metadata_ns: u64,
    pub payload_ns: u64,
    pub stage_query_ns: [u64; 4],
}

/// Constructor-validated dimensions in GL's signed size type.
#[derive(Clone, Copy)]
struct Extent {
    width: GLsizei,
    height: GLsizei,
}

impl Extent {
    fn columns(self) -> GLsizei {
        (self.width + 31) / 32
    }

    fn tile_rows(self) -> GLsizei {
        (self.height + 31) / 32
    }

    fn tiles(self) -> GLsizei {
        self.columns() * self.tile_rows()
    }
}

#[derive(Default)]
struct Programs {
    fixture: GLuint,
    compact: GLuint,
    fingerprints: GLuint,
    motion: GLuint,
    index_clear: GLuint,
}

pub(crate) struct Gpu {
    pub geometry: Geometry,
    pub deduplicate: bool,
    pub profile: bool,
    pub full: Vec<u32>,
    pub header: Vec<u32>,
    pub payload: Vec<u32>,
    extent: Extent,
    programs: Programs,
    texture: [GLuint; 3],
    rows: [GLuint; 3],
    // Whether the matching rows buffer has been fully written on the GPU.
    indexed: [Cell<bool>; 3],
    buffer: [GLuint; 2],
    framebuffer: GLuint,
    queries: StageQueries,
    // EGL context ownership must never cross threads: `Context` is neither
    // `Send` nor `Sync`. It is the last field, so `Drop` below deletes the GL
    // objects while the context is still current.
    context: Context,
}

impl Gpu {
    pub fn new(geometry: Geometry, config: &Config) -> Result<Self, String> {
        Self::build(geometry, config).ok_or_else(|| "GPU initialization failed".into())
    }

    fn build(geometry: Geometry, config: &Config) -> Option<Self> {
        if SHADERS
            .iter()
            .any(|source| source.is_empty() || source.len() > 32768)
        {
            return None;
        }
        let extent = Extent {
            width: GLsizei::try_from(geometry.width).ok()?,
            height: GLsizei::try_from(geometry.height).ok()?,
        };
        let mut gpu = Self {
            geometry,
            deduplicate: config.deduplicate,
            profile: config.profile,
            full: vec![0; geometry.pixels()],
            header: vec![0; 3 * geometry.tiles() + 1],
            payload: vec![0; geometry.tiles() * 1024],
            extent,
            programs: Programs::default(),
            texture: [0; 3],
            rows: [0; 3],
            indexed: Default::default(),
            buffer: [0; 2],
            framebuffer: 0,
            queries: StageQueries::new(config.profile),
            context: Context::new(config.software)?,
        };
        // A failed stage drops `gpu`, which releases whatever already exists.
        let ready = gpu.queries.init(gpu.context.gl()) && gpu.compile() && gpu.allocate();
        ready.then_some(gpu)
    }

    fn compile(&mut self) -> bool {
        let gl = self.context.gl();
        let [fixture, compact, rows, motion, index_clear] = SHADERS;
        // Every source is compiled before judging, so each failure is reported.
        self.programs = Programs {
            fixture: program::compile(gl, fixture, false),
            compact: program::compile(gl, compact, self.deduplicate),
            fingerprints: program::compile(gl, rows, false),
            motion: program::compile(gl, motion, false),
            index_clear: program::compile(gl, index_clear, false),
        };
        self.program_names().iter().all(|&program| program != 0)
    }

    fn allocate(&mut self) -> bool {
        let gl = self.context.gl();
        let Extent { width, height } = self.extent;
        let (columns, tiles) = (self.extent.columns(), self.extent.tiles());
        gl.gen_textures(&mut self.texture);
        gl.gen_buffers(&mut self.rows);
        for (&texture, &rows) in self.texture.iter().zip(&self.rows) {
            gl.bind_texture(gl::TEXTURE_2D, texture);
            gl.tex_parameter_i(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST);
            gl.tex_parameter_i(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST);
            gl.tex_storage_2d(gl::TEXTURE_2D, 1, gl::RGBA8, width, height);
            let mut compatibility: GLint = 0;
            // SAFETY: this parameter returns exactly one GLint.
            unsafe {
                gl.get_tex_parameter_iv(
                    gl::TEXTURE_2D,
                    gl::IMAGE_FORMAT_COMPATIBILITY_TYPE,
                    &mut compatibility,
                )
            };
            if compatibility != gl::IMAGE_FORMAT_COMPATIBILITY_BY_SIZE {
                return false;
            }
            allocate_storage(gl, rows, columns * (height + 2048) * 4, gl::DYNAMIC_COPY);
        }
        gl.gen_buffers(&mut self.buffer);
        allocate_storage(gl, self.buffer[0], (3 * tiles + 1) * 4, gl::DYNAMIC_READ);
        allocate_storage(gl, self.buffer[1], tiles * 4096, gl::DYNAMIC_READ);
        gl.gen_framebuffers(std::slice::from_mut(&mut self.framebuffer));
        no_gl_error(gl)
    }

    fn program_names(&self) -> [GLuint; 5] {
        let programs = &self.programs;
        [
            programs.fixture,
            programs.compact,
            programs.fingerprints,
            programs.motion,
            programs.index_clear,
        ]
    }

    /// Selects `program` and gives it the dimensions its bounds checks use.
    fn use_sized(&self, gl: Gl<'_>, program: GLuint) {
        gl.use_program(program);
        gl.uniform_2i(
            uniform(gl, program, c"size"),
            self.extent.width,
            self.extent.height,
        );
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // GL ignores zero names, so partially built state is released the same way.
        let gl = self.context.gl();
        self.queries.delete(gl);
        for program in self.program_names() {
            gl.delete_program(program);
        }
        gl.delete_textures(&self.texture);
        gl.delete_buffers(&self.buffer);
        gl.delete_buffers(&self.rows);
        gl.delete_framebuffers(&[self.framebuffer]);
    }
}

fn allocate_storage(gl: Gl<'_>, buffer: GLuint, bytes: GLsizei, usage: GLenum) {
    gl.bind_buffer(gl::SHADER_STORAGE_BUFFER, buffer);
    // SAFETY: a null data pointer makes GL allocate uninitialized storage
    // without reading client memory. `bytes` is bounded by `Geometry`.
    unsafe {
        gl.buffer_data(
            gl::SHADER_STORAGE_BUFFER,
            bytes as GLsizeiptr,
            ptr::null(),
            usage,
        )
    };
}

fn uniform(gl: Gl<'_>, program: GLuint, name: &CStr) -> GLint {
    // SAFETY: `name` is a live NUL-terminated string that GL only reads.
    unsafe { gl.get_uniform_location(program, name.as_ptr()) }
}

/// Workgroup count from a non-negative, `Geometry`-bounded extent.
fn groups(count: GLsizei) -> GLuint {
    count.unsigned_abs()
}

/// Reports and consumes the context's pending GL error, if any.
fn no_gl_error(gl: Gl<'_>) -> bool {
    let error = gl.get_error();
    if error != gl::NO_ERROR {
        eprintln!("GL error: {error:x}");
    }
    error == gl::NO_ERROR
}

/// Writes one diagnostic line of raw driver bytes to stderr in a single write.
fn report(parts: &[&[u8]]) {
    let mut line = parts.concat();
    line.push(b'\n');
    // Diagnostics are best effort; a closed stderr must not change the result.
    let _ = std::io::stderr().write_all(&line);
}

fn check(ok: bool) -> Result<(), String> {
    if ok { Ok(()) } else { Err(failed()) }
}

fn failed() -> String {
    "GPU operation failed; experiment invalid".into()
}

/// A validated array index from the C-style scalar the scenario loop passes.
fn slot(index: i32, last: usize) -> Option<usize> {
    usize::try_from(index).ok().filter(|&index| index <= last)
}

#[cfg(test)]
mod tests {
    use super::{Extent, groups, slot};

    #[test]
    fn indices_and_tile_counts_are_bounded() {
        assert_eq!(slot(-1, 2), None);
        assert_eq!(slot(0, 1), Some(0));
        assert_eq!(slot(2, 2), Some(2));
        assert_eq!(slot(2, 1), None);
        let extent = Extent {
            width: 67,
            height: 73,
        };
        assert_eq!((extent.columns(), extent.tile_rows()), (3, 3));
        assert_eq!(groups(extent.tiles()), 9);
    }
}
