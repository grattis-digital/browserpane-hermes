// SPDX-License-Identifier: AGPL-3.0-only
//! Content-index passes: clear, row fingerprints and bounded lookup.
use super::{
    Gpu, check, failed,
    gl::{self, Gl},
    groups, no_gl_error,
    profile::Stage,
    slot,
};

impl Gpu {
    pub fn prime(&mut self, index: i32) -> Result<(), String> {
        let index = slot(index, 2).ok_or_else(failed)?;
        let gl = self.context.gl();
        self.index_rows(gl, index);
        gl.finish();
        check(no_gl_error(gl))
    }

    /// Rebuilds the row fingerprint index of texture `index` on the GPU.
    fn index_rows(&self, gl: Gl<'_>, index: usize) {
        let extent = self.extent;
        let columns = extent.columns();
        self.indexed[index].set(true);
        self.queries.start(gl, Stage::IndexClear);
        self.use_sized(gl, self.programs.index_clear);
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 4, self.rows[index]);
        // SAFETY: the shader only zeroes the lookup table at binding 4. Its
        // bounds come from the `size` uniform set above, the dimensions that
        // `allocate` sized every rows buffer for.
        unsafe { gl.dispatch_compute(groups(columns * 2048 / 64), 1, 1) };
        gl.memory_barrier(gl::SHADER_STORAGE_BARRIER_BIT);
        self.queries.end(gl);
        self.queries.start(gl, Stage::Fingerprints);
        self.use_sized(gl, self.programs.fingerprints);
        gl.bind_image_texture(
            0,
            self.texture[index],
            0,
            gl::FALSE,
            0,
            gl::READ_ONLY,
            gl::R32UI,
        );
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 4, self.rows[index]);
        // SAFETY: the shader returns outside `size` and otherwise writes the
        // fingerprint and eight masked probes inside the same rows buffer.
        unsafe {
            gl.dispatch_compute(
                groups((columns + 7) / 8),
                groups((extent.height + 7) / 8),
                1,
            )
        };
        gl.memory_barrier(gl::SHADER_STORAGE_BARRIER_BIT);
        self.queries.end(gl);
    }

    /// Indexes texture `index` and proposes reuse against both histories.
    ///
    /// Returns false, without dispatching the lookup, when a history index was
    /// never built: its storage would still be uninitialized.
    pub(super) fn find_motion(&self, gl: Gl<'_>, index: usize) -> bool {
        let extent = self.extent;
        if !self.indexed[1 - index].get() || !self.indexed[2].get() {
            return false;
        }
        self.index_rows(gl, index);
        self.queries.start(gl, Stage::Lookup);
        self.use_sized(gl, self.programs.motion);
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 2, self.buffer[0]);
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 4, self.rows[index]);
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 5, self.rows[1 - index]);
        gl.bind_buffer_base(gl::SHADER_STORAGE_BUFFER, 6, self.rows[2]);
        // SAFETY: all three rows buffers were written by `index_rows`, so
        // every stored row lies inside `size`. The shader reads those buffers
        // and writes per-tile header words, all allocated for `size`.
        unsafe {
            gl.dispatch_compute(
                groups((extent.columns() + 7) / 8),
                groups((extent.tile_rows() + 7) / 8),
                1,
            )
        };
        gl.memory_barrier(gl::SHADER_STORAGE_BARRIER_BIT);
        self.queries.end(gl);
        true
    }
}
