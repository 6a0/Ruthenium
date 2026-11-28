//! Entities that are neither avatars nor mobs, as the game's renderers of their types
//! draw them (`ItemEntityRenderer`, `ThrownItemRenderer`, `FireworkEntityRenderer`,
//! `ArrowRenderer`, `ThrownTridentRenderer`, `ExperienceOrbRenderer`,
//! `EndCrystalRenderer`, `WindChargeRenderer`): from the models and items' models the
//! block entities and players are drawn from, as more parts of the same draws.
//!
//! Primed TNT and falling blocks are drawn from their blocks' models (`TntRenderer`,
//! `FallingBlockRenderer`), which are kept among the items' models once they are made.
//! A falling block is lit as one whole, where the game lights each of its corners by
//! the blocks around it, and its tints are those of no biome.
//!
//! Not drawn yet: a crystal's beam, and the wind charge's picture moving over it.

use ruthenium_assets::item::{ItemQuad, Run};
use ruthenium_assets::model::Layer;
use ruthenium_javamath::mth;
use ruthenium_javamath::random::JavaRandom;
use ruthenium_sim::entity::look::{Look, Stand, Tip, shared, stand};
use ruthenium_sim::scene::EntityRecord;

use super::*;
use crate::block_entity::model::{Moved, ORBS};
use crate::terrain::table::{StateInfo, Tint as BlockTint};

/// The pictures these entities need, by their path below `textures/entity`.
pub(super) const TEXTURES: [&str; 7] = [
    ARROW,
    ARROW_TIPPED,
    ARROW_SPECTRAL,
    END_CRYSTAL,
    ORB,
    WIND_CHARGE,
    ARMOR_STAND,
];
const ARMOR_STAND: &str = "armorstand/armorstand";
const ARROW: &str = "projectiles/arrow";
const ARROW_TIPPED: &str = "projectiles/arrow_tipped";
const ARROW_SPECTRAL: &str = "projectiles/arrow_spectral";
const END_CRYSTAL: &str = "end_crystal/end_crystal";
const ORB: &str = "experience/experience_orb";
const WIND_CHARGE: &str = "projectiles/wind_charge";

const DEGREES: f32 = std::f32::consts::PI / 180.0;
/// A thrown thing this near (squared, in blocks) is not drawn in its first two ticks
/// (`MIN_CAMERA_DISTANCE_SQUARED`): it would cover the view of who threw it.
const TOO_NEAR: f64 = 12.25;
/// The shadows of items and orbs, and of the block-sized (`shadowRadius`,
/// `shadowStrength`).
const SMALL_SHADOW: (f32, f32) = (0.15, 0.75);
const BLOCK_SHADOW: (f32, f32) = (0.5, 1.0);
/// The thinnest model that is stacked as a block is, in blocks
/// (`FLAT_ITEM_DEPTH_THRESHOLD`), and how far the items of a stack lie apart
/// (`ITEM_BUNDLE_OFFSET_SCALE`).
const FLAT: f32 = 0.0625;
const APART: f32 = 0.15;
/// How far a dropped item hovers over the ground at least (`ITEM_MIN_HOVER_HEIGHT`).
const HOVER: f32 = 0.0625;

/// A part's light says that it flashes white, and that its faces are shaded as a
/// block's (`model.vert`).
const FLASH: u32 = 1 << 16;
const AS_BLOCK: u32 = 1 << 17;
/// The numbers blocks' models are kept under among the items' models have this bit.
const BLOCK_MESH: u32 = 1 << 31;
/// Blocks' models kept at most.
const KEPT_BLOCK_MESHES: usize = 1024;
/// The seed primed TNT's model is picked by (`BlockModelResolver.MODEL_SEED`).
const MODEL_SEED: i64 = 42;

/// How much larger primed TNT is in its last ten ticks (`TntRenderer.getSwellAmount`).
fn swell(fuse: f32) -> f32 {
    let g = (1.0 - fuse / 10.0).clamp(0.0, 1.0);
    let g = g * g;
    g * g * 0.3
}

/// Whether primed TNT is white now (`TntRenderer.isLit`): five ticks in ten.
fn flashes(fuse: f32) -> bool {
    fuse >= 0.0 && (fuse / 5.0) as i32 % 2 == 0
}

/// A stack that nobody holds.
const UNHELD: HeldHow = HeldHow {
    left: false,
    first_person: false,
    gui: false,
    left_handed: false,
    using: false,
    use_ticks: 0,
    use_remaining: 0,
};

/// Whether an entity this far from the camera (squared) is drawn at all
/// (`Entity.shouldRenderAtSqrDistance` and its overrides), with the scale the view
/// distance and the Entity Distance option give (`Entity.getViewScale`).
fn in_reach(e: &EntityRecord, look: Option<&Look>, away: f64, view_scale: f64) -> bool {
    let [width, height] = e.size.map(f64::from);
    let size = (width + height + width) / 3.0;
    let within = |reach: f64| away < reach * reach;
    let or = |size: f64, otherwise: f64| if size.is_nan() { otherwise } else { size };
    let fresh = e.age < 2 && away < TOO_NEAR;
    match look {
        Some(Look::Arrow { .. } | Look::Trident { .. }) => {
            within(or(size * 10.0, 1.0) * 64.0 * view_scale)
        }
        Some(Look::Thrown { .. } | Look::WindCharge) => {
            !fresh && within(or(size * 4.0, 4.0) * 64.0)
        }
        Some(Look::Firework { attached, .. }) => !attached && away < 4096.0,
        // (`ArmorStand`: four times its box, or four blocks for a marker's, which has
        // none.)
        Some(Look::ArmorStand(_)) => {
            let size = size * 4.0;
            within(
                if size.is_nan() || size == 0.0 {
                    4.0
                } else {
                    size
                } * 64.0,
            )
        }
        Some(Look::EndCrystal { beam: Some(_), .. }) => true,
        _ => within(or(size, 1.0) * 64.0 * view_scale),
    }
}

/// What turns a model to the camera (`CameraRenderState.orientation`): its x to the
/// camera's right, its y up, and its z towards the eye.
fn towards([forward, right, up]: [[f32; 3]; 3]) -> Affine {
    Affine::basis(right, up, forward.map(|c| -c))
}

/// How many items a stack on the ground is drawn as (`getRenderedAmount`).
fn rendered_amount(count: i32) -> usize {
    match count {
        ..=1 => 1,
        2..=16 => 2,
        17..=32 => 3,
        33..=48 => 4,
        _ => 5,
    }
}

