// Ruthenium: lean fragment stage paired with model_fast_vert.glsl.
// Uses uniform texture and glint indices from push constants (no nonuniformEXT) unless
// MIXED_TEX is defined, skips overlay add, skips per-fragment shade multiply for
// single-sided pipelines, and skips fog math when fog_color.a == 0.

#include "push.glsl"
#include "textures.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint glint_texture;
    uint texture;
    uint parts;
    uint lights_lm;
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
} pc;

layout(location = 0) in vec4 v_color;
layout(location = 1) in vec4 v_uv_fog;
#if defined(HAS_GLINT) && defined(MIXED_TEX)
layout(location = 2) in vec3 v_glint;
layout(location = 3) flat in uint v_picture;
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
        sampler2D(u_textures[nonuniformEXT(uint(v_shades_picture.z))], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
#elif defined(MIXED_TEX)
    vec4 color = textureLod(
        sampler2D(u_textures[nonuniformEXT(v_picture)], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
#else
    vec4 color = textureLod(
        sampler2D(u_textures[pc.texture], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
#endif
#ifdef ALPHA_CUTOUT
    if (color.a < ALPHA_CUTOUT) {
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
    float glint_strength = v_glint.z;
    if (glint_strength > 0.0) {
        vec3 glint = glint_strength * textureLod(
            sampler2D(u_textures[pc.glint_texture], u_samplers[SAMPLER_LINEAR_REPEAT]),
            v_glint.xy, 0.0).rgb;
        color.rgb += glint * glint;
        color.a = max(color.a, glint_strength);
    }
#endif
    if (pc.fog_color.a > 0.0) {
        float amount = max(
            fog_amount(v_uv_fog.z, pc.fog_environmental),
            fog_amount(v_uv_fog.w, pc.fog_render_distance));
        color.rgb = mix(color.rgb, pc.fog_color.rgb, amount * pc.fog_color.a);
    }
    o_color = color;
}
