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
}
