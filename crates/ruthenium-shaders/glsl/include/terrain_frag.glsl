// Ruthenium: terrain's fragment stage, shared by every terrain pipeline. Before
// including it a shader defines how the atlas is filtered (TERRAIN_RGSS, or
// TERRAIN_RGSS_REFERENCE, or neither: nearest), ALPHA_CUTOUT for the cutout layer, and
// TERRAIN_PLAIN to leave the fog and the fade out.

#include "push.glsl"
#include "textures.glsl"
#include "terrain_push.glsl"

// Exact IEEE-754 float 2^exp for power-of-two atlas dimensions.
float pow2_u(uint e) {
    return uintBitsToFloat((127u + e) << 23u);
}

vec2 terrain_atlas_size() {
    uint lw = (pc.lightmap_atlas_log2 >> 16u) & 0xFFu;
    uint lh = pc.lightmap_atlas_log2 >> 24u;
    return vec2(pow2_u(lw), pow2_u(lh));
}

uint terrain_atlas_max_log2() {
    uint lw = (pc.lightmap_atlas_log2 >> 16u) & 0xFFu;
    uint lh = pc.lightmap_atlas_log2 >> 24u;
    return max(lw, lh);
}

// As terrain_vert.glsl passes them on.
#ifdef TERRAIN_PLAIN
layout(location = 0) in vec4 v_color;
layout(location = 1) in vec2 v_uv;
#else
layout(location = 0) in vec4 v_color_fade;
layout(location = 1) in vec4 v_uv_fog;
#endif
#ifdef TERRAIN_MERGED
layout(location = 2) flat in uint v_sprite;
#endif
layout(location = 0) out vec4 o_color;

#ifdef TERRAIN_MERGED
vec2 merged_sprite_origin() {
    return vec2((v_sprite & 0x7FFu) << 1u, (v_sprite >> 11u) << 1u);
}
#endif

#ifdef TERRAIN_RGSS_REFERENCE
// Vanilla's sampleNearest and sampleRGSS as they are written, every sample taken and
// every square root and division of theirs: what the shorter way below is measured
// against (--terrain-shader rgss-reference).

// The atlas sampled as vanilla's sampleNearest does it: every texel keeps hard edges,
// but where two texels meet the colour goes from one to the other over the width of one
// pixel of the screen instead of at once. The bilinear sampler does the blending; the
// coordinates are moved to a texel's centre everywhere but in that one-pixel band.
// Explicit derivatives choose the mip level, as the moved coordinates have none of
// their own worth using. `pixel` is how much of the texture one pixel of the screen
// covers along each axis.
vec4 sample_nearest(vec2 uv, vec2 texel, vec2 du, vec2 dv, vec2 pixel) {
#ifdef TERRAIN_MERGED
    if (v_sprite != 0xFFFFFFFFu) {
        vec2 at = fract(uv * (1.0 / 16.0)) * 16.0;
        vec2 border = round(at) - 0.5;
        vec2 along = at - border;
        along = clamp((along - 0.5) * texel / pixel + 0.5, 0.0, 1.0);
        vec2 coord = clamp(border + along, 0.5, 15.5);
        return sample_texture_grad_uniform(
            pc.atlas, SAMPLER_LINEAR_CLAMP, (merged_sprite_origin() + coord) * texel, du, dv);
    }
#endif
    vec2 at = uv / texel;
    // The nearest border between two texels, and how far past the centre of the texel
    // before it the sample is (0 to 1: one texel centre to the next).
    vec2 border = round(at) - 0.5;
    vec2 along = at - border;
    along = clamp((along - 0.5) * texel / pixel + 0.5, 0.0, 1.0);
    return sample_texture_grad_uniform(pc.atlas, SAMPLER_LINEAR_CLAMP, (border + along) * texel, du, dv);
}
#else
// The atlas sampled as vanilla's sampleNearest does it: every texel keeps hard edges,
// but where two texels meet the colour goes from one to the other over the width of one
// pixel of the screen instead of at once. The bilinear sampler does the blending; the
// coordinates are moved to a texel's centre everywhere but in that one-pixel band.
// Explicit derivatives choose the mip level, as the moved coordinates have none of
// their own worth using. `footprint` is the square of how much of the texture one
// pixel of the screen covers along each axis.
//
// Vanilla's arithmetic with its divisions turned into multiplications by what the push
// constants hold and its square root into an inverse one: the atlas's sizes are powers
// of two, so the coordinates in texels are the same numbers.
vec4 sample_nearest_lod0(vec2 uv, vec2 footprint) {
#ifdef TERRAIN_MERGED
    if (v_sprite != 0xFFFFFFFFu) {
        vec2 at = fract(uv * (1.0 / 16.0)) * 16.0;
        vec2 border = round(at) - 0.5;
        vec2 along = at - border;
        vec2 texel_pixels = pc.atlas_texel * inversesqrt(footprint);
        along = clamp((along - 0.5) * texel_pixels + 0.5, 0.0, 1.0);
        vec2 coord = clamp(border + along, 0.5, 15.5);
        return textureLod(
            sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
            (merged_sprite_origin() + coord) * pc.atlas_texel, 0.0);
    }
#endif
    vec2 at = uv * terrain_atlas_size();
    vec2 border = round(at) - 0.5;
    vec2 along = at - border;
    vec2 texel_pixels = pc.atlas_texel * inversesqrt(footprint);
    along = clamp((along - 0.5) * texel_pixels + 0.5, 0.0, 1.0);
    return textureLod(
        sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
        (border + along) * pc.atlas_texel, 0.0);
}

