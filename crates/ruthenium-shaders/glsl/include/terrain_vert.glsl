// Ruthenium: terrain's vertex stage. One vertex per corner of a quad, packed in 16 bytes;
// where the section is and how the camera looks come from the frame's data.
//
// As vanilla's terrain shader: positions are taken relative to the camera's block in
// whole numbers before the camera's fraction of a block is taken off, and the light map
// is sampled here, per vertex, so that the lit colour is what is interpolated. So are
// the two distances the fog goes by and how far the vertex has faded in.
//
// TERRAIN_PLAIN leaves the fog and the fade out, for measuring what they cost.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "terrain_push.glsl"

// xyz: the position in 1/2048 of a block, from 8 blocks before the section's corner.
// w: block light in the low byte and sky light in the high byte, each 0 to 240.
layout(location = 0) in uvec4 a_position_light;
layout(location = 1) in vec4 a_color;
// In eighths of a texel of the atlas.
layout(location = 2) in uvec2 a_uv;

// A vertex passes on as few vectors as it can: on an integrated GPU the terrain's
// draws cost by how many there are (every one of the five there were cost a fifteenth
// of the pass on Intel's), whatever the shaders do with them.
#ifdef TERRAIN_PLAIN
layout(location = 0) out vec4 v_color;
layout(location = 1) out vec2 v_uv;
#else
// rgb: the lit colour. a: how far the vertex has faded in, from 0 (the fog's colour) to
// 1 (as it is), and 2 more for every 255th its own alpha is short of opaque: a quad's
// vertices have one alpha, nearly always opaque, so it rides on the fade (which is
// then exactly what it would be alone) instead of taking a vector of its own.
layout(location = 0) out vec4 v_color_fade;
// xy: the atlas's coordinates (or continuous tile coordinates when TERRAIN_MERGED). z and w:
// unclamped linear fog values (environmental, render-distance) hoisted from terrain_frag.
layout(location = 1) out vec4 v_uv_fog;

// Within this many blocks of the camera a section is all there whatever its fade; over
// as many again its fade comes to count in full.
const float FADE_FREE = 16.0;
#endif
#ifdef TERRAIN_MERGED
// Packed even sprite origin in atlas texels: low 11 bits = sx/2, bits 11..22 = sy/2.
layout(location = 2) flat out uint v_sprite;
#ifndef TERRAIN_PLAIN
// A merged quad is up to 16 blocks long: the fog at its corners says little of the fog in
// its middle, so the place is passed on (x and y in v_uv_fog's z and w, z here) and the
// fog is worked out for each fragment.
layout(location = 3) out float v_position_z;
#endif
#endif

// Specialized per GPU at pipeline creation: 1 on discrete GPUs (L1 FrameWords LUT),
// 0 on integrated GPUs (hardware textureLod). Dead-code-eliminated by the driver compiler.
layout(constant_id = 0) const uint USE_LIGHTMAP_LUT = 0u;

// The solid and the cutout pipeline draw faces that lie in one plane (a grass block's
// side and its overlay): their depths have to come out the same to the bit.
invariant gl_Position;

