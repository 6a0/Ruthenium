#version 460
// Ruthenium: rounded shapes of the modern menus (ruthenium-ui's ShapeList), one instance
// each, pulled from the frame's data. Rectangles are in window pixels.

#include "push.glsl"

struct Shape {
    vec4 rect;   // x0, y0, x1, y1 in pixels from the top left
    vec4 fill;   // straight-alpha RGBA: the colour, the glass tint, or the image's tint
    vec4 params; // corner radius (px), kind (0 flat, 1 glass, 2 image, 3 across, 4 down,
                 // 5 checkerboard), highlight (5: the cell's width, px), refraction (px)
    vec4 uv;     // image: u0, v0, u1, v1; painted (3 to 5): the second colour
    uvec4 tex;   // x: image texture index; y: ring width (float bits); z, w: clip fades (float bits)
    vec4 clip;   // x0, y0, x1, y1 in pixels
    vec4 extra;  // x: opacity; y: glass bevel width (px); z, w: the clip's side fades (px)
};
#define FRAME_ELEMENT Shape
#include "frame.glsl"

layout(push_constant) uniform Push {
    vec2 screen;
    uint scene;
    uint blurred;
    uint first;
    uint backdrop; // 1 when scene and blurred are drawn and may be sampled
    vec2 grade;    // how the window shows the backdrop: its saturation and brightness
} pc;

// The shape itself, the same at every corner: the fragment stage reads its shape here
// and not in the frame's data, where a read for every pixel costs an integrated GPU
// several times what the rest of the shading does.
layout(location = 0) flat out vec4 v_rect;
layout(location = 1) flat out vec4 v_fill;
layout(location = 2) flat out vec4 v_params;
layout(location = 3) flat out vec4 v_uv;
layout(location = 4) flat out uvec4 v_tex;
layout(location = 5) flat out vec4 v_clip;
layout(location = 6) flat out vec4 v_extra;

void main() {
    // The warm-up draws every pipeline with zeroed push constants: draw nothing then.
    if (pc.screen.x == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_rect = vec4(0.0);
        v_fill = vec4(0.0);
        v_params = vec4(0.0);
        v_uv = vec4(0.0);
        v_tex = uvec4(0u);
        v_clip = vec4(0.0);
        v_extra = vec4(0.0);
        return;
    }
    Shape s = frame_data[pc.first + gl_InstanceIndex];
    // One pixel of margin for the anti-aliased edge, clipped against the active clip rect
    // so scrolled-out or transparent list rows emit degenerate triangles (zero fragments).
    vec2 lo = max(s.rect.xy - 1.0, floor(s.clip.xy));
    vec2 hi = min(s.rect.zw + 1.0, ceil(s.clip.zw));
    if (s.extra.x <= 0.0 || lo.x >= hi.x || lo.y >= hi.y) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_rect = vec4(0.0);
        v_fill = vec4(0.0);
        v_params = vec4(0.0);
        v_uv = vec4(0.0);
        v_tex = uvec4(0u);
        v_clip = vec4(0.0);
        v_extra = vec4(0.0);
        return;
    }
    vec2 corner = vec2((0x32 >> gl_VertexIndex) & 1, (0x2C >> gl_VertexIndex) & 1);
    vec2 pixel = mix(lo, hi, corner);
    v_rect = s.rect;
    v_fill = s.fill;
    v_params = s.params;
    v_uv = s.uv;
    v_tex = s.tex;
    v_clip = s.clip;
    v_extra = s.extra;
    gl_Position = vec4(pixel / pc.screen * 2.0 - 1.0, 0.0, 1.0);
}
