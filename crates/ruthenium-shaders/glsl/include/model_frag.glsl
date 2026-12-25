// Ruthenium: the fragment stage of models. Before including it a shader defines
// ALPHA_CUTOUT to leave out texels with holes, PER_FACE if it draws both sides of a
// face, each in its own light, SAMPLE_REPEAT if its picture repeats, and SAMPLE_BLOCK for
// a block out of its place, whose picture is filtered where it is made smaller.

#include "push.glsl"
#include "textures.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix;
    uint parts;
    uint lights;
    // As the terrain's.
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
} pc;

#include "model_varyings.glsl"
layout(location = 0) out vec4 o_color;

void main() {
    uint picture = floatBitsToUint(v_shades_pictures.z);
    // Entities, block entities, and items sample their textures without mipmaps
    // (`TextureAtlas` uses `SamplerCache.getClampToEdge(NEAREST)` with `maxLod = 0`):
    // mipmapping the block atlas causes flat held items seen edge-on to sample blurred
    // transparent texels past their silhouette.
#if defined(SAMPLE_BLOCK)
    // (`RenderTypes.createMovingBlockSetup`: texels with hard edges where they are larger
    // than a pixel, else the mip levels, blended.)
    float level = textureQueryLod(
        sampler2D(u_textures[nonuniformEXT(picture)], u_samplers[SAMPLER_LINEAR_CLAMP]),
        v_uv_fog.xy).y;
    vec4 color = level <= 0.0
        ? textureLod(
            sampler2D(u_textures[nonuniformEXT(picture)], u_samplers[SAMPLER_NEAREST_CLAMP]),
            v_uv_fog.xy, 0.0)
        : textureLod(
            sampler2D(u_textures[nonuniformEXT(picture)], u_samplers[SAMPLER_LINEAR_CLAMP]),
            v_uv_fog.xy, level);
#elif defined(SAMPLE_REPEAT)
    vec4 color = textureLod(
        sampler2D(u_textures[nonuniformEXT(picture)], u_samplers[SAMPLER_NEAREST_REPEAT]),
        v_uv_fog.xy, 0.0);
#else
    vec4 color = textureLod(
        sampler2D(u_textures[nonuniformEXT(picture)], u_samplers[SAMPLER_NEAREST_CLAMP]),
        v_uv_fog.xy, 0.0);
#endif
#ifdef ALPHA_CUTOUT
    if (color.a < ALPHA_CUTOUT) {
        discard;
    }
#endif
#ifdef PER_FACE
    float shade = gl_FrontFacing ? v_shades_pictures.x : v_shades_pictures.y;
#else
    float shade = v_shades_pictures.x;
#endif
    color *= vec4(v_color.rgb * shade, v_color.a);
    color.rgb += v_added_glint.rgb;
    float glint_strength = v_added_glint.a;
    if (glint_strength > 0.0) {
        // Its picture has one level: read without the slopes a discard leaves undefined.
        vec3 glint = glint_strength * textureLod(
            sampler2D(u_textures[nonuniformEXT(floatBitsToUint(v_shades_pictures.w))], u_samplers[SAMPLER_LINEAR_REPEAT]),
            v_glint_uv, 0.0).rgb;
        color.rgb += glint * glint;
        color.a = max(color.a, glint_strength);
    }
    float amount = max(
        fog_amount(v_uv_fog.z, pc.fog_environmental),
        fog_amount(v_uv_fog.w, pc.fog_render_distance));
    color.rgb = mix(color.rgb, pc.fog_color.rgb, amount * pc.fog_color.a);
    o_color = color;
}
