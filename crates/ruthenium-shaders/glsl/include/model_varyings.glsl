// Ruthenium: what a vertex stage passes on to model_frag.glsl. Five vectors, where there
// were ten: an integrated GPU pays for a draw by how many its vertices pass on, whatever
// the shaders do with them. A vertex stage defines MODEL_VERTEX_STAGE before including
// this; the fragment stage includes it as it is.

#ifdef MODEL_VERTEX_STAGE
#define MODEL_VARYING out
#else
#define MODEL_VARYING in
#endif

// The lit colour, before the shade of the way its face looks.
layout(location = 0) MODEL_VARYING vec4 v_color;
// xy: where the picture is read. z and w: how far from the camera in a straight line,
// and sideways or in height, whichever is more.
layout(location = 1) MODEL_VARYING vec4 v_uv_fog;
// Where the glint's picture is read.
layout(location = 2) MODEL_VARYING vec2 v_glint_uv;
// rgb: what is added to the colour (the white of a flash, the tint of a hurt). a: how
// strong the glint is; 0: there is none.
layout(location = 3) flat MODEL_VARYING vec4 v_added_glint;
// x and y: the shade of the face's front and of its back. z and w: the picture and the
// glint's picture in the texture table, whole numbers (a vector has one type, and the
// table has far fewer textures than a float counts exactly).
layout(location = 4) flat MODEL_VARYING vec4 v_shades_pictures;

#ifdef MODEL_VERTEX_STAGE
// A vertex of a face that looks the same from both sides, with nothing added and no
// glint: its lit colour, where its picture is read, where it is from the camera and the
// picture.
void model_plain(vec4 color, vec2 uv, vec3 position, uint picture) {
    v_color = color;
    float xz2 = dot(position.xz, position.xz);
    v_uv_fog = vec4(uv, sqrt(xz2 + position.y * position.y), max(sqrt(xz2), abs(position.y)));
    v_glint_uv = vec2(0.0);
    v_added_glint = vec4(0.0);
    v_shades_pictures = vec4(1.0, 1.0, uintBitsToFloat(picture), uintBitsToFloat(0u));
}
#endif
