//! The leashes things are held on (`EntityRenderer.extractRenderState`,
//! `LeashFeatureRenderer`): each two ribbons crossed along a line that sags, in bands of
//! two browns, lit from one end to the other.

use ruthenium_data::v26_3::registries::EntityType;
use ruthenium_javamath::mth;
use ruthenium_sim::entity::leash::{self, LeashRecord};
use ruthenium_sim::entity::look::shared;
use ruthenium_sim::scene::{EntityRecord, Frame, place_at};

use super::*;

/// The picture they are drawn with, which is no file: one white texel.
pub(super) const PLAIN: &str = "ruthenium:plain";
pub(super) const KNOT: &str = "lead_knot/lead_knot";

/// `LEASH_RENDER_STEPS` and `LEASH_WIDTH`.
const STEPS: i32 = 24;
const WIDTH: f32 = 0.05;

pub(super) fn plain_picture() -> SkyImage {
    SkyImage {
        width: 1,
        height: 1,
        rgba: vec![255; 4],
    }
}

/// Who holds a leash.
pub(super) enum Holder<'a> {
    /// The local player, in whose eyes the camera is.
    Viewer,
    Seen(&'a EntityRecord),
}

impl<'a> Holder<'a> {
    pub fn of(leash: &LeashRecord, frame: &'a Frame, seen: &PlayerView<'_>) -> Option<Holder<'a>> {
        if leash.holder == frame.player.entity_id {
            return Some(match &frame.own {
                Some(own) if !frame.camera_type.is_first_person() => Holder::Seen(own),
                _ => Holder::Viewer,
            });
        }
        let list = frame.others(seen.others);
        let there = (leash.holder_at.and_then(|at| list.get(at as usize)))
            .filter(|h| h.id == leash.holder)
            .or_else(|| list.iter().find(|h| h.id == leash.holder))?;
        Some(Holder::Seen(frame.as_drawn(there, seen.others)))
    }

    /// Whether the leash of what is in the box `low` to `high`, itself out of view, may
    /// be in it (`EntityRenderer.shouldRender`): its holder is, or what is between.
    pub fn in_view(
        &self,
        low: [f64; 3],
        high: [f64; 3],
        sees: impl Fn([f64; 3], [f64; 3]) -> bool,
    ) -> bool {
        let Holder::Seen(h) = self else {
            return true;
        };
        let [w, tall] = h.size.map(f64::from);
        let min = [
            h.position[0] - w / 2.0,
            h.position[1],
            h.position[2] - w / 2.0,
        ];
        let max = [min[0] + w, min[1] + tall, min[2] + w];
        sees(min, max)
            || sees(
                std::array::from_fn(|i| low[i].min(min[i])),
                std::array::from_fn(|i| high[i].max(max[i])),
            )
    }
}

/// The leashes between one entity and who holds it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Leashes {
    /// Where each is tied and where it is held.
    pub ends: Vec<[[f64; 3]; 2]>,
    /// Those of four are taut.
    pub slack: bool,
    /// The block the holder's eyes are in, and whether that one shines or burns.
    pub holder_eyes: [i32; 3],
    pub holder_bright: bool,
}

