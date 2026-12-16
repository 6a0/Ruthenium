#version 460
// Ruthenium: cutout terrain with RGSS, without fog or fade (for settled unfogged bands).

#define TERRAIN_PLAIN
#define TERRAIN_RGSS
#define ALPHA_CUTOUT 0.5
#include "terrain_frag.glsl"
