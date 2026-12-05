// SPDX-License-Identifier: AGPL-3.0-only
//! GLSL ES 3.10 sources of the cached comparison kernel variants.

pub(super) const PREAMBLE: &str = "#version 310 es\nprecision highp float; precision highp int;\n\
layout(local_size_x=8,local_size_y=8) in;\n\
layout(binding=0) uniform highp sampler2D currentFrame;\n\
layout(binding=1) uniform highp sampler2D previousFrame;\n\
layout(std430,binding=0) buffer Dirty { uint bits[16]; };\n";

pub(super) const REDUCTION: &str = "shared uint changed;\n\
void main() {\n \
if(gl_LocalInvocationIndex==0u) changed=0u; barrier();\n \
ivec2 size=textureSize(currentFrame,0);\n \
ivec2 base=ivec2(gl_WorkGroupID.xy)*EDGE+ivec2(gl_LocalInvocationID.xy);\n \
uint different=0u;\n \
for(int y=0;y<EDGE;y+=8) for(int x=0;x<EDGE;x+=8) {\n  \
ivec2 p=base+ivec2(x,y);\n  \
if(all(lessThan(p,size))) different |= uint(any(notEqual(texelFetch(currentFrame,p,0).rgb,texelFetch(previousFrame,p,0).rgb)));\n \
}\n \
if(different!=0u) atomicOr(changed,1u); barrier();\n \
if(gl_LocalInvocationIndex==0u && changed!=0u) {\n  \
uvec2 p=gl_WorkGroupID.xy*uint(EDGE);\n  \
uint tile=(p.y/64u)*uint((size.x+63)/64)+p.x/64u;\n  \
atomicOr(bits[tile/32u],1u<<(tile%32u));\n \
}\n}\n";

pub(super) const PIXEL_ATOMIC: &str = "void main() {\n \
ivec2 size=textureSize(currentFrame,0), p=ivec2(gl_GlobalInvocationID.xy);\n \
if(all(lessThan(p,size)) && any(notEqual(texelFetch(currentFrame,p,0).rgb,texelFetch(previousFrame,p,0).rgb))) {\n  \
uint tile=uint((p.y/64)*((size.x+63)/64)+p.x/64);\n  \
atomicOr(bits[tile/32u],1u<<(tile%32u));\n \
}\n}\n";

/// A positive sample proves the tile dirty; negative samples never omit pixels.
/// `quick` is not written after its publication barrier, so all lanes take the
/// same early return and none strand their peers at a later shared barrier.
pub(super) const PROBE_FIRST: &str = "shared uint quick; shared uint changed;\n\
void main() {\n \
if(gl_LocalInvocationIndex==0u) {quick=0u;changed=0u;} barrier();\n \
ivec2 size=textureSize(currentFrame,0);\n \
ivec2 base=ivec2(gl_WorkGroupID.xy)*64;\n \
ivec2 probe=base+ivec2(gl_LocalInvocationID.xy)*8;\n \
if(all(lessThan(probe,size)) && any(notEqual(texelFetch(currentFrame,probe,0).rgb,texelFetch(previousFrame,probe,0).rgb))) atomicOr(quick,1u);\n\
#ifdef BIDIRECTIONAL\n \
ivec2 back=base+min(ivec2(63),size-base-1)-ivec2(gl_LocalInvocationID.xy)*8;\n \
if(all(greaterThanEqual(back,base)) && any(notEqual(texelFetch(currentFrame,back,0).rgb,texelFetch(previousFrame,back,0).rgb))) atomicOr(quick,1u);\n\
#endif\n \
barrier();\n \
uint tile=gl_WorkGroupID.y*gl_NumWorkGroups.x+gl_WorkGroupID.x;\n \
if(quick!=0u) {if(gl_LocalInvocationIndex==0u) atomicOr(bits[tile/32u],1u<<(tile%32u)); return;}\n \
bool different=false;\n \
for(int y=0;y<64;y+=8) for(int x=0;x<64;x+=8) {\n  \
ivec2 p=base+ivec2(gl_LocalInvocationID.xy)+ivec2(x,y);\n  \
if(all(lessThan(p,size))) different=different || any(notEqual(texelFetch(currentFrame,p,0).rgb,texelFetch(previousFrame,p,0).rgb));\n \
}\n \
if(different) atomicOr(changed,1u); barrier();\n \
if(gl_LocalInvocationIndex==0u && changed!=0u) atomicOr(bits[tile/32u],1u<<(tile%32u));\n\
}\n";