vec4 sample_nearest(vec2 uv, vec2 du, vec2 dv, vec2 footprint) {
#ifdef TERRAIN_MERGED
    if (v_sprite != 0xFFFFFFFFu) {
        vec2 at = fract(uv * (1.0 / 16.0)) * 16.0;
        vec2 border = round(at) - 0.5;
        vec2 along = at - border;
        vec2 texel_pixels = pc.atlas_texel * inversesqrt(footprint);
        along = clamp((along - 0.5) * texel_pixels + 0.5, 0.0, 1.0);
        vec2 coord = clamp(border + along, 0.5, 15.5);
        return sample_texture_grad_uniform(
            pc.atlas, SAMPLER_LINEAR_CLAMP, (merged_sprite_origin() + coord) * pc.atlas_texel, du, dv);
    }
#endif
    vec2 at = uv * terrain_atlas_size();
    // The nearest border between two texels, and how far past the centre of the texel
    // before it the sample is (0 to 1: one texel centre to the next).
    vec2 border = round(at) - 0.5;
    vec2 along = at - border;
    // How many pixels one texel is wide, along each axis.
    vec2 texel_pixels = pc.atlas_texel * inversesqrt(footprint);
    along = clamp((along - 0.5) * texel_pixels + 0.5, 0.0, 1.0);
    return sample_texture_grad_uniform(pc.atlas, SAMPLER_LINEAR_CLAMP, (border + along) * pc.atlas_texel, du, dv);
}
#endif

#if defined(TERRAIN_RGSS) || defined(TERRAIN_RGSS_REFERENCE)
// Where a pixel is sampled four times for vanilla's sampleRGSS, in texels from its
// middle: a square turned so that no two samples share a row or a column.
const vec2 RGSS_OFFSETS[4] = vec2[](
    vec2(0.125, 0.375),
    vec2(-0.125, -0.375),
    vec2(0.375, -0.125),
    vec2(-0.375, 0.125));

// Pre-scaled RGSS offsets in tile units (`RGSS_OFFSETS / 16.0`) for merged water sampling.
const vec2 RGSS_TILE_OFFSETS[4] = vec2[](
    vec2(0.0078125, 0.0234375),
    vec2(-0.0078125, -0.0234375),
    vec2(0.0234375, -0.0078125),
    vec2(-0.0234375, 0.0078125));

