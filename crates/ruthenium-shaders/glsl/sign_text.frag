#version 460
// Ruthenium: fragment stage for signs, holograms and name tags. Leaner than
// model_frag.glsl: two varyings (uniform font page in push constants, no nonuniformEXT),
// no directional shade, no overlay add and no glint branch.

#include "push.glsl"
#include "textures.glsl"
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
    vec4 color = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
    if (color.a < 0.1) {
        discard;
    }
    color *= vec4(v_color.rgb * sign_lit(v_light), v_color.a);
    // (No fog: its colour's alpha is 0.)
    float amount = max(
        fog_amount(v_uv_fog.z, pc.fog_environmental),
        fog_amount(v_uv_fog.w, pc.fog_render_distance));
    color.rgb = mix(color.rgb, pc.fog_color.rgb, amount * pc.fog_color.a);
    o_color = color;
}
