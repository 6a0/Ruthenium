#version 460
// Ruthenium: the box of a section that is tested for being hidden behind what was drawn
// (cull.glsl). An instance is a box; its fragments that pass the depth test say that the
// section may be seen (cull_box.frag).

#include "cull.glsl"
#include "world.glsl"

layout(location = 0) flat out uint v_section;

// How far out of the mesh's box the box is drawn on every side, in blocks. The mesh
// reaches its box's faces, and the two are not cut into pixels alike to the last bit:
// a margin of many such bits, at any distance a section is drawn at, keeps every pixel
// of the mesh under the box.
const float MARGIN = 1.0 / 64.0;

// The corners of the twelve triangles, three bits each (x, y, z: the least or the
// greatest), every triangle going round counter-clockwise seen from outside the box.
const int CORNERS[36] = int[36](
    0, 4, 6, 0, 6, 2, // -x
    1, 3, 7, 1, 7, 5, // +x
    0, 1, 5, 0, 5, 4, // -y
    2, 6, 7, 2, 7, 3, // +y
    0, 2, 3, 0, 3, 1, // -z
    4, 5, 7, 4, 7, 6  // +z
);

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_section = 0u;
        return;
    }
    uint at = pc.boxes + uint(gl_InstanceIndex) * CULL_BOX_WORDS;
    int c = CORNERS[gl_VertexIndex];
    vec3 which = vec3(c & 1, (c >> 1) & 1, (c >> 2) & 1);
    vec3 p = mix(cull_box_min(at) - MARGIN, cull_box_max(at) + MARGIN, which);
    gl_Position = world_matrix_view_projection(pc.matrix)
        * vec4(p + world_camera_offset(pc.world), 1.0);
    v_section = cull_box_section(at);
}
