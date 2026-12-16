#version 460
// Ruthenium: the shadows under entities. A piece is one instance of 4 indexed vertices
// (`0,1,2,2,3,0` via the shared quad index buffer): the part of a shadow that lies on
// one block, with its place and darkness in its record in the frame's data.
//
// As vanilla's shadow shader: the picture is laid over the whole shadow, each piece
// showing its part of it, in no light of its own.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint world;   // word offset of the frame's WORLD record
    uint matrix;  // of its WORLD_MATRIX record
    uint shadows; // of the first SHADOW record
    uint picture; // the shadow's picture in the texture table; 0: draw nothing (the start-up warm-up)
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) flat out float v_alpha;
layout(location = 1) out vec3 v_uv_fog;

// Shadows are drawn this much nearer than the ground they lie on.
const float NEARER = 1.0 - 1.0 / 4096.0;

void main() {
    if (pc.picture == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_alpha = 0.0;
        v_uv_fog = vec3(0.0);
        return;
    }
    uint shadow = pc.shadows + uint(gl_InstanceIndex) * SHADOW_WORDS;
    // Indexed 4-vertex quad matching the shared quad index buffer (0, 1, 2, 2, 3, 0):
    // 0: NW, 1: SW, 2: SE, 3: NE (seen from above).
    uint corner = uint(gl_VertexIndex) & 3u;
    bool east = corner >= 2u;
    bool south = corner == 1u || corner == 2u;
    vec4 box = shadow_box(shadow);
    vec2 at = vec2(east ? box.z : box.x, south ? box.w : box.y);
    vec3 position = shadow_origin(shadow) + vec3(at.x, shadow_height(shadow), at.y);
    gl_Position = pc.view_projection * vec4(position * NEARER, 1.0);

    vec2 uv = -at / 2.0 / shadow_radius(shadow) + 0.5;
    v_alpha = shadow_alpha(shadow);
    float fog = 0.0;
    if (pc.fog_color.a > 0.0) {
        float xz2 = dot(position.xz, position.xz);
        float d_env = sqrt(xz2 + position.y * position.y);
        float d_rd = max(sqrt(xz2), abs(position.y));
        fog = max(
            fog_amount(d_env, pc.fog_environmental),
            fog_amount(d_rd, pc.fog_render_distance)) * pc.fog_color.a;
    }
    v_uv_fog = vec3(uv, fog);
}
