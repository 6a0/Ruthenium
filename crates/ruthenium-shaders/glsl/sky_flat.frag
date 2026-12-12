#version 460
// Ruthenium: flat/fogged sky fragment stage (SkyFlat and SkyFlatBehind). No discard and
// no texture descriptors so hardware early-Z/Hi-Z rejects sky pixels behind terrain.

#include "push.glsl"

#define SKY_FOGGED 0u

layout(push_constant) uniform Push {
    mat4 transform;
    uint enabled;
    uint kind;
    uint texture;
    uint sampler_id;
    vec4 color;
    vec4 fog_color;
    float fog_end;
    float fog_scale;
} pc;

layout(location = 0) in vec4 v_color;
layout(location = 1) in vec2 v_fog;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = pc.color;
    if (pc.kind == SKY_FOGGED) {
        vec4 fog = pc.fog_color;
        float towards = clamp(v_fog.x * pc.fog_scale, 0.0, 1.0);
        float beyond = v_fog.y <= pc.fog_end ? 0.0 : 1.0;
        o_color = vec4(mix(color.rgb, fog.rgb, max(towards, beyond) * fog.a), color.a);
        return;
    }
    o_color = v_color * color;
}
