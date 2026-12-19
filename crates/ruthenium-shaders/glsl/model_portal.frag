#version 460
// Ruthenium: the faces of an end portal and an end gateway (`rendertype_end_portal.fsh`):
// the End's sky, with 15 layers of stars over it (a gateway's 16), each turned, scaled and
// moved on its own. They are read by where they are on the screen, not on the face.

#include "push.glsl"
#include "textures.glsl"
#include "fog.glsl"

layout(push_constant) uniform Push {
    uint world;
    uint matrix;
    uint parts;
    uint lights;
    vec4 fog_color;
    vec2 fog_environmental;
    vec2 fog_render_distance;
} pc;

layout(location = 0) in vec3 v_screen;
layout(location = 1) in vec2 v_distance;
layout(location = 2) flat in uvec3 v_pictures;
layout(location = 0) out vec4 o_color;

const uint GATEWAY = 0x80000000u;

const vec3 COLORS[16] = vec3[](
    vec3(0.022087, 0.098399, 0.110818),
    vec3(0.011892, 0.095924, 0.089485),
    vec3(0.027636, 0.101689, 0.100326),
    vec3(0.046564, 0.109883, 0.114838),
    vec3(0.064901, 0.117696, 0.097189),
    vec3(0.063761, 0.086895, 0.123646),
    vec3(0.084817, 0.111994, 0.166380),
    vec3(0.097489, 0.154120, 0.091064),
    vec3(0.106152, 0.131144, 0.195191),
    vec3(0.097721, 0.110188, 0.187229),
    vec3(0.133516, 0.138278, 0.148582),
    vec3(0.070006, 0.243332, 0.235792),
    vec3(0.196766, 0.142899, 0.214696),
    vec3(0.047281, 0.315338, 0.321970),
    vec3(0.204675, 0.390010, 0.302066),
    vec3(0.080955, 0.314821, 0.661491)
);

// How a layer is turned and scaled, worked out when this is compiled.
#define TURN(layer) ((4.5 - (layer) / 4.0) * 2.0 * vec2( \
    cos(radians(((layer) * (layer) * 4321.0 + (layer) * 9.0) * 2.0)), \
    sin(radians(((layer) * (layer) * 4321.0 + (layer) * 9.0) * 2.0))))
const vec2 TURNS[16] = vec2[](
    TURN(1.0), TURN(2.0), TURN(3.0), TURN(4.0),
    TURN(5.0), TURN(6.0), TURN(7.0), TURN(8.0),
    TURN(9.0), TURN(10.0), TURN(11.0), TURN(12.0),
    TURN(13.0), TURN(14.0), TURN(15.0), TURN(16.0)
);

vec3 read(uint picture, vec2 at) {
    return textureLod(
        sampler2D(u_textures[nonuniformEXT(picture)], u_samplers[SAMPLER_NEAREST_REPEAT]), at, 0.0).rgb;
}

// Where a layer is read (`end_portal_layer`, whose matrices stand to the right).
vec2 layer_at(vec2 at, int i, float time) {
    float layer = float(i + 1);
    vec2 turn = TURNS[i];
    vec2 turned = vec2(at.x * turn.x - at.y * turn.y, at.x * turn.y + at.y * turn.x);
    vec2 moved = turned + vec2(17.0 / layer, (2.0 + layer / 1.5) * (time * 1.5));
    return moved * 0.5 + 0.25;
}

void main() {
    vec2 at = v_screen.xy / v_screen.z;
    uint sky = v_pictures.y & ~GATEWAY;
    int layers = (v_pictures.y & GATEWAY) != 0u ? 16 : 15;
    // The share of a day that has passed.
    float time = float(v_pictures.z) / 16777216.0;
    vec3 color = read(sky, at) * COLORS[0];
    for (int i = 0; i < layers; i++) {
        color += read(v_pictures.x, layer_at(at, i, time)) * COLORS[i];
    }
    float amount = max(
        fog_amount(v_distance.x, pc.fog_environmental),
        fog_amount(v_distance.y, pc.fog_render_distance));
    o_color = vec4(mix(color, pc.fog_color.rgb, amount * pc.fog_color.a), 1.0);
}
