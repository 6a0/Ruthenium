//! Where leashes are tied (`Leashable.getLeashOffset`, `getQuadLeashOffsets`) and held
//! (`Entity.getRopeHoldPosition`, `getQuadLeashHolderOffsets`), for the renderer to draw
//! them between.

use ruthenium_data::v26_3::registries::EntityType;
use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;

use super::{Entity, pose};
use crate::pick::view_vector;
use crate::player::rotate_y;
use crate::scene::EntityRecord;

const DEGREES: f32 = std::f32::consts::PI / 180.0;

/// The four points a quad leash is tied to, in parts of the entity's size
/// (`createQuadLeashOffsets`): how far forward all are, how far apart front and back,
/// how far apart left and right, and how high.
type Quad = [f64; 4];

/// Where a kind of entity has its leash.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Tie {
    /// How high: so much of its eyes' height, and so much of its own.
    eyes: f32,
    height: f32,
    /// How far forward, in its widths.
    forward: f32,
    /// `supportQuadLeash`, and where.
    quad: Option<Quad>,
    /// A camel's moves with its body as it sits down and gets up.
    camel: bool,
}

impl Tie {
    pub(crate) fn of(d: &EntityTypeData) -> Tie {
        let eyes = |eyes, forward| Tie {
            eyes,
            height: 0.0,
            forward,
            quad: None,
            camel: false,
        };
        let height = |height, forward| Tie {
            height,
            ..eyes(0.0, forward)
        };
        let quad = |tie, quad| Tie {
            quad: Some(quad),
            ..tie
        };
        let usual = eyes(1.0, 0.4);
        // The first class that fits: those below another come before it.
        let ties = [
            (
                "Camel",
                Tie {
                    camel: true,
                    ..quad(height(0.0, 0.56), [0.02, 0.48, 0.25, 0.82])
                },
            ),
            ("Llama", eyes(0.75, 0.5)),
            (
                "AbstractChestedHorse",
                quad(usual, [0.04, 0.41, 0.18, 0.73]),
            ),
            ("ZombieHorse", quad(usual, [0.04, 0.41, 0.18, 0.73])),
            ("AbstractHorse", quad(usual, [0.04, 0.52, 0.23, 0.87])),
            ("Sniffer", quad(usual, [-0.01, 0.63, 0.38, 1.15])),
            (
                "AbstractBoat",
                quad(height(0.88, 0.64), [0.0, 0.64, 0.382, 0.88]),
            ),
            ("HappyGhast", eyes(0.0, 0.0)),
            ("Fox", eyes(0.55, 0.4)),
            ("Bee", eyes(0.5, 0.2)),
            ("IronGolem", eyes(0.875, 0.4)),
            ("Strider", eyes(0.6, 0.4)),
            ("Ocelot", eyes(0.5, 0.4)),
            ("CopperGolem", eyes(0.75, 0.0)),
            ("Rabbit", eyes(0.6, 0.4)),
            ("Pig", eyes(0.6, 0.4)),
            ("Allay", eyes(0.6, 0.1)),
            ("SulfurCube", height(0.5, 0.0)),
            ("SnowGolem", eyes(0.75, 0.4)),
            ("Parrot", eyes(0.5, 0.4)),
            ("Wolf", eyes(0.6, 0.4)),
        ];
        (ties.into_iter().find(|(class, _)| d.is(class))).map_or(usual, |(_, tie)| tie)
    }
}

/// How high a young one's eyes are, of those whose size of their own
/// (`BABY_DIMENSIONS`) says so; the others' are as high in it as in the grown one's.
pub(crate) fn baby_eyes(key: &str) -> Option<f32> {
    Some(match key.trim_start_matches("minecraft:") {
        "axolotl" | "dolphin" => 0.09375,
        "chicken" | "panda" => 0.28125,
        "armadillo" => 0.21875,
        "cow" | "mooshroom" => 0.69,
        "cat" | "ocelot" | "fox" | "polar_bear" | "wolf" => 0.34375,
        "goat" => 0.59375,
        "happy_ghast" => 0.46875,
        "rabbit" => 0.39,
        "sheep" => 0.65625,
        "squid" | "glow_squid" => 0.37,
        "pig" => 0.40625,
        "strider" => 0.4375,
        "hoglin" | "zoglin" => 0.625,
        "piglin" | "zombified_piglin" => 0.78,
        "zombie" | "drowned" => 0.775,
        "husk" => 0.825,
        "zombie_villager" => 0.67,
        "villager" => 0.63,
        _ => return None,
    })
}

