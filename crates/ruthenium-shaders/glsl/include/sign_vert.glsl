// Ruthenium: the vertex stage of the text on signs and over heads. A glyph is one instance of six
// vertices; its box, colour and place in a glyph picture come from its record in the
// frame's data, and where the sign is, its light and its outline's colour from the sign's.
// Before including it a shader defines OUTLINE to draw what surrounds glowing text.
//
// As vanilla's text shader: the light map is sampled here, per vertex, and nothing is
// shaded by which way it faces.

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

layout(location = 0) out vec4 v_color;
layout(location = 1) out vec4 v_uv_fog;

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
        v_uv_fog = vec4(0.0);
        return;
    }
#ifdef OUTLINE
    // Each glyph eight times, around itself.
    const ivec2 around[8] = ivec2[](
        ivec2(-1, -1), ivec2(-1, 0), ivec2(-1, 1), ivec2(0, -1),
        ivec2(0, 1), ivec2(1, -1), ivec2(1, 0), ivec2(1, 1));
    uint number = uint(gl_InstanceIndex) / 8u;
#else
    uint number = uint(gl_InstanceIndex);
#endif
    uint glyph = pc.glyphs + number * GLYPH_WORDS;
    uint sign = pc.signs + glyph_sign(glyph) * SIGN_WORDS;
    // Down the left side, along the bottom, up the right: y runs down the sign.
    // Indexed draw using the shared quad index buffer (0, 1, 2, 2, 3, 0): 4 vertices/glyph.
    uint corner = uint(gl_VertexIndex);
    bool right = corner >= 2u;
    bool bottom = corner == 1u || corner == 2u;

    vec4 box = glyph_box(glyph);
    vec2 slant = glyph_slant(glyph);
    vec4 place = vec4(
        (right ? box.z : box.x) + (bottom ? slant.y : slant.x),
        bottom ? box.w : box.y,
        glyph_nearer(glyph),
        1.0);
    uint colour = glyph_colour(glyph);
#ifdef OUTLINE
    // Bars have none: nothing is left of them.
    float distance = glyph_around(glyph);
    place.xy = distance == 0.0 ? vec2(0.0) : place.xy + vec2(around[gl_InstanceIndex % 8]) * distance;
    colour = sign_outline(sign);
#endif
    vec3 position = vec3(
        dot(sign_row_x(sign), place), dot(sign_row_y(sign), place), dot(sign_row_z(sign), place));
    gl_Position = pc.view_projection * vec4(position, 1.0);

    uint texels = glyph_texels(glyph);
    uint size = glyph_size(glyph);
    vec2 from = vec2(texels & 0xFFFFu, texels >> 16u);
    vec2 to = from + vec2(size & 0xFFFFu, size >> 16u);
    vec2 uv = vec2(right ? to.x - INSIDE : from.x + INSIDE, bottom ? to.y - INSIDE : from.y + INSIDE) * INV_PAGE;

    uint packed_light = sign_light(sign);
    // Low 24 bits hold the CPU-prefetched lightmap RGB8 texel; UNLIT marks seen-through text.
    vec4 lit = (packed_light & UNLIT) != 0u
        ? vec4(1.0)
        : vec4(unpackUnorm4x8(packed_light).rgb, 1.0);
    v_color = unpackUnorm4x8(colour) * lit;
    vec2 fog_d = pc.fog_color.a > 0.0
        ? vec2(length(position), max(length(position.xz), abs(position.y)))
        : vec2(0.0);
    v_uv_fog = vec4(uv, fog_d);
}
