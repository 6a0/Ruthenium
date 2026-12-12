#version 460
// Ruthenium: fragment stage for entity shadows. Two varyings instead of five, no glint
// branch, and a dynamically uniform texture index from push constants (no nonuniformEXT).

#include "push.glsl"
#include "textures.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix;
    uint shadows;
    uint picture;
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) in vec4 v_color;
layout(location = 1) in vec4 v_uv_fog;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = textureLod(
        sampler2D(u_textures[pc.picture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
    color *= v_color;
    float amount = max(
        fog_amount(v_uv_fog.z, pc.fog_environmental),
        fog_amount(v_uv_fog.w, pc.fog_render_distance));
    color.rgb = mix(color.rgb, pc.fog_color.rgb, amount * pc.fog_color.a);
    o_color = color;
}
