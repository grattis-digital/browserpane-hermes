// SPDX-License-Identifier: AGPL-3.0-only
//! Fixture production and the two measured readback strategies.
use super::{
    Gpu, Times, check,
    clock::{Clock, elapsed_ns, now_ns},
    failed,
    gl::{self, GLint, GLsizeiptr, GLuint, Gl},
    groups, no_gl_error,
    profile::Stage,
    slot, uniform,
};
use std::ptr;

impl Gpu {
    pub fn render(&mut self, scene: i32, frame: i32, index: i32) -> Result<(), String> {
        let index = slot(index, 2).ok_or_else(failed)?;
        if !(0..=9).contains(&scene) || !(0..=128).contains(&frame) {
            return Err(failed());
        }
        let gl = self.context.gl();
        let (fixture, extent) = (self.programs.fixture, self.extent);
        self.use_sized(gl, fixture);
        gl.uniform_1i(uniform(gl, fixture, c"scene"), scene);
        gl.uniform_1i(uniform(gl, fixture, c"frame"), frame);
        gl.bind_image_texture(
            0,
            self.texture[index],
            0,
            gl::FALSE,
            0,
            gl::WRITE_ONLY,
            gl::RGBA8,
        );
        // SAFETY: the fixture shader binds no buffer, and GL discards image
        // stores that fall outside the bound texture.
        unsafe {
            gl.dispatch_compute(
                groups((extent.width + 7) / 8),
                groups((extent.height + 7) / 8),
                1,
            )
        };
        gl.memory_barrier(gl::SHADER_IMAGE_ACCESS_BARRIER_BIT | gl::FRAMEBUFFER_BARRIER_BIT);
        // Fixture production is completed before BOTH timed strategies. This is a
        // ready-texture component comparison, not overlapping compositor rendering.
        gl.finish();
        check(no_gl_error(gl))
    }

    pub fn capture_full(&mut self, index: i32) -> Result<Times, String> {
        let index = slot(index, 1).ok_or_else(failed)?;
        if self.full.len() != self.geometry.pixels() {
            return Err(failed());
        }
        let gl = self.context.gl();
        let mut times = Times::default();
        let (wall, cpu) = (now_ns(Clock::Monotonic), now_ns(Clock::ThreadCpu));
        gl.bind_framebuffer(gl::FRAMEBUFFER, self.framebuffer);
        gl.framebuffer_texture_2d(
            gl::FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::TEXTURE_2D,
            self.texture[index],
            0,
        );
        if gl.check_framebuffer_status(gl::FRAMEBUFFER) != gl::FRAMEBUFFER_COMPLETE {
            return Err(failed());
        }
        // SAFETY: `full` was just checked to hold width*height `u32`s. This
        // crate never binds a pixel-pack buffer or changes pack state, so GL
        // writes exactly width*height tightly packed RGBA8 pixels into it.
        unsafe {
            gl.read_pixels(
                0,
                0,
                self.extent.width,
                self.extent.height,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                self.full.as_mut_ptr().cast(),
            )
        };
        times.wall_ns = elapsed_ns(Clock::Monotonic, wall);
        times.cpu_ns = elapsed_ns(Clock::ThreadCpu, cpu);
        check(no_gl_error(gl))?;
        Ok(times)
    }

