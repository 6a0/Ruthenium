#version 460
// Ruthenium: single-texture GUI overlay quads with uniform texture and sampler indices in
// push constants (camera overlays, nausea overlay): zero nonuniformEXT waterfall.

#include "push.glsl"

struct Quad {
    vec4 rect;
    vec4 uv;
    uint color;
    uint texture;
    uint smp;
    uint slant;
};
#define FRAME_ELEMENT Quad
#include "frame.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    float scale;
    uint first;
    uint texture;
    uint smp;
} pc;

layout(location = 0) noperspective out vec2 v_uv;
layout(location = 1) flat out vec4 v_color;

void main() {
    if (pc.scale == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        v_color = vec4(0.0);
        return;
    }
    Quad q = frame_data[pc.first + gl_InstanceIndex];
    vec2 corner = vec2((0x32 >> gl_VertexIndex) & 1, (0x2C >> gl_VertexIndex) & 1);
    vec2 place = mix(q.rect.xy, q.rect.zw, corner);
    vec2 slant = unpackHalf2x16(q.slant);
    place.x += mix(slant.x, slant.y, corner.y);
    v_uv = mix(q.uv.xy, q.uv.zw, corner);
    v_color = unpackUnorm4x8(q.color).zyxw;
    vec2 pixel = place * pc.scale;
    gl_Position = vec4(pixel / pc.screen * 2.0 - 1.0, 0.0, 1.0);
}
