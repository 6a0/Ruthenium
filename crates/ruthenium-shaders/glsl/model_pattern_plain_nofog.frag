#version 460
// Ruthenium: banner pattern plain no-fog fragment stage (uniform texture, discard alpha == 0, no fog).
#define DISCARD_ZERO
#define MODEL_NOFOG
#include "model_fast_frag.glsl"
