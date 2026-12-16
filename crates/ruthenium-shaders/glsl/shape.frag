#version 460
// Ruthenium: rounded shapes with anti-aliased edges. Flat shapes are filled; glass
// shapes (the "Liquid Glass" pills) show the blurred backdrop through a tint, bent
// inwards at a narrow bevelled edge lit from the top left, flat inside it (a slab); image
// shapes show a texture (the logo). A shape with a ring width keeps only a band that wide
// inside its edge (the focus ring). Painted shapes go from one colour to another across
// or down them, or are a checkerboard of the two (the colour picker). Every shape is
// clipped to its clip rectangle.

#include "push.glsl"
#include "textures.glsl"
#include "clip.glsl"
#include "grade.glsl"

// A shape, as shape.vert describes its fields and hands it on.
struct Shape {
    vec4 rect;
    vec4 fill;
    vec4 params;
    vec4 uv;
    uvec4 tex;
    vec4 clip;
    vec4 extra;
};

layout(push_constant) uniform Push {
    vec2 screen;
    uint scene;
    uint blurred;
    uint first;
    uint backdrop;
    vec2 grade; // how the window shows the backdrop: its saturation and brightness
} pc;

layout(location = 0) flat in vec4 v_rect;
layout(location = 1) flat in vec4 v_fill;
layout(location = 2) flat in vec4 v_params;
layout(location = 3) flat in vec4 v_uv;
layout(location = 4) flat in uvec4 v_tex;
layout(location = 5) flat in vec4 v_clip;
layout(location = 6) flat in vec4 v_extra;
layout(location = 0) out vec4 o_color;

// Signed distance to a rounded rectangle centred at the origin (negative inside).
float rounded_rect(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    Shape s = Shape(v_rect, v_fill, v_params, v_uv, v_tex, v_clip, v_extra);
    vec2 p = gl_FragCoord.xy;
    vec2 centre = 0.5 * (s.rect.xy + s.rect.zw);
    vec2 half_size = 0.5 * (s.rect.zw - s.rect.xy);
    float radius = min(s.params.x, min(half_size.x, half_size.y));
    float d = rounded_rect(p - centre, half_size, radius);
    float coverage = clamp(0.5 - d, 0.0, 1.0);
    float ring = uintBitsToFloat(s.tex.y);
    if (ring > 0.0) {
        coverage *= clamp(d + ring + 0.5, 0.0, 1.0);
    }
    vec4 fade = vec4(uintBitsToFloat(s.tex.z), uintBitsToFloat(s.tex.w), s.extra.zw);
    coverage *= clip_coverage(s.clip, fade) * s.extra.x;
    if (coverage <= 0.0) {
        discard;
    }
    if (s.params.y == 2.0) {
        // An image in premultiplied alpha, mip-mapped: back to straight alpha for blending.
        vec2 size = s.rect.zw - s.rect.xy;
        vec2 t = clamp((p - s.rect.xy) / size, 0.0, 1.0);
        // UV change per pixel, exact for an axis-aligned rectangle.
        vec2 per_px = (s.uv.zw - s.uv.xy) / size;
        vec4 c = sample_texture_grad(s.tex.x, SAMPLER_LINEAR_CLAMP, mix(s.uv.xy, s.uv.zw, t),
                                     vec2(per_px.x, 0.0), vec2(0.0, per_px.y)) * s.fill;
        if (c.a <= 0.0) {
            discard;
        }
        o_color = vec4(c.rgb / c.a, c.a * coverage);
        return;
    }
    if (s.params.y >= 3.0) {
        // Painted: from `fill` to `uv` across the shape (3) or down it (4), straight
        // alpha mixed as the menus blend; or a checkerboard of the two in cells `params.z`
        // pixels wide (5), what shows under a colour that is not opaque.
        vec2 at = p - s.rect.xy;
        vec4 c;
        if (s.params.y == 5.0) {
            vec2 cell = floor(at / max(s.params.z, 1.0));
            c = mod(cell.x + cell.y, 2.0) < 0.5 ? s.fill : s.uv;
        } else {
            vec2 t = clamp(at / max(s.rect.zw - s.rect.xy, vec2(1.0)), 0.0, 1.0);
            c = mix(s.fill, s.uv, s.params.y == 3.0 ? t.x : t.y);
        }
        o_color = vec4(c.rgb, c.a * coverage);
        return;
    }
    if (s.params.y == 0.0 || pc.backdrop == 0u) {
        // Flat (or glass before the backdrop exists): plain fill.
        float a = s.fill.a * coverage;
        if (s.params.y != 0.0) {
            a = max(a, 0.18 * coverage);
        }
        o_color = vec4(s.fill.rgb, a);
        return;
    }

    float inside = max(-d, 0.0);
    // 1 at the rim, falling to 0 a bevel's width in; the face beyond is flat.
    float bevel = max(s.extra.y, 1.0);
    float edge_band = max(bevel, 1.5);
    vec3 c;
    if (inside < edge_band) {
        // The outward normal, from the distance field's gradient.
        vec2 e = vec2(0.5, 0.0);
        vec2 n = normalize(vec2(
            rounded_rect(p - centre + e.xy, half_size, radius) - rounded_rect(p - centre - e.xy, half_size, radius),
            rounded_rect(p - centre + e.yx, half_size, radius) - rounded_rect(p - centre - e.yx, half_size, radius)
        ) + 1e-6);
        float rim = 1.0 - smoothstep(0.0, bevel, inside);
        // Lensing: near the rim the backdrop is pulled from further inside the shape.
        vec2 offset = -n * s.params.w * rim * rim;
        vec2 uv = (p + offset) / pc.screen;
        vec3 frost = textureLod(
            sampler2D(u_textures[pc.blurred], u_samplers[SAMPLER_LINEAR_CLAMP]), uv, 0.0).rgb;
        vec3 sharp = textureLod(
            sampler2D(u_textures[pc.scene], u_samplers[SAMPLER_LINEAR_CLAMP]), uv, 0.0).rgb;
        // Mostly frosted, a little of the sharp scene at the rim where the glass is thin.
        c = graded(mix(frost, sharp, 0.35 * rim), pc.grade);
        // Glass lifts what is behind it slightly, then the tint.
        c = c * 1.03 + 0.012;
        c = mix(c, s.fill.rgb, s.fill.a);

        // Light from the top left: a bright rim facing it, a dimmer one opposite.
        const vec2 light = vec2(-0.54330536, -0.83953517);
        float facing = dot(n, light);
        // The bevel is one facet, evenly lit up to where it meets the face, so that nothing
        // shades the face; the rim itself catches a crisp line.
        float facet = 1.0 - smoothstep(0.7 * bevel, bevel, inside);
        float edge = 1.0 - smoothstep(0.0, max(0.35 * bevel, 1.5), inside);
        float sheen = facet * (max(facing, 0.0) * 0.14 + max(-facing, 0.0) * 0.07);
        c += s.params.z * (sheen + edge * (0.20 + 0.45 * max(facing, 0.0)));
    } else {
        // Flat interior: rim, offset, facet and edge are identically zero, so only the
        // frosted backdrop is needed (no SDF gradient or full-resolution scene fetch).
        vec2 uv = p / pc.screen;
        vec3 frost = textureLod(
            sampler2D(u_textures[pc.blurred], u_samplers[SAMPLER_LINEAR_CLAMP]), uv, 0.0).rgb;
        c = graded(frost, pc.grade);
        c = c * 1.03 + 0.012;
        c = mix(c, s.fill.rgb, s.fill.a);
    }

    o_color = vec4(min(c, vec3(1.0)), coverage);
}
