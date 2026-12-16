#version 460
// Ruthenium: cutout model plain no-fog fragment stage (uniform texture, vec2 v_uv, no fog).
#define ALPHA_CUTOUT 0.1
#define MODEL_NOFOG
#include "model_fast_frag.glsl"
