// Ruthenium: a model's picture, by its word (ruthenium_gpu::TextureId).
//
// The word is a slot of the texture table. With PICTURE_CELL set the picture is not the
// slot's whole texture but one cell of it: the texture is a page of 8 by 8 cells (a
// player's skin, or a cape in a cell's upper half), numbered along its rows. So many
// pictures share one slot, on a table that has few.
//
// The vertex stage reads the word: it moves the model's texture coordinates into the
// cell and passes the slot on, so the fragment stage samples as it does any texture.
// (Not for pictures that repeat: a cell has neighbours.)

const uint PICTURE_SLOT = 0x003FFFFFu;
const uint PICTURE_HALF = 0x00400000u;
const uint PICTURE_CELL = 0x80000000u;

uint picture_slot(uint picture) {
    return picture & PICTURE_SLOT;
}

vec2 picture_uv(uint picture, vec2 uv) {
    if ((picture & PICTURE_CELL) == 0u) {
        return uv;
    }
    uint cell = (picture >> 23u) & 0xFFu;
    float tall = (picture & PICTURE_HALF) != 0u ? 0.5 : 1.0;
    return (vec2(float(cell & 7u), float(cell >> 3u)) + vec2(uv.x, uv.y * tall)) * 0.125;
}
