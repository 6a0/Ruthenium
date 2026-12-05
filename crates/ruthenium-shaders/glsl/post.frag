#version 460
// Ruthenium: the post effects vanilla draws over the world (`/posteffect`, a spectated
// creeper's, spider's or enderman's view, the Glowing outline), as native passes of a
// fixed chain each (`ruthenium_render::post`). Drawn with background.vert's full-screen
// triangle. Every mode reads `src` (and the spider's lens also `second`) and writes one
// target; the numbers each mode works with come in p0 to p3.
//
// Vanilla's passes measure their texture coordinates from the bottom left of the
// picture (OpenGL's way); v_uv starts at the top left. The modes whose result depends on
// which way is up (the mosaic's cells, the spider's lenses) work in vanilla's
// coordinates, and every texel picked without filtering is picked as OpenGL picks it.

#include "push.glsl"
#include "textures.glsl"

layout(location = 0) in vec2 v_uv;
layout(location = 0) out vec4 o_color;

layout(push_constant) uniform Push {
    vec2 out_size;
    vec2 in_size;   // of `src`
    uint src;
    uint second;
    uint mode;
    uint linear;    // `src` is read with bilinear filtering
    vec4 p0;
    vec4 p1;
    vec4 p2;
    vec4 p3;
} pc;

// The modes (`post::Mode`). 0 draws nothing: the start-up warm-up's zeroed constants.
#define MODE_BOX_BLUR 1u
#define MODE_OUTLINE_BLUR 2u
#define MODE_SOBEL 3u
#define MODE_CONVOLVE 4u
#define MODE_BITS 5u
#define MODE_INVERT 6u
#define MODE_BLIT 7u
#define MODE_SPIDER 8u
#define MODE_COPY 9u

// The weights the effects take brightness by.
const vec3 LUMA = vec3(0.3, 0.59, 0.11);

// From top-left coordinates to bottom-left ones and back (the same flip both ways).
vec2 flipped(vec2 p) {
    return vec2(p.x, 1.0 - p.y);
}

// The texel of `tex` (`size` texels) at `i`, counted from the bottom left; outside
// the picture, the nearest edge's (clamped).
vec4 texel_at(uint tex, vec2 size, ivec2 i) {
    ivec2 n = ivec2(size);
    i = clamp(i, ivec2(0), n - 1);
    return texelFetch(sampler2D(u_textures[nonuniformEXT(tex)], u_samplers[SAMPLER_NEAREST_CLAMP]),
        ivec2(i.x, n.y - 1 - i.y), 0);
}

// The texel of `tex` OpenGL's nearest filter picks at `p`, a place in bottom-left
// coordinates: the one whose square holds it.
vec4 nearest_at(uint tex, vec2 size, vec2 p) {
    return texel_at(tex, size, ivec2(floor(p * size)));
}

// `src` at `p` (bottom-left coordinates), filtered as the pass reads it.
vec4 src_at(vec2 p) {
    if (pc.linear != 0u) {
        return sample_texture(pc.src, SAMPLER_LINEAR_CLAMP, flipped(p));
    }
    return nearest_at(pc.src, pc.in_size, p);
}

// A box of `radius` texels to each side along `dir`, read two texels at a time between
// their centres: every other place from the far side, and the last texel alone at half
// weight (an odd count, 2 * radius + 1, of equal weights).
vec4 box(vec2 at, vec2 dir, float radius) {
    vec2 step = dir / pc.in_size;
    vec4 sum = vec4(0.0);
    for (float a = 0.5 - radius; a <= radius; a += 2.0) {
        sum += src_at(at + step * a);
    }
    return sum + 0.5 * src_at(at + step * radius);
}

