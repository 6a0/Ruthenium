#version 460
// Ruthenium: untextured flat-colour fragment stage for name-tag and display-text
// background bars (no texture fetch, no discard).

#include "push.glsl"
#include "fog.glsl"
#include "sign_light.glsl"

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
layout(location = 1) in vec4 v_uv_fog;
layout(location = 2) flat in uint v_light;
layout(location = 0) out vec4 o_color;

void main() {
    // With no fog its colour's alpha is 0 and the `mix` changes nothing: one basic block
    // without a branch.
    float amount = max(
        fog_amount(v_uv_fog.z, pc.fog_environmental),
        fog_amount(v_uv_fog.w, pc.fog_render_distance));
    vec3 lit = v_color.rgb * sign_lit(v_light);
    o_color = vec4(mix(lit, pc.fog_color.rgb, amount * pc.fog_color.a), v_color.a);
}
