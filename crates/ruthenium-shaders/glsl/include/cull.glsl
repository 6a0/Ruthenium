// Ruthenium: what the steps share that hide terrain behind terrain (ruthenium-gpu's
// Occlusion): a frame draws the sections it takes to be seen, then the boxes of the
// sections it tests, against the depths so far and writing neither colour nor depth.
// A fragment of a box that passes the depth test writes that its section may be seen;
// the vertices of triangles drawn next, outside the picture, write those answers into
// the draw commands of the sections not drawn yet, which the frame draws after them.

#include "push.glsl"

#define CULL_SET 2

layout(push_constant) uniform Push {
    uint world;         // word offset of the frame's WORLD record
    uint matrix;        // of its WORLD_MATRIX record
    uint boxes;         // of the first CULL_BOX record
    uint results;       // the word of the results that is section 0's
    uint commands;      // the word of the frame's data that the first draw command starts at
    uint command_count; // how many draw commands follow it
    uint enabled;       // 0: draw nothing (the start-up warm-up, with zeroed push constants)
} pc;