// The mean of the four samples at one mip level (or trilinearly filtered at a fractional
// mip level, since SAMPLER_LINEAR_CLAMP uses VK_SAMPLER_MIPMAP_MODE_LINEAR and the four
// offsets are independent of mip level).
vec4 sample_four(vec2 uv, float level) {
#ifdef TERRAIN_MERGED
    if (v_sprite != 0xFFFFFFFFu) {
        vec2 origin = merged_sprite_origin();
        // When `level > 3.0`, `ceil(level) >= 4`, so `half_mip == 8.0` and all four
        // clamped RGSS taps collapse bit-identically onto `(origin + 8.0)`: 1 fetch vs 4.
        if (level > 3.0) {
            return textureLod(
                sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
                (origin + vec2(8.0)) * pc.atlas_texel, level);
        }
        vec2 uv16 = uv * (1.0 / 16.0);
        vec2 base = origin * pc.atlas_texel;
        vec2 tile_step = 16.0 * pc.atlas_texel;
        float m = pow2_u(uint(ceil(level))) * (0.5 / 16.0);
        float hi = 1.0 - m;
        vec4 sum = textureLod(
            sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
            base + clamp(fract(uv16 + RGSS_TILE_OFFSETS[0]), m, hi) * tile_step, level);
        sum += textureLod(
            sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
            base + clamp(fract(uv16 + RGSS_TILE_OFFSETS[1]), m, hi) * tile_step, level);
        sum += textureLod(
            sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
            base + clamp(fract(uv16 + RGSS_TILE_OFFSETS[2]), m, hi) * tile_step, level);
        sum += textureLod(
            sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]),
            base + clamp(fract(uv16 + RGSS_TILE_OFFSETS[3]), m, hi) * tile_step, level);
        return sum * 0.25;
    }
#endif
    vec2 off0 = vec2(0.125, 0.375) * pc.atlas_texel;
    vec2 off1 = vec2(0.375, -0.125) * pc.atlas_texel;
    vec4 sum = textureLod(
        sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]), uv + off0, level);
    sum += textureLod(
        sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]), uv - off0, level);
    sum += textureLod(
        sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]), uv + off1, level);
    sum += textureLod(
        sampler2D(u_textures[pc.atlas], u_samplers[SAMPLER_LINEAR_CLAMP]), uv - off1, level);
    return sum * 0.25;
}
#endif

