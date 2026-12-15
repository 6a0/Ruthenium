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

// Drawn as an 8-vertex indexed cube (36 indices): `gl_VertexIndex` in 0..8 directly
// encodes the corner bits (x, y, z: min or max), cutting VS invocations 4.5x and SSBO
// reads 16.7x compared to 36 unindexed vertices reading matrix/world from SSBO.
void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_section = 0u;
        return;
    }
    uint at = pc.boxes + uint(gl_InstanceIndex) * CULL_BOX_WORDS;
    int c = gl_VertexIndex;
    vec3 which = vec3(c & 1, (c >> 1) & 1, (c >> 2) & 1);
    vec3 p = mix(cull_box_min(at) - MARGIN, cull_box_max(at) + MARGIN, which);
    gl_Position = pc.view_projection * vec4(p + pc.camera_offset, 1.0);
    v_section = cull_box_section(at);
}
