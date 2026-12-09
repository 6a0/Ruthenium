#version 460
// Ruthenium: lightning bolts (`rendertype_lightning.fsh`): the colour faded out by the fog
// (not into its colour), for a blend that adds it to what is there.

#include "push.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix;
    uint quads;
    uint enabled;
    // As the models'.
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
} pc;

layout(location = 0) in vec4 v_color;
layout(location = 1) in float v_spherical;
layout(location = 2) in float v_cylindrical;
layout(location = 0) out vec4 o_color;

void main() {
    float amount = max(
        fog_amount(v_spherical, pc.fog_environmental),
        fog_amount(v_cylindrical, pc.fog_render_distance));
    o_color = v_color * (1.0 - amount);
}
