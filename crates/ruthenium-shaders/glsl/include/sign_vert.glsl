// Ruthenium: the vertex stage of the text on signs and over heads. A glyph is one instance of six
// vertices; its box, colour and place in a glyph picture come from its record in the
// frame's data, and where the sign is, its light and its outline's colour from the sign's.
// Before including it a shader defines OUTLINE to draw what surrounds glowing text.
//
// As vanilla's text shader: the light map is sampled here, per vertex, and nothing is
// shaded by which way it faces.
//
// With fog, this stage passes on the two distances fog is measured by and the fragment
// stage works out how much there is, as model.vert and model_frag.glsl do. Worked out
// here, per vertex, it came out as all of it on an HD 4000 (Mesa 26.3.2): text in the
// fog's colour, whatever the distance.

#include "push.glsl"
#include "textures.glsl"
#include "world.glsl"

layout(push_constant) uniform Push {
    uint lightmap; // lightmap TextureId (avoids WORLD SSBO reads)
    uint texture;  // uniform font page TextureId for this glyph run
    uint glyphs;   // of the first GLYPH record
    uint signs;    // of the first SIGN record; 0: draw nothing (the start-up warm-up)
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
    mat4 view_projection;
} pc;

layout(location = 0) in vec4 in_box;
layout(location = 1) in vec4 in_slant_near_around;
layout(location = 2) in uvec4 in_tex_size_col_sign;

layout(location = 0) flat out vec4 v_color;
#ifdef SIGN_NOFOG
layout(location = 1) out vec2 v_uv;
#elif !defined(SIGN_BG_NOFOG)
// The place in the glyph's picture, then the distances the environment's fog and the
// render distance's are measured by.
layout(location = 1) out vec4 v_uv_fog;
#endif

// How far inside the edge of its texels a glyph's picture is sampled, in texels.
const float INSIDE = 0.01;
// Inverse of GlyphPages::PAGE (always 512x512).
const float INV_PAGE = 1.0 / 512.0;
// The bit of a sign's light that says it is drawn in none.
const uint UNLIT = 0x80000000u;

void main() {
    if (pc.signs == 0u) {
        gl_Position = vec4(2.0, 2.0, 0.0, 1.0);
        v_color = vec4(0.0);
#ifdef SIGN_NOFOG
        v_uv = vec2(0.0);
#elif !defined(SIGN_BG_NOFOG)
        v_uv_fog = vec4(0.0);
#endif
        return;
    }
    uint sign = pc.signs + in_tex_size_col_sign.w * SIGN_WORDS;
#ifdef OUTLINE
    // Each glyph eight times around itself, emitted as 8 indexed quads (48 indices,
    // vertices 0..32) per instance so the per-instance glyph buffer stays divisor-1.
    const ivec2 around[8] = ivec2[](
        ivec2(-1, -1), ivec2(-1, 0), ivec2(-1, 1), ivec2(0, -1),
        ivec2(0, 1), ivec2(1, -1), ivec2(1, 0), ivec2(1, 1));
    uint dir = uint(gl_VertexIndex) >> 2u;
    uint corner = uint(gl_VertexIndex) & 3u;
#else
    // Down the left side, along the bottom, up the right: y runs down the sign.
    // Indexed draw using the shared quad index buffer (0, 1, 2, 2, 3, 0): 4 vertices/glyph.
    uint corner = uint(gl_VertexIndex);
#endif
    bool right = corner >= 2u;
    bool bottom = corner == 1u || corner == 2u;

    vec4 box = in_box;
    vec2 slant = in_slant_near_around.xy;
    vec4 place = vec4(
        (right ? box.z : box.x) + (bottom ? slant.y : slant.x),
        bottom ? box.w : box.y,
        in_slant_near_around.z,
        1.0);
    uint colour = in_tex_size_col_sign.z;
#ifdef OUTLINE
    // Bars have none: nothing is left of them.
    float distance = in_slant_near_around.w;
    place.xy = distance == 0.0 ? vec2(0.0) : place.xy + vec2(around[dir]) * distance;
    colour = sign_outline(sign);
#endif
    vec3 position = vec3(
        dot(sign_row_x(sign), place), dot(sign_row_y(sign), place), dot(sign_row_z(sign), place));
    gl_Position = pc.view_projection * vec4(position, 1.0);

#ifndef SIGN_BG_NOFOG
    uint texels = in_tex_size_col_sign.x;
    uint size = in_tex_size_col_sign.y;
    vec2 from = vec2(texels & 0xFFFFu, texels >> 16u);
    vec2 to = from + vec2(size & 0xFFFFu, size >> 16u);
    vec2 uv = vec2(right ? to.x - INSIDE : from.x + INSIDE, bottom ? to.y - INSIDE : from.y + INSIDE) * INV_PAGE;
#endif

    uint packed_light = sign_light(sign);
    // Low 24 bits hold the CPU-prefetched lightmap RGB8 texel; UNLIT marks seen-through text.
    vec4 lit = (packed_light & UNLIT) != 0u
        ? vec4(1.0)
        : vec4(unpackUnorm4x8(packed_light).rgb, 1.0);
    v_color = unpackUnorm4x8(colour) * lit;
#ifdef SIGN_NOFOG
    v_uv = uv;
#elif !defined(SIGN_BG_NOFOG)
    float xz2 = dot(position.xz, position.xz);
    v_uv_fog = vec4(uv, sqrt(xz2 + position.y * position.y), max(sqrt(xz2), abs(position.y)));
#endif
}
