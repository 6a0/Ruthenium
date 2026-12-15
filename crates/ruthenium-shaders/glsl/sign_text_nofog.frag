#version 460
// Ruthenium: no-fog fragment stage for see-through name tags (`NameTagSheer`), whose
// push constants always pass zero fog alpha (`clear`).

#include "push.glsl"
#include "textures.glsl"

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
    vec4 color = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
    if (color.a < 0.1) {
        discard;
    }
    o_color = color * v_color;
}
