#version 460
// Ruthenium: the shapes of glowing entities, flat in their team's colour, for the
// outline drawn around them. The same vertices and part records as model.vert's; only
// where a part is, its picture (whose clear texels are left out) and its colour, which
// is the outline's here.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "picture.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix; // word offset of the frame's WORLD_MATRIX record
    uint parts;  // of the first MODEL_PART record
    uint draw;   // 0: draw nothing (the start-up warm-up)
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;

layout(location = 0) out vec2 v_uv;
layout(location = 1) flat out uint v_texture;
layout(location = 2) flat out uint v_colour;
layout(location = 3) flat out uint v_repeat;

// As model.vert: `overlay >> 8` holds a repeating UV scroll (12 + 12 bits).
const uint LIGHT_UV_SCROLL = 0x08000000u;

void main() {
    if (pc.draw == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        v_texture = 0u;
        v_colour = 0u;
        v_repeat = 0u;
        return;
    }
    uint part = pc.parts + uint(gl_InstanceIndex) * MODEL_PART_WORDS;
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(model_part_row_x(part), place), dot(model_part_row_y(part), place),
        dot(model_part_row_z(part), place));
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);
    bool scroll = (model_part_light(part) & LIGHT_UV_SCROLL) != 0u;
    uint effects = model_part_overlay(part);
    vec2 offset = scroll
        ? vec2(float((effects >> 8u) & 0xFFFu), float((effects >> 20u) & 0xFFFu)) / 4096.0
        : vec2(0.0);
    uint picture = model_part_texture(part);
    v_uv = picture_uv(picture, a_uv) + offset;
    v_texture = picture_slot(picture);
    v_colour = model_part_colour(part);
    v_repeat = scroll ? 1u : 0u;
}
