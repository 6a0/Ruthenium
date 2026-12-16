#version 460
// Ruthenium: the clouds' colour, fading out with distance as vanilla's (`core/clouds.fsh`).

layout(location = 0) in float v_distance;
layout(location = 1) flat in vec4 v_color;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 color = v_color;
    color.a *= 1.0 - clamp(v_distance, 0.0, 1.0);
    o_color = color;
}