/// A leash as it is drawn: who holds it and where it is tied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeashRecord {
    /// The holder's entity id.
    pub holder: i32,
    /// Its place in the frame's list of entities, if it is in it.
    pub holder_at: Option<u32>,
    /// Where it is tied, from the entity's feet, were it to face south: as its last tick
    /// began and as it ends.
    pub tied: [[f64; 3]; 2],
    /// The same of the four a holder that can takes instead.
    pub quad: Option<[[f64; 3]; 4]>,
}

impl Entity {
    /// Its leash, if someone has it.
    pub(crate) fn leash_record(&self, game_time: i64) -> Option<Box<LeashRecord>> {
        let holder = self.facts.leash();
        if holder == 0 {
            return None;
        }
        let t = &self.info.tie;
        let width = self.size.width;
        let up = if t.camel {
            let scale = if self.baby { 0.6 } else { 1.0 };
            [0.0, 1.0].map(|partial| {
                self.body_anchor(true, game_time, partial, scale) - f64::from(0.2 * scale)
            })
        } else {
            [f64::from(t.eyes * self.eye_height() + t.height * self.size.height); 2]
        };
        Some(Box::new(LeashRecord {
            holder,
            holder_at: None,
            tied: up.map(|up| [0.0, up, f64::from(width * t.forward)]),
            quad: t.quad.map(|q| corners([width, self.size.height], q)),
        }))
    }
}

/// `Leashable.createQuadLeashOffsets`.
fn corners([width, height]: [f32; 2], [front, along, across, up]: Quad) -> [[f64; 3]; 4] {
    let (width, height) = (f64::from(width), f64::from(height));
    let (front, along, across, up) = (front * width, along * width, across * width, up * height);
    [
        [-across, up, along + front],
        [-across, up, -along + front],
        [across, up, -along + front],
        [across, up, along + front],
    ]
}

/// Says of each leash where in the list its holder is.
pub(crate) fn find_holders(list: &mut [EntityRecord]) {
    if list.iter().all(|e| e.leash.is_none()) {
        return;
    }
    let places: std::collections::HashMap<i32, u32> =
        (0..).zip(&*list).map(|(at, e)| (e.id, at)).collect();
    for leash in list.iter_mut().filter_map(|e| e.leash.as_mut()) {
        leash.holder_at = places.get(&leash.holder).copied();
    }
}

fn is(e: &EntityRecord, types: &[EntityType]) -> bool {
    types.iter().any(|t| t.id() as i32 == e.entity_type)
}

/// How its body is turned (`getPreciseBodyRotation`), in radians.
pub fn body_turn(e: &EntityRecord, partial: f32) -> f32 {
    let (old, now) = match (&e.mob, &e.avatar) {
        (Some(m), _) => m.body_rot,
        (_, Some(a)) => a.body_rot,
        _ => (e.old_rot.0, e.y_rot),
    };
    mth::lerp(partial, old, now) * DEGREES
}

/// `v` turned with a body that faces `turn`.
pub fn turned(v: [f64; 3], turn: f32) -> [f64; 3] {
    rotate_y(v, -turn)
}

/// Where one that takes four leashes has them (`supportQuadLeashAsHolder`,
/// `getQuadLeashHolderOffsets`), were it to face south.
pub fn quad_held(e: &EntityRecord) -> Option<[[f64; 3]; 4]> {
    if is(e, &[EntityType::HappyGhast]) {
        Some(corners(e.size, [-0.03125, 0.4375, 0.46875, 0.03125]))
    } else if is(e, &[EntityType::Ghast]) {
        Some(corners(e.size, [0.0, 0.5, 0.5, 0.0]))
    } else {
        None
    }
}

