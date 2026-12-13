#version 460
// Ruthenium: untextured GUI quads (backing panels, bars, free-corner shapes). One varying
// (v_color) instead of gui.vert's four, paired with gui_flat.frag.

#include "push.glsl"

struct Quad {
    vec4 rect;
    vec4 uv;
    uint color;
    uint texture;
    uint smp;
    uint slant;
};
#define GUI_SHAPE 0xFFFFFFFDu
#define FRAME_ELEMENT Quad
#include "frame.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    float scale;
    uint first;
} pc;

layout(location = 0) out vec4 v_color;

void main() {
    if (pc.scale == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
        return;
    }
    Quad q = frame_data[pc.first + gl_InstanceIndex];
    vec2 corner = vec2((0x32 >> gl_VertexIndex) & 1, (0x2C >> gl_VertexIndex) & 1);
    vec2 place;
    v_color = unpackUnorm4x8(q.color).zyxw;
    if (q.texture == GUI_SHAPE) {
        uint i = uint(corner.x) + 2u * uint(corner.y);
        vec2 corners[4] = vec2[4](q.rect.xy, q.rect.zw, q.uv.xy, q.uv.zw);
        place = corners[i];
        v_color.a *= unpackUnorm4x8(q.slant)[i];
    } else {
        place = mix(q.rect.xy, q.rect.zw, corner);
        vec2 slant = unpackHalf2x16(q.slant);
        place.x += mix(slant.x, slant.y, corner.y);
    }
    vec2 pixel = place * pc.scale;
    gl_Position = vec4(pixel / pc.screen * 2.0 - 1.0, 0.0, 1.0);
}
