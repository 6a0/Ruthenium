#version 460
// Ruthenium: fogged sky fragment stage (SkyFlat and SkyFlatBehind). Single scalar
// varying `v_t`, zero branches, no discard, and no texture descriptors so hardware
// early-Z/Hi-Z rejects sky pixels behind terrain.

#include "push.glsl"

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

layout(location = 0) in float v_t;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 fog = pc.fog_color;
    float t = clamp(v_t, 0.0, 1.0) * fog.a;
    o_color = vec4(mix(pc.color.rgb, fog.rgb, t), pc.color.a);
}
