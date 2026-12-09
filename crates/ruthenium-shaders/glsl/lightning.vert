#version 460
// Ruthenium: lightning bolts (`rendertype_lightning.vsh`): quads with a colour at each
// corner and no light, read from LIT_QUAD records as lit_quad.vert reads them.

#include "push.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint world;   // word offset of the frame's WORLD record
    uint matrix;  // of its WORLD_MATRIX record
    uint quads;   // of the first LIT_QUAD record
    uint enabled; // 0: draw nothing (the start-up warm-up)
} pc;

layout(location = 0) out vec4 v_color;
layout(location = 1) out float v_spherical;
layout(location = 2) out float v_cylindrical;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        v_spherical = 0.0;
        v_cylindrical = 0.0;
        return;
    }
    uint q = pc.quads + uint(gl_InstanceIndex) * LIT_QUAD_WORDS;
    const uint corners[6] = uint[](0u, 1u, 2u, 0u, 2u, 3u);
    uint corner = corners[gl_VertexIndex];
    vec3 position;
    uint col;
    if (corner == 0u) {
        position = lit_quad_a(q);
        col = lit_quad_col_a(q);
    } else if (corner == 1u) {
        position = lit_quad_b(q);
        col = lit_quad_col_b(q);
    } else if (corner == 2u) {
        position = lit_quad_c(q);
        col = lit_quad_col_c(q);
    } else {
        position = lit_quad_d(q);
        col = lit_quad_col_d(q);
    }
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);
    v_color = unpackUnorm4x8(col);
    v_spherical = length(position);
    v_cylindrical = max(length(position.xz), abs(position.y));
}
