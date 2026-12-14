#version 460
// Ruthenium: writes the results the boxes left into the draw commands that follow
// (cull.glsl). One point per draw command (`POINT_LIST`, `rasterizerDiscardEnable`
// in an attachment-less pass): its first instance is its section's number, and its
// instance count becomes the section's result, so that a hidden section's commands
// draw nothing. (A vertex shader and not a compute shader: going over to compute and
// back in the middle of a frame stalls an integrated GPU for milliseconds.)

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
    gl_Position = vec4(0.0, 0.0, 0.0, 1.0);
    gl_PointSize = 1.0;
    uint i = uint(gl_VertexIndex);
    if (pc.enabled == 0u || i >= pc.command_count) {
        return;
    }
    uint at = pc.commands + i * 5u;
    words[at + 1u] = results[pc.results + words[at + 4u]];
}
