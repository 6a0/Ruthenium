#version 460
// Ruthenium: dynamic per-corner lit quads (end crystal beams, smoothly lit falling blocks).
// Each quad is one instance of six vertices reading its corners, UVs, colours, lights and
// texture from a LIT_QUAD record in the frame's data. A corner whose light is all ones is
// drawn in its colour as it is (a beacon's beam).

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint world;   // word offset of the frame's WORLD record
    uint matrix;  // of its WORLD_MATRIX record
    uint quads;   // of the first LIT_QUAD record
    uint enabled; // 0: draw nothing (the start-up warm-up)
} pc;

#define MODEL_VERTEX_STAGE
#include "model_varyings.glsl"

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        model_plain(vec4(0.0), vec2(0.0), vec3(0.0), 0u);
        return;
    }
    uint q = pc.quads + uint(gl_InstanceIndex) * LIT_QUAD_WORDS;
    const uint corners[6] = uint[](0u, 1u, 2u, 0u, 2u, 3u);
    uint corner = corners[gl_VertexIndex];
    vec3 position;
    vec2 uv;
    uint col;
    uint packed_light;
    if (corner == 0u) {
        position = lit_quad_a(q);
        uv = lit_quad_uv_a(q);
        col = lit_quad_col_a(q);
        packed_light = lit_quad_light_ab(q) & 0xFFFFu;
    } else if (corner == 1u) {
        position = lit_quad_b(q);
        uv = lit_quad_uv_b(q);
        col = lit_quad_col_b(q);
        packed_light = lit_quad_light_ab(q) >> 16u;
    } else if (corner == 2u) {
        position = lit_quad_c(q);
        uv = lit_quad_uv_c(q);
        col = lit_quad_col_c(q);
        packed_light = lit_quad_light_cd(q) & 0xFFFFu;
    } else {
        position = lit_quad_d(q);
        uv = lit_quad_uv_d(q);
        col = lit_quad_col_d(q);
        packed_light = lit_quad_light_cd(q) >> 16u;
    }
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);
    vec2 light = vec2(packed_light & 0xFFu, (packed_light >> 8u) & 0xFFu);
    vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
    vec4 lit = packed_light == 0xFFFFu ? vec4(1.0) : textureLod(
        sampler2D(u_textures[world_lightmap(pc.world)], u_samplers[SAMPLER_LINEAR_CLAMP]),
        light_uv, 0.0);
    vec4 color = unpackUnorm4x8(col) * lit;
    model_plain(color, uv, position, lit_quad_texture(q));
}
