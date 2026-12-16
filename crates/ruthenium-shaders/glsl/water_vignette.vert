#version 460
// Ruthenium: fused full-screen underwater overlay + grayscale HUD vignette quad.
// Draws a screen-clamped quad in one Blend::Premultiplied pass, eliminating a second
// full-screen 1080p ROP read-modify-write pass while underwater.

#include "push.glsl"

layout(push_constant) uniform Push {
    vec4 rect;        // x0, y0, x1, y1 of the water quad in target pixels (covers screen)
    vec4 uv;          // u0, v0, u1, v1 of the water quad
    vec2 screen;      // target size in pixels (0: start-up warm-up, draw nothing)
    uint color;       // packed BGRA8 water tint colour
    uint texture;     // uniform NearestRepeat underwater texture id
    vec2 hud_size;    // HUD layout pixel size (scale.width * scale, scale.height * scale)
    uint vig_texture; // uniform LinearRepeat R8_UNORM vignette texture id
    float darkness;   // vignette darkness in [0, 1]
} pc;

layout(location = 0) noperspective out vec4 v_uv; // xy: water UV, zw: vignette UV

void main() {
    if (pc.screen.x == 0.0 || pc.screen.y == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_uv = vec4(0.0);
        return;
    }
    vec2 corner = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    vec2 pixel = corner * pc.screen;
    vec2 t = (pixel - pc.rect.xy) / (pc.rect.zw - pc.rect.xy);
    vec2 water_uv = mix(pc.uv.xy, pc.uv.zw, t);
    vec2 vig_uv = pixel / pc.hud_size;
    v_uv = vec4(water_uv, vig_uv);
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
