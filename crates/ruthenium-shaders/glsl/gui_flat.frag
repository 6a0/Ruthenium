#version 460
// Ruthenium: untextured GUI quads over the world (no texture fetch, no discard).

layout(location = 0) in vec4 v_color;
layout(location = 0) out vec4 o_color;

void main() {
    o_color = v_color;
}
