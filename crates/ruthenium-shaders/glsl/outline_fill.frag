#version 460
// Ruthenium: the Block Overlay's fill, as outline.frag (one colour, in the world's fog),
// with each point of the shape's surface tinted once however many boxes the shape is
// made of. A face's point is left out where the line from the eye to it goes through
// another box of the shape first: the inner faces of stairs, and the faces a box shows
// behind another when the fill is drawn over everything. Where two boxes' faces meet
// at the point (both start there), the box that comes first keeps it.

#include "push.glsl"
#include "world.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix;
    uint boxes;  // word offset of the first OUTLINE_BOX record
    uint count;  // how many there are; the top bit: each box alone (a development switch)
    // As the terrain's.
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    vec2 screen;
} pc;

layout(location = 0) in vec4 v_color;
layout(location = 1) in float v_spherical;
layout(location = 2) in float v_cylindrical;
layout(location = 3) in vec3 v_position;
layout(location = 4) flat in uint v_box;
layout(location = 0) out vec4 o_color;

// How near, in blocks, counts as the same place.
const float SAME = 1.0 / 1024.0;

// Whether box `other` hides the point `p` (from the eye at the origin): the line from
// the eye to it is inside the box for more than a touch before `p`; or, if `first`,
// the line enters the box at `p` itself and goes on inside it.
bool hides(uint other, vec3 p, bool first) {
    uint at = pc.boxes + other * OUTLINE_BOX_WORDS;
    vec3 low = outline_box_min(at);
    vec3 high = outline_box_max(at);
    // Along the line `t * p`: where it is between each pair of planes.
    vec3 d = vec3(
        abs(p.x) < 1e-6 ? 1e-6 : p.x,
        abs(p.y) < 1e-6 ? 1e-6 : p.y,
        abs(p.z) < 1e-6 ? 1e-6 : p.z);
    vec3 a = low / d;
    vec3 b = high / d;
    vec3 near = min(a, b);
    vec3 far = max(a, b);
    float enter = max(max(near.x, near.y), near.z);
    float leave = min(min(far.x, far.y), far.z);
    float same = SAME / max(length(p), SAME);
    // Missed or grazed, or the eye inside it (the box's own faces are not drawn then).
    if (leave - enter <= same || enter < 0.0) {
        return false;
    }
    if (enter < 1.0 - same) {
        return true;
    }
    return first && enter <= 1.0 + same && leave > 1.0 + same;
}

void main() {
    uint count = (pc.count & 0x80000000u) != 0u ? 0u : pc.count;
    for (uint i = 0u; i < count; i++) {
        if (i != v_box && hides(i, v_position, i < v_box)) {
            discard;
        }
    }
    float amount = max(
        fog_amount(v_spherical, pc.fog_environmental),
        fog_amount(v_cylindrical, pc.fog_render_distance));
    o_color = vec4(mix(v_color.rgb, pc.fog_color.rgb, amount * pc.fog_color.a), v_color.a);
}