impl Leashes {
    /// Those of `e`, which stands at `here`.
    pub fn of(
        e: &EntityRecord,
        leash: &LeashRecord,
        holder: &Holder<'_>,
        (here, motion): ([f64; 3], f32),
        frame: &Frame,
        seen: &PlayerView<'_>,
    ) -> Leashes {
        let turn = leash::body_turn(e, motion);
        let tied = |v: [f64; 3]| plus(here, leash::turned(v, turn));
        let one = |held: [f64; 3]| {
            let [old, now] = leash.tied;
            let at = std::array::from_fn(|i| old[i] + f64::from(motion) * (now[i] - old[i]));
            vec![[tied(at), held]]
        };
        let (ends, slack, eyes, bright) = match holder {
            Holder::Viewer => {
                let p = &frame.player;
                let at = place_at(p.old_position, p.position, p.on_ground, seen.motion);
                let eyes = plus(at, [0.0, f64::from(p.eye_height), 0.0]);
                // (As the mouse has turned since the tick.)
                let now = if frame.camera_entity.is_none() {
                    (seen.camera.y_rot, seen.camera.x_rot)
                } else {
                    (p.y_rot, p.x_rot)
                };
                let old = (now.0 + mth::wrap_degrees(p.old_rot.0 - now.0), p.old_rot.1);
                let left = p.first_person.left_handed;
                let held = leash::held_in_view(eyes, old, now, left, seen.motion);
                let burns = p.avatar.as_ref().is_some_and(|a| a.on_fire);
                (one(held), true, eyes, burns)
            }
            Holder::Seen(h) => {
                let (_, motion) = seen.times(frame, h.id, h.vehicle);
                let at = avatar::position(h, motion);
                let eyes = plus(at, [0.0, f64::from(h.eye_height), 0.0]);
                let burns =
                    h.flags & shared::ON_FIRE != 0 || h.avatar.as_ref().is_some_and(|a| a.on_fire);
                let (ends, slack) = match (leash.quad, leash::quad_held(h)) {
                    (Some(ties), Some(holds)) => {
                        let turn = leash::body_turn(h, motion);
                        let ends = ties.iter().zip(holds);
                        let ends = ends.map(|(t, h)| [tied(*t), plus(at, leash::turned(h, turn))]);
                        (ends.collect(), false)
                    }
                    _ => (one(leash::held_at(h, at, motion)), true),
                };
                (ends, slack, eyes, burns || shines(h))
            }
        };
        Leashes {
            ends,
            slack,
            holder_eyes: eyes.map(|c| c.floor() as i32),
            holder_bright: bright,
        }
    }

    /// Adds them as seen from `camera`, in the block and sky light at their two ends.
    pub fn add(
        &self,
        camera: [f64; 3],
        lights: [(u8, u8); 2],
        texture: TextureId,
        out: &mut Vec<LitQuad>,
    ) {
        for [tied, held] in &self.ends {
            let from: [f32; 3] = std::array::from_fn(|i| (tied[i] - camera[i]) as f32);
            let along: [f32; 3] = std::array::from_fn(|i| (held[i] - tied[i]) as f32);
            ribbons(from, along, self.slack, lights, texture, out);
        }
    }
}

fn plus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

/// Those in full block light wherever they are (`getBlockLightLevel`).
pub(super) fn shines(e: &EntityRecord) -> bool {
    [
        EntityType::Allay,
        EntityType::Blaze,
        EntityType::MagmaCube,
        EntityType::Wither,
    ]
    .iter()
    .any(|t| t.id() as i32 == e.entity_type)
}

