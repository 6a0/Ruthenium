#version 460
// Ruthenium: writes the results the boxes left into the draw commands that follow
// (cull.glsl). A triangle is a draw command: its first instance is its section's
// number, and its instance count becomes the section's result, so that a hidden
// section's commands draw nothing. The triangles are outside the picture: nothing is
// drawn. (A vertex shader and not a compute shader: going over to compute and back in
// the middle of a frame stalls an integrated GPU for milliseconds every few frames.
// Triangles and not points, as every other pipeline draws triangles.)

#include "cull.glsl"

layout(set = CULL_SET, binding = 0, std430) readonly buffer Results {
    uint results[];
};
// The frame's data, as words: a command is five (the index count, the instance
// count, the first index, the vertex offset, the first instance).
layout(set = CULL_SET, binding = 1, std430) buffer Commands {
    uint words[];
};

void main() {
    gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
    // A triangle's first vertex writes.
    uint i = uint(gl_VertexIndex) / 3u;
    if (pc.enabled == 0u || gl_VertexIndex % 3 != 0 || i >= pc.command_count) {
        return;
    }
    uint at = pc.commands + i * 5u;
    words[at + 1u] = results[pc.results + words[at + 4u]];
}
