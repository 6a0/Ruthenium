#version 460
// Ruthenium: full-screen HUD vignette. Always one quad with one texture and
// SAMPLER_LINEAR_REPEAT, so the texture index is dynamically uniform (no nonuniformEXT
// waterfall loop over every pixel of the screen).

#include "textures.glsl"

layout(location = 0) in vec2 v_uv;
layout(location = 1) in vec4 v_color;
layout(location = 2) flat in uint v_texture;
layout(location = 3) flat in uint v_sampler;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = v_color * sample_texture_uniform(v_texture, v_sampler, v_uv);
    // Under Blend::Darken (dst * (1 - src)), any src RGB below 0.5/255 leaves every
    // UNORM8 framebuffer channel bit-identical to dst; discarding skips the RMW blend.
    if (max(color.r, max(color.g, color.b)) < (0.49 / 255.0)) {
        discard;
    }
    o_color = color;
}
