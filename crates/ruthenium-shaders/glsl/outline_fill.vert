#version 460
// Ruthenium: the faces of the block the crosshair is on, tinted (the Block Overlay
// module's fill). A box of its outline's shape is one instance of 36 vertices: its six
// faces, each turned to face out of the box, with its corners and its colour in its
// record in the frame's data. In one colour, in the world's fog, each point of the
// shape's surface tinted once: outline_fill.frag.

#include "push.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint world;   // word offset of the frame's WORLD record (not read here)
    uint matrix;  // of its WORLD_MATRIX record
    uint boxes;   // of the first OUTLINE_BOX record
    uint count;   // how many boxes the shape has; 0: draw nothing (the start-up warm-up)
    // What the fragment stage reads.
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    // The target's size in pixels (not read here).
    vec2 screen;
} pc;

layout(location = 0) out vec4 v_color;
layout(location = 1) out float v_spherical;
layout(location = 2) out float v_cylindrical;
// Where the point is, in blocks from the camera, and which box it is of.
layout(location = 3) out vec3 v_position;
layout(location = 4) flat out uint v_box;

// Each face's corners, counter-clockwise seen from outside the box: a corner's bits are
// its x, y and z, each 1 on the box's high side. Down, up, north, south, west, east.
const uint FACES[24] = uint[](
    0u, 1u, 5u, 4u,
    2u, 6u, 7u, 3u,
    0u, 2u, 3u, 1u,
    4u, 5u, 7u, 6u,
    0u, 4u, 6u, 2u,
    1u, 3u, 7u, 5u);

void main() {
    if (pc.count == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        v_spherical = 0.0;
        v_cylindrical = 0.0;
        v_position = vec3(0.0);
        v_box = 0u;
        return;
    }
    uint box = pc.boxes + uint(gl_InstanceIndex) * OUTLINE_BOX_WORDS;
    vec3 low = outline_box_min(box);
    vec3 high = outline_box_max(box);
    const uint corners[6] = uint[](0u, 1u, 2u, 0u, 2u, 3u);
    uint face = uint(gl_VertexIndex) / 6u;
    uint corner = FACES[face * 4u + corners[uint(gl_VertexIndex) % 6u]];
    vec3 position = vec3(
        (corner & 1u) != 0u ? high.x : low.x,
        (corner & 2u) != 0u ? high.y : low.y,
        (corner & 4u) != 0u ? high.z : low.z);
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);

    v_color = unpackUnorm4x8(outline_box_colour(box));
    v_spherical = length(position);
    v_cylindrical = max(length(position.xz), abs(position.y));
    v_position = position;
    v_box = uint(gl_InstanceIndex);
}
