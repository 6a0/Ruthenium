#version 460
// Ruthenium: cutout double-sided plain model fragment stage with per-instance texture (3 varyings).
#define ALPHA_CUTOUT 0.1
#define PER_FACE
#define MIXED_TEX
#include "model_fast_frag.glsl"
