#version 460
// Ruthenium: banner pattern mixed-texture plain no-fog fragment stage (discard alpha == 0, no fog).
#define MIXED_TEX
#define DISCARD_ZERO
#define MODEL_NOFOG
#include "model_fast_frag.glsl"
