// Ruthenium: lean vertex stage for common model batches without hurt/flash overlays or
// UV scrolling. Reads no WORLD SSBO (lightmap rides in the high 16 bits of pc.lights_lm),
// folds directional shade into v_color for single-sided pipelines, and emits 2 or 3
// varying vectors instead of 5.
//
// Defines selected by wrapper shaders:
//   BACK_FACE  - fold back-face shade into v_color (for ModelCutoutBacks*)
//   PER_FACE   - emit front and back shades separately (for double-sided pipelines)
//   MIXED_TEX  - emit per-instance texture index instead of using uniform pc.texture
//   HAS_GLINT  - compute and emit glint UV + strength (with uniform pc.glint_texture)

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint glint_texture; // uniform glint TextureId (HAS_GLINT)
    uint texture;       // uniform base TextureId (non-MIXED_TEX)
    uint parts;         // word offset of the first MODEL_PART record
    uint lights_lm;     // low 16: lights mode (0 = warm-up, 1..5); high 16: lightmap TextureId
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_normal;
// Per-instance 64-byte MODEL_PART attributes fetched once per instance via binding 1
// (replaces 15 scalar SSBO loads per vertex).
layout(location = 3) in vec4 a_row0;
layout(location = 4) in vec4 a_row1;
layout(location = 5) in vec4 a_row2;
layout(location = 6) in uvec4 a_meta; // x: packed_light, y: colour, z: texture, w: overlay

layout(location = 0) flat out vec4 v_color;
layout(location = 1) out vec3 v_uv_fog;
#if defined(HAS_GLINT) && defined(MIXED_TEX)
layout(location = 2) out vec3 v_glint;
layout(location = 3) flat out uint v_picture;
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
        v_uv_fog = vec3(0.0);
#if defined(HAS_GLINT) && defined(MIXED_TEX)
        v_glint = vec3(0.0);
        v_picture = 0u;
#elif defined(HAS_GLINT)
        v_glint = vec3(0.0);
#elif defined(PER_FACE) && defined(MIXED_TEX)
        v_shades_picture = vec3(1.0, 1.0, 0.0);
#elif defined(PER_FACE)
        v_shades = vec2(1.0);
#elif defined(MIXED_TEX)
        v_picture = 0u;
#endif
        return;
    }
    vec4 place = vec4(a_position, 1.0);
    vec3 position = vec3(dot(a_row0, place), dot(a_row1, place), dot(a_row2, place));
    gl_Position = pc.view_projection * vec4(position, 1.0);

    vec3 n = normalize(vec3(
        dot(a_row0.xyz, a_normal.xyz), dot(a_row1.xyz, a_normal.xyz), dot(a_row2.xyz, a_normal.xyz)));
    vec2 facing;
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

    uint packed_light = a_meta.x;
    // Low 24 bits hold the CPU-prefetched 16x16 lightmap RGB8 texel; high 8 bits hold flags.
    vec4 lit = vec4(unpackUnorm4x8(packed_light).rgb, 1.0);
    vec4 color = unpackUnorm4x8(a_meta.y) * lit;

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
    v_shades_picture = vec3(front_shade, back_shade, float(a_meta.z));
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
#ifdef MIXED_TEX
    v_picture = a_meta.z;
#endif
#endif

#ifdef HAS_GLINT
    uint glint = a_meta.w >> 8u;
    if (glint != 0u) {
        float decal = glint_decal(glint);
        vec3 uv = vec3(decal == 0.0 ? a_uv : decal_uv(a_position, a_normal.xyz) * decal, 1.0);
        v_glint = vec3(
            dot(glint_row_u(glint), uv),
            dot(glint_row_v(glint), uv),
            glint_strength(glint));
    } else {
        v_glint = vec3(0.0);
    }
#endif

    float fog = 0.0;
    if (pc.fog_color.a > 0.0) {
        float d_env = length(position);
        float d_rd = max(length(position.xz), abs(position.y));
        fog = max(
            fog_amount(d_env, pc.fog_environmental),
            fog_amount(d_rd, pc.fog_render_distance)) * pc.fog_color.a;
    }
    v_uv_fog = vec3(a_uv, fog);
}
