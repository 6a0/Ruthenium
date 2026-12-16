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

layout(location = 0) noperspective in vec2 v_uv;
layout(location = 1) flat in vec4 v_color;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = v_color * textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv, 0.0);
    if (color.a == 0.0) {
        discard;
    }
    o_color = color;
}
