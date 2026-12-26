//! The flames on what burns (`FlameFeatureRenderer`): a stack of upright pictures as wide
//! as the entity, turned to the camera but never tilted, each narrower than the one under
//! it and a little farther back.

use ruthenium_sim::environment::CardinalLight;

use super::entities::{entity_diffuse_shade, shaded_tint};
use super::*;
use crate::terrain::BlockTable;

/// More pictures than this a stack never needs: each is a tenth narrower than the last,
/// so these are far below a pixel. (Vanilla goes on to the top of the entity, for ever
/// if it has no width.)
const MOST: i32 = 64;

/// What the flames of a frame have in common.
#[derive(Debug, Clone, Copy)]
pub(super) struct Flames {
    /// The camera's right, which is level.
    right: [f32; 3],
    colour: u32,
    /// `block/fire_0` and `block/fire_1`: u0, v0, u1, v1.
    uvs: [[f32; 4]; 2],
    atlas: TextureId,
    /// The sprites' bits among the atlas's animated ones.
    pub anims: u128,
}

impl Flames {
    pub fn new(
        [_, right, _]: [[f32; 3]; 3],
        cardinal: CardinalLight,
        table: &BlockTable,
        atlas: TextureId,
    ) -> Flames {
        let f = &table.fluids;
        Flames {
            right,
            // (Its normal is up, whichever way it faces.)
            colour: shaded_tint(0x00FF_FFFF, entity_diffuse_shade([0.0, 1.0, 0.0], cardinal)),
            uvs: f.fire.map(|s| [s.u0, s.v0, s.u1, s.v1]),
            atlas,
            anims: f.fire_anims,
        }
    }

    /// Adds the flames of an entity whose feet are at `from` (from the camera), in full
    /// block light and the `sky` light where it is.
    pub fn add(&self, from: [f32; 3], size: [f32; 2], sky: u8, out: &mut Vec<LitQuad>) {
        self.stack(from, size, sky, false, out);
    }

    /// Adds those of an entity of this size at scale 1 in a GUI, whose own space `at`
    /// places there. (Its eye is before the entity, never above it; and what faces up is
    /// in the GUI's full light.)
    pub fn add_gui(&self, at: Affine, crouches: bool, size: [f32; 2], out: &mut Vec<LitQuad>) {
        let gui = Flames {
            right: [-1.0, 0.0, 0.0],
            colour: u32::MAX,
            ..*self
        };
        let start = out.len();
        let down = if crouches { -2.0 / 16.0 } else { 0.0 };
        gui.stack([0.0, down, 0.0], size, 15, true, out);
        for q in &mut out[start..] {
            q.corners = q.corners.map(|c| at.point(c));
        }
    }

