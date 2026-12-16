#version 460
// Ruthenium: banner pattern mixed-texture plain fragment stage (discards exact alpha == 0.0).
#define DISCARD_ZERO
#define MIXED_TEX
#include "model_fast_frag.glsl"
