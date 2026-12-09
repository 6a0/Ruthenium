//! `LightningBoltRenderer` (LightningBoltRenderer.java): a bolt's jagged trunk and two
//! branches, four layers of widening boxes, drawn from the seed the bolt last drew in a
//! pale blue that adds light to what is behind it (`RenderTypes.lightning`:
//! `BlendFunction.LIGHTNING`), faded out by the fog rather than into it. Not culled by
//! the view (`affectedByCulling` is false); drawn within 64 blocks times the Entity
//! Distance (`shouldRenderAtSqrDistance`).

use ruthenium_javamath::random::JavaRandom;

/// The colour of every corner (LightningBoltRenderer.java:14-16, 0.3 alpha).
pub const BOLT_COLOUR: [f32; 4] = [0.45, 0.45, 0.5, 0.3];

/// How far a bolt is drawn from, times the view scale.
pub const BOLT_REACH: f64 = 64.0;

/// Packs an RGBA float colour into `u32` (little-endian RGBA for `unpackUnorm4x8`),
/// rounding each channel's 255ths down as `ARGB.colorFromFloat` does.
pub fn pack_bolt_colour(colour: [f32; 4]) -> u32 {
    let [r, g, b, a] = colour.map(|c| (c * 255.0).floor() as u32);
    r | (g << 8) | (b << 16) | (a << 24)
}

/// Whether a bolt at `bolt` is within draw reach of `camera`
/// (`LightningBolt.shouldRenderAtSqrDistance`, LightningBolt.java:240-243):
/// strictly less than `(64.0 * view_scale)^2` in squared 3D distance.
pub fn bolt_in_reach(bolt: [f64; 3], camera: [f64; 3], view_scale: f64) -> bool {
    let reach = BOLT_REACH * view_scale;
    let away: f64 = (0..3)
        .map(|i| {
            let d = bolt[i] - camera[i];
            d * d
        })
        .sum();
    !away.is_nan() && away < reach * reach
}

/// The quads of a bolt drawn by `seed`, from its feet, as `submit` gives them (each its
/// four corners in order), into `out`.
pub fn bolt_quads(seed: i64, out: &mut Vec<[[f32; 3]; 4]>) {
    let mut x_offsets = [0.0f32; 8];
    let mut z_offsets = [0.0f32; 8];
    let (mut x_offset, mut z_offset) = (0.0f32, 0.0f32);
    // `RandomSource.createThreadLocalInstance(seed)`: the legacy generator.
    let mut random = JavaRandom::new(seed);
    for segment in (0..8).rev() {
        x_offsets[segment] = x_offset;
        z_offsets[segment] = z_offset;
        x_offset += (random.next_int(11) - 5) as f32;
        z_offset += (random.next_int(11) - 5) as f32;
    }
    for layer in 0..4 {
        let mut random = JavaRandom::new(seed);
        for branch in 0..3usize {
            let trunk = branch == 0;
            let start = 7 - branch;
            let end = if trunk { 0 } else { start - 3 + 1 };
            let mut start_x = x_offsets[start] - x_offset;
            let mut start_z = z_offsets[start] - z_offset;
            for segment in (end..=start).rev() {
                let (end_x, end_z) = (start_x, start_z);
                if trunk {
                    start_x += (random.next_int(11) - 5) as f32;
                    start_z += (random.next_int(11) - 5) as f32;
                } else {
                    start_x += (random.next_int(31) - 15) as f32;
                    start_z += (random.next_int(31) - 15) as f32;
                }
                let mut top = 0.1 + layer as f32 * 0.2;
                let mut bottom = top;
                if trunk {
                    top *= segment as f32 * 0.1 + 1.0;
                    bottom *= (segment as f32 - 1.0) * 0.1 + 1.0;
                }
                for sides in [
                    [false, false, true, false],
                    [true, false, true, true],
                    [true, true, false, true],
                    [false, true, false, false],
                ] {
                    out.push(quad(
                        [start_x, start_z],
                        [end_x, end_z],
                        segment as i32,
                        [top, bottom],
                        sides,
                    ));
                }
            }
        }
    }
}

