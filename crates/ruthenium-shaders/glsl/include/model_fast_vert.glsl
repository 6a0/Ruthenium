// Ruthenium: lean vertex stage for common model batches without hurt/flash overlays or
// UV scrolling. Reads no WORLD SSBO (lightmap rides in the high 16 bits of pc.lights_lm),
// folds directional shade into v_color for single-sided pipelines, and emits 2 or 3
// varying vectors instead of 5.
//
// Defines selected by wrapper shaders:
//   BACK_FACE   - fold back-face shade into v_color (for ModelCutoutBacks*)
//   PER_FACE    - emit front and back shades separately (for double-sided pipelines)
//   MIXED_TEX   - emit per-instance texture index instead of using uniform pc.texture
//   HAS_GLINT   - compute and emit glint UV + strength (with uniform pc.glint_texture)
//   MODEL_NOFOG - omit per-vertex fog math and emit vec2 v_uv instead of vec3 v_uv_fog
//   PLAN_SSBO   - read 16-byte PlayerPlanPart from binding 1 (`a_plan`, `a_plan_colour`)
//                 and fetch 48-byte limb Affine + 4-byte packed_light from `frame_words`
//                 (full fog supported)

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "picture.glsl"
#ifndef MODEL_NOFOG
#include "fog.glsl"
#endif

