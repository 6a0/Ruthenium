#version 460
// Ruthenium: particles. Each is one instance of six vertices: a square around a point,
// facing the camera, the point drawn between where the particle was a tick ago and where
// it is; coloured as vanilla's particle shader colours it (`core/particle.vsh`): its
// colour times the light map.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"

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
    // The records' origin from the camera.
    vec4 origin;
} pc;

layout(location = 0) out vec2 v_uv;
layout(location = 1) out vec4 v_color;
layout(location = 2) out float v_spherical;
layout(location = 3) out float v_cylindrical;
layout(location = 4) flat out uint v_texture;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        v_color = vec4(0.0);
        v_spherical = 0.0;
        v_cylindrical = 0.0;
        v_texture = 0u;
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
    // A kind that grows reaches its size a thirty-second into its life.
    float size = particle_size(at);
    float lifetime = particle_lifetime(at);
    if (lifetime > 0.0) {
        size *= clamp((particle_age(at) + partial) / lifetime * 32.0, 0.0, 1.0);
    }
    vec3 middle = mix(particle_old(at), particle_position(at), partial) + pc.origin.xyz;
    vec3 position = middle + (pc.right_partial.xyz * corner.x + pc.up.xyz * corner.y) * size;
    vec4 uv = particle_uv(at);
    v_uv = vec2(corner.x > 0.0 ? uv.z : uv.x, corner.y > 0.0 ? uv.y : uv.w);
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);

    // Vanilla's sample_lightmap: sixteenths of a level, at texel centres.
    uint packed = particle_light(at);
    vec2 light = vec2(packed & 0xFFFFu, packed >> 16u);
    vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
    vec4 lit = textureLod(
        sampler2D(u_textures[nonuniformEXT(world_lightmap(pc.world))], u_samplers[SAMPLER_LINEAR_CLAMP]),
        light_uv, 0.0);
    v_color = unpackUnorm4x8(particle_colour(at)) * lit;
    v_spherical = length(position);
    v_cylindrical = max(length(position.xz), abs(position.y));
    v_texture = particle_texture(at);
}