void main() {
    vec2 at = flipped(v_uv);
    if (pc.mode == MODE_BOX_BLUR) {
        float radius = pc.p0.z;
        o_color = box(at, pc.p0.xy, radius) / (radius + 0.5);
    } else if (pc.mode == MODE_OUTLINE_BLUR) {
        // Two texels each side; the colour averaged, the coverage summed (the outline
        // grows bolder where the edge was strong).
        vec4 sum = box(at, pc.p0.xy, 2.0);
        o_color = vec4(sum.rgb / 2.5, sum.a);
    } else if (pc.mode == MODE_SOBEL) {
        // Where the coverage changes from one texel to its neighbours: the edge, in the
        // mean colour of the five.
        vec2 dx = vec2(1.0 / pc.in_size.x, 0.0);
        vec2 dy = vec2(0.0, 1.0 / pc.in_size.y);
        vec4 c = src_at(at);
        vec4 n[4] = vec4[](src_at(at - dx), src_at(at + dx), src_at(at - dy), src_at(at + dy));
        float edge = 0.0;
        vec3 colour = c.rgb * c.a;
        for (int i = 0; i < 4; i++) {
            edge += abs(c.a - n[i].a);
            colour += n[i].rgb * n[i].a;
        }
        o_color = vec4(colour * 0.2, clamp(edge, 0.0, 1.0));
    } else if (pc.mode == MODE_CONVOLVE) {
        // A colour matrix (row by row), then the saturation pushed by p3.x.
        vec3 c = src_at(at).rgb;
        vec3 m = vec3(dot(c, pc.p0.xyz), dot(c, pc.p1.xyz), dot(c, pc.p2.xyz));
        float y = dot(m, LUMA);
        o_color = vec4(y + (m - y) * pc.p3.x, 1.0);
    } else if (pc.mode == MODE_BITS) {
        // Cells of p0.y texels, each the colour of one texel, in p0.x levels a channel,
        // saturated by p0.z. Vanilla's `bits.fsh` reads at the cell's lower-left corner,
        // which its sums leave a hair short of: what its pictures show is the texel
        // below and left of the cell (on 26.3's own client, 97% of a mosaic's pixels
        // the same against 69% for the cell's own corner texel).
        ivec2 texel = ivec2(floor(at * pc.in_size));
        int size = int(pc.p0.y);
        vec3 c = texel_at(pc.src, pc.in_size, texel / size * size - 1).rgb;
        c -= fract(c * pc.p0.x) / pc.p0.x;
        float y = dot(c, LUMA);
        o_color = vec4(y + (c - y) * pc.p0.z, 1.0);
    } else if (pc.mode == MODE_INVERT) {
        vec4 c = src_at(at);
        o_color = vec4(mix(c.rgb, 1.0 - c.rgb, pc.p0.x), 1.0);
    } else if (pc.mode == MODE_BLIT) {
        o_color = src_at(at) * pc.p0;
    } else if (pc.mode == MODE_SPIDER) {
        // A lens: `src` seen through a turned and scaled window (p0: scale and offset, p1.x:
        // the turn in degrees), the blurred `second` around it, cut at p2 and faded in
        // between p2 and p3, one side after another.
        float turn = radians(pc.p1.x);
        float c = cos(turn);
        float s = sin(turn);
        vec2 lens = vec2(at.x * c - at.y * s, at.y * c + at.x * s) * pc.p0.xy + pc.p0.zw;
        vec4 inside = src_at(lens);
        vec4 around = nearest_at(pc.second, vec2(textureSize(
            sampler2D(u_textures[nonuniformEXT(pc.second)], u_samplers[SAMPLER_NEAREST_CLAMP]), 0)), at);
        vec4 cut = pc.p2;
        vec4 fade = pc.p3;
        vec4 o = inside;
        if (lens.x < cut.x || lens.y < cut.y || lens.x > cut.z || lens.y > cut.w) {
            o = around;
        }
        if (lens.x < fade.x) {
            o = mix(around, o, (cut.x - lens.x) / (cut.x - fade.x));
        }
        if (lens.y < fade.y) {
            o = mix(around, o, (cut.y - lens.y) / (cut.y - fade.y));
        }
        if (lens.x > fade.z) {
            o = mix(around, o, (cut.z - lens.x) / (cut.z - fade.z));
        }
        if (lens.y > fade.w) {
            o = mix(around, o, (cut.w - lens.y) / (cut.w - fade.w));
        }
        o_color = vec4(o.rgb, 1.0);
    } else if (pc.mode == MODE_COPY) {
        o_color = texelFetch(sampler2D(u_textures[nonuniformEXT(pc.src)], u_samplers[SAMPLER_NEAREST_CLAMP]),
            ivec2(gl_FragCoord.xy), 0);
    } else {
        o_color = vec4(0.0);
    }
}
