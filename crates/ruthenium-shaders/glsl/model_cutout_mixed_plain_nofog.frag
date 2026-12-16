#version 460
// Ruthenium: cutout model mixed-texture plain no-fog fragment stage (vec2 v_uv, no fog).
#define MIXED_TEX
#define ALPHA_CUTOUT 0.1
#define MODEL_NOFOG
#include "model_fast_frag.glsl"
