#version 460
// Ruthenium: fused underwater overlay + grayscale HUD vignette fragment stage, paired
// with Blend::Premultiplied (ONE, ONE_MINUS_SRC_ALPHA):
//   mid = w.rgb * w.a + dst * (1 - w.a)
//   out = mid * (1 - v) = w.rgb * w.a * (1 - v) + dst * (1 - w.a) * (1 - v)
//       = src.rgb * 1 + dst * (1 - src.a)  where src.a = w.a + v - w.a * v.

#include "push.glsl"
#include "textures.glsl"

layout(push_constant) uniform Push {
    vec4 rect;
    vec4 uv;
    vec2 screen;
    uint color;
    uint texture;
    vec2 hud_size;
    uint vig_texture;
    float darkness;
} pc;

layout(location = 0) noperspective in vec4 v_uv;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 tint = unpackUnorm4x8(pc.color).zyxw;
    vec4 w = tint * textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_REPEAT]),
        v_uv.xy, 0.0);
    float v = textureLod(
        sampler2D(u_textures[pc.vig_texture], u_samplers[SAMPLER_LINEAR_REPEAT]),
        v_uv.zw, 0.0).r * pc.darkness;
    float one_minus_v = 1.0 - v;
    o_color = vec4(w.rgb * (w.a * one_minus_v), w.a + v - w.a * v);
}
