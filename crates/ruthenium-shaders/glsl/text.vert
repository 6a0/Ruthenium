#version 460
// Ruthenium: text of the modern menus, one quad per glyph from the frame's data, drawn
// from the glyph distance-field atlas. Rectangles are in window pixels.

#include "push.glsl"

struct Glyph {
    vec4 rect;   // x0, y0, x1, y1 in pixels
    vec4 uv;     // u0, v0, u1, v1 in the atlas
    vec4 color;  // straight-alpha RGBA
    vec4 params; // x: the field's range in screen pixels; y, z: the clip's top and bottom fades in pixels; w: opacity
    vec4 clip;   // x0, y0, x1, y1 in pixels
    vec4 sides;  // x, y: the clip's left and right fades in pixels
};
#define FRAME_ELEMENT Glyph
#include "frame.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    uint atlas;
    uint first;
} pc;

layout(location = 0) out vec2 v_uv;
layout(location = 1) out vec4 v_color;
layout(location = 2) out float v_range;
layout(location = 3) flat out vec4 v_clip;
layout(location = 4) flat out vec4 v_fade; // top, bottom, left, right
layout(location = 5) flat out float v_opacity;

void main() {
    // The warm-up draws every pipeline with zeroed push constants: draw nothing then.
    if (pc.screen.x == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        v_color = vec4(0.0);
        v_range = 1.0;
        v_clip = vec4(0.0);
        v_fade = vec4(0.0);
        v_opacity = 0.0;
        return;
    }
    Glyph g = frame_data[pc.first + gl_InstanceIndex];
    vec2 lo = max(g.rect.xy, floor(g.clip.xy));
    vec2 hi = min(g.rect.zw, ceil(g.clip.zw));
    if (g.params.w <= 0.0 || lo.x >= hi.x || lo.y >= hi.y) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        v_color = vec4(0.0);
        v_range = 1.0;
        v_clip = vec4(0.0);
        v_fade = vec4(0.0);
        v_opacity = 0.0;
        return;
    }
    vec2 corner = vec2((0x32 >> gl_VertexIndex) & 1, (0x2C >> gl_VertexIndex) & 1);
    vec2 pixel = mix(lo, hi, corner);
    if (lo == g.rect.xy && hi == g.rect.zw) {
        v_uv = mix(g.uv.xy, g.uv.zw, corner);
    } else {
        vec2 span = max(g.rect.zw - g.rect.xy, vec2(1e-6));
        v_uv = mix(g.uv.xy, g.uv.zw, (pixel - g.rect.xy) / span);
    }
    v_color = g.color;
    v_range = g.params.x;
    v_clip = g.clip;
    v_fade = vec4(g.params.yz, g.sides.xy);
    v_opacity = g.params.w;
    gl_Position = vec4(pixel / pc.screen * 2.0 - 1.0, 0.0, 1.0);
}
