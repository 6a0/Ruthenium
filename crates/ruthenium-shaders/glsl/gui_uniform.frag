#version 460
// Ruthenium: textured GUI quads with a dynamically uniform NearestClamp texture index
// (no nonuniformEXT waterfall loop).

#include "push.glsl"
#include "textures.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    float scale;
    uint first;
    uint texture;
} pc;

layout(location = 0) in vec2 v_uv;
layout(location = 1) in vec4 v_color;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = v_color * sample_texture_uniform(pc.texture, SAMPLER_NEAREST_CLAMP, v_uv);
    if (color.a == 0.0) {
        discard;
    }
    o_color = color;
}
