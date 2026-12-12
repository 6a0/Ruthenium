#version 460
// Ruthenium: the shadows under entities. A piece is one instance of six vertices: the part
// of a shadow that lies on one block, with its place and darkness in its record in the
// frame's data.
//
// As vanilla's shadow shader: the picture is laid over the whole shadow, each piece
// showing its part of it, in no light of its own.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"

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

layout(location = 0) out vec4 v_color;
layout(location = 1) out vec4 v_uv_fog;

// Shadows are drawn this much nearer than the ground they lie on.
const float NEARER = 1.0 - 1.0 / 4096.0;

void main() {
    if (pc.picture == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        v_uv_fog = vec4(0.0);
        return;
    }
    uint shadow = pc.shadows + uint(gl_InstanceIndex) * SHADOW_WORDS;
    // North-west, south-west, south-east, north-east: seen from above.
    const uint corners[6] = uint[](0u, 1u, 2u, 2u, 3u, 0u);
    uint corner = corners[gl_VertexIndex];
    bool east = corner >= 2u;
    bool south = corner == 1u || corner == 2u;
    vec4 box = shadow_box(shadow);
    vec2 at = vec2(east ? box.z : box.x, south ? box.w : box.y);
    vec3 position = shadow_origin(shadow) + vec3(at.x, shadow_height(shadow), at.y);
    gl_Position = pc.view_projection * vec4(position * NEARER, 1.0);

    vec2 uv = -at / 2.0 / shadow_radius(shadow) + 0.5;
    v_color = vec4(1.0, 1.0, 1.0, shadow_alpha(shadow));
    v_uv_fog = vec4(uv, length(position), max(length(position.xz), abs(position.y)));
}
