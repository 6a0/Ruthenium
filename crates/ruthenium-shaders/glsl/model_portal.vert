#version 460
// Ruthenium: the faces of an end portal and an end gateway (`rendertype_end_portal.vsh`).
// The vertices and part records are model.vert's, but a part is in no light: its colour
// names the picture behind the others, and its overlay the time.

#include "push.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix;
    uint parts;  // word offset of the first MODEL_PART record
    uint lights; // 0: draw nothing (the start-up warm-up)
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) in vec3 a_position;

// Where on the screen it is, from its left and its bottom edge, and what to divide the
// two by.
layout(location = 0) out vec3 v_screen;
// How far from the camera in a straight line, and sideways or in height, whichever is
// more.
layout(location = 1) out vec2 v_distance;
// The moving picture, the one behind it (with the top bit: a gateway's), and the time.
layout(location = 2) flat out uvec3 v_pictures;

void main() {
    if (pc.lights == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_screen = vec3(0.0, 0.0, 1.0);
        v_distance = vec2(0.0);
        v_pictures = uvec3(0u);
        return;
    }
    uint part = pc.parts + uint(gl_InstanceIndex) * MODEL_PART_WORDS;
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(model_part_row_x(part), place), dot(model_part_row_y(part), place),
        dot(model_part_row_z(part), place));
    vec4 at = pc.view_projection * vec4(position, 1.0);
    gl_Position = at;
    // (The target's y points down, the game's up: `projection_from_position`.)
    v_screen = vec3((at.w + at.x) * 0.5, (at.w - at.y) * 0.5, at.w);
    v_distance = vec2(length(position), max(length(position.xz), abs(position.y)));
    v_pictures = uvec3(model_part_texture(part), model_part_colour(part), model_part_overlay(part) >> 8u);
}
