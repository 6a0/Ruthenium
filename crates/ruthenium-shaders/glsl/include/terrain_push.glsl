// Ruthenium: push constants shared by every terrain vertex and fragment stage (128 bytes).
// Putting view_projection and camera_offset directly in push constants eliminates all
// WORLD and WORLD_MATRIX SSBO reads from terrain_vert, while unpacked atlas and power-of-2
// atlas dimensions keep terrain_frag free of bitmasking on the texture index and free of
// per-pixel log2(scale).
layout(push_constant) uniform Push {
    // Camera view-projection matrix (vertex stage).
    mat4 view_projection;
    // The fog's colour; its alpha scales how much of it there is.
    vec4 fog_color;
    // Minus the camera's place inside its block (vertex stage).
    vec3 camera_offset;
    // Word offset of the first SECTION record in FrameWords (vertex stage).
    uint sections;
    // Environmental fog (spherical) and render-distance fog (cylindrical) as (scale, bias).
    vec2 fog_environmental;
    vec2 fog_render_distance;
    // One texel of the block atlas in UV coordinates (0.0 during start-up warm-up).
    vec2 atlas_texel;
    // Block atlas TextureId (fragment stage, unpacked for direct uniform indexing).
    uint atlas;
    // Low 16 bits: lightmap TextureId (vertex stage).
    // Bits 16..23: log2(atlas_width), bits 24..31: log2(atlas_height).
    uint lightmap_atlas_log2;
} pc;
