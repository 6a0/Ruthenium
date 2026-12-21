// Ruthenium: a sign's light as the fragment stages of its text read it.
//
// The vertex stage passes the sign's light word on as it is, and the colour is multiplied
// by it here, per fragment. Unpacked and multiplied in the vertex stage, the colours of
// text displays came out wrong on an HD 4000 (Mesa 26.3.2), whose driver compiles vertex
// stages another way than fragment stages.

// The bit of a sign's light that says it is drawn in none.
const uint SIGN_UNLIT = 0x80000000u;

// What the light multiplies a colour by. Its low 24 bits hold the light map's texel for
// the sign's light, read on the CPU.
vec3 sign_lit(uint light) {
    return (light & SIGN_UNLIT) != 0u ? vec3(1.0) : unpackUnorm4x8(light).rgb;
}