    pub fn capture_compact(
        &mut self,
        index: i32,
        wrong_candidate: bool,
        valid: bool,
    ) -> Result<Times, String> {
        let index = slot(index, 1).ok_or_else(failed)?;
        let tiles = self.geometry.tiles();
        if self.header.len() != 3 * tiles + 1 || self.payload.len() != tiles * 1024 {
            return Err(failed());
        }
        let gl = self.context.gl();
        let mut times = Times::default();
        self.queries.reset(gl);
        let (wall, cpu) = (now_ns(Clock::Monotonic), now_ns(Clock::ThreadCpu));
        let zero: u32 = 0;
        gl.bind_buffer(gl::SHADER_STORAGE_BUFFER, self.buffer[0]);
        // SAFETY: GL reads exactly the four bytes of `zero` to reset the count.
        unsafe { gl.buffer_sub_data(gl::SHADER_STORAGE_BUFFER, 0, 4, (&raw const zero).cast()) };
        if !self.find_motion(gl, index) {
            return Err(failed());
        }
        self.verify_and_gather(gl, index, wrong_candidate, valid);
        gl.memory_barrier(gl::BUFFER_UPDATE_BARRIER_BIT);
        if !read_buffer(gl, self.buffer[0], &mut self.header) {
            return Err(failed());
        }
        let metadata_end = now_ns(Clock::Monotonic);
        // Bound the GPU-produced count before it sizes the payload copy.
        let count = usize::try_from(self.header[0]).map_err(|_| failed())?;
        if count > tiles || !read_buffer(gl, self.buffer[1], &mut self.payload[..count * 1024]) {
            return Err(failed());
        }
        times.wall_ns = elapsed_ns(Clock::Monotonic, wall);
        times.cpu_ns = elapsed_ns(Clock::ThreadCpu, cpu);
        times.metadata_ns = metadata_end.wrapping_sub(wall);
        times.payload_ns = times.wall_ns.wrapping_sub(times.metadata_ns);
        check(no_gl_error(gl) && self.queries.collect(gl, &mut times))?;
        Ok(times)
    }

    /// Exact per-pixel verification and dirty-tile gathering in one dispatch.
    fn verify_and_gather(&self, gl: Gl<'_>, index: usize, wrong_candidate: bool, valid: bool) {
        let (compact, extent) = (self.programs.compact, self.extent);
        self.queries.start(gl, Stage::VerifyGather);
        self.use_sized(gl, compact);
        gl.uniform_1i(
            uniform(gl, compact, c"wrong_candidate"),
            GLint::from(wrong_candidate),
        );
        gl.uniform_1i(uniform(gl, compact, c"history_valid"), GLint::from(valid));
        for (unit, source) in (0..).zip([index, 1 - index, 2]) {
            gl.bind_image_texture(
                unit,
                self.texture[source],
                0,
                gl::FALSE,
                0,
                gl::READ_ONLY,
                gl::R32UI,
            );
        }
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 2, self.buffer[0]);
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 3, self.buffer[1]);
        // SAFETY: one workgroup per tile reads and writes its own header
        // words and takes at most one payload slot from the count that
        // `capture_compact` reset to zero, so every access stays inside the
        // header and payload buffers that `allocate` sized for `size`.
        unsafe { gl.dispatch_compute(groups(extent.columns()), groups(extent.tile_rows()), 1) };
        self.queries.end(gl);
    }
}

/// Copies the first `output.len()` words of `buffer` through a read mapping.
fn read_buffer(gl: Gl<'_>, buffer: GLuint, output: &mut [u32]) -> bool {
    if output.is_empty() {
        return true;
    }
    let bytes = size_of_val(output);
    let Ok(length) = GLsizeiptr::try_from(bytes) else {
        return false;
    };
    gl.bind_buffer(gl::SHADER_STORAGE_BUFFER, buffer);
    let mapped = gl.map_buffer_range(gl::SHADER_STORAGE_BUFFER, 0, length, gl::MAP_READ_BIT);
    if mapped.is_null() {
        return false;
    }
    // SAFETY: GL maps exactly `bytes` readable bytes or fails with null when
    // the range exceeds the buffer. `output` is a separate allocation of
    // exactly `bytes` bytes, and the mapping lives until the unmap below.
    unsafe { ptr::copy_nonoverlapping(mapped.cast::<u8>(), output.as_mut_ptr().cast(), bytes) };
    // SAFETY: only the raw pointer above referred to the mapping, and it is
    // not used again.
    unsafe { gl.unmap_buffer(gl::SHADER_STORAGE_BUFFER) == gl::TRUE }
}
