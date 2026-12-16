#version 460
// Ruthenium: slim sky vertex stage for SkyBlend/SkyGlow (sunrise, stars, sun, moon,
// End sky, End flash). Drops SKY_FOGGED (only SkyFlat uses it), omits both fog sqrt()s,
// premultiplies a_color * pc.color, and emits 6 varying floats instead of 8.

#include "push.glsl"

layout(push_constant) uniform Push {
    mat4 transform;
    uint enabled;
    uint kind;
    uint texture;
    uint sampler_id;
    vec4 color;
    vec4 fog_color;
    float fog_end;
    float fog_scale;
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;

layout(location = 0) out vec4 v_color;
layout(location = 1) out vec2 v_uv;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        v_uv = vec2(0.0);
        return;
    }
    gl_Position = pc.transform * vec4(a_position, 1.0);
    gl_Position.z = 0.0;
    if (abs(gl_Position.w) < 1e-5) {
        gl_Position.w = -1e-5;
    }
    v_color = a_color * pc.color;
    v_uv = a_uv;
}
