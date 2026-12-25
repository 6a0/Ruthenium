#version 460
// Ruthenium: a glowing entity's shape, flat in its outline's colour and fully covering,
// wherever its picture is not wholly clear.

#include "push.glsl"
#include "textures.glsl"

layout(location = 0) in vec2 v_uv;
layout(location = 1) flat in uint v_texture;
layout(location = 2) flat in uint v_colour;
layout(location = 3) flat in uint v_repeat;
layout(location = 0) out vec4 o_color;

void main() {
    uint smp = v_repeat != 0u ? SAMPLER_NEAREST_REPEAT : SAMPLER_NEAREST_CLAMP;
    // Both may differ between the instances of one draw.
    float alpha = textureLod(
        sampler2D(u_textures[nonuniformEXT(v_texture)], u_samplers[nonuniformEXT(smp)]), v_uv, 0.0).a;
    if (alpha == 0.0) {
        discard;
    }
    o_color = vec4(unpackUnorm4x8(v_colour).rgb, 1.0);
}
