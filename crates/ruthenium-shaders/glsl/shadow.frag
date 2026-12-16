#version 460
// Ruthenium: fragment stage for entity shadows. Flat scalar alpha + vertex-computed
// linear fog (`vec3 v_uv_fog`) and uniform texture index from push constants.

#include "push.glsl"
#include "textures.glsl"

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

layout(location = 0) flat in float v_alpha;
layout(location = 1) in vec3 v_uv_fog;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = textureLod(
        sampler2D(u_textures[pc.picture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
    color.a *= v_alpha;
    // `shadow.vert` always emits `v_uv_fog.z == 0.0` when `pc.fog_color.a <= 0.0`, so
    // unconditional `mix` is bit-identical and keeps the shader a single branchless block.
    color.rgb = mix(color.rgb, pc.fog_color.rgb, v_uv_fog.z);
    o_color = color;
}
