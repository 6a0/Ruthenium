#version 460
// Ruthenium: HUD vignette. Single vec2 varying, uniform texture and darkness from push
// constants, and no discard so hardware color-compression fast paths stay active across
// the full-screen darkening pass (empty interior tiles are culled in geometry).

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
    vec3 rgb = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_LINEAR_REPEAT]),
        v_uv, 0.0).rgb;
    o_color = vec4(rgb * pc.darkness, 1.0);
}