/// One leash (`LeashFeatureRenderer.prepare`) from `from` as far as `along`.
fn ribbons(
    from: [f32; 3],
    along: [f32; 3],
    slack: bool,
    lights: [(u8, u8); 2],
    texture: TextureId,
    out: &mut Vec<LitQuad>,
) {
    let [dx, dy, dz] = along;
    let half = (dx * dx + dz * dz).sqrt().recip() * WIDTH / 2.0;
    let (across_x, across_z) = (dz * half, dx * half);
    // (Straight up or down it has no sides, in the game as well.)
    if !(across_x.is_finite() && across_z.is_finite()) {
        return;
    }
    let point = |k: i32, side: f32, up: f32| {
        let p = k as f32 / STEPS as f32;
        let y = if !slack {
            dy * p
        } else if dy > 0.0 {
            dy * p * p
        } else {
            dy - dy * (1.0 - p) * (1.0 - p)
        };
        [
            from[0] + dx * p + side * across_x,
            from[1] + y + up,
            from[2] + dz * p - side * across_z,
        ]
    };
    let light = |k: i32| {
        let at =
            |a: u8, b: u8| mth::lerp(k as f32 / STEPS as f32, f32::from(a), f32::from(b)) as u8;
        let [a, b] = lights;
        record_light(at(a.0, b.0), at(a.1, b.1)) as u16
    };
    // (0.5, 0.4, 0.3), and 0.7 of it.
    const BROWNS: [u32; 2] = [0xFF35_4759, 0xFF4C_667F];
    for k in 0..STEPS {
        // Down one ribbon and back along the other: a piece has the colour and light of
        // the end it is come to first (`flat`).
        for (up, first) in [([WIDTH, 0.0], k), ([0.0, WIDTH], k + 1)] {
            out.push(LitQuad {
                corners: [
                    point(k, 1.0, up[1]),
                    point(k + 1, 1.0, up[1]),
                    point(k + 1, -1.0, up[0]),
                    point(k, -1.0, up[0]),
                ],
                uvs: [[0.5; 2]; 4],
                colours: [BROWNS[(k % 2) as usize]; 4],
                lights: [light(first); 4],
                texture,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(along: [f32; 3], slack: bool, lights: [(u8, u8); 2]) -> Vec<LitQuad> {
        let mut out = Vec::new();
        let from = [1.0, 2.0, 3.0];
        ribbons(from, along, slack, lights, TextureId::MISSING, &mut out);
        out
    }

    /// The middle of the leash at each step, over its tie.
    fn heights(quads: &[LitQuad]) -> Vec<f32> {
        let up = |q: &LitQuad, a: usize, b: usize| (q.corners[a][1] + q.corners[b][1]) / 2.0;
        let first = up(&quads[0], 0, 3);
        (quads.iter().step_by(2))
            .map(|q| up(q, 1, 2) - first)
            .collect()
    }

    #[track_caller]
    fn close(a: [f32; 3], b: [f32; 3]) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() < 1e-5), "{a:?} {b:?}");
    }

    #[test]
    fn a_leash_is_two_crossed_ribbons_from_end_to_end() {
        let quads = drawn([0.0, 0.0, 4.8], true, [(0, 15), (0, 15)]);
        assert_eq!(quads.len(), 48);
        // Along z it is as wide as in the game to both sides of x, one ribbon's edges
        // where the other's aren't.
        let q = &quads[0].corners;
        close(q[0], [1.025, 2.0, 3.0]);
        close(q[1], [1.025, 2.0, 3.2]);
        close(q[2], [0.975, 2.05, 3.2]);
        close(q[3], [0.975, 2.05, 3.0]);
        let q = &quads[1].corners;
        close(q[0], [1.025, 2.05, 3.0]);
        close(q[3], [0.975, 2.0, 3.0]);
        close(quads[47].corners[2], [0.975, 2.0, 7.8]);
        // In bands of two browns.
        let browns: Vec<u32> = quads.iter().map(|q| q.colours[0]).collect();
        assert_eq!(browns[..2], [0xFF35_4759; 2]);
        assert_eq!(browns[2..4], [0xFF4C_667F; 2]);
        assert_eq!(browns[4], browns[0]);
    }

    #[test]
    fn it_sags_towards_the_lower_end_unless_taut() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
        let up = heights(&drawn([3.0, 2.0, 0.0], true, [(0, 15); 2]));
        assert!(near(up[11], 0.5) && near(up[23], 2.0), "{up:?}");
        let down = heights(&drawn([3.0, -2.0, 0.0], true, [(0, 15); 2]));
        assert!(near(down[11], -1.5) && near(down[23], -2.0), "{down:?}");
        let taut = heights(&drawn([3.0, 2.0, 0.0], false, [(0, 15); 2]));
        assert!(near(taut[11], 1.0) && near(taut[23], 2.0), "{taut:?}");
    }

    #[test]
    fn it_is_lit_from_one_end_to_the_other() {
        let quads = drawn([0.0, 1.0, 4.0], true, [(0, 15), (12, 3)]);
        let light = |i: usize| quads[i].lights;
        assert_eq!(light(0), [record_light(0, 15) as u16; 4]);
        // (The way back begins at each piece's far end.)
        assert_eq!(light(3), [record_light(1, 14) as u16; 4]);
        assert_eq!(light(24), [record_light(6, 9) as u16; 4]);
        assert_eq!(light(47), [record_light(12, 3) as u16; 4]);
    }

    #[test]
    fn straight_up_it_has_no_sides() {
        assert!(drawn([0.0, 3.0, 0.0], true, [(0, 15); 2]).is_empty());
        assert!(drawn([0.0; 3], true, [(0, 15); 2]).is_empty());
    }
}
