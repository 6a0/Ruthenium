#version 460
// Ruthenium: double-sided model mixed-texture no-fog fragment stage (vec2 v_uv, no fog).
#define PER_FACE
#define MIXED_TEX
#define ALPHA_CUTOUT 0.1
#define MODEL_NOFOG
#include "model_fast_frag.glsl"
