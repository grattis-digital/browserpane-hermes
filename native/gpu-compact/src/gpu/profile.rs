// SPDX-License-Identifier: AGPL-3.0-only
//! Diagnostic-only GL query intervals. V3D implements timestamps with scheduled
//! CPU-queue jobs, NOT a pure hardware GPU clock. Never pool with clean runs.
use super::{
    Times,
    gl::{self, GLint, GLuint, GLuint64, Gl},
    no_gl_error,
};

/// The four GPU-ordered passes reported in `stageQueryNs`, in output order.
#[derive(Clone, Copy)]
pub(super) enum Stage {
    IndexClear = 0,
    Fingerprints = 1,
    Lookup = 2,
    VerifyGather = 3,
}

pub(super) struct StageQueries {
    enabled: bool,
    query: [GLuint; 4],
}

impl StageQueries {
    /// No GL work happens until [`Self::init`].
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            query: [0; 4],
        }
    }

    pub(super) fn init(&mut self, gl: Gl<'_>) -> bool {
        if !self.enabled {
            return true;
        }
        if !gl.has_extension(c"GL_EXT_disjoint_timer_query") {
            eprintln!("Stage profiling unavailable: EXT_disjoint_timer_query missing");
            return false;
        }
        let mut bits: GLint = 0;
        // SAFETY: QUERY_COUNTER_BITS returns exactly one GLint into `bits`.
        unsafe { gl.get_query_iv_ext(gl::TIME_ELAPSED_EXT, gl::QUERY_COUNTER_BITS_EXT, &mut bits) };
        if bits < 30 {
            return false;
        }
        gl.gen_queries_ext(&mut self.query);
        eprintln!(
            "stage-query=EXT_disjoint_timer_query bits={bits} (driver intervals, not GPU clock attribution)"
        );
        no_gl_error(gl)
    }

    /// Reading the disjoint flag clears what happened before this capture.
    pub(super) fn reset(&self, gl: Gl<'_>) {
        if self.enabled {
            let _ = disjoint(gl);
        }
    }

    pub(super) fn start(&self, gl: Gl<'_>, stage: Stage) {
        if self.enabled {
            gl.begin_query_ext(gl::TIME_ELAPSED_EXT, self.query[stage as usize]);
        }
    }

    pub(super) fn end(&self, gl: Gl<'_>) {
        if self.enabled {
            gl.end_query_ext(gl::TIME_ELAPSED_EXT);
        }
    }

    pub(super) fn collect(&self, gl: Gl<'_>, times: &mut Times) -> bool {
        if !self.enabled {
            return true;
        }
        // Only this explicitly intrusive diagnostic waits for trailing query jobs,
        // after ALL capture work and outside the recorded capture spans. A payload
        // BO wait alone need not complete a timestamp job writing a different BO.
        gl.finish();
        // No polling loop or blocking RESULT query before availability is confirmed.
        for (&query, stage_ns) in self.query.iter().zip(&mut times.stage_query_ns) {
            let mut ready: GLuint = 0;
            // SAFETY: QUERY_RESULT_AVAILABLE returns exactly one GLuint.
            unsafe {
                gl.get_query_object_uiv_ext(query, gl::QUERY_RESULT_AVAILABLE_EXT, &mut ready)
            };
            if ready == 0 {
                eprintln!("Stage query unavailable after capture; diagnostic invalid");
                return false;
            }
            let mut value: GLuint64 = 0;
            // SAFETY: QUERY_RESULT returns exactly one GLuint64.
            unsafe { gl.get_query_object_ui64v_ext(query, gl::QUERY_RESULT_EXT, &mut value) };
            // <1s is safe even at the minimum 30-bit counter width. Do not silently
            // accept wrapped, saturated or nonsensical intervals in this finite test.
            if value == 0 || value >= 1_000_000_000 {
                return false;
            }
            *stage_ns = value;
        }
        let disjoint = disjoint(gl);
        if disjoint {
            eprintln!("Disjoint stage queries; diagnostic invalid");
        }
        !disjoint && no_gl_error(gl)
    }

    /// Queries exist only if `init` generated them, which also proves that the
    /// extension entry points are present.
    pub(super) fn delete(&mut self, gl: Gl<'_>) {
        if self.query[0] != 0 {
            gl.delete_queries_ext(&self.query);
            self.query = [0; 4];
        }
    }
}

fn disjoint(gl: Gl<'_>) -> bool {
    let mut disjoint: GLint = 0;
    // SAFETY: GPU_DISJOINT returns exactly one GLint into `disjoint`.
    unsafe { gl.get_integer_v(gl::GPU_DISJOINT_EXT, &mut disjoint) };
    disjoint != 0
}
