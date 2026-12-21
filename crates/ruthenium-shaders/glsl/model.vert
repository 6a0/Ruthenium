#version 460
// Ruthenium: models made of parts (block entities). The vertices are a part's, in its own
// space; where the part is, its light, colour and texture come from its record in the
// frame's data.
//
// As vanilla's entity shader: two lights shade a face by its normal, and the light map is
// sampled here, per vertex. What is enchanted has its glint's picture laid over it, moved
// and turned by the glint's record. Pipelines that draw both sides of a face shade its back by
// the opposite of its normal.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "picture.glsl"

layout(push_constant) uniform Push {
    uint world;  // word offset of the frame's WORLD record
    uint matrix; // of its WORLD_MATRIX record
    uint parts;  // of the first MODEL_PART record
    uint lights; // 0: draw nothing (the start-up warm-up); 1: the usual lights; 2: the Nether's;
                 // 3, 4: those of an item in a GUI, a flat one's and a block's;
                 // 5: an entity in a GUI (`Lighting.Entry.ENTITY_IN_UI`)
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_normal;

#define MODEL_VERTEX_STAGE
#include "model_varyings.glsl"

// A banner's patterns lie in its cloth's plane: their depths have to come out the same.
invariant gl_Position;

const float AMBIENT = 0.4;
const float POWER = 0.6;
// How much primed TNT keeps while it flashes; the rest is white.
const float FLASH_KEEPS = 63.0 / 255.0;
// A part's light says more than its two levels: that it flashes white, that its faces
// are shaded by the way they face as a block's are, that directional shading is skipped,
// and that `overlay >> 8` holds a packed 12+12-bit repeating UV scroll offset instead of
// a glint record offset.
const uint LIGHT_FLASH = 0x01000000u;
const uint LIGHT_AS_BLOCK = 0x02000000u;
const uint LIGHT_UNSHADED = 0x04000000u;
const uint LIGHT_UV_SCROLL = 0x08000000u;
const uint LIGHT_NEARER = 0x10000000u;
const float TOWARDS_CAMERA = 1.0 - 1.0 / 4096.0;

// Where a corner of a face reads a picture laid flat against the face, in blocks: by its
// place in the model and the way the face looks (the game's sheeted decal, as it lays
// the glint over a compass or a clock).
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

float shade(vec2 light) {
    vec2 lit = max(light, vec2(0.0));
    return min(1.0, (lit.x + lit.y) * POWER + AMBIENT);
}

// A block's face by the direction nearest its normal: the level's usual shades, or the
// Nether's.
float block_shade(vec3 n, bool nether) {
    vec3 a = abs(n);
    if (a.y >= a.x && a.y >= a.z) {
        return nether ? 0.9 : (n.y > 0.0 ? 1.0 : 0.5);
    }
    return a.z >= a.x ? 0.8 : 0.6;
}

void main() {
    if (pc.lights == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        model_plain(vec4(0.0), vec2(0.0), vec3(0.0), 0u);
        return;
    }
    uint part = pc.parts + uint(gl_InstanceIndex) * MODEL_PART_WORDS;
    uint packed_light = model_part_light(part);
    vec4 rows[3] = vec4[](model_part_row_x(part), model_part_row_y(part), model_part_row_z(part));
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(rows[0], place), dot(rows[1], place), dot(rows[2], place));
    vec3 clip_pos = (packed_light & LIGHT_NEARER) != 0u ? position * TOWARDS_CAMERA : position;
    gl_Position = pc.view_projection * vec4(clip_pos, 1.0);

    // Parts are scaled alike along every axis, so a normal turns as a direction does.
    vec3 n = normalize(vec3(
        dot(rows[0].xyz, a_normal.xyz), dot(rows[1].xyz, a_normal.xyz), dot(rows[2].xyz, a_normal.xyz)));
    const vec3 USUAL_0 = vec3(0.16169042, 0.80845208, -0.56591646);
    const vec3 USUAL_1 = vec3(-0.16169042, 0.80845208, 0.56591646);
    const vec3 NETHER_1 = vec3(-0.16169042, -0.80845208, 0.56591646);
    const vec3 ENTITY_UI_0 = vec3(0.14002801, -0.70014004, 0.70014004);
    const vec3 ENTITY_UI_1 = vec3(-0.19611614, -0.98058068, 0.0);
    vec3 first = USUAL_0;
    vec3 second = pc.lights == 2u ? NETHER_1 : USUAL_1;
    // The usual two as the game turns them for its GUI (`Lighting.ITEMS_FLAT` and
    // `ITEMS_3D`), where y points down the screen.
    if (pc.lights == 3u) {
        first = vec3(-0.222519, -0.17149863, 0.9597257);
        second = vec3(-0.21501213, -0.97182524, 0.0965678);
    } else if (pc.lights == 4u) {
        first = vec3(-0.9334392, -0.26269472, -0.24430016);
        second = vec3(-0.10357137, -0.9766068, 0.18844642);
    } else if (pc.lights == 5u) {
        // `Lighting.Entry.ENTITY_IN_UI` (`INVENTORY_DIFFUSE_LIGHT_0` and `_1`), y down.
        first = ENTITY_UI_0;
        second = ENTITY_UI_1;
    }
    vec2 facing = vec2(dot(first, n), dot(second, n));

    // Low 24 bits hold the CPU-prefetched 16x16 lightmap RGB8 texel for this part's
    // (block_light, sky_light); high 8 bits hold LIGHT_* flags.
    vec4 lit = vec4(unpackUnorm4x8(packed_light).rgb, 1.0);
    vec4 color = unpackUnorm4x8(model_part_colour(part)) * lit;
    uint effects = model_part_overlay(part);
    bool hurt = (effects & 1u) != 0u;
    bool uv_scroll = (packed_light & LIGHT_UV_SCROLL) != 0u;
    uint glint = uv_scroll ? 0u : (effects >> 8u);
    vec2 uv_offset = uv_scroll
        ? vec2(float((effects >> 8u) & 0xFFFu), float((effects >> 20u) & 0xFFFu)) / 4096.0
        : vec2(0.0);
    uint glint_picture = 0u;
    float strength = 0.0;
    if (glint != 0u) {
        float decal = glint_decal(glint);
        vec3 uv = vec3(decal == 0.0 ? a_uv : decal_uv(a_position, a_normal.xyz) * decal, 1.0);
        v_glint_uv = vec2(dot(glint_row_u(glint), uv), dot(glint_row_v(glint), uv));
        glint_picture = glint_texture(glint);
        strength = glint_strength(glint);
    } else {
        v_glint_uv = vec2(0.0);
    }
    bool flash = (packed_light & LIGHT_FLASH) != 0u;
    vec4 hurt_tint = unpackUnorm4x8(world_hurt_colour(pc.world));
    float hurt_keeps = 1.0 - hurt_tint.a;
    color.rgb *= hurt ? hurt_keeps : flash ? FLASH_KEEPS : 1.0;
    vec3 added = hurt ? hurt_tint.rgb * hurt_tint.a * lit.rgb
        : flash ? vec3(1.0 - FLASH_KEEPS) * lit.rgb : vec3(0.0);
    v_added_glint = vec4(added, strength);
    bool as_block = (packed_light & LIGHT_AS_BLOCK) != 0u;
    bool unshaded = (packed_light & LIGHT_UNSHADED) != 0u;
    bool nether = pc.lights == 2u;
    float front_shade = unshaded ? 1.0 : (as_block ? block_shade(n, nether) : shade(facing));
    float back_shade = unshaded ? 1.0 : (as_block ? block_shade(-n, nether) : shade(-facing));
    // A part has one colour and a face one shade: the fragment stage multiplies them.
    v_color = color;
    uint picture = model_part_texture(part);
    v_shades_pictures = vec4(
        front_shade,
        back_shade,
        uintBitsToFloat(picture_slot(picture)),
        uintBitsToFloat(glint_picture));
    float xz2 = dot(position.xz, position.xz);
    v_uv_fog = vec4(picture_uv(picture, a_uv) + uv_offset, sqrt(xz2 + position.y * position.y), max(sqrt(xz2), abs(position.y)));
}
