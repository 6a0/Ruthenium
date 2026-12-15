#version 460
// Ruthenium: particles, as vanilla's particle shader colours them (`core/particle.fsh`):
// the picture times the colour, nothing below a tenth of alpha, in the world's fog.
// Uses a dynamically uniform texture index per draw run (no nonuniformEXT waterfall)
// and linear vertex-computed fog in 2 varyings.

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
    if (color.a < 0.1) {
        discard;
    }
    o_color = vec4(mix(color.rgb, pc.fog_color.rgb, v_uv_fog.z), color.a);
}
