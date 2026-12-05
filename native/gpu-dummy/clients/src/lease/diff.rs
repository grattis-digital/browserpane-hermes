// SPDX-License-Identifier: AGPL-3.0-only
//! Reference GLES compute comparison of two leased frames.
//!
//! Independent exact RGB comparison, not a lossy hash or movement estimator.
//! Reads imported GPU textures directly. Only a 64-byte dirty mask reaches
//! the CPU. Shader compilation/allocation and the pixel oracle are outside
//! the timing scope.

use crate::clock::now_ms;
use crate::gles::{GL_BUFFER_UPDATE_BARRIER_BIT, GL_NO_ERROR, GL_TEXTURE0, GL_TEXTURE1, Gles};

use super::LeaseFrame;

/// Reference kernel; `compare::Kernels` reuses it as `reference_cached`.
pub const REFERENCE_SOURCE: &str = "#version 310 es\n\
precision highp float; precision highp int;\n\
layout(local_size_x=8,local_size_y=8) in;\n\
layout(binding=0) uniform highp sampler2D currentFrame;\n\
layout(binding=1) uniform highp sampler2D previousFrame;\n\
layout(std430,binding=0) buffer Dirty { uint bits[16]; };\n\
shared uint changed;\n\
void main() {\n \
if(gl_LocalInvocationIndex==0u) changed=0u; barrier();\n \
ivec2 size=textureSize(currentFrame,0);\n \
ivec2 base=ivec2(gl_WorkGroupID.xy)*64+ivec2(gl_LocalInvocationID.xy);\n \
bool different=false;\n \
for(int y=0;y<64;y+=8) for(int x=0;x<64;x+=8) {\n  \
ivec2 p=base+ivec2(x,y);\n  \
if(all(lessThan(p,size))) different=different || any(notEqual(texelFetch(currentFrame,p,0).rgb,texelFetch(previousFrame,p,0).rgb));\n \
}\n \
if(different) atomicOr(changed,1u); barrier();\n \
if(gl_LocalInvocationIndex==0u && changed!=0u) {\n  \
uint tile=gl_WorkGroupID.y*gl_NumWorkGroups.x+gl_WorkGroupID.x;\n  \
atomicOr(bits[tile/32u],1u<<(tile%32u));\n \
}\n\
}\n";

/// Milliseconds spent submitting, waiting for metadata, and in total.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiffTiming {
    pub dispatch_ms: f64,
    pub metadata_wait_ms: f64,
    pub compare_ms: f64,
}

/// Decodes the 64-byte storage buffer into sixteen native-endian mask words.
pub fn mask_words(bytes: &[u8; 64]) -> [u32; 16] {
    std::array::from_fn(|word| {
        u32::from_ne_bytes([
            bytes[word * 4],
            bytes[word * 4 + 1],
            bytes[word * 4 + 2],
            bytes[word * 4 + 3],
        ])
    })
}

/// Compares two imported frames and requires exactly `expected` dirty tiles.
///
/// # Panics
///
/// Panics (aborting the probe) on shader, mapping or oracle failure.
pub fn lease_diff(
    gl: &Gles,
    current: &LeaseFrame,
    previous: &LeaseFrame,
    expected: u32,
) -> DiffTiming {
    assert!(
        current.wire.width == previous.wire.width && current.wire.height == previous.wire.height
    );
    let (shader, compiled) = gl.compile_compute_shader(&[REFERENCE_SOURCE]);
    if !compiled {
        eprintln!("{}", gl.shader_info_log(shader, 2048));
    }
    assert!(compiled);
    let (program, linked) = gl.link_program(shader);
    assert!(linked);
    let mut mask = [0u8; 64];
    let buffer = gl.gen_buffer();
    gl.bind_storage_buffer(buffer);
    gl.storage_buffer_data(mask.len(), Some(&mask));
    gl.bind_storage_buffer_base(0, buffer);
    gl.use_program(program);
    gl.active_texture(GL_TEXTURE0);
    gl.bind_texture_2d(current.texture());
    gl.active_texture(GL_TEXTURE1);
    gl.bind_texture_2d(previous.texture());
    let start = now_ms();
    gl.dispatch_compute(
        current.wire.width.div_ceil(64),
        current.wire.height.div_ceil(64),
    );
    gl.memory_barrier(GL_BUFFER_UPDATE_BARRIER_BIT);
    let submitted = now_ms();
    assert!(gl.read_storage_buffer(&mut mask));
    let read = now_ms();
    let words = mask_words(&mask);
    let count: u32 = words.iter().map(|word| word.count_ones()).sum();
    assert!(count == expected && gl.error() == GL_NO_ERROR);
    if expected == 1 {
        assert!(words[0] == 1); // Patch is entirely within tile 0.
    }
    gl.delete_buffer(buffer);
    gl.delete_program(program);
    gl.delete_shader(shader);
    DiffTiming {
        dispatch_ms: submitted - start,
        metadata_wait_ms: read - submitted,
        compare_ms: read - start,
    }
}
