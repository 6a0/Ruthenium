#version 460
// Ruthenium: the cracks in a block being broken. A quad of the block's model is one
// instance of six vertices, with its corners and where the cracks' picture is read at
// each in its record in the frame's data.
//
// As vanilla's crumbling shader: the picture alone, in no light, in the world's fog.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint world;   // word offset of the frame's WORLD record
    uint matrix;  // of its WORLD_MATRIX record
    uint cracks;  // of the first CRACK record
    uint picture; // the stage's picture in the texture table; 0: draw nothing (the start-up warm-up)
} pc;

#define MODEL_VERTEX_STAGE
#include "model_varyings.glsl"

// The cracks lie in the planes of the faces they are on: their depths have to come out
// as the terrain's, whose own are invariant.
invariant gl_Position;

void main() {
    if (pc.picture == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        model_plain(vec4(0.0), vec2(0.0), vec3(0.0), 0u);
        return;
    }
    uint crack = pc.cracks + uint(gl_InstanceIndex) * CRACK_WORDS;
    const uint corners[6] = uint[](0u, 1u, 2u, 0u, 2u, 3u);
    uint corner = corners[gl_VertexIndex];
    vec3 position;
    vec2 uv;
    if (corner == 0u) {
        position = crack_a(crack);
        uv = crack_uv_a(crack);
    } else if (corner == 1u) {
        position = crack_b(crack);
        uv = crack_uv_b(crack);
    } else if (corner == 2u) {
        position = crack_c(crack);
        uv = crack_uv_c(crack);
    } else {
        position = crack_d(crack);
        uv = crack_uv_d(crack);
    }
    // As the terrain's vertices: from the camera's block first, then the camera's place in
    // it, so that the cracks' depths are those of the faces they lie on.
    position += world_camera_offset(pc.world);
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);
    model_plain(vec4(1.0), uv, position, pc.picture);
}
