#version 460
// Ruthenium: flat/fogged sky vertex stage (SkyFlat and SkyFlatBehind). Emits only the
// colour and the two fog distances (two vectors instead of four), paired with
// sky_flat.frag which has no discard or texture reads so early-Z/Hi-Z rejects every sky
// pixel covered by opaque terrain.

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

#define SKY_FOGGED 0u

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec4 a_color;

// Single vec4 varying (4 floats instead of 6): for SKY_FOGGED, .x holds the pre-scaled
// spherical fog parameter; for COLOURED, .rgba holds pre-multiplied vertex * push colour.
layout(location = 0) out vec4 v_out;

void main() {
    if (pc.enabled == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_out = vec4(0.0);
        return;
    }
    gl_Position = pc.transform * vec4(a_position, 1.0);
    gl_Position.z = 0.0;
    if (abs(gl_Position.w) < 1e-5) {
        gl_Position.w = -1e-5;
    }
    if (pc.kind == SKY_FOGGED) {
        float t = (pc.fog_end <= 0.0)
            ? ((max(length(a_position.xz), abs(a_position.y)) <= pc.fog_end) ? 0.0 : 1.0)
            : length(a_position) * pc.fog_scale;
        v_out = vec4(t, 0.0, 0.0, 0.0);
    } else {
        v_out = a_color * pc.color;
    }
}