/// Where the items of a stack on the ground are, from the first one's place
/// (`ItemEntityRenderer.submitMultipleFromCount`): thick ones scattered about it,
/// flat ones lying behind each other. `depth` is how thick the model is.
fn scatter(amount: usize, seed: i32, depth: f32, mut each: impl FnMut([f32; 3])) {
    let mut random = JavaRandom::new(i64::from(seed));
    let mut next = |by: f32| (random.next_float() * 2.0 - 1.0) * APART * by;
    if depth > FLAT {
        each([0.0; 3]);
        for _ in 1..amount {
            let (x, y, z) = (next(1.0), next(1.0), next(1.0));
            each([x, y, z]);
        }
    } else {
        let step = depth * 1.5;
        let mut z = -(step * (amount - 1) as f32 / 2.0);
        each([0.0, 0.0, z]);
        for _ in 1..amount {
            z += step;
            let (x, y) = (next(0.5), next(0.5));
            each([x, y, z]);
        }
    }
}

/// Where an item lies on the ground (`ItemEntityRenderer.submit`): it bobs over the
/// ground, its model's lowest corner (`lowest`, in the item's own space) clear of it,
/// and turns.
fn item_lying(base: Affine, age: f32, bob: f32, lowest: f32) -> Affine {
    let bobbing = mth::sin(f64::from(age / 10.0 + bob)) * 0.1 + 0.1;
    base.translate([0.0, bobbing + HOVER - lowest, 0.0])
        .rotate_y(age / 20.0 + bob)
}

/// Where a thrown item is drawn (`ThrownItemRenderer.submit`): so large, and turned
/// to the camera.
fn thrown_at(base: Affine, scale: f32, facing: Affine) -> Affine {
    base.scale([scale; 3]).then_inner(facing)
}

/// Where a firework rocket is drawn (`FireworkEntityRenderer.submit`): turned to the
/// camera, and on its side when it was shot from a crossbow.
fn rocket_at(base: Affine, facing: Affine, angled: bool) -> Affine {
    let at = base.then_inner(facing);
    if angled {
        at.rotate_z(180.0 * DEGREES)
            .rotate_y(180.0 * DEGREES)
            .rotate_x(90.0 * DEGREES)
    } else {
        at
    }
}

/// Where an arrow turned so (y, x) is drawn (`ArrowRenderer.submit`).
fn arrow_at(base: Affine, (y, x): (f32, f32)) -> Affine {
    base.rotate_y((y - 90.0) * DEGREES).rotate_z(x * DEGREES)
}

/// How far an arrow that still shakes for so long is turned about itself, in radians
/// (`ArrowModel.setupAnim`).
fn arrow_wobble(shake: f32) -> f32 {
    if shake > 0.0 {
        -mth::sin(f64::from(shake * 3.0)) * shake * DEGREES
    } else {
        0.0
    }
}

/// Moves a part of an arrow's model: the whole of it wobbles.
fn arrow_part(name: &str, m: &mut Moved, wobble: f32) -> bool {
    if name.is_empty() {
        m.rotation[2] += wobble;
    }
    true
}

/// Where a trident turned so (y, x) is drawn (`ThrownTridentRenderer.submit`).
fn trident_at(base: Affine, (y, x): (f32, f32)) -> Affine {
    base.rotate_y((y - 90.0) * DEGREES)
        .rotate_z((x + 90.0) * DEGREES)
}

/// Where an experience orb's square is drawn (`ExperienceOrbRenderer.submit`).
fn orb_at(base: Affine, facing: Affine) -> Affine {
    base.translate([0.0, 0.1, 0.0])
        .then_inner(facing)
        .scale([0.3; 3])
}

/// Where an end crystal's model is drawn (`EndCrystalRenderer.submit`).
fn crystal_at(base: Affine) -> Affine {
    base.scale([2.0; 3]).translate([0.0, -0.5, 0.0])
}

/// Moves a part of a wind charge's model (`WindChargeModel.setupAnim`): the two turn
/// against each other.
fn wind_charge_part(name: &str, m: &mut Moved, age: f32) -> bool {
    let turn = age * 16.0 * DEGREES;
    match name {
        "wind" => m.rotation[1] = turn,
        "wind_charge" => m.rotation[1] = -turn,
        _ => {}
    }
    true
}

/// Where primed TNT with so much fuse left is drawn (`TntRenderer.submit`): about its
/// middle, it swells before it goes off.
fn tnt_at(base: Affine, fuse: f32) -> Affine {
    let mut at = base.translate([0.0, 0.5, 0.0]);
    if fuse < 10.0 {
        at = at.scale([1.0 + swell(fuse); 3]);
    }
    at.translate([-0.5; 3])
}

/// Where an armour stand turned so (its yaw) is drawn, so many ticks after it was last
/// struck (`LivingEntityRenderer.submit` with `ArmorStandRenderer.setupRotations`):
/// struck, it wobbles for five ticks.
fn stand_at(base: Affine, y: f32, since_hit: f32) -> Affine {
    let mut at = base.rotate_y((180.0 - y) * DEGREES);
    if since_hit < 5.0 {
        let wobble = mth::sin(f64::from(since_hit / 1.5 * std::f32::consts::PI)) * 3.0;
        at = at.rotate_y(wobble * DEGREES);
    }
    at.scale([-1.0, -1.0, 1.0]).translate([0.0, -1.501, 0.0])
}

/// Moves a part of an armour stand's model, or of a piece of armour on it
/// (`ArmorStandModel.setupAnim`, `ArmorStandArmorModel.setupAnim`); whether it is
/// shown. `own`: of the stand itself, whose arms and plate are shown as its flags say,
/// and which has no hat.
fn stand_part(name: &str, m: &mut Moved, s: &Stand, y: f32, own: bool) -> bool {
    let turn = |m: &mut Moved, part: usize| m.rotation = s.poses[part].map(|d| d * DEGREES);
    match name {
        "head" => turn(m, stand::HEAD),
        "hat" => return !own,
        "body" | "right_body_stick" | "left_body_stick" | "shoulder_stick" => turn(m, stand::BODY),
        "left_arm" => {
            turn(m, stand::LEFT_ARM);
            return !own || s.arms;
        }
        "right_arm" => {
            turn(m, stand::RIGHT_ARM);
            return !own || s.arms;
        }
        "left_leg" => turn(m, stand::LEFT_LEG),
        "right_leg" => turn(m, stand::RIGHT_LEG),
        // The plate stays as the world lies while the stand turns over it.
        "base_plate" => {
            m.rotation[1] = -y * DEGREES;
            return s.plate;
        }
        _ => {}
    }
    true
}

/// Where a hand that is at `on_arm` (its arm's place in the model, itself at `at`)
/// holds things (`ItemInHandLayer.submitArmWithItem`).
fn hand_at(at: Affine, on_arm: Affine, left: bool) -> Affine {
    let side = if left { -1.0 } else { 1.0 };
    at.then_inner(on_arm)
        .rotate_x(-std::f32::consts::FRAC_PI_2)
        .rotate_y(std::f32::consts::PI)
        .translate([side / 16.0, 0.125, -0.625])
}

