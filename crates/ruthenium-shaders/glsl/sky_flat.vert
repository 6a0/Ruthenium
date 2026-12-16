#version 460
// Ruthenium: fogged sky vertex stage (SkyFlat and SkyFlatBehind: sky dome and dark disc).
// Emits a single scalar fog parameter `v_t` (1 float instead of 4, -75% SF interpolation)
// and reads only `a_position` (no `a_color`, no `pc.kind` branch).

#include "push.glsl"

layout(push_constant) uniform Push {
    mat4 transform; // view-projection times the piece's model matrix
    uint enabled;   // 0: draw nothing (the start-up warm-up, with zeroed push constants)
    uint kind;
    uint texture;
    uint sampler_id;
    vec4 color;
    vec4 fog_color;
    float fog_end;
    float fog_scale;
} pc;

layout(location = 0) in vec3 a_position;

layout(location = 0) out float v_t;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_t = 0.0;
        return;
    }
    gl_Position = pc.transform * vec4(a_position, 1.0);
    gl_Position.z = 0.0;
    if (abs(gl_Position.w) < 1e-5) {
        gl_Position.w = -1e-5;
    }
    v_t = (pc.fog_end <= 0.0)
        ? ((max(length(a_position.xz), abs(a_position.y)) <= pc.fog_end) ? 0.0 : 1.0)
        : length(a_position) * pc.fog_scale;
}