    /// `faces`: the eye is known to be before them.
    fn stack(
        &self,
        from: [f32; 3],
        [width, height]: [f32; 2],
        sky: u8,
        faces: bool,
        out: &mut Vec<LitQuad>,
    ) {
        let s = width * 1.4;
        // (Not a number either.)
        if !(s > 0.0 && height > 0.0) {
            return;
        }
        let [rx, _, rz] = self.right;
        // To the camera, level.
        let back = [-rz, 0.0, rx];
        let light = record_light(15, sky) as u16;
        let mut left = height / s;
        let nearer = 0.3 - (left as i32) as f32 * 0.02;
        let (mut half, mut y, mut z) = (0.5f32, 0.0f32, 0.0f32);
        for n in 0..MOST {
            if left <= 0.0 {
                break;
            }
            let at = |x: f32, y: f32| {
                let z = z + nearer;
                [
                    from[0] + s * (x * rx + z * back[0]),
                    from[1] + s * y,
                    from[2] + s * (x * rz + z * back[2]),
                ]
            };
            let [mut u0, v0, mut u1, v1] = self.uvs[n as usize % 2];
            if n / 2 % 2 == 0 {
                std::mem::swap(&mut u0, &mut u1);
            }
            let corners = [
                at(-half, y),
                at(half, y),
                at(half, y + 1.4),
                at(-half, y + 1.4),
            ];
            // Its back isn't drawn (`entityCutoutCull`): seen when looking steeply down.
            if faces || corners[0][0] * back[0] + corners[0][2] * back[2] < 0.0 {
                out.push(LitQuad {
                    corners,
                    uvs: [[u1, v1], [u0, v1], [u0, v0], [u1, v0]],
                    colours: [self.colour; 4],
                    lights: [light; 4],
                    texture: self.atlas,
                });
            }
            left -= 0.45;
            y += 0.45;
            half *= 0.9;
            z -= 0.03;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The camera looks south (its right is west).
    fn flames(right: [f32; 3]) -> Flames {
        Flames {
            right,
            colour: 0xFFFF_FFFF,
            uvs: [[0.0, 0.0, 0.25, 0.25], [0.5, 0.5, 0.75, 0.75]],
            atlas: TextureId::MISSING,
            anims: 0,
        }
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5)
    }

    #[test]
    fn a_players_flames_stack_to_its_head() {
        let mut out = Vec::new();
        flames([-1.0, 0.0, 0.0]).add([0.0, -1.62, 5.0], [0.6, 1.8], 7, &mut out);
        // 1.8 / 0.84 = 2.14 of its own units, 0.45 at a time.
        assert_eq!(out.len(), 5);
        // The first: half a unit to each side, 0.3 - 2 * 0.02 units nearer the camera.
        let z = 5.0 - 0.84 * 0.26;
        let q = &out[0];
        assert!(close(q.corners[0], [0.42, -1.62, z]), "{:?}", q.corners);
        assert!(
            close(q.corners[2], [-0.42, -1.62 + 1.176, z]),
            "{:?}",
            q.corners
        );
        // The first two are mirrored, the next two not; the pictures take turns.
        assert_eq!(q.uvs, [[0.0, 0.25], [0.25, 0.25], [0.25, 0.0], [0.0, 0.0]]);
        assert_eq!(out[1].uvs[0], [0.5, 0.75]);
        assert_eq!(out[2].uvs[0], [0.25, 0.25]);
        assert_eq!(out[4].uvs[0], [0.0, 0.25]);
        // Each narrower, higher and farther.
        let q = &out[1];
        let z = 5.0 - 0.84 * 0.23;
        assert!(
            close(q.corners[0], [0.378, -1.62 + 0.378, z]),
            "{:?}",
            q.corners
        );
        assert_eq!(q.lights, [record_light(15, 7) as u16; 4]);
        // Two blocks high, a sixth reaches over the end.
        out.clear();
        flames([-1.0, 0.0, 0.0]).add([0.0, -1.62, 5.0], [0.6, 2.0], 7, &mut out);
        assert_eq!(out.len(), 6);
    }

    /// In a GUI: before the entity, in its own space, all bright and not turned with the
    /// game's camera, a little lower on one that crouches.
    #[test]
    fn in_a_gui_they_stand_before_the_entity() {
        let mut f = flames([0.0, 0.0, 1.0]);
        f.colour = 0xFF80_8080;
        let at = Affine::IDENTITY.translate([100.0, 50.0, 0.0]);
        let mut out = Vec::new();
        f.add_gui(at, false, [0.6, 1.8], &mut out);
        assert_eq!(out.len(), 5);
        let q = &out[0];
        let z = -0.84 * 0.26;
        assert!(close(q.corners[0], [100.42, 50.0, z]), "{:?}", q.corners);
        assert!(close(q.corners[2], [99.58, 51.176, z]), "{:?}", q.corners);
        assert_eq!(q.colours, [u32::MAX; 4]);
        assert_eq!(q.lights, [record_light(15, 15) as u16; 4]);
        f.add_gui(at, true, [0.6, 1.8], &mut out);
        assert!(close(out[5].corners[0], [100.42, 49.875, z]));
    }

    #[test]
    fn what_has_no_size_or_shows_its_back_has_none() {
        let mut out = Vec::new();
        let f = flames([-1.0, 0.0, 0.0]);
        f.add([0.0, 0.0, 5.0], [0.0, 2.0], 0, &mut out);
        f.add([0.0, 0.0, 5.0], [1.0, 0.0], 0, &mut out);
        f.add([0.0, 0.0, 5.0], [f32::NAN, 1.0], 0, &mut out);
        // Behind the level line through the camera, seen looking down.
        f.add([0.0, -5.0, -3.0], [0.6, 1.8], 0, &mut out);
        assert!(out.is_empty());
        // Thin and tall: no more than are to be seen.
        f.add([0.0, 0.0, 5.0], [0.01, 60.0], 0, &mut out);
        assert_eq!(out.len(), MOST as usize);
    }
}
