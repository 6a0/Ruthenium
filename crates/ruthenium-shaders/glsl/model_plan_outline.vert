#version 460
// Ruthenium: the shapes of glowing players drawn from the persistent plan
// (model_fast_vert.glsl's PLAN_SSBO), flat in their outline's colour: model_outline.vert
// with a part's place from the plan's limbs and its colour from the plan's players. A
// player with no outline has no colour (0) and draws nothing.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "picture.glsl"

layout(push_constant) uniform Push {
    uint matrix;  // word offset of the frame's WORLD_MATRIX record
    uint limbs;   // of the plan's limbs in frame_words (12 words each)
    uint colours; // of the outline colours of the plan's players (a word each)
    uint draw;    // 0: draw nothing (the start-up warm-up)
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
// The 16-byte PlayerPlanPart of the instance: x the limb, y the player (its low 16 bits),
// w the texture.
layout(location = 2) in uvec4 a_plan;

layout(location = 0) out vec2 v_uv;
layout(location = 1) flat out uint v_texture;
layout(location = 2) flat out uint v_colour;
layout(location = 3) flat out uint v_repeat;

void main() {
    uint colour = pc.draw == 0u ? 0u : frame_words[pc.colours + (a_plan.y & 0xFFFFu)];
    if (colour == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        v_texture = 0u;
        v_colour = 0u;
        v_repeat = 0u;
        return;
    }
    uint limb = pc.limbs + a_plan.x * 12u;
    // (A limb is twelve words laid out as the rows a part's record begins with.)
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(model_part_row_x(limb), place), dot(model_part_row_y(limb), place),
        dot(model_part_row_z(limb), place));
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);
    v_uv = picture_uv(a_plan.w, a_uv);
    v_texture = picture_slot(a_plan.w);
    v_colour = colour;
    v_repeat = 0u;
}