/// `LightningBoltRenderer.quad`: one side of a segment's box, from its start below to
/// its end above, each corner pushed out by the radius on the sides given (right x, right
/// z, left x, left z: positive or not).
fn quad(
    [start_x, start_z]: [f32; 2],
    [end_x, end_z]: [f32; 2],
    segment: i32,
    [top, bottom]: [f32; 2],
    [right_x, right_z, left_x, left_z]: [bool; 4],
) -> [[f32; 3]; 4] {
    let side = |positive: bool, radius: f32| if positive { radius } else { -radius };
    let (low, high) = ((segment * 16) as f32, ((segment + 1) * 16) as f32);
    [
        [
            start_x + side(right_x, bottom),
            low,
            start_z + side(right_z, bottom),
        ],
        [end_x + side(right_x, top), high, end_z + side(right_z, top)],
        [end_x + side(left_x, top), high, end_z + side(left_z, top)],
        [
            start_x + side(left_x, bottom),
            low,
            start_z + side(left_z, bottom),
        ],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("lightning_golden.rs");

    fn fnv(quads: &[[[f32; 3]; 4]]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for corner in quads.iter().flatten() {
            for v in corner {
                for byte in v.to_bits().to_le_bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        hash
    }

    #[test]
    fn bolts_have_the_shapes_vanilla_draws_from_their_seeds() {
        let mut quads = Vec::new();
        bolt_quads(77, &mut quads);
        let corners: Vec<[f32; 3]> = quads.iter().flatten().copied().collect();
        assert_eq!(corners, BOLT_FIRST);
        for (case, &(count, hash)) in BOLT_SHAPES.iter().enumerate() {
            let seed = (case as i64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64)
                .wrapping_add(77);
            quads.clear();
            bolt_quads(seed, &mut quads);
            assert_eq!((quads.len() * 4, fnv(&quads)), (count, hash), "case {case}");
        }
    }

    #[test]
    fn bolt_colour_packs_with_floor_per_channel() {
        // `(0.45, 0.45, 0.5, 0.3)` * 255 = (114.75, 114.75, 127.5, 76.5) -> floor = (114, 114, 127, 76).
        let packed = pack_bolt_colour(BOLT_COLOUR);
        let [r, g, b, a] = packed.to_le_bytes();
        assert_eq!([r, g, b, a], [114, 114, 127, 76]);
        assert_eq!(packed, 0x4c7f_7272);
        assert_eq!(pack_bolt_colour([0.0, 0.0, 0.0, 0.0]), 0);
        assert_eq!(pack_bolt_colour([1.0, 1.0, 1.0, 1.0]), 0xffff_ffff);
    }

    #[test]
    fn bolt_draw_reach_scales_with_entity_view_scale() {
        let cam = [10.0, 64.0, -20.0];
        // Default view scale 1.0: cutoff strictly below 64 blocks.
        assert!(bolt_in_reach([10.0, 64.0, -20.0], cam, 1.0));
        assert!(bolt_in_reach([10.0 + 63.99, 64.0, -20.0], cam, 1.0));
        assert!(!bolt_in_reach([10.0 + 64.0, 64.0, -20.0], cam, 1.0));
        assert!(!bolt_in_reach([10.0 + 64.01, 64.0, -20.0], cam, 1.0));
        // 3D Euclidean distance: 36^2 * 3 = 3888 < 4096, 37^2 * 3 = 4107 >= 4096.
        assert!(bolt_in_reach(
            [cam[0] + 36.0, cam[1] + 36.0, cam[2] + 36.0],
            cam,
            1.0
        ));
        assert!(!bolt_in_reach(
            [cam[0] + 37.0, cam[1] + 37.0, cam[2] + 37.0],
            cam,
            1.0
        ));
        // Scaling by 0.5 halves reach to 32 blocks; scaling by 2.0 doubles reach to 128 blocks.
        assert!(bolt_in_reach([cam[0] + 31.99, cam[1], cam[2]], cam, 0.5));
        assert!(!bolt_in_reach([cam[0] + 32.0, cam[1], cam[2]], cam, 0.5));
        assert!(bolt_in_reach([cam[0] + 127.99, cam[1], cam[2]], cam, 2.0));
        assert!(!bolt_in_reach([cam[0] + 128.0, cam[1], cam[2]], cam, 2.0));
        // Zero view scale or NaN coordinates never draw.
        assert!(!bolt_in_reach(cam, cam, 0.0));
        assert!(!bolt_in_reach([f64::NAN, 64.0, 0.0], cam, 1.0));
        assert!(!bolt_in_reach(cam, [0.0, f64::NAN, 0.0], 1.0));
    }
}
