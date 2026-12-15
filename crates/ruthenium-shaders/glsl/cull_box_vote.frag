#version 460
// Ruthenium: subgroup-vote variant of cull_box.frag. Collapses 16-32 per-fragment SSBO
// read-then-writes against snooped Readback memory per subgroup into a single write when
// all active invocations belong to the same section box.
#extension GL_KHR_shader_subgroup_vote : require

#include "cull.glsl"

layout(early_fragment_tests) in;

layout(location = 0) flat in uint v_section;

layout(set = CULL_SET, binding = 0, std430) buffer Results {
    uint results[];
};

void main() {
    if (subgroupAllEqual(v_section)) {
        if (subgroupElect()) {
            uint at = pc.results + v_section;
            if (results[at] == 0u) {
                results[at] = 1u;
            }
        }
    } else {
        uint at = pc.results + v_section;
        if (results[at] == 0u) {
            results[at] = 1u;
        }
    }
}
