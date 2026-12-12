#version 460
// Ruthenium: opaque single-sided plain model fragment stage for mixed-texture batches
// (opaque player skin inner limbs, backface-culled with Early-Z and no discard).

#define MIXED_TEX
#include "model_fast_frag.glsl"
