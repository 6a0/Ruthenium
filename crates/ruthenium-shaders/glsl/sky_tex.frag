#version 460
// Ruthenium: slim sky fragment stage for SkyBlend/SkyGlow (coloured & textured draws).
// No SKY_FOGGED branch, premultiplied v_color from VS, and 1-mip textureLod(..., 0.0).

#include "push.glsl"
#include "textures.glsl"

#define SKY_TEXTURED 2u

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
layout(location = 1) in vec2 v_uv;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = v_color;
    if (pc.kind == SKY_TEXTURED) {
        color *= textureLod(
            sampler2D(u_textures[pc.texture], u_samplers[pc.sampler_id]), v_uv, 0.0);
    }
    o_color = color;
}
