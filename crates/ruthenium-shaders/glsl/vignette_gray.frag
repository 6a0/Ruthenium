#version 460
// Ruthenium: grayscale R8_UNORM HUD vignette paired with Blend::DarkenAlpha
// (dst.rgb *= 1 - src.a). Single vec2 varying, 1-byte/texel R8 texture, scalar alpha
// blend factor, and no discard.

#include "push.glsl"
#include "textures.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    float scale;
    uint first;
    uint texture;
    float darkness;
} pc;

layout(location = 0) noperspective in vec2 v_uv;
layout(location = 0) out vec4 o_color;

void main() {
    float v = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_LINEAR_REPEAT]),
        v_uv, 0.0).r;
    o_color = vec4(0.0, 0.0, 0.0, v * pc.darkness);
}