/// Where one that stands at `at` holds a leash (`getRopeHoldPosition`).
pub fn held_at(e: &EntityRecord, at: [f64; 3], partial: f32) -> [f64; 3] {
    let turn = body_turn(e, partial);
    let height = f64::from(e.size[1]);
    let offset = if is(e, &[EntityType::Player])
        && let Some(a) = e.avatar.as_deref()
    {
        let side = if a.left_handed { 0.22 } else { -0.22 };
        // (From this tick's back to the last one's, and only half of the way.)
        let pitch = mth::lerp(partial * 0.5, e.x_rot, e.old_rot.1) * DEGREES;
        if a.fall_flying || a.spin_attack {
            let head = mth::rot_lerp(partial, a.head_rot.0, a.head_rot.1);
            let look = view_vector(mth::lerp(partial, e.old_rot.1, e.x_rot), head);
            let roll = roll(look, a.movement.1);
            turned(pitched(rolled([side, -0.11, 0.85], -roll), -pitch), turn)
        } else if e.pose == pose::SWIMMING || e.pose == pose::FALL_FLYING {
            turned(pitched([side, 0.2, -0.15], -pitch), turn)
        } else {
            let back = if e.pose == pose::CROUCHING {
                -0.2
            } else {
                0.07
            };
            turned([side, height - 1.0, back], turn)
        }
    } else if is(e, &[EntityType::Villager, EntityType::WanderingTrader]) {
        turned([0.0, height - 1.0, 0.2], turn)
    } else if is(e, &[EntityType::LeashKnot]) {
        [0.0, 0.2, 0.0]
    } else {
        [0.0, f64::from(e.eye_height) * 0.7, 0.0]
    };
    std::array::from_fn(|i| at[i] + offset[i])
}

/// Where the local player holds a leash in its own eyes' view
/// (`LocalPlayer.getRopeHoldPosition`): `eyes` where they are, turned from `old` to `now`
/// (y, x).
pub fn held_in_view(
    eyes: [f64; 3],
    old: (f32, f32),
    now: (f32, f32),
    left_handed: bool,
    partial: f32,
) -> [f64; 3] {
    let back = |now: f32, old: f32| mth::lerp(partial * 0.5, now, old) * DEGREES;
    let side = if left_handed { 0.39 } else { -0.39 };
    let offset = turned(
        pitched([side, -0.6, 0.3], -back(now.1, old.1)),
        back(now.0, old.0),
    );
    std::array::from_fn(|i| eyes[i] + offset[i])
}

/// How far one that glides leans into its turn (`Player.getRopeHoldPosition`).
fn roll(look: [f64; 3], movement: [f64; 3]) -> f32 {
    let level = |v: [f64; 3]| v[0] * v[0] + v[2] * v[2];
    let (speed, looks) = (level(movement), level(look));
    if speed <= 0.0 || looks <= 0.0 {
        return 0.0;
    }
    let dot = (movement[0] * look[0] + movement[2] * look[2]) / (speed * looks).sqrt();
    let side = movement[0] * look[2] - movement[2] * look[0];
    // (Rounding may take the first past 1: no angle at all, in the game.)
    let sign = if side == 0.0 { 0.0 } else { side.signum() };
    let roll = (sign * dot.acos()) as f32;
    if roll.is_nan() { 0.0 } else { roll }
}

/// `Vec3.xRot`.
fn pitched(v: [f64; 3], radians: f32) -> [f64; 3] {
    let cos = f64::from(mth::cos(f64::from(radians)));
    let sin = f64::from(mth::sin(f64::from(radians)));
    [v[0], v[1] * cos + v[2] * sin, v[2] * cos - v[1] * sin]
}

/// `Vec3.zRot`.
fn rolled(v: [f64; 3], radians: f32) -> [f64; 3] {
    let cos = f64::from(mth::cos(f64::from(radians)));
    let sin = f64::from(mth::sin(f64::from(radians)));
    [v[0] * cos + v[1] * sin, v[1] * cos - v[0] * sin, v[2]]
}

#[cfg(test)]
mod tests;