void main() {
    if (pc.atlas_texel.x == 0.0) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
#ifdef TERRAIN_PLAIN
        v_color = vec4(0.0);
        v_uv = vec2(0.0);
#else
        v_color_fade = vec4(0.0, 0.0, 0.0, 1.0);
        v_uv_fog = vec4(0.0);
#endif
#ifdef TERRAIN_MERGED
        v_sprite = 0u;
#ifndef TERRAIN_PLAIN
        v_position_z = 0.0;
#endif
#endif
        return;
    }
    uint section = pc.sections + uint(gl_InstanceIndex) * SECTION_WORDS;
    vec3 local = vec3(a_position_light.xyz) * (1.0 / 2048.0) - 8.0;
    vec3 position = local + vec3(section_origin(section)) + pc.camera_offset;
    gl_Position = pc.view_projection * vec4(position, 1.0);

    // Vanilla's sample_lightmap: sixteenths of a level, at texel centres.
    // On discrete GPUs (USE_LIGHTMAP_LUT != 0), read the 16x16 lightmap RGB8 LUT from
    // FrameWords right before `pc.sections`; on integrated GPUs, use hardware textureLod.
    vec4 lm;
    if (USE_LIGHTMAP_LUT != 0u) {
        uint b = min(a_position_light.w & 0xFFu, 240u);
        uint s = min(a_position_light.w >> 8u, 240u);
        uint bx = b >> 4u;
        uint sy = s >> 4u;
        uint bf = b & 15u;
        uint sf = s & 15u;
        uint lut = pc.sections - 256u;
        if ((bf | sf) == 0u) {
            lm = vec4(unpackUnorm4x8(frame_words[lut + (sy << 4u) + bx]).rgb, 1.0);
        } else {
            uint bx1 = min(bx + 1u, 15u);
            uint sy1 = min(sy + 1u, 15u);
            uint r0 = lut + (sy << 4u);
            uint r1 = lut + (sy1 << 4u);
            vec3 c00 = unpackUnorm4x8(frame_words[r0 + bx]).rgb;
            vec3 c10 = unpackUnorm4x8(frame_words[r0 + bx1]).rgb;
            vec3 c01 = unpackUnorm4x8(frame_words[r1 + bx]).rgb;
            vec3 c11 = unpackUnorm4x8(frame_words[r1 + bx1]).rgb;
            vec3 row0 = mix(c00, c10, float(bf) * (1.0 / 16.0));
            vec3 row1 = mix(c01, c11, float(bf) * (1.0 / 16.0));
            lm = vec4(mix(row0, row1, float(sf) * (1.0 / 16.0)), 1.0);
        }
    } else {
        vec2 light = vec2(a_position_light.w & 0xFFu, a_position_light.w >> 8u);
        vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
        uint lightmap = pc.lightmap_atlas_log2 & 0xFFFFu;
        lm = textureLod(
            sampler2D(u_textures[lightmap], u_samplers[SAMPLER_LINEAR_CLAMP]),
            light_uv, 0.0);
    }
    vec4 lit = a_color * lm;
#ifdef TERRAIN_MERGED
    // Hybrid translucent vertex stage: bit 31 of section_visibility signals a greedily
    // merged section (`(sx >> 1) | (tile_u << 11)` in `a_uv`), while unmerged sections
    // pass `v_sprite = 0xFFFFFFFFu` so both draw under one pipeline with zero switches.
    bool merged = (frame_words[section + 3u] & 0x80000000u) != 0u;
    vec2 uv;
    if (merged) {
        v_sprite = (a_uv.x & 0x7FFu) | ((a_uv.y & 0x7FFu) << 11u);
        uv = vec2(a_uv.x >> 11u, a_uv.y >> 11u);
    } else {
        v_sprite = 0xFFFFFFFFu;
        uv = vec2(a_uv) * (pc.atlas_texel * 0.125);
    }
#else
    vec2 uv = vec2(a_uv) * (pc.atlas_texel * 0.125);
#endif
#ifdef TERRAIN_PLAIN
    v_color = lit;
    v_uv = uv;
#else
    float xz2 = dot(position.xz, position.xz);
    float spherical = sqrt(xz2 + position.y * position.y);
    float cylindrical = max(sqrt(xz2), abs(position.y));
    float vis = abs(section_visibility(section));
    float fade = (vis >= 1.0)
        ? 1.0
        : mix(1.0, vis, clamp((spherical - FADE_FREE) * (1.0 / FADE_FREE), 0.0, 1.0));
#ifdef TERRAIN_MERGED
    v_color_fade = vec4(lit.rgb, fade + 2.0 * (255.0 - round(lit.a * 255.0)));
    v_uv_fog = vec4(uv, position.xy);
    v_position_z = position.z;
#else
    float env_fog = spherical * pc.fog_environmental.x + pc.fog_environmental.y;
    float rd_fog = cylindrical * pc.fog_render_distance.x + pc.fog_render_distance.y;
    v_color_fade = vec4(lit.rgb, fade + 2.0 * (255.0 - round(lit.a * 255.0)));
    v_uv_fog = vec4(uv, env_fog, rd_fog);
#endif
#endif
}
