#version 460
// Ruthenium: untextured flat-colour fragment stage for name-tag and display-text
// background bars (no texture fetch, no discard).

#include "push.glsl"

layout(push_constant) uniform Push {
    uint lightmap;
    uint texture;
    uint glyphs;
    uint signs;
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) flat in vec4 v_color;
layout(location = 1) in vec3 v_uv_fog;
layout(location = 0) out vec4 o_color;

void main() {
    // `sign_vert` sets `v_uv_fog.z == 0.0` when `pc.fog_color.a <= 0.0`, so unconditional
    // `mix` is bit-identical and keeps the shader a single branchless basic block.
    o_color = vec4(mix(v_color.rgb, pc.fog_color.rgb, v_uv_fog.z), v_color.a);
}
