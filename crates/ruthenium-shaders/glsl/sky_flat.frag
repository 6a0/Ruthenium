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

layout(location = 0) in vec4 v_out;
layout(location = 0) out vec4 o_color;

void main() {
    if (pc.kind == SKY_FOGGED) {
        vec4 fog = pc.fog_color;
        float t = clamp(v_out.x, 0.0, 1.0) * fog.a;
        o_color = vec4(mix(pc.color.rgb, fog.rgb, t), pc.color.a);
        return;
    }
    o_color = v_out;
}
