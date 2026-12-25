#version 460
// Ruthenium: particles. Each is one instance of 4 indexed vertices (`0,1,2,2,3,0`):
// a square around a point, facing the camera, interpolated between old and current
// tick state. Per-instance 104-byte vertex attributes (binding 0, VERTEX_INPUT_RATE_INSTANCE)
// eliminate 27 scalar SSBO fetches per vertex.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint matrix;  // word offset of the frame's WORLD_MATRIX record
    uint world;   // of its WORLD record (the light map)
    uint first;   // unused with per-instance VB (kept for 96-byte push ABI)
    uint enabled; // 0: draw nothing (the start-up warm-up)
    // What the fragment stage reads.
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    // The camera's right, and how far the tick has come (0 to 1).
    vec4 right_partial;
    // The camera's up.
    vec4 up;
    // The records' origin from the camera, and the uniform texture index for this run.
    vec3 origin;
    uint texture;
} pc;

// Per-instance 104-byte particle attributes (binding 0, VERTEX_INPUT_RATE_INSTANCE):
//   loc 0 (off  0, R32G32B32A32_SFLOAT): old.xyz, size
//   loc 1 (off 16, R32G32B32A32_SFLOAT): position.xyz, size_end
//   loc 2 (off 32, R32G32B32A32_SFLOAT): uv (u0, v0, u1, v1)
//   loc 3 (off 56, R32G32_UINT):         packed_lights, facing
//                                         packed_lights = b | (s<<8) | (b_end<<16) | (s_end<<24)
//   loc 4 (off 64, R32G32B32A32_SFLOAT): turn (roll.x or quat)
//   loc 5 (off 80, R32G32B32A32_SFLOAT): turn_end
//   loc 6 (off 96, R32G32_SFLOAT):       age, lifetime
//   loc 7 (off 48, R8G8B8A8_UNORM):      colour
//   loc 8 (off 52, R8G8B8A8_UNORM):      colour_end
// (The colours are not unpacked from words here: see model_fast_vert.glsl.)
layout(location = 0) in vec4 a_old_size;
layout(location = 1) in vec4 a_pos_size_end;
layout(location = 2) in vec4 a_uv;
layout(location = 3) in uvec2 a_light_facing;
layout(location = 4) in vec4 a_turn;
layout(location = 5) in vec4 a_turn_end;
layout(location = 6) in vec2 a_grow;
layout(location = 7) in vec4 a_colour;
layout(location = 8) in vec4 a_colour_end;

layout(location = 0) flat out vec4 v_color;
layout(location = 1) out vec3 v_uv_fog;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        v_uv_fog = vec3(0.0);
        return;
    }
    // Indexed 4-vertex quad matching the shared quad index buffer (0, 1, 2, 2, 3, 0):
    // right bottom, right top, left top, left bottom.
    const vec2 corners[4] = vec2[](
        vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(-1.0, -1.0));
    vec2 corner = corners[gl_VertexIndex];
    float partial = pc.right_partial.w;
    // The size, colour and light go from the tick's start to its end in a straight line.
    float size = mix(a_old_size.w, a_pos_size_end.w, partial);
    // A kind that grows reaches its size a thirty-second into its life.
    float lifetime = a_grow.y;
    if (lifetime > 0.0) {
        size *= clamp((a_grow.x + partial) / lifetime * 32.0, 0.0, 1.0);
    }
    vec3 middle = mix(a_old_size.xyz, a_pos_size_end.xyz, partial) + pc.origin;
    uint facing = a_light_facing.y & 3u;
    vec4 turn = a_turn;
    vec4 turn_end = a_turn_end;
    vec3 offset;
    if (facing == 2u) {
        // A rotation of its own (vanilla's quaternion transform, which divides by the
        // norm): the corner turned by it.
        vec4 q = mix(turn, dot(turn, turn_end) < 0.0 ? -turn_end : turn_end, partial);
        q /= max(length(q), 1e-6);
        vec3 v = vec3(corner, 0.0);
        offset = v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
    } else {
        // Turned about the line of sight first (`rotateZ(roll)`), then as the camera
        // faces; upright, only as it turns about the vertical.
        vec2 l = corner;
        if (turn.x != 0.0 || turn_end.x != 0.0) {
            float roll = mix(turn.x, turn_end.x, partial);
            float s = sin(roll);
            float c = cos(roll);
            l = vec2(corner.x * c - corner.y * s, corner.x * s + corner.y * c);
        }
        vec3 right = pc.right_partial.xyz;
        vec3 up = pc.up.xyz;
        if (facing == 1u) {
            vec3 level = vec3(right.x, 0.0, right.z);
            right = dot(level, level) > 1e-12 ? normalize(level) : vec3(1.0, 0.0, 0.0);
            up = vec3(0.0, 1.0, 0.0);
        }
        offset = right * l.x + up * l.y;
    }
    vec3 position = middle + offset * size;
    vec2 tex_uv = vec2(corner.x > 0.0 ? a_uv.z : a_uv.x, corner.y > 0.0 ? a_uv.y : a_uv.w);
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);

    // Vanilla's sample_lightmap: sixteenths of a level, at texel centres.
    uint packed = a_light_facing.x;
    vec2 light = mix(
        vec2(packed & 0xFFu, (packed >> 8u) & 0xFFu),
        vec2((packed >> 16u) & 0xFFu, packed >> 24u),
        partial);
    vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
    vec4 lit = textureLod(
        sampler2D(u_textures[world_lightmap(pc.world)], u_samplers[SAMPLER_LINEAR_CLAMP]),
        light_uv, 0.0);
    v_color = mix(a_colour, a_colour_end, partial) * lit;
    float fog = 0.0;
    if (pc.fog_color.a > 0.0) {
        float xz2 = dot(position.xz, position.xz);
        float spherical = sqrt(xz2 + position.y * position.y);
        float cylindrical = max(sqrt(xz2), abs(position.y));
        float amount = max(
            fog_amount(spherical, pc.fog_environmental),
            fog_amount(cylindrical, pc.fog_render_distance));
        fog = amount * pc.fog_color.a;
    }
    v_uv_fog = vec3(tex_uv, fog);
}