// The atlas's colour at `uv`.
vec4 sample_atlas(vec2 uv) {
    // Derivatives first: after a branch they are not defined.
    vec2 du = dFdx(uv);
    vec2 dv = dFdy(uv);
#ifdef TERRAIN_MERGED
    if (v_sprite != 0xFFFFFFFFu) {
        du *= pc.atlas_texel;
        dv *= pc.atlas_texel;
    }
#endif
#ifdef TERRAIN_RGSS_REFERENCE
    // Vanilla's sampleRGSS: while a texel is larger than a pixel, the nearest sample
    // above; once a pixel covers two texels, four samples at each of the two mip levels
    // around the one the pixel's size asks for; and between, both, blended.
    vec2 texel = pc.atlas_texel;
    vec2 pixel = sqrt(du * du + dv * dv);
    float texel_size = min(texel.x, texel.y);
    float blend = smoothstep(texel_size, texel_size * 2.0, max(pixel.x, pixel.y));
    float du_length = length(du);
    float dv_length = length(dv);
    float derivative = sqrt(min(du_length, dv_length) * max(du_length, dv_length));
    float level = max(0.0, log2(derivative / texel_size));
    float low = floor(level);
    float between = fract(level);
    vec4 far = mix(sample_four(uv, low), sample_four(uv, low + 1.0), between);
    return mix(sample_nearest(uv, texel, du, dv, pixel), far, blend);
#else
    vec2 du2 = du * du;
    vec2 dv2 = dv * dv;
    vec2 footprint = du2 + dv2;
#ifdef TERRAIN_RGSS
    // Vanilla's sampleRGSS, leaving out the samples whose weight is exactly nothing:
    // while a texel is larger than a pixel, the nearest sample above, which is most of
    // what is near; once a pixel covers two texels, four samples at each of the two mip
    // levels around the one the pixel's size asks for; and between, both, blended.
    //
    // How far the pixel reaches along its longer axis, in the shorter side of a texel,
    // squared: vanilla's blend is nothing up to 1 and full from 2, so the square root
    // is taken only between.
    uint lmax = terrain_atlas_max_log2();
    float max2 = pow2_u(2u * lmax);
    float reach = max(footprint.x, footprint.y) * max2;
    if (reach <= 1.0) {
        // When both screen-axis derivative vectors are <= 1 texel, hardware mip LOD is
        // guaranteed <= 0.0 (clamped to 0.0), so `textureLod(..., 0.0)` (`sample_l`) is
        // bit-identical to `textureGrad` (`sample_d`) at 2x sampler throughput on Intel Gen12.
        if (max(du2.x + du2.y, dv2.x + dv2.y) * max2 <= 1.0) {
            return sample_nearest_lod0(uv, footprint);
        }
        return sample_nearest(uv, du, dv, footprint);
    }
    // The mip level: the logarithm of the geometric mean of the two derivatives'
    // lengths in texels, which is a quarter of the logarithm of the product of their
    // squares. SAMPLER_LINEAR_CLAMP has VK_SAMPLER_MIPMAP_MODE_LINEAR and RGSS_OFFSETS
    // are identical across mip levels, so 4 hardware trilinear taps equal the mean of
    // 4 taps at floor(level) mixed with 4 taps at floor(level)+1.
    float level = max(0.0, 0.25 * log2((du2.x + du2.y) * (dv2.x + dv2.y)) + float(lmax));
    vec4 far = sample_four(uv, level);
    if (reach >= 4.0) {
        return far;
    }
    // smoothstep from one texel to two.
    float t = sqrt(reach) - 1.0;
    float blend = t * t * (3.0 - 2.0 * t);
    return mix(sample_nearest(uv, du, dv, footprint), far, blend);
#else
    uint lmax = terrain_atlas_max_log2();
    if (max(du2.x + du2.y, dv2.x + dv2.y) * pow2_u(2u * lmax) <= 1.0) {
        return sample_nearest_lod0(uv, footprint);
    }
    return sample_nearest(uv, du, dv, footprint);
#endif
#endif
}

#ifndef TERRAIN_PLAIN
#include "fog.glsl"
#endif

void main() {
#ifdef TERRAIN_PLAIN
    vec4 color = sample_atlas(v_uv) * v_color;
#ifdef ALPHA_CUTOUT
    if (color.a < ALPHA_CUTOUT) {
        discard;
    }
#endif
#else
    // The fade, 0 to 1, and 2 more for every 255th the vertex's alpha is short of
    // opaque: a quarter either way is far more than a triangle's interpolation is off.
    float short_of_opaque = floor(v_color_fade.a * 0.5 + 0.25);
    float fade = v_color_fade.a - 2.0 * short_of_opaque;
    float lit_a = (255.0 - short_of_opaque) * (1.0 / 255.0);
    vec4 texel = sample_atlas(v_uv_fog.xy);
    float alpha = texel.a * lit_a;
#ifdef ALPHA_CUTOUT
    if (alpha < ALPHA_CUTOUT) {
        discard;
    }
#endif
    vec4 fog = pc.fog_color;
    // The stronger of the place's fog and the fog at the edge of the view, combined with
    // section fade-in (`mix(mix(fog, rgb, fade), fog, f) == mix(fog, rgb, fade * (1 - f))`).
    float amount = max(
        fog_amount(v_uv_fog.z, pc.fog_environmental),
        fog_amount(v_uv_fog.w, pc.fog_render_distance));
    float keep = fade * (1.0 - amount * fog.a);
    vec4 color = vec4(
        mix(fog.rgb, texel.rgb * v_color_fade.rgb, keep),
        alpha * mix(fog.a, 1.0, fade));
#endif
    o_color = color;
}
