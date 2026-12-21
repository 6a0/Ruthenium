#version 460
// Ruthenium: no-fog fragment stage for see-through name tags (`NameTagSheer`), whose
// push constants always pass zero fog alpha (`clear`).

#include "push.glsl"
#include "textures.glsl"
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
layout(location = 1) in vec2 v_uv;
layout(location = 2) flat in uint v_light;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv, 0.0);
    if (color.a < 0.1) {
        discard;
    }
    o_color = color * vec4(v_color.rgb * sign_lit(v_light), v_color.a);
}
