// SPDX-License-Identifier: AGPL-3.0-only
//! Cached GLES comparison kernel variants on immutable leased frame pairs.

mod fixture;
mod sources;

pub use fixture::{compare_fixture, compare_oracle};

use crate::clock::now_ms;
use crate::gles::{GL_BUFFER_UPDATE_BARRIER_BIT, GL_NO_ERROR, GL_TEXTURE0, GL_TEXTURE1, Gles};
use crate::lease::{LeaseFrame, REFERENCE_SOURCE, mask_words};

/// Number of kernel variants.
pub const COMPARE_VARIANTS: usize = 7;

const NAMES: [&str; COMPARE_VARIANTS] = [
    "reference_cached",
    "branchless64",
    "reduce16",
    "reduce8",
    "pixel_atomic",
    "probe_first64",
    "probe_both64",
];
const EDGES: [u32; COMPARE_VARIANTS] = [64, 64, 16, 8, 8, 64, 64];

/// One compiled variant with its 64-byte result buffer.
#[derive(Clone, Copy, Debug)]
pub struct CompareKernel {
    pub name: &'static str,
    pub edge: u32,
    program: u32,
    buffer: u32,
}

/// Milliseconds of one comparison, split at the submission boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CompareTimes {
    pub setup: f64,
    pub submit: f64,
    pub wait: f64,
    pub total: f64,
}

/// Source parts of variant `index`, in compilation order.
fn variant_parts(index: usize) -> Vec<String> {
    if index == 0 {
        return vec![REFERENCE_SOURCE.to_owned()];
    }
    let bidirectional = if index == 6 {
        "#define BIDIRECTIONAL 1\n"
    } else {
        ""
    };
    let body = match index {
        5.. => sources::PROBE_FIRST,
        4 => sources::PIXEL_ATOMIC,
        _ => sources::REDUCTION,
    };
    vec![
        sources::PREAMBLE.to_owned(),
        format!("#define EDGE {}\n{bidirectional}", EDGES[index]),
        body.to_owned(),
    ]
}

fn compile(gl: &Gles, parts: &[String]) -> u32 {
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let (shader, compiled) = gl.compile_compute_shader(&parts);
    if !compiled {
        eprintln!("{}", gl.shader_info_log(shader, 4096));
    }
    assert!(compiled);
    let (program, linked) = gl.link_program(shader);
    assert!(linked);
    gl.delete_shader(shader);
    program
}

/// Compiles every variant once.
///
/// # Panics
///
/// Panics (aborting the probe) if a shader fails to compile or link.
pub fn compare_init(gl: &Gles) -> [CompareKernel; COMPARE_VARIANTS] {
    let kernels = std::array::from_fn(|index| {
        let program = compile(gl, &variant_parts(index));
        let buffer = gl.gen_buffer();
        gl.bind_storage_buffer(buffer);
        gl.storage_buffer_data(64, None);
        CompareKernel {
            name: NAMES[index],
            edge: EDGES[index],
            program,
            buffer,
        }
    });
    assert!(gl.error() == GL_NO_ERROR);
    kernels
}

/// Runs one variant and requires the exact expected dirty mask.
///
/// # Panics
///
/// Panics (aborting the probe) on a mask mismatch or GL error.
pub fn compare_run(
    gl: &Gles,
    kernel: &CompareKernel,
    current: &LeaseFrame,
    previous: &LeaseFrame,
    expected: &[u32; 16],
) -> CompareTimes {
    let mut mask = [0u8; 64];
    let start = now_ms();
    gl.use_program(kernel.program);
    gl.active_texture(GL_TEXTURE0);
    gl.bind_texture_2d(current.texture());
    gl.active_texture(GL_TEXTURE1);
    gl.bind_texture_2d(previous.texture());
    gl.bind_storage_buffer(kernel.buffer);
    gl.storage_buffer_sub_data(&mask);
    gl.bind_storage_buffer_base(0, kernel.buffer);
    let prepared = now_ms();
    gl.dispatch_compute(
        current.wire.width.div_ceil(kernel.edge),
        current.wire.height.div_ceil(kernel.edge),
    );
    gl.memory_barrier(GL_BUFFER_UPDATE_BARRIER_BIT);
    let submitted = now_ms();
    assert!(gl.read_storage_buffer(&mut mask));
    let completed = now_ms();
    let words = mask_words(&mask);
    if words != *expected {
        eprintln!("Comparison oracle failed variant={}", kernel.name);
        for (index, (actual, wanted)) in words.iter().zip(expected).enumerate() {
            eprintln!("{index}: {actual:08x} expected {wanted:08x}");
        }
        panic!("assertion failed: !memcmp(mask, expected, sizeof(mask))");
    }
    assert!(gl.error() == GL_NO_ERROR);
    CompareTimes {
        setup: prepared - start,
        submit: submitted - prepared,
        wait: completed - submitted,
        total: completed - start,
    }
}

/// Deletes the buffers and programs of every variant.
pub fn compare_close(gl: &Gles, kernels: &[CompareKernel; COMPARE_VARIANTS]) {
    for kernel in kernels {
        gl.delete_buffer(kernel.buffer);
        gl.delete_program(kernel.program);
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