layout(push_constant) uniform Push {
    uint glint_texture; // uniform glint TextureId (HAS_GLINT)
    uint texture;       // uniform base TextureId (non-MIXED_TEX)
    uint parts;         // word offset of first MODEL_PART (or uniform GLINT record word offset in PLAN_SSBO)
    uint lights_lm;     // low 16: lights mode (0 = warm-up, 1..5); high 16: lightmap TextureId
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
#ifdef PLAN_SSBO
    uint limbs_base;    // offset 112: word offset in frame_words of `limbs` (12 contiguous words per Affine)
    uint lights_base;   // offset 116: word offset in frame_words of `packed_lights` (1 word per player)
#endif
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_normal;
#ifdef PLAN_SSBO
// Per-instance 16-byte PlayerPlanPart fetched once per instance via binding 1:
//   x: limb_idx (into frame_words[pc.limbs_base + limb_idx * 12u])
//   y: player_idx (low 16) | (flags << 16) (bit 1 of flags -> LIGHT_NEARER bit 28)
//   z: colour (packed RGBA8)
//   w: texture (TextureId)
layout(location = 3) in uvec4 a_plan;
// The colour word's four bytes (red, green, blue, alpha), as the vertex fetch reads them.
layout(location = 4) in vec4 a_plan_colour;
#else
// Per-instance 64-byte MODEL_PART attributes fetched once per instance via binding 1
// (replaces 15 scalar SSBO loads per vertex).
layout(location = 3) in vec4 a_row0;
layout(location = 4) in vec4 a_row1;
layout(location = 5) in vec4 a_row2;
layout(location = 6) in uvec4 a_meta; // x: packed_light, y: colour, z: texture, w: overlay
// The colour word's four bytes (red, green, blue, alpha), as the vertex fetch reads them.
layout(location = 7) in vec4 a_colour;
#endif

layout(location = 0) flat out vec4 v_color;
#ifdef MODEL_NOFOG
layout(location = 1) out vec2 v_uv;
#else
layout(location = 1) out vec3 v_uv_fog;
#endif
#if defined(HAS_GLINT) && defined(MIXED_TEX)
layout(location = 2) out vec2 v_glint_uv;
layout(location = 3) flat out uvec2 v_picture_glint;
#elif defined(HAS_GLINT)
layout(location = 2) out vec3 v_glint;
#elif defined(PER_FACE) && defined(MIXED_TEX)
layout(location = 2) flat out vec3 v_shades_picture;
#elif defined(PER_FACE)
layout(location = 2) flat out vec2 v_shades;
#elif defined(MIXED_TEX)
layout(location = 2) flat out uint v_picture;
#endif

invariant gl_Position;

const float AMBIENT = 0.4;
const float POWER = 0.6;
const uint LIGHT_AS_BLOCK = 0x02000000u;
const uint LIGHT_UNSHADED = 0x04000000u;
const uint LIGHT_NEARER = 0x10000000u;
const float TOWARDS_CAMERA = 1.0 - 1.0 / 4096.0;

#ifdef HAS_GLINT
vec2 decal_uv(vec3 p, vec3 n) {
    vec3 a = abs(n);
    if (a.y >= a.x && a.y >= a.z) {
        return vec2(p.x, n.y < 0.0 ? -p.z : p.z);
    }
    if (a.z >= a.x) {
        return vec2(n.z < 0.0 ? -p.x : p.x, -p.y);
    }
    return vec2(n.x < 0.0 ? -p.z : p.z, -p.y);
}
#endif

float shade(vec2 light) {
    vec2 lit = max(light, vec2(0.0));
    return min(1.0, (lit.x + lit.y) * POWER + AMBIENT);
}

float block_shade(vec3 n, bool nether) {
    vec3 a = abs(n);
    if (a.y >= a.x && a.y >= a.z) {
        return nether ? 0.9 : (n.y > 0.0 ? 1.0 : 0.5);
    }
    return a.z >= a.x ? 0.8 : 0.6;
}

void main() {
    uint lights = pc.lights_lm & 0xFFFFu;
    if (lights == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
#ifdef MODEL_NOFOG
        v_uv = vec2(0.0);
#else
        v_uv_fog = vec3(0.0);
#endif
#if defined(HAS_GLINT) && defined(MIXED_TEX)
        v_glint_uv = vec2(0.0);
        v_picture_glint = uvec2(0u);
#elif defined(HAS_GLINT)
        v_glint = vec3(0.0);
#elif defined(PER_FACE) && defined(MIXED_TEX)
        v_shades_picture = vec3(1.0, 1.0, uintBitsToFloat(0u));
#elif defined(PER_FACE)
        v_shades = vec2(1.0);
#elif defined(MIXED_TEX)
        v_picture = 0u;
#endif
        return;
    }
#ifdef PLAN_SSBO
    uint limb_at = pc.limbs_base + a_plan.x * 12u;
    vec4 row0 = vec4(
        uintBitsToFloat(frame_words[limb_at + 0u]),
        uintBitsToFloat(frame_words[limb_at + 1u]),
        uintBitsToFloat(frame_words[limb_at + 2u]),
        uintBitsToFloat(frame_words[limb_at + 3u]));
    vec4 row1 = vec4(
        uintBitsToFloat(frame_words[limb_at + 4u]),
        uintBitsToFloat(frame_words[limb_at + 5u]),
        uintBitsToFloat(frame_words[limb_at + 6u]),
        uintBitsToFloat(frame_words[limb_at + 7u]));
    vec4 row2 = vec4(
        uintBitsToFloat(frame_words[limb_at + 8u]),
        uintBitsToFloat(frame_words[limb_at + 9u]),
        uintBitsToFloat(frame_words[limb_at + 10u]),
        uintBitsToFloat(frame_words[limb_at + 11u]));
    uint player_idx = a_plan.y & 0xFFFFu;
    uint plan_flags = a_plan.y >> 16u;
    uint packed_light = frame_words[pc.lights_base + player_idx] | ((plan_flags & 2u) << 27u);
    vec4 part_colour = a_plan_colour;
    uint part_texture = a_plan.w;
#else
    vec4 row0 = a_row0;
    vec4 row1 = a_row1;
    vec4 row2 = a_row2;
    uint packed_light = a_meta.x;
    vec4 part_colour = a_colour;
    uint part_texture = a_meta.z;
#endif
    // The picture's word: its slot goes on to the fragment stage, and where it lies in
    // the slot's texture moves the texture coordinates (picture.glsl).
#ifdef MIXED_TEX
    vec2 uv_in_picture = picture_uv(part_texture, a_uv);
    part_texture = picture_slot(part_texture);
#else
    vec2 uv_in_picture = picture_uv(pc.texture, a_uv);
#endif
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(row0, place), dot(row1, place), dot(row2, place));
    vec3 clip_pos = (packed_light & LIGHT_NEARER) != 0u ? position * TOWARDS_CAMERA : position;
    gl_Position = pc.view_projection * vec4(clip_pos, 1.0);

    vec3 n = normalize(vec3(
        dot(row0.xyz, a_normal.xyz), dot(row1.xyz, a_normal.xyz), dot(row2.xyz, a_normal.xyz)));
    vec2 facing;
#ifdef PLAN_SSBO
    // `ModelPlan*` only runs in world draws (`lights` is 1 = usual or 2 = nether, never GUI 3..5).
    float xz = 0.16169042 * n.x - 0.56591646 * n.z;
    float y = 0.80845208 * n.y;
    float d0 = y + xz;
    facing = vec2(d0, lights == 2u ? -d0 : y - xz);
#else
    if (lights <= 2u) {
        // USUAL_0 = (0.16169042, 0.80845208, -0.56591646),
        // USUAL_1 = (-0.16169042, 0.80845208, 0.56591646),
        // NETHER_1 = -USUAL_0. Share xz and y terms (2 FMAs vs 6).
        float xz = 0.16169042 * n.x - 0.56591646 * n.z;
        float y = 0.80845208 * n.y;
        float d0 = y + xz;
        facing = vec2(d0, lights == 2u ? -d0 : y - xz);
    } else {
        const vec3 ENTITY_UI_0 = vec3(0.14002801, -0.70014004, 0.70014004);
        const vec3 ENTITY_UI_1 = vec3(-0.19611614, -0.98058068, 0.0);
        vec3 first = ENTITY_UI_0;
        vec3 second = ENTITY_UI_1;
        if (lights == 3u) {
            first = vec3(-0.222519, -0.17149863, 0.9597257);
            second = vec3(-0.21501213, -0.97182524, 0.0965678);
        } else if (lights == 4u) {
            first = vec3(-0.9334392, -0.26269472, -0.24430016);
            second = vec3(-0.10357137, -0.9766068, 0.18844642);
        }
        facing = vec2(dot(first, n), dot(second, n));
    }
#endif

    // Low 24 bits hold the CPU-prefetched 16x16 lightmap RGB8 texel; high 8 bits hold flags.
    vec4 lit = vec4(unpackUnorm4x8(packed_light).rgb, 1.0);
    // The colour is an attribute of its own, not unpacked from the record's second word:
    // Mesa's vertex compiler for Intel Gen7 (HD 4000) unpacks an attribute's first word
    // whichever is asked for, here the light, whose flags became the alpha.
    vec4 color = part_colour * lit;

    uint light_flags = packed_light & (LIGHT_AS_BLOCK | LIGHT_UNSHADED);
#ifdef PER_FACE
    float front_shade;
    float back_shade;
    if (light_flags == 0u) {
        front_shade = shade(facing);
        back_shade = shade(-facing);
    } else if ((light_flags & LIGHT_UNSHADED) != 0u) {
        front_shade = 1.0;
        back_shade = 1.0;
    } else {
        bool nether = lights == 2u;
        front_shade = block_shade(n, nether);
        back_shade = block_shade(-n, nether);
    }
    v_color = color;
#ifdef MIXED_TEX
    v_shades_picture = vec3(front_shade, back_shade, uintBitsToFloat(part_texture));
#else
    v_shades = vec2(front_shade, back_shade);
#endif
#else
    float s;
    if (light_flags == 0u) {
#ifdef BACK_FACE
        s = shade(-facing);
#else
        s = shade(facing);
#endif
    } else if ((light_flags & LIGHT_UNSHADED) != 0u) {
        s = 1.0;
    } else {
        bool nether = lights == 2u;
#ifdef BACK_FACE
        s = block_shade(-n, nether);
#else
        s = block_shade(n, nether);
#endif
    }
    v_color = vec4(color.rgb * s, color.a);
#if defined(MIXED_TEX) && !defined(HAS_GLINT)
    v_picture = part_texture;
#endif
#endif

#ifdef HAS_GLINT
#ifdef PLAN_SSBO
    uint glint = pc.parts;
#else
    uint glint = a_meta.w >> 8u;
#endif
    vec2 glint_uv = vec2(0.0);
    float glint_str = 0.0;
    if (glint != 0u) {
        float decal = glint_decal(glint);
        vec3 uv = vec3(decal == 0.0 ? a_uv : decal_uv(a_position, a_normal.xyz) * decal, 1.0);
        glint_uv = vec2(dot(glint_row_u(glint), uv), dot(glint_row_v(glint), uv));
        glint_str = glint_strength(glint);
    }
#ifdef MIXED_TEX
    v_glint_uv = glint_uv;
    v_picture_glint = uvec2(part_texture, floatBitsToUint(glint_str));
#else
    v_glint = vec3(glint_uv, glint_str);
#endif
#endif

#ifdef MODEL_NOFOG
    v_uv = uv_in_picture;
#else
    float fog = 0.0;
    if (pc.fog_color.a > 0.0) {
        float xz2 = dot(position.xz, position.xz);
        float d_env = sqrt(xz2 + position.y * position.y);
        float d_rd = max(sqrt(xz2), abs(position.y));
        fog = max(
            fog_amount(d_env, pc.fog_environmental),
            fog_amount(d_rd, pc.fog_render_distance)) * pc.fog_color.a;
    }
    v_uv_fog = vec3(uv_in_picture, fog);
#endif
}
