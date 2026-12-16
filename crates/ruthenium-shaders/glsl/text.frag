#version 460
// Ruthenium: glyphs from a multi-channel signed distance field: the median of the three
// channels is the distance (0.5 on the outline), scaled to screen pixels for a one-pixel
// anti-aliased edge at any size.

#include "push.glsl"
#include "textures.glsl"
#include "clip.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    uint atlas;
    uint first;
} pc;

layout(location = 0) noperspective in vec2 v_uv;
layout(location = 1) flat in vec4 v_color;
layout(location = 2) flat in vec2 v_range_opacity;
layout(location = 3) flat in vec4 v_clip;
layout(location = 4) flat in vec4 v_fade;
layout(location = 0) out vec4 o_color;

float median(vec3 c) {
    return max(min(c.r, c.g), min(max(c.r, c.g), c.b));
}

void main() {
    vec3 field = textureLod(
        sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
        v_uv, 0.0).rgb;
    float distance = (median(field) - 0.5) * max(v_range_opacity.x, 1.0);
    float coverage = clamp(distance + 0.5, 0.0, 1.0) * clip_coverage(v_clip, v_fade) * v_range_opacity.y;
    if (coverage <= 0.0) {
        discard;
    }
    o_color = vec4(v_color.rgb, v_color.a * coverage);
}
