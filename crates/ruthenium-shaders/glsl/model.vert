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

layout(push_constant) uniform Push {
    uint world;  // word offset of the frame's WORLD record
    uint matrix; // of its WORLD_MATRIX record
    uint parts;  // of the first MODEL_PART record
    uint lights; // 0: draw nothing (the start-up warm-up); 1: the usual lights; 2: the Nether's;
                 // 3, 4: those of an item in a GUI, a flat one's and a block's;
                 // 5: an entity in a GUI (`Lighting.Entry.ENTITY_IN_UI`)
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_normal;

layout(location = 0) out vec4 v_front;
layout(location = 1) out vec4 v_back;
layout(location = 2) out vec2 v_uv;
layout(location = 3) out float v_spherical;
layout(location = 4) out float v_cylindrical;
layout(location = 5) flat out uint v_texture;
layout(location = 6) flat out vec3 v_added;
layout(location = 7) out vec2 v_glint_uv;
layout(location = 8) flat out uint v_glint_texture;
layout(location = 9) flat out float v_glint_strength;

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
const uint LIGHT_FLASH = 0x10000u;
const uint LIGHT_AS_BLOCK = 0x20000u;
const uint LIGHT_UNSHADED = 0x40000u;
const uint LIGHT_UV_SCROLL = 0x80000u;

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
        v_front = vec4(0.0);
        v_back = vec4(0.0);
        v_uv = vec2(0.0);
        v_spherical = 0.0;
        v_cylindrical = 0.0;
        v_texture = 0u;
        v_added = vec3(0.0);
        v_glint_uv = vec2(0.0);
        v_glint_texture = 0u;
        v_glint_strength = 0.0;
        return;
    }
    uint part = pc.parts + uint(gl_InstanceIndex) * MODEL_PART_WORDS;
    vec4 rows[3] = vec4[](model_part_row_x(part), model_part_row_y(part), model_part_row_z(part));
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(rows[0], place), dot(rows[1], place), dot(rows[2], place));
    gl_Position = world_matrix_view_projection(pc.matrix) * vec4(position, 1.0);

    // Parts are scaled alike along every axis, so a normal turns as a direction does.
    vec3 n = normalize(vec3(
        dot(rows[0].xyz, a_normal.xyz), dot(rows[1].xyz, a_normal.xyz), dot(rows[2].xyz, a_normal.xyz)));
    vec3 first = normalize(vec3(0.2, 1.0, -0.7));
    vec3 second = normalize(vec3(-0.2, pc.lights == 2u ? -1.0 : 1.0, 0.7));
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
        first = normalize(vec3(0.2, -1.0, 1.0));
        second = normalize(vec3(-0.2, -1.0, 0.0));
    }
    vec2 facing = vec2(dot(first, n), dot(second, n));

    uint packed_light = model_part_light(part);
    vec2 light = vec2(packed_light & 0xFFu, packed_light >> 8u & 0xFFu);
    vec2 light_uv = clamp(light / 256.0 + 0.5 / 16.0, vec2(0.5 / 16.0), vec2(15.5 / 16.0));
    vec4 lit = textureLod(
        sampler2D(u_textures[nonuniformEXT(world_lightmap(pc.world))], u_samplers[SAMPLER_LINEAR_CLAMP]),
        light_uv, 0.0);
    vec4 color = unpackUnorm4x8(model_part_colour(part)) * lit;
    uint effects = model_part_overlay(part);
    bool hurt = (effects & 1u) != 0u;
    bool uv_scroll = (packed_light & LIGHT_UV_SCROLL) != 0u;
    uint glint = uv_scroll ? 0u : (effects >> 8u);
    vec2 uv_offset = uv_scroll
        ? vec2(float((effects >> 8u) & 0xFFFu), float((effects >> 20u) & 0xFFFu)) / 4096.0
        : vec2(0.0);
    if (glint != 0u) {
        float decal = glint_decal(glint);
        vec3 uv = vec3(decal == 0.0 ? a_uv : decal_uv(a_position, a_normal.xyz) * decal, 1.0);
        v_glint_uv = vec2(dot(glint_row_u(glint), uv), dot(glint_row_v(glint), uv));
        v_glint_texture = glint_texture(glint);
        v_glint_strength = glint_strength(glint);
    } else {
        v_glint_uv = vec2(0.0);
        v_glint_texture = 0u;
        v_glint_strength = 0.0;
    }
    bool flash = (packed_light & LIGHT_FLASH) != 0u;
    vec4 hurt_tint = unpackUnorm4x8(world_hurt_colour(pc.world));
    float hurt_keeps = 1.0 - hurt_tint.a;
    color.rgb *= hurt ? hurt_keeps : flash ? FLASH_KEEPS : 1.0;
    v_added = hurt ? hurt_tint.rgb * hurt_tint.a * lit.rgb
        : flash ? vec3(1.0 - FLASH_KEEPS) * lit.rgb : vec3(0.0);
    bool as_block = (packed_light & LIGHT_AS_BLOCK) != 0u;
    bool unshaded = (packed_light & LIGHT_UNSHADED) != 0u;
    bool nether = pc.lights == 2u;
    float front_shade = unshaded ? 1.0 : (as_block ? block_shade(n, nether) : shade(facing));
    float back_shade = unshaded ? 1.0 : (as_block ? block_shade(-n, nether) : shade(-facing));
    v_front = vec4(color.rgb * front_shade, color.a);
    v_back = vec4(color.rgb * back_shade, color.a);
    v_uv = a_uv + uv_offset;
    v_spherical = length(position);
    v_cylindrical = max(length(position.xz), abs(position.y));
    v_texture = model_part_texture(part);
}
