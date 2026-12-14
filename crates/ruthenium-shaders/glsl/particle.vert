#version 460
// Ruthenium: particles. Each is one instance of six vertices: a square around a point,
// facing the camera, the point drawn between where the particle was a tick ago and where
// it is; coloured as vanilla's particle shader colours it (`core/particle.vsh`): its
// colour times the light map.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint matrix;  // word offset of the frame's WORLD_MATRIX record
    uint world;   // of its WORLD record (the light map)
    uint first;   // of the first PARTICLE record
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

layout(location = 0) out vec4 v_color;
layout(location = 1) out vec3 v_uv_fog;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        v_uv_fog = vec3(0.0);
        return;
    }
    uint at = pc.first + uint(gl_InstanceIndex) * PARTICLE_WORDS;
    // The corners as the game's quad has them: right bottom, right top, left top, left
    // bottom; two triangles.
    const vec2 corners[6] = vec2[](
        vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0),
        vec2(-1.0, 1.0), vec2(-1.0, -1.0), vec2(1.0, -1.0));
    vec2 corner = corners[gl_VertexIndex];
    float partial = pc.right_partial.w;
    // The size, colour and light go from the tick's start to its end in a straight line.
    float size = mix(particle_size(at), particle_size_end(at), partial);
    // A kind that grows reaches its size a thirty-second into its life.
    float lifetime = particle_lifetime(at);
    if (lifetime > 0.0) {
        size *= clamp((particle_age(at) + partial) / lifetime * 32.0, 0.0, 1.0);
    }
    vec3 middle = mix(particle_old(at), particle_position(at), partial) + pc.origin;
    uint facing = particle_facing(at);
    vec4 turn = particle_turn(at);
    vec4 turn_end = particle_turn_end(at);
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
    vec4 uv = particle_uv(at);
    vec2 tex_uv = vec2(corner.x > 0.0 ? uv.z : uv.x, corner.y > 0.0 ? uv.y : uv.w);
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);

    // Vanilla's sample_lightmap: sixteenths of a level, at texel centres.
    uint packed = particle_light(at);
    uint packed_end = particle_light_end(at);
    vec2 light = mix(
        vec2(packed & 0xFFFFu, packed >> 16u),
        vec2(packed_end & 0xFFFFu, packed_end >> 16u),
        partial);
    vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
    vec4 lit = textureLod(
        sampler2D(u_textures[world_lightmap(pc.world)], u_samplers[SAMPLER_LINEAR_CLAMP]),
        light_uv, 0.0);
    v_color = mix(unpackUnorm4x8(particle_colour(at)), unpackUnorm4x8(particle_colour_end(at)), partial) * lit;
    float fog = 0.0;
    if (pc.fog_color.a > 0.0) {
        float spherical = length(position);
        float cylindrical = max(length(position.xz), abs(position.y));
        float amount = max(
            fog_amount(spherical, pc.fog_environmental),
            fog_amount(cylindrical, pc.fog_render_distance));
        fog = amount * pc.fog_color.a;
    }
    v_uv_fog = vec3(tex_uv, fog);
}
