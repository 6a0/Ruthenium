#version 460
// Ruthenium: no-fog untextured flat-colour fragment stage for name-tag/display
// background bars (0 smooth varyings, no texture fetch, no discard, no fog branch).

layout(location = 0) flat in vec4 v_color;
layout(location = 0) out vec4 o_color;

void main() {
    o_color = v_color;
}
