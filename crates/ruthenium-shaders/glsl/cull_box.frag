#version 460
// Ruthenium: a fragment of a tested section's box (cull_box.vert) that is as near as
// what was drawn or nearer: the section may be seen. The depth test comes before this
// runs, so that only such fragments write; nothing is written to the colour or the
// depth (the pipeline's).

#include "cull.glsl"

layout(early_fragment_tests) in;

layout(location = 0) flat in uint v_section;

layout(set = CULL_SET, binding = 0, std430) buffer Results {
    uint results[];
};

void main() {
    uint at = pc.results + v_section;
    if (results[at] == 0u) {
        results[at] = 1u;
    }
}