/// Grows the box `bounds` to hold `p`.
fn include(bounds: &mut Option<([f32; 3], [f32; 3])>, p: [f32; 3]) {
    let (low, high) = bounds.get_or_insert((p, p));
    for i in 0..3 {
        low[i] = low[i].min(p[i]);
        high[i] = high[i].max(p[i]);
    }
}

/// What colours a block's faces of one tint where no biome is asked: as a record's
/// colour.
fn block_tint(table: &BlockTable, (first, count): (u32, u8), index: i32) -> u32 {
    let colour = usize::try_from(index)
        .ok()
        .filter(|i| *i < usize::from(count))
        .map_or(0xFF_FFFF, |i| match table.tints[first as usize + i] {
            BlockTint::Constant(c) => c,
            BlockTint::Biome { hand, .. } => hand,
        });
    record_colour(colour & 0xFF_FFFF)
}

/// How high an end crystal floats, in the blocks of its model (`EndCrystalRenderer.getY`).
fn crystal_y(age: f32) -> f32 {
    let h = mth::sin(f64::from(age * 0.2)) / 2.0 + 0.5;
    (h * h + h) * 0.4 - 1.4
}

/// Moves a part of an end crystal's model (`EndCrystalModel.setupAnim`); whether it is
/// shown.
fn crystal_part(name: &str, m: &mut Moved, age: f32, bottom: bool) -> bool {
    const TILT: f32 = std::f32::consts::FRAC_PI_3;
    const AXIS: [f32; 3] = [
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ];
    let spin = age * 3.0 * DEGREES;
    match name {
        "base" => return bottom,
        "outer_glass" => {
            m.position[1] += crystal_y(age) * 16.0 / 2.0;
            m.then = Affine::IDENTITY.rotate_y(spin).rotate_axis(TILT, AXIS);
        }
        "inner_glass" | "cube" => {
            m.then = Affine::IDENTITY.rotate_axis(TILT, AXIS).rotate_y(spin);
        }
        _ => {}
    }
    true
}

/// An experience orb's colour at an age, as a record's (`ExperienceOrbRenderer`): its
/// red and blue come and go, and it covers half.
fn orb_colour(age: f32) -> u32 {
    let phase = age / 2.0;
    let red = ((mth::sin(f64::from(phase)) + 1.0) * 0.5 * 255.0) as i32 as u32;
    let blue = ((mth::sin(f64::from(phase + 4.188_790_3)) + 1.0) * 0.1 * 255.0) as i32 as u32;
    128 << 24 | (blue & 0xFF) << 16 | 255 << 8 | red & 0xFF
}

/// How an entity is turned between its last two ticks (`getYRot(partialTicks)`,
/// `getXRot`).
fn turned(e: &EntityRecord, partial: f32) -> (f32, f32) {
    if partial == 1.0 {
        (e.y_rot, e.x_rot)
    } else {
        (
            mth::rot_lerp(partial, e.old_rot.0, e.y_rot),
            mth::lerp(partial, e.old_rot.1, e.x_rot),
        )
    }
}

