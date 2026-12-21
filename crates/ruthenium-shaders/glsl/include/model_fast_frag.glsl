// Ruthenium: lean fragment stage paired with model_fast_vert.glsl.
// Uses uniform texture and glint indices from push constants (no nonuniformEXT) unless
// MIXED_TEX is defined, skips overlay add, skips per-fragment shade multiply for
// single-sided pipelines, and skips fog math when fog_color.a == 0.

#include "push.glsl"
#include "textures.glsl"
#include "picture.glsl"

layout(push_constant) uniform Push {
    uint glint_texture;
    uint texture;
    uint parts;
    uint lights_lm;
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
} pc;

layout(location = 0) flat in vec4 v_color;
#ifdef MODEL_NOFOG
layout(location = 1) in vec2 v_uv;
#define MODEL_UV v_uv
#else
layout(location = 1) in vec3 v_uv_fog;
#define MODEL_UV v_uv_fog.xy
#endif
#if defined(HAS_GLINT) && defined(MIXED_TEX)
layout(location = 2) in vec2 v_glint_uv;
layout(location = 3) flat in uvec2 v_picture_glint;
#elif defined(HAS_GLINT)
layout(location = 2) in vec3 v_glint;
#elif defined(PER_FACE) && defined(MIXED_TEX)
layout(location = 2) flat in vec3 v_shades_picture;
#elif defined(PER_FACE)
layout(location = 2) flat in vec2 v_shades;
#elif defined(MIXED_TEX)
layout(location = 2) flat in uint v_picture;
#endif
layout(location = 0) out vec4 o_color;

void main() {
#if defined(PER_FACE) && defined(MIXED_TEX)
    vec4 color = textureLod(
        sampler2D(u_textures[nonuniformEXT(floatBitsToUint(v_shades_picture.z))], u_samplers[SAMPLER_NEAREST_CLAMP]),
        MODEL_UV, 0.0);
#elif defined(HAS_GLINT) && defined(MIXED_TEX)
    vec4 color = textureLod(
        sampler2D(u_textures[nonuniformEXT(v_picture_glint.x)], u_samplers[SAMPLER_NEAREST_CLAMP]),
        MODEL_UV, 0.0);
#elif defined(MIXED_TEX)
    vec4 color = textureLod(
        sampler2D(u_textures[nonuniformEXT(v_picture)], u_samplers[SAMPLER_NEAREST_CLAMP]),
        MODEL_UV, 0.0);
#else
    vec4 color = textureLod(
        sampler2D(u_textures[pc.texture & PICTURE_SLOT], u_samplers[SAMPLER_NEAREST_CLAMP]),
        MODEL_UV, 0.0);
#endif
#ifdef ALPHA_CUTOUT
    if (color.a < ALPHA_CUTOUT) {
        discard;
    }
#elif defined(DISCARD_ZERO)
    if (color.a == 0.0) {
        discard;
    }
#endif
#if defined(PER_FACE) && defined(MIXED_TEX)
    float s = gl_FrontFacing ? v_shades_picture.x : v_shades_picture.y;
    color *= vec4(v_color.rgb * s, v_color.a);
#elif defined(PER_FACE)
    float s = gl_FrontFacing ? v_shades.x : v_shades.y;
    color *= vec4(v_color.rgb * s, v_color.a);
#else
    color *= v_color;
#endif
#ifdef HAS_GLINT
#ifdef MIXED_TEX
    float glint_strength = uintBitsToFloat(v_picture_glint.y);
    vec2 glint_uv = v_glint_uv;
#else
    float glint_strength = v_glint.z;
    vec2 glint_uv = v_glint.xy;
#endif
    if (glint_strength > 0.0) {
        vec3 glint = glint_strength * textureLod(
            sampler2D(u_textures[pc.glint_texture], u_samplers[SAMPLER_LINEAR_REPEAT]),
            glint_uv, 0.0).rgb;
        color.rgb += glint * glint;
        color.a = max(color.a, glint_strength);
    }
#endif
#ifndef MODEL_NOFOG
    // `model_fast_vert` always emits `v_uv_fog.z == 0.0` when `pc.fog_color.a <= 0.0`, so
    // unconditional `mix` is bit-identical and eliminates 2 branches + 4 blocks per shader.
    color.rgb = mix(color.rgb, pc.fog_color.rgb, v_uv_fog.z);
#endif
    o_color = color;
}
