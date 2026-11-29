#version 460
// Ruthenium: dynamic per-corner lit quads (end crystal beams, smoothly lit falling blocks).
// Each quad is one instance of six vertices reading its corners, UVs, colours, lights and
// texture from a LIT_QUAD record in the frame's data.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint world;   // word offset of the frame's WORLD record
    uint matrix;  // of its WORLD_MATRIX record
    uint quads;   // of the first LIT_QUAD record
    uint enabled; // 0: draw nothing (the start-up warm-up)
} pc;

// What model_frag.glsl takes.
layout(location = 0) out vec4 v_front;
layout(location = 1) out vec4 v_back;
layout(location = 2) out vec2 v_uv;
layout(location = 3) out float v_spherical;
layout(location = 4) out float v_cylindrical;
layout(location = 5) flat out uint v_texture;
layout(location = 6) flat out vec3 v_added;
layout(location = 7) out vec2 v_glint_uv;
layout(location = 8) flat out uint v_glint_texture;
layout(location = 9) flat out float v_glint_strength;

void main() {
    v_added = vec3(0.0);
    v_glint_uv = vec2(0.0);
    v_glint_texture = 0u;
    v_glint_strength = 0.0;
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_front = vec4(0.0);
        v_back = vec4(0.0);
        v_uv = vec2(0.0);
        v_spherical = 0.0;
        v_cylindrical = 0.0;
        v_texture = 0u;
        return;
    }
    uint q = pc.quads + uint(gl_InstanceIndex) * LIT_QUAD_WORDS;
    const uint corners[6] = uint[](0u, 1u, 2u, 0u, 2u, 3u);
    uint corner = corners[gl_VertexIndex];
    vec3 position;
    uint col;
    uint packed_light;
    if (corner == 0u) {
        position = lit_quad_a(q);
        v_uv = lit_quad_uv_a(q);
        col = lit_quad_col_a(q);
        packed_light = lit_quad_light_ab(q) & 0xFFFFu;
    } else if (corner == 1u) {
        position = lit_quad_b(q);
        v_uv = lit_quad_uv_b(q);
        col = lit_quad_col_b(q);
        packed_light = lit_quad_light_ab(q) >> 16u;
    } else if (corner == 2u) {
        position = lit_quad_c(q);
        v_uv = lit_quad_uv_c(q);
        col = lit_quad_col_c(q);
        packed_light = lit_quad_light_cd(q) & 0xFFFFu;
    } else {
        position = lit_quad_d(q);
        v_uv = lit_quad_uv_d(q);
        col = lit_quad_col_d(q);
        packed_light = lit_quad_light_cd(q) >> 16u;
    }
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);
    vec2 light = vec2(packed_light & 0xFFu, (packed_light >> 8u) & 0xFFu);
    vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
    vec4 lit = textureLod(
        sampler2D(u_textures[nonuniformEXT(world_lightmap(pc.world))], u_samplers[SAMPLER_LINEAR_CLAMP]),
        light_uv, 0.0);
    vec4 color = unpackUnorm4x8(col) * lit;
    v_front = color;
    v_back = color;
    v_spherical = length(position);
    v_cylindrical = max(length(position.xz), abs(position.y));
    v_texture = lit_quad_texture(q);
}
