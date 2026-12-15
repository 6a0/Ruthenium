#version 460
// Ruthenium: fully-opaque particles (no transparent texels, alpha >= 0.1). Omits
// `discard` so hardware Early-Z, HiZ, and colour compression stay active across dense
// overlapping terrain-breaking particles.

#include "push.glsl"
#include "textures.glsl"

layout(push_constant) uniform Push {
    uint matrix;
    uint world;
    uint first;
    uint enabled;
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    vec4 right_partial;
    vec4 up;
    vec3 origin;
    uint texture;
} pc;

layout(location = 0) flat in vec4 v_color;
layout(location = 1) in vec3 v_uv_fog;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0) * v_color;
    o_color = vec4(mix(color.rgb, pc.fog_color.rgb, v_uv_fog.z), color.a);
}
