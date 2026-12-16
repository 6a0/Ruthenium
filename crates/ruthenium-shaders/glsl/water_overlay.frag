#version 460
// Ruthenium: full-screen underwater overlay fragment stage. Uniform NearestRepeat
// texture, textureLod(..., 0.0), single vec2 varying, and no discard (alpha=0 is a
// no-op under Blend::Alpha with Depth::Ignore).

#include "push.glsl"
#include "textures.glsl"

layout(push_constant) uniform Push {
    vec4 rect;
    vec4 uv;
    vec2 screen;
    uint color;
    uint texture;
} pc;

layout(location = 0) noperspective in vec2 v_uv;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 tint = unpackUnorm4x8(pc.color).zyxw;
    o_color = tint * textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_REPEAT]),
        v_uv, 0.0);
}