impl BlockEntityRenderer {
    /// Gathers the entities in view that are neither avatars nor mobs, for this frame.
    #[allow(clippy::too_many_arguments)]
    pub fn gather_entities(
        &mut self,
        frame: &Frame,
        terrain: &Terrain,
        table: &BlockTable,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
        (block_atlas, atlas_size): (TextureId, [f32; 2]),
        shown: impl Fn([i32; 3]) -> bool,
    ) {
        let (view, camera) = (seen.view, seen.camera.position);
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let facing = towards(seen.camera.axes());
        // `Entity.getViewScale`.
        let view_scale = (f64::from(seen.view_distance) / 8.0).clamp(1.0, 2.5);
        let axes = seen.camera.axes();
        for e in &frame.entities {
            // Avatars are the players' pass's; of the rest, those with a look are drawn,
            // and any may have a name over it.
            let look = e.look.as_ref();
            if e.avatar.is_some() || look.is_none() && e.name.is_none() {
                continue;
            }
            // What is not a player stands still while the game is frozen.
            let partial = if frame.frozen { 1.0 } else { seen.partial };
            let away: f64 = (0..3).map(|i| (e.position[i] - camera[i]).powi(2)).sum();
            if away.is_nan() || !in_reach(e, look, away, view_scale) {
                continue;
            }
            let here = avatar::position(e, partial);
            let [width, height] = e.size.map(f64::from);
            let low = [here[0] - width / 2.0, here[1], here[2] - width / 2.0];
            let size = [width, height, width];
            let corner = |by: f64, high: f64| -> [f32; 3] {
                std::array::from_fn(|i| {
                    (low[i] + size[i] * high + by - f64::from(view.block[i])) as f32
                })
            };
            // (`getBoundingBoxForCulling`: a trident's box is larger; `shouldRender`: a
            // box of no size is taken as two blocks about its entity.)
            let grow = if matches!(look, Some(Look::Trident { .. })) || width + height == 0.0 {
                2.0
            } else {
                0.5
            };
            let beams = matches!(look, Some(Look::EndCrystal { beam: Some(_), .. }));
            if !(beams || view.sees(corner(-grow, 0.0), corner(grow, 1.0)))
                || !shown(e.position.map(|c| c.floor() as i32))
            {
                continue;
            }
            let eyes = [here[0], here[1] + f64::from(e.eye_height), here[2]];
            let (block, sky) = terrain
                .probe(eyes.map(|c| c.floor() as i32))
                .map_or((0, 15), |p| (p.block_light, p.sky_light));
            let block = if e.flags & shared::ON_FIRE != 0 {
                15
            } else {
                block
            };
            let block = match look {
                Some(Look::Orb { .. }) => (block + 7).min(15),
                Some(Look::Thrown { bright: true, .. }) => 15,
                _ => block,
            };
            let light = record_light(block, sky);
            let from: [f32; 3] = std::array::from_fn(|i| (here[i] - camera[i]) as f32);
            let base = Affine::IDENTITY.translate(from);
            let age = e.age as f32 + partial;
            let usable = |r: &Self, path: &str| {
                r.textures
                    .get(path)
                    .copied()
                    .filter(|t| textures.is_ready(*t))
            };
            if let Some(name) = &e.name {
                let top = [from[0], from[1] + e.size[1], from[2]];
                self.add_name(e.id, name, top, away, (block, sky), axes);
            }
            let Some(look) = look else {
                continue;
            };
            let mut shadow = None;
            match look {
                Look::Item { stack, bob } => {
                    let Some((lowest, highest)) = self.ground_bounds(stack) else {
                        continue;
                    };
                    let lying = item_lying(base, age, *bob, lowest[1]);
                    let seed = stack.item.wrapping_add(stack.c.damage.unwrap_or(0));
                    let mut places = [[0.0; 3]; 5];
                    let mut count = 0;
                    scatter(
                        rendered_amount(stack.count),
                        seed,
                        highest[2] - lowest[2],
                        |at| {
                            places[count] = at;
                            count += 1;
                        },
                    );
                    for at in &places[..count] {
                        let _ = self.add_stack_at(
                            stack,
                            lying.translate(*at),
                            UNHELD,
                            true,
                            light,
                            atlases,
                            textures,
                        );
                    }
                    shadow = Some(SMALL_SHADOW);
                }
                Look::Thrown { stack, scale, .. } => {
                    let at = thrown_at(base, *scale, facing);
                    let _ = self.add_stack_at(stack, at, UNHELD, true, light, atlases, textures);
                }
                Look::Firework { stack, angled, .. } => {
                    let at = rocket_at(base, facing, *angled);
                    let _ = self.add_stack_at(stack, at, UNHELD, true, light, atlases, textures);
                }
                Look::Arrow { tip, shake } => {
                    let path = match tip {
                        Tip::Plain => ARROW,
                        Tip::Tipped => ARROW_TIPPED,
                        Tip::Spectral => ARROW_SPECTRAL,
                    };
                    let Some(texture) = usable(self, path) else {
                        continue;
                    };
                    let at = arrow_at(base, turned(e, partial));
                    // One that has just struck shakes.
                    let wobble = arrow_wobble(*shake as f32 - partial);
                    self.add_model(
                        Model::Arrow,
                        at,
                        (CUTOUT, texture, WHITE, Glint::None),
                        light,
                        |name, m| arrow_part(name, m, wobble),
                    );
                }
                Look::Trident { foil } => {
                    let Some(texture) = usable(self, TRIDENT) else {
                        continue;
                    };
                    let at = trident_at(base, turned(e, partial));
                    let glint =
                        if *foil && self.glint_pictures[1].is_some_and(|t| textures.is_ready(t)) {
                            Glint::Entity
                        } else {
                            Glint::None
                        };
                    self.add_model(
                        Model::Trident,
                        at,
                        (SOLID, texture, WHITE, glint),
                        light,
                        |_, _| true,
                    );
                }
                Look::Orb { icon } => {
                    let Some(texture) = usable(self, ORB) else {
                        continue;
                    };
                    self.add_model(
                        Model::Orb((*icon).min(ORBS - 1)),
                        orb_at(base, facing),
                        (SKIN_SORTED, texture, orb_colour(age), Glint::None),
                        light,
                        |_, _| true,
                    );
                    shadow = Some(SMALL_SHADOW);
                }
                Look::EndCrystal { time, bottom, .. } => {
                    let Some(texture) = usable(self, END_CRYSTAL) else {
                        continue;
                    };
                    let age = *time as f32 + partial;
                    let bottom = *bottom;
                    self.add_model(
                        Model::EndCrystal,
                        crystal_at(base),
                        (CUTOUT_FACES, texture, WHITE, Glint::None),
                        light,
                        |name, m| crystal_part(name, m, age, bottom),
                    );
                    shadow = Some(BLOCK_SHADOW);
                }
                Look::WindCharge => {
                    let Some(texture) = usable(self, WIND_CHARGE) else {
                        continue;
                    };
                    self.add_model(
                        Model::WindCharge,
                        base,
                        (SKIN_SORTED, texture, WHITE, Glint::None),
                        light,
                        |name, m| wind_charge_part(name, m, age),
                    );
                }
                Look::ArmorStand(s) => {
                    let s: &Stand = s;
                    let (y, _) = turned(e, partial);
                    let since_hit = frame.game_time.saturating_sub(s.last_hit) as f32 + partial;
                    let at = stand_at(base, y, since_hit);
                    let model = Model::ArmorStand { small: s.small };
                    // One that is not seen is not drawn, but for what it wears and holds.
                    if e.flags & shared::INVISIBLE == 0
                        && let Some(texture) = usable(self, ARMOR_STAND)
                    {
                        self.add_model(
                            model,
                            at,
                            (CUTOUT_FACES, texture, WHITE, Glint::None),
                            light,
                            |name, m| stand_part(name, m, s, y, true),
                        );
                    }
                    for place in [1, 2, 3, 0] {
                        let piece = Model::StandArmour {
                            small: s.small,
                            piece: place as u8,
                        };
                        self.add_worn(
                            (at, piece),
                            &|name, m| stand_part(name, m, s, y, false),
                            place,
                            &s.worn[place],
                            light,
                            textures,
                        );
                    }
                    for (left, stack) in [(false, &s.held[0]), (true, &s.held[1])] {
                        if stack.is_empty() {
                            continue;
                        }
                        let arm = if left { "left_arm" } else { "right_arm" };
                        let on_arm = self.models.part_transform(model, arm, |name, m| {
                            stand_part(name, m, s, y, true);
                        });
                        let Some(on_arm) = on_arm else {
                            continue;
                        };
                        let how = HeldHow { left, ..UNHELD };
                        let hand = hand_at(at, on_arm, left);
                        let _ = self.add_held_at(stack, hand, how, light, atlases, textures);
                    }
                }
                Look::Tnt { fuse, state } => {
                    let Some((id, mesh)) = self.block_mesh(*state, MODEL_SEED, table, atlas_size)
                    else {
                        continue;
                    };
                    let fuse = *fuse as f32 - partial + 1.0;
                    let light = light | if flashes(fuse) { FLASH } else { 0 };
                    let tints = table.state(*state).tints;
                    self.add_item(
                        id,
                        &mesh,
                        tnt_at(base, fuse),
                        |tint| block_tint(table, tints, tint),
                        light,
                        Glint::None,
                        atlases,
                        textures,
                    );
                    shadow = Some(BLOCK_SHADOW);
                }
                Look::FallingBlock { state, start } => {
                    // Not where the level has that very block (as it starts to fall,
                    // and as it has landed).
                    let stands = e.position.map(|c| c.floor() as i32);
                    let info = table.state(*state);
                    if terrain
                        .probe(stands)
                        .is_some_and(|p| u32::from(p.block) == *state)
                        || info.flags & StateInfo::DRAWN == 0
                    {
                        continue;
                    }
                    let seed = ruthenium_sim::blocks::seed(start[0], start[1], start[2]);
                    let Some((id, mesh)) = self.block_mesh(*state, seed, table, atlas_size) else {
                        continue;
                    };
                    // Lit where its top is, and by itself.
                    let top = [e.position[0], e.position[1] + height, e.position[2]];
                    let (block, sky) = terrain
                        .probe(top.map(|c| c.floor() as i32))
                        .map_or((0, 15), |p| (p.block_light, p.sky_light));
                    let light = record_light(block.max(info.light_emission), sky) | AS_BLOCK;
                    let tints = info.tints;
                    self.add_item(
                        id,
                        &mesh,
                        base.translate([-0.5, 0.0, -0.5]),
                        |tint| block_tint(table, tints, tint),
                        light,
                        Glint::None,
                        atlases,
                        textures,
                    );
                    shadow = Some(BLOCK_SHADOW);
                }
            }
            self.stats.entities += 1;
            if let Some((radius, strength)) = shadow
                && e.flags & shared::INVISIBLE == 0
            {
                self.add_shadow(
                    here, from, radius, strength, away, frame, terrain, table, seen,
                );
            }
        }
    }

