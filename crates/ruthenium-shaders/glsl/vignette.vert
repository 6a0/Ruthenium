#version 460
// Ruthenium: HUD vignette quads. Pulls only rect and uv from the frame's Quad records,
// emitting a single vec2 varying (no color, texture or sampler varyings).

#include "push.glsl"

struct Quad {
    vec4 rect;    // x0, y0, x1, y1 in GUI units from the top left
    vec4 uv;      // u0, v0, u1, v1
    uint color;   // unused
    uint texture; // unused (uniform in push constants)
    uint smp;     // unused (SAMPLER_LINEAR_REPEAT)
    uint slant;   // unused
};
#define FRAME_ELEMENT Quad
#include "frame.glsl"

layout(push_constant) uniform Push {
    vec2 screen;    // target size in pixels
    float scale;    // GUI scale (0: start-up warm-up, draw nothing)
    uint first;     // index of the first quad
    uint texture;   // uniform vignette texture id
    float darkness; // 0..1 darkening factor
} pc;

layout(location = 0) noperspective out vec2 v_uv;

void main() {
    if (pc.scale == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        return;
    }
    Quad q = frame_data[pc.first + gl_InstanceIndex];
    vec2 corner = vec2((0x32 >> gl_VertexIndex) & 1, (0x2C >> gl_VertexIndex) & 1);
    vec2 pixel = mix(q.rect.xy, q.rect.zw, corner) * pc.scale;
    v_uv = mix(q.uv.xy, q.uv.zw, corner);
    gl_Position = vec4(pixel / pc.screen * 2.0 - 1.0, 0.0, 1.0);
}
