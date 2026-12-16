#version 460
// Ruthenium: full-screen underwater overlay quad (`front`). Reads rect, uv, colour and
// uniform texture directly from push constants (zero FrameData allocation, 1 varying).

#include "push.glsl"

layout(push_constant) uniform Push {
    vec4 rect;    // x0, y0, x1, y1 in target pixels
    vec4 uv;      // u0, v0, u1, v1
    vec2 screen;  // target size in pixels (0: start-up warm-up, draw nothing)
    uint color;   // packed BGRA8 colour
    uint texture; // uniform NearestRepeat texture id
} pc;

layout(location = 0) noperspective out vec2 v_uv;

void main() {
    if (pc.screen.x == 0.0 || pc.screen.y == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec2(0.0);
        return;
    }
    vec2 corner = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    vec2 pixel = corner * pc.screen;
    vec2 t = (pixel - pc.rect.xy) / (pc.rect.zw - pc.rect.xy);
    v_uv = mix(pc.uv.xy, pc.uv.zw, t);
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
