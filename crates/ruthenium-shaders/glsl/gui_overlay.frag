#version 460
// Ruthenium: single-texture GUI overlay fragment stage with uniform texture & sampler
// indices and 1-mip textureLod(..., 0.0) (no nonuniformEXT waterfall).

#include "push.glsl"
#include "textures.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    float scale;
    uint first;
    uint texture;
    uint smp;
} pc;

layout(location = 0) noperspective in vec2 v_uv;
layout(location = 1) flat in vec4 v_color;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = v_color * textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[pc.smp]),
        v_uv, 0.0);
    if (color.a == 0.0) {
        discard;
    }
    o_color = color;
}
