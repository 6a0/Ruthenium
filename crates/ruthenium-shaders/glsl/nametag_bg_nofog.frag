#version 460
// Ruthenium: no-fog untextured flat-colour fragment stage for name-tag/display
// background bars (0 smooth varyings, no texture fetch, no discard, no fog branch).

#include "sign_light.glsl"

layout(location = 0) flat in vec4 v_color;
layout(location = 2) flat in uint v_light;
layout(location = 0) out vec4 o_color;

void main() {
    o_color = vec4(v_color.rgb * sign_lit(v_light), v_color.a);
}
