// SPDX-License-Identifier: AGPL-3.0-only
//! Compute-program compilation with a compile-time variant definition.
use super::{
    gl::{self, GLchar, GLint, GLuint, Gl},
    report,
};
use std::ptr;

/// Compiles and links one compute shader, returning zero on any failure.
pub(super) fn compile(gl: Gl<'_>, source: &str, deduplicate: bool) -> GLuint {
    // Preserve #version as the first line. Select at compile time so even the
    // control shader has no added per-pixel uniform branch/register pressure.
    let Some(newline) = source.find('\n') else {
        return 0;
    };
    let (version, body) = source.split_at(newline + 1);
    let define = if deduplicate {
        "#define BPANE_DEDUPLICATE 1\n"
    } else {
        "#define BPANE_DEDUPLICATE 0\n"
    };
    let parts = [version, define, body];
    let pointers = parts.map(|part| part.as_ptr().cast::<GLchar>());
    let mut lengths: [GLint; 3] = [0; 3];
    for (length, part) in lengths.iter_mut().zip(parts) {
        let Ok(bytes) = GLint::try_from(part.len()) else {
            return 0;
        };
        *length = bytes;
    }
    let shader = gl.create_shader(gl::COMPUTE_SHADER);
    // SAFETY: three live strings with their exact byte lengths, so no NUL
    // terminator is needed; GL copies the source before returning.
    unsafe { gl.shader_source(shader, 3, pointers.as_ptr(), lengths.as_ptr()) };
    gl.compile_shader(shader);
    let mut ok: GLint = 0;
    // SAFETY: COMPILE_STATUS returns exactly one GLint into `ok`.
    unsafe { gl.get_shader_iv(shader, gl::COMPILE_STATUS, &mut ok) };
    if ok == 0 {
        report_log(gl, shader);
        gl.delete_shader(shader);
        return 0;
    }
    let program = gl.create_program();
    gl.attach_shader(program, shader);
    gl.link_program(program);
    gl.delete_shader(shader);
    // SAFETY: LINK_STATUS returns exactly one GLint into `ok`.
    unsafe { gl.get_program_iv(program, gl::LINK_STATUS, &mut ok) };
    if ok == 0 {
        gl.delete_program(program);
        return 0;
    }
    program
}

fn report_log(gl: Gl<'_>, shader: GLuint) {
    let mut log = [0u8; 4096];
    // SAFETY: GL writes at most the stated capacity, including the terminator,
    // into `log`; a null length output is permitted.
    unsafe { gl.get_shader_info_log(shader, 4096, ptr::null_mut(), log.as_mut_ptr().cast()) };
    let end = log.iter().position(|&byte| byte == 0).unwrap_or(log.len());
    report(&[b"Shader: ", &log[..end]]);
}