    /// The model of a block state made into an item's, and the number it is kept under:
    /// the parts the state is drawn from with `seed`, all their faces. Nothing when no
    /// more are kept.
    fn block_mesh(
        &mut self,
        state: u32,
        seed: i64,
        table: &BlockTable,
        atlas_size: [f32; 2],
    ) -> Option<(u32, Arc<ItemMesh>)> {
        let mut parts = Vec::new();
        table.models.parts(state, seed, &mut parts);
        // Which parts they are says which model it is (FNV-1a over where they are).
        let mut key = 0xcbf2_9ce4_8422_2325u64;
        for part in &parts {
            for byte in (std::ptr::from_ref(*part) as usize).to_le_bytes() {
                key = (key ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        if let Some(id) = self.block_mesh_ids.get(&key) {
            return self.block_meshes.get(id).map(|m| (*id, m.clone()));
        }
        if self.block_meshes.len() >= KEPT_BLOCK_MESHES {
            return None;
        }
        let mut quads: Vec<(bool, i32, ItemQuad)> = parts
            .iter()
            .flat_map(|p| p.all())
            .map(|q| {
                let quad = ItemQuad {
                    positions: q.positions,
                    uvs: q.uvs.map(|[u, v]| [u / atlas_size[0], v / atlas_size[1]]),
                    direction: q.direction,
                };
                (q.layer == Layer::Translucent, q.tint_index, quad)
            })
            .collect();
        quads.sort_by_key(|(translucent, tint, _)| (*translucent, *tint));
        let mut mesh = ItemMesh::default();
        for (translucent, tint_index, quad) in quads {
            match mesh.runs.last_mut() {
                Some(run) if (run.translucent, run.tint_index) == (translucent, tint_index) => {
                    run.count += 1;
                }
                _ => mesh.runs.push(Run {
                    block_atlas: true,
                    translucent,
                    tint_index,
                    first: mesh.quads.len() as u32,
                    count: 1,
                }),
            }
            mesh.quads.push(quad);
        }
        let id = BLOCK_MESH | self.block_meshes.len() as u32;
        let mesh = Arc::new(mesh);
        self.block_mesh_ids.insert(key, id);
        self.block_meshes.insert(id, mesh.clone());
        Some((id, mesh))
    }

    /// Adds a model's parts, posed by `moves`, as `drawn` says: the layer, the picture,
    /// the colour and what glints over them.
    fn add_model(
        &mut self,
        model: Model,
        at: Affine,
        (layer, texture, colour, glint): (u8, TextureId, u32, Glint),
        light: u32,
        moves: impl FnMut(&str, &mut Moved) -> bool,
    ) {
        let first = self.instances.len();
        self.parts.clear();
        self.models.draw_by(model, &mut self.parts, moves);
        for p in &self.parts {
            self.instances.push(Instance {
                batch: (layer, 0, p.first_quad),
                quads: p.quads,
                transform: at.then_inner(p.transform),
                light,
                colour,
                texture,
                hurt: false,
                glint,
                source: 0,
            });
        }
        self.sort(first, layer);
    }

    /// The box around a stack's models as they lie on the ground, in the item's own
    /// space (`ItemStackRenderState.getModelBoundingBox`): its lowest and highest
    /// corners. Nothing for a stack that has no model.
    fn ground_bounds(&mut self, stack: &Stack) -> Option<([f32; 3], [f32; 3])> {
        let id = stack
            .c
            .item_model
            .as_deref()
            .filter(|_| !stack.is_empty())?;
        let items = self.items.take()?;
        let has = |name: &str, _ignore_default: bool| has_component(stack, name);
        let held = held(stack, UNHELD, true, &has);
        let mut bounds: Option<([f32; 3], [f32; 3])> = None;
        let mut include = |p: [f32; 3]| include(&mut bounds, p);
        let mut any = false;
        let (models, parts) = (&self.models, &mut self.parts);
        items.resolve_each(id, &held, &mut |leaf| {
            any = true;
            let (mesh, transformation, special) = match leaf {
                Drawn::Model {
                    mesh,
                    transformation,
                    ..
                } => (mesh, transformation, None),
                Drawn::Special {
                    base,
                    transformation,
                    special,
                    ..
                } => (base, transformation, Some(special)),
            };
            let Some(model) = items.mesh(mesh) else {
                return;
            };
            let placed = place_item(Affine::IDENTITY, model.ground, false)
                .then_inner(Affine(*transformation));
            match special {
                None => {
                    for quad in &model.quads {
                        for p in quad.positions {
                            include(placed.point(p));
                        }
                    }
                }
                // The game's own model of it, as [`Self::add_special`] places it.
                Some(special) => {
                    let model = match special {
                        Special::Shield => Model::Shield,
                        Special::Trident => Model::Trident,
                        Special::Other => return,
                    };
                    parts.clear();
                    models.draw(model, Pose::Rest, parts);
                    for part in parts.iter() {
                        let to = placed.then_inner(part.transform);
                        let quads =
                            part.first_quad as usize..(part.first_quad + part.quads) as usize;
                        for face in &models.quads()[quads] {
                            for [x, y, z, ..] in face.corners {
                                include(to.point([x / 16.0, y / 16.0, z / 16.0]));
                            }
                        }
                    }
                }
            }
        });
        self.items = Some(items);
        // (A model without a corner is a box of no size at the origin.)
        any.then(|| bounds.unwrap_or(([0.0; 3], [0.0; 3])))
    }

    /// Adds the shadow of an entity at `here` (`from` the camera), as the players' are
    /// added (`EntityRenderer.extractShadow`).
    #[allow(clippy::too_many_arguments)]
    fn add_shadow(
        &mut self,
        here: [f64; 3],
        from: [f32; 3],
        radius: f32,
        strength: f32,
        away: f64,
        frame: &Frame,
        terrain: &Terrain,
        table: &BlockTable,
        seen: &PlayerView<'_>,
    ) {
        if !self.show_shadows || self.shadow_picture.is_none() {
            return;
        }
        let ground = |pos: [i32; 3]| {
            let below = terrain.probe([pos[0], pos[1] - 1, pos[2]])?;
            let bounds = table.shadow_ground(u32::from(below.block))?;
            let over = terrain.probe(pos)?;
            let sky = i32::from(over.sky_light) - seen.sky_darken;
            Some(Ground {
                bounds,
                light: sky.max(i32::from(over.block_light)),
            })
        };
        self.pieces.clear();
        shadow::pieces(
            here,
            radius,
            shadow::power(away, strength),
            frame.environment.ambient_light,
            ground,
            &mut self.pieces,
        );
        let room = MAX_SHADOW_PIECES.saturating_sub(self.shadows.len());
        self.stats.overflowed += self.pieces.len().saturating_sub(room) as u64;
        self.shadows
            .extend(self.pieces.iter().take(room).map(|&piece| ShadowRun {
                origin: from,
                radius: radius.min(32.0),
                piece,
            }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(size: [f32; 2], age: i32) -> EntityRecord {
        EntityRecord {
            id: 1,
            uuid: 0,
            entity_type: 0,
            position: [0.0; 3],
            old_position: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            old_rot: (0.0, 0.0),
            on_ground: false,
            pose: 0,
            baby: false,
            age,
            size,
            eye_height: 0.0,
            flags: 0,
            vehicle: None,
            look: None,
            avatar: None,
            name: None,
        }
    }

    #[test]
    fn each_kind_is_drawn_from_as_far_as_the_games() {
        let orb = Look::Orb { icon: 0 };
        // A box of half a block: 32 blocks, more with a longer view.
        let e = record([0.5, 0.5], 10);
        assert!(in_reach(&e, Some(&orb), 31.9 * 31.9, 1.0));
        assert!(!in_reach(&e, Some(&orb), 32.0 * 32.0, 1.0));
        assert!(in_reach(&e, Some(&orb), 79.9 * 79.9, 2.5));
        // Arrows ten times as far.
        let arrow = Look::Arrow {
            tip: Tip::Plain,
            shake: 0,
        };
        assert!(in_reach(&e, Some(&arrow), 319.0 * 319.0, 1.0));
        assert!(!in_reach(&e, Some(&arrow), 320.0 * 320.0, 1.0));
        // Thrown things four times as far whatever the view, and not in the face of
        // who threw them.
        let thrown = Look::Thrown {
            stack: Stack::empty(),
            scale: 1.0,
            bright: false,
        };
        let e = record([0.25, 0.25], 10);
        assert!(in_reach(&e, Some(&thrown), 63.9 * 63.9, 2.5));
        assert!(!in_reach(&e, Some(&thrown), 64.0 * 64.0, 2.5));
        assert!(!in_reach(
            &record([0.25, 0.25], 1),
            Some(&thrown),
            12.0,
            1.0
        ));
        assert!(in_reach(
            &record([0.25, 0.25], 1),
            Some(&thrown),
            12.25,
            1.0
        ));
        assert!(in_reach(&record([0.25, 0.25], 2), Some(&thrown), 12.0, 1.0));
        // A rocket on its player's back is not drawn; a crystal with a beam always is.
        let rocket = |attached| Look::Firework {
            stack: Stack::empty(),
            angled: false,
            attached,
        };
        assert!(in_reach(&e, Some(&rocket(false)), 4095.0, 1.0));
        assert!(!in_reach(&e, Some(&rocket(false)), 4096.0, 1.0));
        assert!(!in_reach(&e, Some(&rocket(true)), 1.0, 1.0));
        let crystal = |beam| Look::EndCrystal {
            time: 0,
            bottom: true,
            beam,
        };
        let large = record([2.0, 2.0], 5);
        assert!(!in_reach(&large, Some(&crystal(None)), 1.0e6, 1.0));
        assert!(in_reach(&large, Some(&crystal(Some([0; 3]))), 1.0e6, 1.0));
        // An armour stand four times as far as its box says, whatever the view; a
        // marker, which has no box, from 256 blocks.
        let stand = Look::ArmorStand(Default::default());
        let tall = record([0.5, 1.975], 5);
        let reach = (0.5 + 1.975 + 0.5) / 3.0 * 4.0 * 64.0;
        assert!(in_reach(
            &tall,
            Some(&stand),
            (reach - 0.1) * (reach - 0.1),
            2.5
        ));
        assert!(!in_reach(
            &tall,
            Some(&stand),
            (reach + 0.1) * (reach + 0.1),
            2.5
        ));
        let marker = record([0.0, 0.0], 5);
        assert!(in_reach(&marker, Some(&stand), 255.0 * 255.0, 1.0));
        assert!(!in_reach(&marker, Some(&stand), 256.0 * 256.0, 1.0));
        // One that only has a name over it: as far as its box says.
        assert!(in_reach(&large, None, 127.0 * 127.0, 1.0));
        assert!(!in_reach(&large, None, 128.0 * 128.0, 1.0));
    }

    use std::collections::BTreeMap;

    use ruthenium_prepare::exporters::ModelPart as LayerPart;

    use super::super::entity_golden as golden;
    use crate::terrain::CameraPose;

    /// The models with the game's parts where they rest, and no faces.
    fn models() -> ModelSet {
        fn build(model: &str, path: &str) -> LayerPart {
            let rest = |p: &&(&str, &str, [f32; 9])| p.0 == model;
            let (_, _, n) = golden::REST
                .iter()
                .filter(rest)
                .find(|p| p.1 == path)
                .expect("the part is listed");
            let children = golden::REST
                .iter()
                .filter(rest)
                .filter(|p| {
                    p.1.strip_prefix(path)
                        .and_then(|below| below.strip_prefix('/'))
                        .is_some_and(|name| !name.contains('/'))
                })
                .map(|p| {
                    let name = p.1.rsplit('/').next().unwrap_or_default();
                    (name.to_owned(), build(model, p.1))
                })
                .collect();
            LayerPart {
                position: [n[0], n[1], n[2]],
                rotation: [n[3], n[4], n[5]],
                scale: [n[6], n[7], n[8]],
                faces: Vec::new(),
                children,
            }
        }
        let empty = LayerPart {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            faces: Vec::new(),
            children: Vec::new(),
        };
        let mut layers = BTreeMap::new();
        for m in Model::ALL {
            layers.insert(m.layer().to_owned(), empty.clone());
        }
        // Those the game's tool listed, by the layers' own names.
        for (layer, path, _) in golden::REST {
            if path.is_empty() {
                assert!(layers.contains_key(*layer), "{layer} is a model here");
                layers.insert((*layer).to_owned(), build(layer, ""));
            }
        }
        ModelSet::new(&layers.into_iter().collect()).unwrap()
    }

    fn close(got: Affine, want: &[f32; 12], what: &str) {
        for (i, (g, w)) in got.0.as_flattened().iter().zip(want).enumerate() {
            assert!(
                (g - w).abs() < 2e-4,
                "{what}: {i}: {g} is not {w}\n{got:?}\n{want:?}"
            );
        }
    }

    /// A posed model's parts against the game's, each found by the last name of its path.
    fn parts_are(
        set: &ModelSet,
        model: Model,
        at: Affine,
        want: golden::Parts,
        what: &str,
        mut moves: impl FnMut(&str, &mut Moved),
    ) {
        assert!(!want.is_empty(), "{what}");
        for (path, rows) in want {
            let name = path.rsplit('/').next().unwrap_or_default();
            let part = set
                .part_transform(model, name, &mut moves)
                .unwrap_or_else(|| panic!("{what}: no part {name}"));
            close(at.then_inner(part), rows, &format!("{what} {path}"));
        }
    }

    fn facing(yaw: f32, pitch: f32) -> Affine {
        towards(
            CameraPose {
                position: [0.0; 3],
                y_rot: yaw,
                x_rot: pitch,
                fov: 70.0,
            }
            .axes(),
        )
    }

    fn placing(n: &[f32; 9]) -> Option<ItemTransform> {
        Some(ItemTransform {
            rotation: [n[0], n[1], n[2]],
            translation: [n[3], n[4], n[5]],
            scale: [n[6], n[7], n[8]],
        })
    }

    #[test]
    fn arrows_tridents_crystals_and_wind_charges_are_posed_as_the_games() {
        let set = models();
        let i = Affine::IDENTITY;
        for (n, ([y, x, shake], want)) in golden::ARROWS.iter().enumerate() {
            let wobble = arrow_wobble(*shake);
            parts_are(
                &set,
                Model::Arrow,
                arrow_at(i, (*y, *x)),
                want,
                &format!("arrow {n}"),
                |name, m| {
                    arrow_part(name, m, wobble);
                },
            );
        }
        for (n, ([y, x], want)) in golden::TRIDENTS.iter().enumerate() {
            parts_are(
                &set,
                Model::Trident,
                trident_at(i, (*y, *x)),
                want,
                &format!("trident {n}"),
                |_, _| {},
            );
        }
        for (n, (age, want)) in golden::CRYSTALS.iter().enumerate() {
            parts_are(
                &set,
                Model::EndCrystal,
                crystal_at(i),
                want,
                &format!("crystal {n}"),
                |name, m| {
                    crystal_part(name, m, *age, true);
                },
            );
        }
        for (n, (age, want)) in golden::WIND_CHARGES.iter().enumerate() {
            parts_are(
                &set,
                Model::WindCharge,
                i,
                want,
                &format!("wind charge {n}"),
                |name, m| {
                    wind_charge_part(name, m, *age);
                },
            );
        }
    }

    #[test]
    fn armour_stands_their_armour_and_their_hands_are_posed_as_the_games() {
        let set = models();
        for (n, ([yaw, since_hit, small], poses, own, armour, hands)) in
            golden::STANDS.iter().enumerate()
        {
            let s = Stand {
                small: *small == 1.0,
                arms: true,
                poses: *poses,
                ..Stand::default()
            };
            let at = stand_at(Affine::IDENTITY, *yaw, *since_hit);
            let model = Model::ArmorStand { small: s.small };
            parts_are(&set, model, at, own, &format!("stand {n}"), |name, m| {
                stand_part(name, m, &s, *yaw, true);
            });
            for (piece, want) in armour.iter().enumerate() {
                let model = Model::StandArmour {
                    small: s.small,
                    piece: piece as u8,
                };
                parts_are(
                    &set,
                    model,
                    at,
                    want,
                    &format!("stand {n}, armour {piece}"),
                    |name, m| {
                        stand_part(name, m, &s, *yaw, false);
                    },
                );
            }
            for (arm, want) in ["right_arm", "left_arm"].iter().zip(hands) {
                let on_arm = set
                    .part_transform(model, arm, |name, m| {
                        stand_part(name, m, &s, *yaw, true);
                    })
                    .unwrap();
                close(at.then_inner(on_arm), want, &format!("stand {n}, {arm}"));
            }
        }
    }

    #[test]
    fn an_armour_stand_shows_what_its_flags_say() {
        let mut m = Moved {
            position: [0.0; 3],
            rotation: [0.0; 3],
            then: Affine::IDENTITY,
        };
        let bare = Stand::default();
        let shown = |s: &Stand, name: &str, own: bool| {
            let mut m = m;
            stand_part(name, &mut m, s, 0.0, own)
        };
        // Its own model: no hat, no arms unless it shows them, a plate unless it has none.
        assert!(!shown(&bare, "hat", true));
        assert!(!shown(&bare, "left_arm", true) && !shown(&bare, "right_arm", true));
        assert!(shown(&bare, "base_plate", true) && shown(&bare, "head", true));
        let other = Stand {
            arms: true,
            plate: false,
            ..Stand::default()
        };
        assert!(shown(&other, "left_arm", true) && shown(&other, "right_arm", true));
        assert!(!shown(&other, "base_plate", true));
        // Armour on it is whole whatever the stand shows of itself.
        assert!(shown(&bare, "hat", false) && shown(&bare, "right_arm", false));
        assert!(shown(&bare, "left_arm", false));
        // The plate turns against the stand, by its yaw.
        stand_part("base_plate", &mut m, &bare, 90.0, true);
        assert_eq!(m.rotation, [0.0, -90.0 * DEGREES, 0.0]);
        // A hand holds things at its side of the arm.
        let right = hand_at(Affine::IDENTITY, Affine::IDENTITY, false).point([0.0; 3]);
        let left = hand_at(Affine::IDENTITY, Affine::IDENTITY, true).point([0.0; 3]);
        // (A sixteenth to its side, an eighth along the arm's turn, five eighths down it.)
        for (got, want) in right.iter().zip([-0.0625, 0.625, -0.125]) {
            assert!((got - want).abs() < 1e-6, "{right:?}");
        }
        assert!(right[0] < -0.06 && left[0] > 0.06);
        for i in 0..3 {
            let mirrored = if i == 0 { -left[i] } else { left[i] };
            assert!((right[i] - mirrored).abs() < 1e-6, "{right:?} {left:?}");
        }
    }

    #[test]
    fn orbs_are_the_games_square_in_its_colour() {
        let set = models();
        for (n, ([age, icon, yaw, pitch], colour, corners)) in golden::ORBS.iter().enumerate() {
            let c = orb_colour(*age).to_le_bytes();
            assert_eq!(c, *colour, "orb {n}");
            let at = orb_at(Affine::IDENTITY, facing(*yaw, *pitch));
            let mut parts = Vec::new();
            set.draw(Model::Orb(*icon as u8), Pose::Rest, &mut parts);
            assert_eq!((parts.len(), parts[0].quads), (1, 1));
            let quad = &set.quads()[parts[0].first_quad as usize];
            for (ours, theirs) in quad.corners.iter().zip(corners) {
                let [x, y, z, u, v] = *ours;
                let p = at
                    .then_inner(parts[0].transform)
                    .point([x / 16.0, y / 16.0, z / 16.0]);
                for (g, w) in p.iter().chain(&[u, v]).zip(theirs) {
                    assert!(
                        (g - w).abs() < 2e-4,
                        "orb {n}: {p:?} {u} {v} is not {theirs:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn items_lie_fly_and_face_the_camera_as_the_games() {
        for (n, ([age, bob, count, seed], ground, corners, want)) in
            golden::ITEMS.iter().enumerate()
        {
            let ground = placing(ground);
            let placed = place_item(Affine::IDENTITY, ground, false);
            let mut bounds = None;
            for p in *corners {
                include(&mut bounds, placed.point(*p));
            }
            let (low, high) = bounds.unwrap();
            let lying = item_lying(Affine::IDENTITY, *age, *bob, low[1]);
            let mut ours = Vec::new();
            scatter(*count as usize, *seed as i32, high[2] - low[2], |at| {
                ours.push(place_item(lying.translate(at), ground, false));
            });
            assert_eq!(ours.len(), want.len(), "item {n}");
            for (k, (got, rows)) in ours.iter().zip(*want).enumerate() {
                close(*got, rows, &format!("item {n}, the {k}th of its stack"));
            }
        }
        for (n, ([scale, yaw, pitch], ground, want)) in golden::THROWN.iter().enumerate() {
            let at = thrown_at(Affine::IDENTITY, *scale, facing(*yaw, *pitch));
            close(
                place_item(at, placing(ground), false),
                want,
                &format!("thrown {n}"),
            );
        }
        for (n, ([angled, yaw, pitch], ground, want)) in golden::ROCKETS.iter().enumerate() {
            let at = rocket_at(Affine::IDENTITY, facing(*yaw, *pitch), *angled == 1.0);
            close(
                place_item(at, placing(ground), false),
                want,
                &format!("rocket {n}"),
            );
        }
    }

    #[test]
    fn primed_tnt_swells_and_flashes_as_the_games() {
        for (fuse, swollen, lit) in golden::TNT {
            assert_eq!(
                (swell(*fuse), flashes(*fuse)),
                (*swollen, *lit),
                "fuse {fuse}"
            );
        }
        // About its middle: its middle stays where it is however large it is.
        for fuse in [80.0, 5.0, 0.0] {
            let middle = tnt_at(Affine::IDENTITY, fuse).point([0.5; 3]);
            assert_eq!(middle, [0.0, 0.5, 0.0]);
        }
    }

    #[test]
    fn primed_tnt_swells_and_flashes_before_it_goes_off() {
        assert_eq!(swell(10.0), 0.0);
        assert_eq!(swell(40.0), 0.0);
        assert_eq!(swell(5.0), 0.5f32.powi(4) * 0.3);
        assert_eq!(swell(0.0), 0.3);
        assert_eq!(swell(-3.0), 0.3);
        // White for five ticks, itself for five; never once its fuse is out.
        let lit = [80.0, 79.5, 75.0, 74.9, 70.0, 4.9, 0.0, -0.5].map(flashes);
        assert_eq!(lit, [true, false, false, true, true, true, true, false]);
    }

    #[test]
    fn stacks_are_drawn_as_a_few_items() {
        let amounts = [0, 1, 2, 16, 17, 32, 33, 48, 49, 64, 99].map(rendered_amount);
        assert_eq!(amounts, [1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 5]);
    }

    #[test]
    fn flat_items_lie_behind_each_other_about_their_middle() {
        let mut places = Vec::new();
        scatter(3, 7, 0.03125, |p| places.push(p));
        let step = 0.03125 * 1.5;
        assert_eq!(places.len(), 3);
        assert_eq!(places[0], [0.0, 0.0, -step]);
        for (i, p) in places.iter().enumerate() {
            assert!((p[2] - (i as f32 - 1.0) * step).abs() < 1e-6, "{p:?}");
            assert!(
                p[0].abs() <= APART * 0.5 && p[1].abs() <= APART * 0.5,
                "{p:?}"
            );
        }
        // The same stack lies the same way every frame.
        let mut again = Vec::new();
        scatter(3, 7, 0.03125, |p| again.push(p));
        assert_eq!(places, again);
    }

    #[test]
    fn thick_items_are_scattered_about_the_first() {
        let mut places = Vec::new();
        scatter(5, 1, 0.5, |p| places.push(p));
        assert_eq!(places.len(), 5);
        assert_eq!(places[0], [0.0; 3]);
        assert!(
            places[1..]
                .iter()
                .all(|p| p.iter().all(|c| c.abs() <= APART))
        );
        assert!(places[1..].iter().any(|p| p[2] != 0.0));
    }

    #[test]
    fn a_model_turned_to_the_camera_shows_it_its_front() {
        // Looking south (along z): the model's right is the camera's (west), and its
        // z comes towards the eye.
        let axes = [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let t = towards(axes);
        assert_eq!(t.point([1.0, 0.0, 0.0]), [-1.0, 0.0, 0.0]);
        assert_eq!(t.point([0.0, 1.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(t.point([0.0, 0.0, 1.0]), [0.0, 0.0, -1.0]);
    }

    #[test]
    fn a_crystal_floats_between_its_bounds() {
        let ys: Vec<f32> = (0..200).map(|t| crystal_y(t as f32 * 0.37)).collect();
        let (low, high) = ys
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(*y), h.max(*y)));
        assert!((-1.4..-1.39).contains(&low), "{low}");
        assert!((-0.61..=-0.6).contains(&high), "{high}");
    }

    #[test]
    fn a_crystals_slab_is_shown_as_the_server_says() {
        let mut m = Moved {
            position: [0.0; 3],
            rotation: [0.0; 3],
            then: Affine::IDENTITY,
        };
        assert!(crystal_part("base", &mut m, 3.0, true));
        assert!(!crystal_part("base", &mut m, 3.0, false));
        assert_eq!(m.then, Affine::IDENTITY);
        assert!(crystal_part("outer_glass", &mut m, 3.0, false));
        assert_eq!(m.position[1], crystal_y(3.0) * 8.0);
        assert_ne!(m.then, Affine::IDENTITY);
    }

    #[test]
    fn an_orb_is_green_and_covers_half() {
        for age in [0.0, 1.5, 7.0, 100.25] {
            let c = orb_colour(age);
            assert_eq!(c >> 24, 128);
            assert_eq!(c >> 8 & 0xFF, 255);
            assert!(c >> 16 & 0xFF <= 51, "blue is a fifth at most");
        }
        // At age 0 its red is a half.
        assert_eq!(orb_colour(0.0) & 0xFF, 127);
    }

    #[test]
    fn an_entity_is_turned_between_its_ticks() {
        let mut e = record([0.5, 0.5], 3);
        e.old_rot = (350.0, 10.0);
        e.y_rot = 10.0;
        e.x_rot = 30.0;
        assert_eq!(turned(&e, 1.0), (10.0, 30.0));
        // The short way round.
        assert_eq!(turned(&e, 0.5), (360.0, 20.0));
    }
}
