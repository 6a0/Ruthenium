//! Entities that are not avatars: non-living entities (`ItemEntityRenderer`,
//! `ThrownItemRenderer`, `FireworkEntityRenderer`, `ArrowRenderer`, `ThrownTridentRenderer`,
//! `ExperienceOrbRenderer`, `EndCrystalRenderer`, `WindChargeRenderer`,
//! `FishingHookRenderer`, `LlamaSpitRenderer` and `ShulkerBulletRenderer` (via
//! [`super::spit_bullet`]), `ItemFrameRenderer`, `PaintingRenderer`, `DisplayRenderer`,
//! `ArmorStandRenderer`, `TntRenderer`, `FallingBlockRenderer`), boats and minecarts (via
//! [`super::vehicles`]) and living mobs (via [`super::mobs`]).

use ruthenium_assets::item::{ItemQuad, Run};
use ruthenium_assets::model::{BakedQuad, Layer};
use ruthenium_javamath::mth;
use ruthenium_javamath::random::JavaRandom;
use ruthenium_sim::blocks::offset as block_offset;
use ruthenium_sim::entity::look::{
    DisplayState, DisplaySub, Look, Stand, Tip, argb_lerp, shared, stand, text_display,
};
use ruthenium_sim::environment::CardinalLight;
use ruthenium_sim::scene::EntityRecord;

use super::display_block::display_light;
#[cfg(test)]
use super::display_block::display_models;
use super::*;
use crate::block_entity::model::{Moved, ORBS};
use crate::terrain::BiomeTints;
use crate::terrain::mesher::STEPS;
use crate::terrain::smooth::{self, Cell, Face};
use crate::terrain::table::{StateInfo, Tint as BlockTint};

/// The pictures these entities need, by their path below `textures/entity`.
pub(super) const TEXTURES: [&str; 9] = [
    ARROW,
    ARROW_TIPPED,
    ARROW_SPECTRAL,
    END_CRYSTAL,
    END_CRYSTAL_BEAM,
    ORB,
    WIND_CHARGE,
    ARMOR_STAND,
    FISHING_HOOK,
];
const ARMOR_STAND: &str = "armorstand/armorstand";
const ARROW: &str = "projectiles/arrow";
const ARROW_TIPPED: &str = "projectiles/arrow_tipped";
const ARROW_SPECTRAL: &str = "projectiles/arrow_spectral";
const END_CRYSTAL: &str = "end_crystal/end_crystal";
const END_CRYSTAL_BEAM: &str = "end_crystal/end_crystal_beam";
const ORB: &str = "experience/experience_orb";
const WIND_CHARGE: &str = "projectiles/wind_charge";
const FISHING_HOOK: &str = "fishing/fishing_hook";

pub(super) const DEGREES: f32 = std::f32::consts::PI / 180.0;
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

/// A part's light says that it flashes white, that its faces are shaded as a block's, or
/// that directional shading is skipped (`model.vert`).
pub(super) const FLASH: u32 = 1 << 16;
const AS_BLOCK: u32 = 1 << 17;
pub(super) const UNSHADED: u32 = 1 << 18;
/// The numbers blocks' models are kept under among the items' models have this bit.
const BLOCK_MESH: u32 = 1 << 31;
/// Blocks' models kept at most.
const KEPT_BLOCK_MESHES: usize = 1024;
/// The seed primed TNT's model is picked by (`BlockModelResolver.MODEL_SEED`).
const MODEL_SEED: i64 = 42;

/// How much larger primed TNT is in its last ten ticks (`TntRenderer.getSwellAmount`).
pub(super) fn swell(fuse: f32) -> f32 {
    let g = (1.0 - fuse / 10.0).clamp(0.0, 1.0);
    let g = g * g;
    g * g * 0.3
}

/// Whether primed TNT is white now (`TntRenderer.isLit`): five ticks in ten.
pub(super) fn flashes(fuse: f32) -> bool {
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
        Some(Look::FishingHook { .. }) => away < 4096.0,
        Some(Look::ShulkerBullet) => away < 16384.0,
        Some(Look::ItemFrame { .. }) => within(16.0 * 64.0 * view_scale),
        Some(Look::Painting { width, height, .. }) => {
            let size = (f64::from(*width) + f64::from(*height) + 0.0625) / 3.0;
            within(size * 64.0 * view_scale)
        }
        Some(Look::Display(d)) => within(f64::from(d.view_range) * 64.0 * view_scale),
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

/// How far above the ground an item that lies on it is drawn (the Item Physics module),
/// so that its underside does not flicker with the ground's top.
const SETTLED_CLEAR: f32 = 1.0 / 64.0;

/// Where a stack on the ground is drawn with the Item Physics module on, drawn only (its
/// place is the server's): turned by `turn` (where it takes the item's own x, y and z,
/// [`tumble::columns`]) about the middle of its pile, all its copies as one (`places`,
/// [`scatter`]'s), and its lowest point, of whichever copy, just clear of the ground at
/// `base` (where the entity stands), as it rolls and as it lies. `bounds` is its model's
/// lowest and highest corners in the item's own space, `outline` the points of it that
/// can be lowest (a flat picture's edges, not the corners of its frame where nothing is
/// drawn; none: the corners of `bounds`). Each copy is drawn at this translated by its
/// place.
fn item_tumbled(
    base: Affine,
    turn: [[f32; 3]; 3],
    (lowest, highest): ([f32; 3], [f32; 3]),
    outline: &[[f32; 3]],
    places: &[[f32; 3]],
) -> Affine {
    let mut pile = None;
    for at in places {
        include(&mut pile, std::array::from_fn(|i| lowest[i] + at[i]));
        include(&mut pile, std::array::from_fn(|i| highest[i] + at[i]));
    }
    let Some((low, high)) = pile else {
        return base;
    };
    let middle: [f32; 3] = std::array::from_fn(|i| (low[i] + high[i]) / 2.0);
    let turned = Affine::basis(turn[0], turn[1], turn[2]);
    // How high a point of the item's own space is, turned: the lowest of the model's,
    // and of the copies' places about the middle.
    let height = |p: [f32; 3]| turn[0][1] * p[0] + turn[1][1] * p[1] + turn[2][1] * p[2];
    let model = if outline.is_empty() {
        (0..8)
            .map(|corner: u32| {
                height(std::array::from_fn(|i| {
                    if corner >> i & 1 == 0 {
                        lowest[i]
                    } else {
                        highest[i]
                    }
                }))
            })
            .fold(f32::MAX, f32::min)
    } else {
        outline.iter().map(|p| height(*p)).fold(f32::MAX, f32::min)
    };
    let pile = places
        .iter()
        .map(|at| height(std::array::from_fn(|i| at[i] - middle[i])))
        .fold(f32::MAX, f32::min);
    let bottom = model + pile;
    base.translate([0.0, SETTLED_CLEAR - bottom, 0.0])
        .then_inner(turned)
        .translate(middle.map(|c| -c))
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
pub(super) fn stand_at(base: Affine, y: f32, since_hit: f32) -> Affine {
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
pub(super) fn stand_part(name: &str, m: &mut Moved, s: &Stand, y: f32, own: bool) -> bool {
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
pub(super) fn hand_at(at: Affine, on_arm: Affine, left: bool) -> Affine {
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

/// How an end crystal's healing beam is placed and shaped
/// (`EnderDragonRenderer.submitCrystalBeams`): an 8-sided tapered cone from
/// `beam_target + (0, 2, 0)` (narrow, opaque black) to `crystal + (0, 2 + crystal_y, 0)`
/// (wide, white shaded by local normal `(0, -1, 0)`), with scrolling repeating V.
#[allow(clippy::too_many_arguments)]
fn crystal_beam_quads(
    crystal: [f64; 3],
    target: [i32; 3],
    camera: [f64; 3],
    age: f32,
    light: u16,
    cardinal: CardinalLight,
    texture: TextureId,
    out: &mut Vec<LitQuad>,
) {
    let target_center = [
        f64::from(target[0]) + 0.5,
        f64::from(target[1]) + 0.5,
        f64::from(target[2]) + 0.5,
    ];
    let dx = (crystal[0] - target_center[0]) as f32;
    let dy = (crystal[1] - target_center[1]) as f32 + crystal_y(age);
    let dz = (crystal[2] - target_center[2]) as f32;
    let horiz = (dx * dx + dz * dz).sqrt();
    let length = (dx * dx + dy * dy + dz * dz).sqrt();
    if length <= 1.0e-5 {
        return;
    }
    let at = Affine::IDENTITY
        .translate([
            (target_center[0] - camera[0]) as f32,
            (target_center[1] - camera[1]) as f32 + 2.0,
            (target_center[2] - camera[2]) as f32,
        ])
        .rotate_y(-dz.atan2(dx) - std::f32::consts::FRAC_PI_2)
        .rotate_x(-horiz.atan2(dy) - std::f32::consts::FRAC_PI_2);
    // Transform local normal `(0, -1, 0)` through `at`'s rotation to apply entity diffuse
    // shading (`model.vert` / `core/entity`).
    let nx = -at.0[0][1];
    let ny = -at.0[1][1];
    let nz = -at.0[2][1];
    let nlen = (nx * nx + ny * ny + nz * nz).sqrt().max(1.0e-6);
    let n = [nx / nlen, ny / nlen, nz / nlen];
    let shade = entity_diffuse_shade(n, cardinal);
    let c = (shade * 255.0).round().clamp(0.0, 255.0) as u32;
    let far_colour = 0xFF00_0000 | (c << 16) | (c << 8) | c;
    let near_colour = 0xFF00_0000;
    let v0 = -age * 0.01;
    let v1 = length / 32.0 - age * 0.01;
    let mut last_sin = 0.0_f32;
    let mut last_cos = 0.75_f32;
    let mut last_u = 0.0_f32;
    for i in 1..=8 {
        let theta = i as f32 * (std::f32::consts::TAU / 8.0);
        let sin = mth::sin(f64::from(theta)) * 0.75;
        let cos = mth::cos(f64::from(theta)) * 0.75;
        let u = i as f32 / 8.0;
        out.push(LitQuad {
            corners: [
                at.point([last_sin * 0.2, last_cos * 0.2, 0.0]),
                at.point([last_sin, last_cos, length]),
                at.point([sin, cos, length]),
                at.point([sin * 0.2, cos * 0.2, 0.0]),
            ],
            uvs: [[last_u, v0], [last_u, v1], [u, v1], [u, v0]],
            colours: [near_colour, far_colour, far_colour, near_colour],
            lights: [light; 4],
            texture,
        });
        last_sin = sin;
        last_cos = cos;
        last_u = u;
    }
}

/// Vanilla two-light entity diffuse factor (`model.vert` / `Lighting.ENTITY`).
pub(super) fn entity_diffuse_shade(n: [f32; 3], cardinal: CardinalLight) -> f32 {
    let norm = |[x, y, z]: [f32; 3]| {
        let l = (x * x + y * y + z * z).sqrt();
        [x / l, y / l, z / l]
    };
    let first = norm([0.2, 1.0, -0.7]);
    let second = norm([
        -0.2,
        if cardinal == CardinalLight::Nether {
            -1.0
        } else {
            1.0
        },
        0.7,
    ]);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let lit = dot(first, n).max(0.0) + dot(second, n).max(0.0);
    (lit * 0.6 + 0.4).min(1.0)
}

/// Cardinal face shade for a falling block (`CardinalLighting.byFace`).
fn block_cardinal_shade(direction: usize, cardinal: CardinalLight) -> f32 {
    match (cardinal, direction) {
        (CardinalLight::Nether, 0 | 1) => 0.9,
        (_, 0) => 0.5,
        (_, 1) => 1.0,
        (_, 2 | 3) => 0.8,
        _ => 0.6,
    }
}

/// The shade a falling block's quad takes (`BlockModelLighter.getDirectionalBrightness`):
/// that of the direction it overrides its shade with, or else of its own.
fn falling_quad_shade(q: &BakedQuad, cardinal: CardinalLight) -> f32 {
    let direction = q.shade_direction.unwrap_or(q.direction);
    block_cardinal_shade(usize::from(direction.min(5)), cardinal)
}

/// Vanilla's two-light entity directional shade (`model.vert:109-120`), for dynamic
/// entity geometry drawn through `lit_quad.vert` (paintings).
fn entity_shade(n: [f32; 3], cardinal: CardinalLight) -> f32 {
    let inv_len = (0.2_f32 * 0.2 + 1.0 + 0.7 * 0.7).sqrt().recip();
    let first = [0.2 * inv_len, 1.0 * inv_len, -0.7 * inv_len];
    let second_y = if matches!(cardinal, CardinalLight::Nether) {
        -1.0
    } else {
        1.0
    };
    let second = [-0.2 * inv_len, second_y * inv_len, 0.7 * inv_len];
    let d1 = (first[0] * n[0] + first[1] * n[1] + first[2] * n[2]).max(0.0);
    let d2 = (second[0] * n[0] + second[1] * n[1] + second[2] * n[2]).max(0.0);
    ((d1 + d2) * 0.6 + 0.4).min(1.0)
}

/// `ItemFrameRenderer.submit`: moves from the entity's wall-attached centre back to its
/// block centre (`+dir * 0.46875`) and rotates to face `direction` (`0..=5`: D, U, N, S, W, E).
pub(super) fn item_frame_transform(base: Affine, direction: u8) -> Affine {
    let dir = usize::from(direction.min(5));
    let step = STEPS[dir];
    let (x_rot, y_rot) = match dir {
        0 => (90.0_f32, 180.0_f32),
        1 => (-90.0, 180.0),
        2 => (0.0, 0.0),
        3 => (0.0, 180.0),
        4 => (0.0, 90.0),
        _ => (0.0, -90.0),
    };
    base.translate([
        step[0] as f32 * 0.46875,
        step[1] as f32 * 0.46875,
        step[2] as f32 * 0.46875,
    ])
    .rotate_x(x_rot * DEGREES)
    .rotate_y(y_rot * DEGREES)
}

/// Multiplies a `0xRRGGBB` tint colour by a `0..=1` brightness into RGBA8.
fn shaded_tint(rgb: u32, brightness: f32) -> u32 {
    let scale = |shift: u32| -> u32 {
        ((((rgb >> shift) & 0xFF) as f32) * brightness.clamp(0.0, 1.0))
            .round()
            .clamp(0.0, 255.0) as u32
    };
    let r = scale(16);
    let g = scale(8);
    let b = scale(0);
    0xFF00_0000 | (b << 16) | (g << 8) | r
}

/// Resolves a block's tint layer at `pos` using `biomes` (`MovingBlockRenderState.getBlockTint`).
fn world_block_tint(
    table: &BlockTable,
    biomes: &BiomeTints,
    biome: Option<u16>,
    (first, count): (u32, u8),
    index: i32,
    pos: [i32; 3],
) -> u32 {
    let Ok(i) = usize::try_from(index) else {
        return 0xFF_FFFF;
    };
    if i >= usize::from(count) {
        return 0xFF_FFFF;
    }
    match table.tints[first as usize + i] {
        BlockTint::Constant(c) => c & 0xFF_FFFF,
        BlockTint::Biome { kind, hand, .. } => biomes
            .colour_at(biome, kind, pos[0], pos[2])
            .unwrap_or(hand & 0xFF_FFFF),
    }
}

/// An experience orb's colour at an age, as a record's (`ExperienceOrbRenderer`): its
/// red and blue come and go, and it covers half.
fn orb_colour(age: f32) -> u32 {
    let phase = age / 2.0;
    let red = ((mth::sin(f64::from(phase)) + 1.0) * 0.5 * 255.0) as i32 as u32;
    let blue = ((mth::sin(f64::from(phase + 4.188_790_3)) + 1.0) * 0.1 * 255.0) as i32 as u32;
    128 << 24 | (blue & 0xFF) << 16 | 255 << 8 | red & 0xFF
}

/// `DisplayRenderer.calculateOrientation` (`DisplayRenderer.java:117-126`):
/// `rotationYXZ(y_rad, x_rad, 0)` = `rotate_y(y_rad).rotate_x(x_rad)`.
fn display_orientation(
    billboard: u8,
    (entity_y, entity_x): (f32, f32),
    (cam_y, cam_x): (f32, f32),
) -> Affine {
    let (y_deg, x_deg) = match billboard {
        1 => (-(cam_y - 180.0), entity_x), // VERTICAL
        2 => (-entity_y, -cam_x),          // HORIZONTAL
        3 => (-(cam_y - 180.0), -cam_x),   // CENTER
        _ => (-entity_y, entity_x),        // FIXED
    };
    Affine::IDENTITY
        .rotate_y(y_deg * DEGREES)
        .rotate_x(x_deg * DEGREES)
}

/// `FishingHookRenderer.getPlayerHandPos` (`FishingHookRenderer.java:72-96`): world-space
/// rod tip position for either the local first-person player or a remote third-person player.
/// The first-person one is measured with the FOV option (not the camera's sprinting or
/// flying field of view) from the player's own eyes (not the camera's eased ones).
fn fishing_hand_pos(
    owner: i32,
    frame: &Frame,
    seen: &PlayerView<'_>,
    partial: f32,
) -> Option<[f64; 3]> {
    // (The local player's from its body as anyone's out of the first person, F5.)
    if owner == frame.player.entity_id && frame.camera_type.is_first_person() {
        let fp = &frame.player.first_person;
        let rod_in_main = fp.held[0].c.name == "minecraft:fishing_rod";
        let right_arm = rod_in_main != fp.left_handed;
        let invert = if right_arm { 1.0_f64 } else { -1.0_f64 };
        let swing = mth::lerp(seen.partial, fp.swing_progress.0, fp.swing_progress.1);
        let swing2 = mth::sin(f64::from(swing.sqrt() * std::f32::consts::PI));
        let fov = f64::from(seen.fov_option.max(1.0));
        let vb_scale = 960.0 / fov;
        let z_near = 0.05_f64;
        let aspect = f64::from(seen.screen[0]) / f64::from(seen.screen[1].max(1.0));
        let plane_h = (fov * 0.5 * std::f64::consts::PI / 180.0).tan() * z_near;
        let plane_w = plane_h * aspect;
        let [fwd, right, up] = seen.camera.axes();
        // `getNearPlane().getPointOnPlane(invert * 0.525, -0.1)` where `left = -right`.
        let mut p = [
            (f64::from(fwd[0]) * z_near
                + f64::from(up[0]) * (-0.1 * plane_h)
                + f64::from(right[0]) * (invert * 0.525 * plane_w))
                * vb_scale,
            (f64::from(fwd[1]) * z_near
                + f64::from(up[1]) * (-0.1 * plane_h)
                + f64::from(right[1]) * (invert * 0.525 * plane_w))
                * vb_scale,
            (f64::from(fwd[2]) * z_near
                + f64::from(up[2]) * (-0.1 * plane_h)
                + f64::from(right[2]) * (invert * 0.525 * plane_w))
                * vb_scale,
        ];
        // `Vec3.yRot(swing2 * 0.5)` then `Vec3.xRot(-swing2 * 0.7)` (`Vec3.java:236-252`).
        let (sy, cy) = (f64::from(swing2 * 0.5)).sin_cos();
        p = [p[0] * cy + p[2] * sy, p[1], p[2] * cy - p[0] * sy];
        let (sx, cx) = (f64::from(-swing2 * 0.7)).sin_cos();
        p = [p[0], p[1] * cx + p[2] * sx, p[2] * cx - p[1] * sx];
        // `owner.getEyePosition(partialTicks)`.
        let pl = &frame.player;
        let t = f64::from(partial);
        let eye: [f64; 3] =
            std::array::from_fn(|i| pl.old_position[i] + (pl.position[i] - pl.old_position[i]) * t);
        return Some([
            eye[0] + p[0],
            eye[1] + f64::from(pl.eye_height) + p[1],
            eye[2] + p[2],
        ]);
    }
    let owner_e =
        (frame.entities.iter().chain(&frame.own)).find(|e| e.id == owner && e.avatar.is_some())?;
    let r = owner_e.avatar.as_deref()?;
    let rod_in_main = r.held[0].c.name == "minecraft:fishing_rod";
    let right_arm = rod_in_main != r.left_handed;
    let invert = if right_arm { 1.0_f64 } else { -1.0_f64 };
    let y_rot = f64::from(mth::lerp(partial, r.body_rot.0, r.body_rot.1) * DEGREES);
    let (sin_y, cos_y) = (f64::from(mth::sin(y_rot)), f64::from(mth::cos(y_rot)));
    let scale = f64::from(r.scale);
    let right_off = invert * 0.35 * scale;
    let fwd_off = 0.8 * scale;
    let y_off = if owner_e.pose == ruthenium_sim::entity::pose::CROUCHING {
        -0.1875
    } else {
        0.0
    };
    let pos = avatar::position(owner_e, partial);
    Some([
        pos[0] - cos_y * right_off - sin_y * fwd_off,
        pos[1] + f64::from(r.eye_height) + y_off - 0.45 * scale,
        pos[2] - sin_y * right_off + cos_y * fwd_off,
    ])
}

/// Word-wraps styled characters into lines no wider than `max_width` pixels, each with
/// its width (`Font.split`, `StringSplitter.splitLines`): a line ends at a newline, or
/// where a character would take it past the width, at the last space before that
/// character if there is one. The newline or space it ends at is dropped; a text that
/// ends with a newline has an empty line after it, and an empty text has no lines.
fn wrap_text(
    chars: &[(char, Style)],
    max_width: f32,
    font: &Font,
) -> Vec<(Vec<(char, Style)>, f32)> {
    let max_width = max_width.max(1.0);
    let char_w = |c: char, style: Style| font_of(font, style).glyph(c).advance(style.bold);
    let mut lines: Vec<(Vec<(char, Style)>, f32)> = Vec::new();
    let mut push = |line: &[(char, Style)]| lines.push((line.to_vec(), sign::width(line, font)));
    let mut rest = chars;
    let mut ended_by_newline = false;
    while !rest.is_empty() {
        // `LineBreakFinder`: where the line from the start of the rest ends, if before the
        // rest does. Its first character that is not of no width always fits.
        let mut width = 0.0_f32;
        let mut any_wide = false;
        let mut last_space = None;
        let mut end = None;
        for (i, &(c, style)) in rest.iter().enumerate() {
            if c == '\n' {
                end = Some(i);
                break;
            }
            if c == ' ' {
                last_space = Some(i);
            }
            let w = char_w(c, style);
            width += w;
            if any_wide && width > max_width {
                end = Some(last_space.unwrap_or(i));
                break;
            }
            any_wide |= w != 0.0;
        }
        let Some(end) = end else {
            push(rest);
            return lines;
        };
        push(&rest[..end]);
        ended_by_newline = rest[end].0 == '\n';
        let skip = usize::from(matches!(rest[end].0, '\n' | ' '));
        rest = &rest[end + skip..];
    }
    if ended_by_newline {
        push(&[]);
    }
    lines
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
        biomes: &BiomeTints,
        smooth_lighting: bool,
        seen: &PlayerView<'_>,
        textures: &TextureTable,
        (block_atlas, atlas_size): (TextureId, [f32; 2]),
        mut shown: impl FnMut([i32; 3]) -> bool,
    ) {
        let (view, camera) = (seen.view, seen.camera.position);
        let atlases = Atlases {
            items: self.item_atlas.filter(|t| textures.is_ready(*t)),
            blocks: Some(block_atlas).filter(|t| textures.is_ready(*t)),
        };
        let atlases_key = (atlases.blocks, atlases.items);
        let glint_active = self.gui_glint_options.strength > 0.0
            && self.glint_pictures[0].is_some_and(|t| textures.is_ready(t));
        let glint_item_ready = self.gui_glint_options.strength > 0.0
            && self.glint_pictures[1].is_some_and(|t| textures.is_ready(t));
        let facing = towards(seen.camera.axes());
        // Precompute camera-only CENTER billboard orientation & text-display scaled basis once.
        let center_billboard =
            display_orientation(3, (0.0, 0.0), (seen.camera.y_rot, seen.camera.x_rot));
        let mut center_text_basis = [[0.0f32; 3]; 3];
        for r in 0..3 {
            center_text_basis[r][0] = center_billboard.0[r][0] * 0.025;
            center_text_basis[r][1] = center_billboard.0[r][1] * -0.025;
            center_text_basis[r][2] = center_billboard.0[r][2] * 0.025;
        }
        // `Entity.getViewScale`.
        let view_scale = seen.view_scale();
        let axes = seen.camera.axes();
        self.name_basis = super::nametag::basis(axes, self.nametag_style.scale);
        // Item Physics: the game's clock its tumbles go by (they stand while the game is
        // frozen), and the mark of the tumbles of the items still there.
        let clock = (!frame.frozen).then(|| frame.ticks as f64 + f64::from(seen.partial));
        self.tumble_mark = self.tumble_mark.wrapping_add(1);
        // The particles' partial tick: 1 while the level is frozen.
        let world_partial = if frame.frozen { 1.0 } else { seen.partial };
        // An elder guardian's curse: its face before the camera.
        self.add_elder_guardian_faces(frame, world_partial, facing, textures);
        // `ItemPickupParticle`: what was picked up, drawn where it flies into its picker.
        let flying: Vec<EntityRecord> = if frame.particles.pickups.is_empty() {
            Vec::new()
        } else {
            frame
                .particles
                .pickups
                .iter()
                .map(|p| {
                    let at = p.position(world_partial);
                    EntityRecord {
                        position: at,
                        old_position: at,
                        ..p.entity.clone()
                    }
                })
                .collect()
        };
        // Lightning bolts, near enough (`LightningBolt.shouldRenderAtSqrDistance`), wherever
        // the view looks.
        for bolt in &frame.bolts {
            if !super::lightning::bolt_in_reach(bolt.position, camera, view_scale) {
                continue;
            }
            let from = std::array::from_fn::<f64, 3, _>(|i| bolt.position[i] - camera[i]);
            let start = self.bolt_quads.len();
            super::lightning::bolt_quads(bolt.seed, &mut self.bolt_quads);
            let origin = from.map(|d| d as f32);
            for corner in self.bolt_quads[start..].iter_mut().flatten() {
                for i in 0..3 {
                    corner[i] += origin[i];
                }
            }
        }
        let mut probes = terrain.probe_cache();
        let terrain_epoch = terrain.epoch();
        let terrain_stamp = terrain.stamp();
        let mut last_shown_sec: Option<([i32; 3], bool)> = None;
        let use_partition =
            self.non_avatar_slice == (frame.entities.as_ptr() as usize, frame.entities.len());
        self.non_avatar_slice = (0, 0);
        let non_avatars = if use_partition {
            std::mem::take(&mut self.non_avatar_entities)
        } else {
            Vec::new()
        };
        let camera_hidden = if frame.camera_type.is_first_person() {
            frame.camera_entity
        } else {
            None
        };
        let text_bg_bits = self.text_background.to_bits();
        let mut entity_tick = std::mem::take(&mut self.entity_tick);
        let tick_hit = !frame.frozen
            && std::sync::Weak::as_ptr(&entity_tick.entities) == Arc::as_ptr(&frame.entities)
            && entity_tick.entities_len == frame.entities.len()
            && entity_tick.camera_hidden == camera_hidden
            && entity_tick.display_rev == self.display_rev
            && entity_tick.text_background_bits == text_bg_bits;
        const ID_ROT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
        if !tick_hit {
            entity_tick.prev_display_slots.clear();
            if entity_tick.display_rev == self.display_rev {
                entity_tick.prev_display_slots.extend(
                    entity_tick
                        .items
                        .iter()
                        .filter(|te| te.display_slot != u32::MAX)
                        .map(|te| (te.entity_id, te.display_slot)),
                );
            }
            let mut prev_cursor = 0usize;
            let prev_len = entity_tick.prev_display_slots.len();
            let prev_slots = &entity_tick.prev_display_slots;
            let default_bg = (((self.text_background.clamp(0.0, 1.0) * 255.0) as u32) << 24) as i32;
            entity_tick.items.clear();
            entity_tick.text_displays.clear();
            let mut push_entity =
                |idx: usize,
                 e: &EntityRecord,
                 items: &mut Vec<TickEntity>,
                 text_displays: &mut Vec<TickTextDisplay>| {
                    if e.avatar.is_some() || frame.camera_hides(e.id) {
                        return;
                    }
                    if e.look.is_none() && e.mob.is_none() && e.name.is_none() {
                        return;
                    }
                    let pos_stationary = e.position == e.old_position;
                    let block_pos = e.position.map(|c| c.floor() as i32);
                    let sec_key = [block_pos[0] >> 4, block_pos[1] >> 4, block_pos[2] >> 4];
                    let eye_block = [
                        block_pos[0],
                        (e.position[1] + f64::from(e.eye_height)).floor() as i32,
                        block_pos[2],
                    ];
                    let (display_slot, display_simple_center, display_settled, text_idx) =
                        if let Some(Look::Display(shared)) = e.look.as_ref() {
                            let d: &DisplayState = shared;
                            let is_text = matches!(d.sub, DisplaySub::Text { .. });
                            let slot = if is_text {
                                if prev_cursor < prev_len && prev_slots[prev_cursor].0 == e.id {
                                    let s = prev_slots[prev_cursor].1;
                                    prev_cursor += 1;
                                    if (s as usize) < self.display_laid_arena.len() {
                                        s
                                    } else {
                                        self.display_laid.get(&e.id).copied().unwrap_or(u32::MAX)
                                    }
                                } else {
                                    if prev_cursor < prev_len {
                                        prev_cursor += 1;
                                    }
                                    self.display_laid.get(&e.id).copied().unwrap_or(u32::MAX)
                                }
                            } else {
                                u32::MAX
                            };
                            let interp_done = d.interp_duration <= 0
                                || i64::from(e.age) - d.interp_start_tick
                                    >= i64::from(d.interp_duration);
                            let simple_center = d.has_state
                                && d.billboard == 3
                                && (interp_done || d.prev_xform == d.cur_xform)
                                && d.cur_xform.left_rot == ID_ROT
                                && d.cur_xform.right_rot == ID_ROT
                                && d.cur_xform.scale == [1.0; 3];
                            let (settled, tidx) = if simple_center
                                && interp_done
                                && slot != u32::MAX
                                && e.name.is_none()
                                && e.outline.is_none()
                                && d.cur_shadow_radius <= 0.0
                                && let DisplaySub::Text {
                                    background,
                                    opacity,
                                    flags,
                                    ..
                                } = &d.sub
                            {
                                let bg = if *flags & text_display::DEFAULT_BACKGROUND != 0 {
                                    default_bg
                                } else {
                                    *background
                                };
                                let op = *opacity as u8;
                                let laid = &self.display_laid_arena[slot as usize];
                                if laid.shows(shared, bg, op) && !laid.obfuscated {
                                    let r_base = f64::from(d.view_range) * 64.0;
                                    let no_cull = d.width == 0.0 || d.height == 0.0;
                                    let tr = d.cur_xform.translation;
                                    let tidx = text_displays.len() as u32;
                                    text_displays.push(TickTextDisplay {
                                        entity_id: e.id,
                                        pos: e.position,
                                        reach_sq_base: r_base * r_base,
                                        half_w: f64::from(d.width) * 0.5,
                                        height: f64::from(d.height),
                                        eye_height: e.eye_height,
                                        no_cull,
                                        on_fire: e.flags & shared::ON_FIRE != 0,
                                        translation: tr,
                                        has_tr: tr != [0.0; 3],
                                        brightness: d.brightness,
                                        see_through: *flags & text_display::SEE_THROUGH != 0,
                                        tx: 1.0 - laid.size[0] * 0.5,
                                        ty: -laid.size[1],
                                        opacity: laid.opacity,
                                        has_bg: laid.has_bg,
                                        newest: laid.newest,
                                        glyphs_ptr: laid.glyphs.as_ptr() as usize,
                                        glyphs_len: laid.glyphs.len() as u32,
                                        single_page: laid.single_page,
                                        text_single_page: laid.text_single_page,
                                    });
                                    (true, tidx)
                                } else {
                                    (false, u32::MAX)
                                }
                            } else {
                                (false, u32::MAX)
                            };
                            (slot, simple_center, settled, tidx)
                        } else {
                            (u32::MAX, false, false, u32::MAX)
                        };
                    items.push(TickEntity {
                        idx: idx as u32,
                        entity_id: e.id,
                        pos_stationary,
                        block_pos,
                        sec_key,
                        eye_block,
                        display_slot,
                        text_idx,
                        display_settled,
                        display_simple_center,
                        light_cache: None,
                    });
                };
            if use_partition {
                entity_tick.items.reserve(non_avatars.len());
                for &idx in &non_avatars {
                    let idx = idx as usize;
                    push_entity(
                        idx,
                        &frame.entities[idx],
                        &mut entity_tick.items,
                        &mut entity_tick.text_displays,
                    );
                }
            } else {
                for (idx, e) in frame.entities.iter().enumerate() {
                    push_entity(
                        idx,
                        e,
                        &mut entity_tick.items,
                        &mut entity_tick.text_displays,
                    );
                }
            }
            if !frame.frozen {
                entity_tick.entities = Arc::downgrade(&frame.entities);
                entity_tick.entities_len = frame.entities.len();
                entity_tick.camera_hidden = camera_hidden;
                entity_tick.display_rev = self.display_rev;
                entity_tick.text_background_bits = text_bg_bits;
            } else {
                entity_tick.entities = std::sync::Weak::new();
                entity_tick.entities_len = 0;
            }
        }
        let cached_len = entity_tick.items.len();
        let total = cached_len + flying.len();
        let vb = [
            f64::from(view.block[0]),
            f64::from(view.block[1]),
            f64::from(view.block[2]),
        ];
        let frozen = frame.frozen;
        let view_scale_sq = view_scale * view_scale;
        for iter_idx in 0..total {
            // Ultra-fast settled scale-1 CENTER `TextDisplay` path (400 holograms in `crowd`):
            // zero `Arc<DisplayState>` derefs, zero `display_laid_arena` chases, and zero
            // `frame.entities[idx]` touches when stationary.
            if iter_idx < cached_len {
                let te = &entity_tick.items[iter_idx];
                if te.text_idx != u32::MAX && te.display_settled {
                    let td = entity_tick.text_displays[te.text_idx as usize];
                    let dx = td.pos[0] - camera[0];
                    let dy = td.pos[1] - camera[1];
                    let dz = td.pos[2] - camera[2];
                    let away = dx * dx + dy * dy + dz * dz;
                    if away.is_nan() || away >= td.reach_sq_base * view_scale_sq {
                        continue;
                    }
                    let here = if te.pos_stationary {
                        td.pos
                    } else {
                        let partial = if frozen && frame.tick_entity_frozen(td.entity_id) {
                            1.0
                        } else {
                            seen.partial
                        };
                        avatar::position(&frame.entities[te.idx as usize], partial)
                    };
                    if !td.no_cull {
                        let min = [
                            (here[0] - td.half_w - 0.5 - vb[0]) as f32,
                            (here[1] - 0.5 - vb[1]) as f32,
                            (here[2] - td.half_w - 0.5 - vb[2]) as f32,
                        ];
                        let max = [
                            (here[0] + td.half_w + 0.5 - vb[0]) as f32,
                            (here[1] + td.height + 0.5 - vb[1]) as f32,
                            (here[2] + td.half_w + 0.5 - vb[2]) as f32,
                        ];
                        if !view.sees(min, max) {
                            continue;
                        }
                    }
                    let sec_shown = match last_shown_sec {
                        Some((k, v)) if k == te.sec_key => v,
                        _ => {
                            let v = shown(te.block_pos);
                            last_shown_sec = Some((te.sec_key, v));
                            v
                        }
                    };
                    if !sec_shown {
                        continue;
                    }
                    self.outline_from(None);
                    let light_pair = if td.brightness != -1 {
                        (
                            ((td.brightness >> 4) & 15) as u8,
                            ((td.brightness >> 20) & 15) as u8,
                        )
                    } else {
                        let eye_block = if te.pos_stationary {
                            te.eye_block
                        } else {
                            [
                                here[0].floor() as i32,
                                (here[1] + f64::from(td.eye_height)).floor() as i32,
                                here[2].floor() as i32,
                            ]
                        };
                        let te_mut = &mut entity_tick.items[iter_idx];
                        let probed = match te_mut.light_cache {
                            Some((ep, st, blk, lv))
                                if ep == terrain_epoch
                                    && st == terrain_stamp
                                    && blk == eye_block =>
                            {
                                lv
                            }
                            _ => {
                                let lv = probes
                                    .probe(eye_block)
                                    .map_or((0, 15), |p| (p.block_light, p.sky_light));
                                te_mut.light_cache =
                                    Some((terrain_epoch, terrain_stamp, eye_block, lv));
                                lv
                            }
                        };
                        (if td.on_fire { 15 } else { probed.0 }, probed.1)
                    };
                    if self.pages.arrived(td.newest) && td.glyphs_len > 0 {
                        let from = [
                            (here[0] - camera[0]) as f32,
                            (here[1] - camera[1]) as f32,
                            (here[2] - camera[2]) as f32,
                        ];
                        let mut m = [[0.0f32; 4]; 3];
                        for r in 0..3 {
                            let b = center_text_basis[r];
                            m[r][0] = b[0];
                            m[r][1] = b[1];
                            m[r][2] = b[2];
                            let mut w3 = from[r];
                            if td.has_tr {
                                let cb = center_billboard.0[r];
                                w3 += cb[0] * td.translation[0]
                                    + cb[1] * td.translation[1]
                                    + cb[2] * td.translation[2];
                            }
                            m[r][3] = w3 + b[0] * td.tx + b[1] * td.ty;
                        }
                        self.display_texts.push(DisplayTextRun {
                            transform: Affine(m),
                            light: light_pair,
                            see_through: td.see_through,
                            opacity: td.opacity,
                            has_bg: td.has_bg,
                            away: away as f32,
                            entity_id: td.entity_id,
                            slot: entity_tick.items[iter_idx].display_slot,
                            glyphs_ptr: td.glyphs_ptr,
                            glyphs_len: td.glyphs_len,
                            single_page: td.single_page,
                            text_single_page: td.text_single_page,
                        });
                    }
                    self.stats.entities += 1;
                    continue;
                }
            }
            let (e, te_idx) = if iter_idx < cached_len {
                let idx = entity_tick.items[iter_idx].idx as usize;
                (&frame.entities[idx], Some(iter_idx))
            } else {
                let e = &flying[iter_idx - cached_len];
                if e.avatar.is_some() || frame.camera_hides(e.id) {
                    continue;
                }
                if e.look.is_none() && e.mob.is_none() && e.name.is_none() {
                    continue;
                }
                (e, None)
            };
            let look = e.look.as_ref();
            self.outline_from(e.outline);
            // An item out of sight keeps its tumble for when it is seen again.
            if self.item_physics
                && matches!(look, Some(Look::Item { .. }))
                && let Some(t) = self.tumbles.get_mut(&e.id)
            {
                t.seen = self.tumble_mark;
            }
            // What is not a player, nor carries one, stands still while the game is frozen
            // (`isEntityFrozen`, LevelExtractor.java:267).
            let partial = if frozen && frame.tick_entity_frozen(e.id) {
                1.0
            } else {
                seen.partial
            };
            let dx = e.position[0] - camera[0];
            let dy = e.position[1] - camera[1];
            let dz = e.position[2] - camera[2];
            let away = dx * dx + dy * dy + dz * dz;
            if away.is_nan() || !in_reach(e, look, away, view_scale) {
                continue;
            }
            let pos_stationary = te_idx.is_some_and(|i| entity_tick.items[i].pos_stationary);
            let here = if pos_stationary {
                e.position
            } else {
                avatar::position(e, partial)
            };
            let no_cull = matches!(
                look,
                Some(Look::EndCrystal { beam: Some(_), .. } | Look::FishingHook { .. })
            ) || matches!(look, Some(Look::Display(d)) if d.width == 0.0 || d.height == 0.0);
            if !no_cull {
                let (low, size, grow_empty) =
                    match look {
                        Some(Look::ItemFrame {
                            direction, item, ..
                        }) => {
                            let span = if item.c.work.map_id { 0.5 } else { 0.375 };
                            let axis = match (*direction).min(5) {
                                0 | 1 => 1,
                                2 | 3 => 2,
                                _ => 0,
                            };
                            let half: [f64; 3] =
                                std::array::from_fn(|a| if a == axis { 0.03125 } else { span });
                            (
                                std::array::from_fn(|a| here[a] - half[a]),
                                half.map(|h| h * 2.0),
                                false,
                            )
                        }
                        Some(Look::Painting {
                            direction,
                            width,
                            height,
                            ..
                        }) => {
                            let d = (*direction).clamp(2, 5);
                            let half = [
                                if d >= 4 {
                                    0.03125
                                } else {
                                    f64::from(*width) * 0.5
                                },
                                f64::from(*height) * 0.5,
                                if d < 4 {
                                    0.03125
                                } else {
                                    f64::from(*width) * 0.5
                                },
                            ];
                            (
                                std::array::from_fn(|a| here[a] - half[a]),
                                half.map(|h| h * 2.0),
                                false,
                            )
                        }
                        // (`AbstractMinecartRenderer.getBoundingBoxForCulling`: up as far as what
                        // it carries.)
                        Some(Look::Minecart(m)) => {
                            let [w, h] = e.size.map(f64::from);
                            let carries = ruthenium_data::v26_3::blocks::BlockState::from_id(
                                m.display_block(),
                            )
                            .is_some_and(|s| {
                                use ruthenium_data::v26_3::registries::Block;
                                !matches!(s.block(), Block::Air | Block::CaveAir | Block::VoidAir)
                            });
                            let up = if carries {
                                f64::from(m.offset as f32 * 0.75 / 16.0)
                            } else {
                                0.0
                            };
                            (
                                [here[0] - w / 2.0, here[1] + up.min(0.0), here[2] - w / 2.0],
                                [w, h + up.abs(), w],
                                w + h == 0.0,
                            )
                        }
                        Some(Look::Display(d)) if d.width > 0.0 && d.height > 0.0 => {
                            let (w, h) = (f64::from(d.width), f64::from(d.height));
                            (
                                [here[0] - w / 2.0, here[1], here[2] - w / 2.0],
                                [w, h, w],
                                false,
                            )
                        }
                        _ => {
                            let [w, h] = e.size.map(f64::from);
                            (
                                [here[0] - w / 2.0, here[1], here[2] - w / 2.0],
                                [w, h, w],
                                w + h == 0.0,
                            )
                        }
                    };
                // (`getBoundingBoxForCulling`: a trident's box is larger; `shouldRender`: a
                // box of no size is taken as two blocks about its entity.)
                let grow = if matches!(look, Some(Look::Trident { .. })) || grow_empty {
                    2.0
                } else {
                    0.5
                };
                let min = [
                    (low[0] - grow - vb[0]) as f32,
                    (low[1] - grow - vb[1]) as f32,
                    (low[2] - grow - vb[2]) as f32,
                ];
                let max = [
                    (low[0] + size[0] + grow - vb[0]) as f32,
                    (low[1] + size[1] + grow - vb[1]) as f32,
                    (low[2] + size[2] + grow - vb[2]) as f32,
                ];
                if !view.sees(min, max) {
                    continue;
                }
            }
            let (block_pos, sec_key) = if let Some(ti) = te_idx {
                let te = &entity_tick.items[ti];
                (te.block_pos, te.sec_key)
            } else {
                let bp = e.position.map(|c| c.floor() as i32);
                (bp, [bp[0] >> 4, bp[1] >> 4, bp[2] >> 4])
            };
            let sec_shown = match last_shown_sec {
                Some((k, v)) if k == sec_key => v,
                _ => {
                    let v = shown(block_pos);
                    last_shown_sec = Some((sec_key, v));
                    v
                }
            };
            if !sec_shown {
                continue;
            }
            let defer_display_probe = e.name.is_none()
                && matches!(
                    look,
                    Some(Look::Display(d)) if d.brightness == -1 && matches!(d.sub, DisplaySub::Text { .. })
                );
            let need_probe = !defer_display_probe
                && (e.name.is_some()
                    || !matches!(look, Some(Look::Display(d)) if d.brightness != -1));
            let (block, sky) = if need_probe {
                let eye_block = if pos_stationary && let Some(ti) = te_idx {
                    entity_tick.items[ti].eye_block
                } else {
                    [
                        here[0].floor() as i32,
                        (here[1] + f64::from(e.eye_height)).floor() as i32,
                        here[2].floor() as i32,
                    ]
                };
                if let Some(ti) = te_idx {
                    let te = &mut entity_tick.items[ti];
                    match te.light_cache {
                        Some((ep, st, blk, lv))
                            if ep == terrain_epoch && st == terrain_stamp && blk == eye_block =>
                        {
                            lv
                        }
                        _ => {
                            let lv = probes
                                .probe(eye_block)
                                .map_or((0, 15), |p| (p.block_light, p.sky_light));
                            te.light_cache = Some((terrain_epoch, terrain_stamp, eye_block, lv));
                            lv
                        }
                    }
                } else {
                    probes
                        .probe(eye_block)
                        .map_or((0, 15), |p| (p.block_light, p.sky_light))
                }
            } else {
                (0, 15)
            };
            let block = if e.flags & shared::ON_FIRE != 0 {
                15
            } else {
                block
            };
            let block = match look {
                Some(Look::Orb { .. }) => (block + 7).min(15),
                Some(Look::Thrown { bright: true, .. }) => 15,
                // (`ShulkerBulletRenderer.getBlockLightLevel`.)
                Some(Look::ShulkerBullet) => 15,
                _ => block,
            };
            let light = record_light(block, sky);
            let from = [
                (here[0] - camera[0]) as f32,
                (here[1] - camera[1]) as f32,
                (here[2] - camera[2]) as f32,
            ];
            let base = Affine::IDENTITY.translate(from);
            let age = e.age as f32 + partial;
            let usable = |r: &Self, path: &str| r.mob_texture(path, textures);
            if let Some(name) = &e.name {
                let top = [from[0], from[1] + e.size[1], from[2]];
                self.add_name(e.id, name, top, away, (block, sky), axes);
            }
            if let Some(mob) = e.mob.as_deref() {
                let shadow = self.add_mob(
                    e,
                    mob,
                    frame,
                    partial,
                    from,
                    away,
                    light,
                    atlases,
                    textures,
                    Some((table, atlas_size)),
                );
                if let Some((radius, strength)) = shadow {
                    self.add_shadow(
                        e.id,
                        pos_stationary,
                        terrain_epoch,
                        terrain_stamp,
                        here,
                        from,
                        radius,
                        strength,
                        away,
                        frame,
                        &mut probes,
                        table,
                        seen,
                    );
                }
                self.stats.entities += 1;
                continue;
            }
            let Some(look) = look else {
                continue;
            };
            let mut shadow = None;
            match look {
                Look::Item { stack, bob } => {
                    let assets_rev = self.held_assets_rev;
                    let skins_rev = self.skins.revision();
                    let cache_hit = te_idx.is_some()
                        && self.cached_dropped_items.get(&e.id).is_some_and(|c| {
                            c.assets_rev == assets_rev
                                && c.skins_rev == skins_rev
                                && c.atlases == atlases_key
                                && c.glint_item_ready == glint_item_ready
                                && c.local_time.is_none_or(|lt| lt == self.local_time)
                                && c.slot.matches(stack)
                        });
                    if cache_hit {
                        let c = &self.cached_dropped_items[&e.id];
                        let (lowest, highest) = (c.lowest, c.highest);
                        let depth = highest[2] - lowest[2];
                        let places = c.places;
                        let count = usize::from(c.place_count);
                        let places_slice = &places[..count];
                        let lying = if self.item_physics {
                            let shape = if depth > FLAT {
                                tumble::Shape::Thick
                            } else {
                                tumble::Shape::Flat
                            };
                            let turn = self.item_physics_turn(e, *bob, shape, clock);
                            let outline = self.ground_outline(shape);
                            item_tumbled(base, turn, (lowest, highest), outline, places_slice)
                        } else {
                            item_lying(base, age, *bob, lowest[1])
                        };
                        let c = &self.cached_dropped_items[&e.id];
                        self.active_block_animated |= c.block_animated;
                        for at in places_slice {
                            Self::emit_cached_parts_into(
                                &mut self.instances,
                                &mut self.sorted,
                                &c.parts,
                                lying.translate(*at),
                                light,
                            );
                        }
                    } else {
                        let Some((lowest, highest)) = self.ground_bounds(stack) else {
                            continue;
                        };
                        let (amount, depth) =
                            (rendered_amount(stack.count), highest[2] - lowest[2]);
                        let seed = stack.item.wrapping_add(stack.c.damage.unwrap_or(0));
                        let mut places = [[0.0; 3]; 5];
                        let mut count = 0;
                        scatter(amount, seed, depth, |at| {
                            places[count] = at;
                            count += 1;
                        });
                        let places_slice = &places[..count];
                        let lying = if self.item_physics {
                            let shape = if depth > FLAT {
                                tumble::Shape::Thick
                            } else {
                                tumble::Shape::Flat
                            };
                            let turn = self.item_physics_turn(e, *bob, shape, clock);
                            let outline = self.ground_outline(shape);
                            item_tumbled(base, turn, (lowest, highest), outline, places_slice)
                        } else {
                            item_lying(base, age, *bob, lowest[1])
                        };
                        let uses_time = stack.c.item_model.as_deref().is_some_and(|id| {
                            self.items.as_ref().is_some_and(|i| i.uses_local_time(id))
                        });
                        let start_inst = self.instances.len();
                        let start_sorted = self.sorted.len();
                        let start_items_wanted = self.items_wanted.len();
                        let start_unsettled = self.unsettled.get();
                        let start_mobs_wanted = self.mob_textures_wanted.borrow().len();
                        let prev_anim = self.active_block_animated;
                        self.active_block_animated = 0;
                        let _ = self.add_stack_at(
                            stack,
                            Affine::IDENTITY,
                            UNHELD,
                            true,
                            0,
                            atlases,
                            textures,
                        );
                        let block_animated = self.active_block_animated;
                        self.active_block_animated |= prev_anim;
                        let settled = self.items_wanted.len() == start_items_wanted
                            && self.unsettled.get() == start_unsettled
                            && self.mob_textures_wanted.borrow().len() == start_mobs_wanted;
                        self.sorted.truncate(start_sorted);
                        let mut parts = Vec::with_capacity(self.instances.len() - start_inst);
                        let mut has_scroll = false;
                        let mut plain_light = true;
                        for inst in self.instances.drain(start_inst..) {
                            if inst.glint.scroll_bits().is_some() {
                                has_scroll = true;
                            }
                            if inst.light & 0xFFFF != 0 || inst.hurt {
                                plain_light = false;
                            }
                            parts.push(CachedHeldPart {
                                batch: inst.batch,
                                quads: inst.quads,
                                local: inst.transform,
                                light_flags: inst.light,
                                colour: inst.colour,
                                texture: inst.texture,
                                glint: inst.glint,
                                source: inst.source,
                            });
                        }
                        if !plain_light {
                            for at in places_slice {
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
                        } else {
                            for at in places_slice {
                                Self::emit_cached_parts_into(
                                    &mut self.instances,
                                    &mut self.sorted,
                                    &parts,
                                    lying.translate(*at),
                                    light,
                                );
                            }
                            if te_idx.is_some() && settled && !has_scroll && !parts.is_empty() {
                                self.cached_dropped_items.insert(
                                    e.id,
                                    CachedDroppedItem {
                                        slot: HeldSlotKey::from_stack(stack),
                                        assets_rev,
                                        skins_rev,
                                        atlases: atlases_key,
                                        glint_item_ready,
                                        local_time: uses_time.then_some(self.local_time),
                                        lowest,
                                        highest,
                                        places,
                                        place_count: count as u8,
                                        block_animated,
                                        parts,
                                    },
                                );
                            }
                        }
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
                Look::EndCrystal { time, bottom, beam } => {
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
                    if let Some(target) = *beam
                        && let Some(beam_tex) = usable(self, END_CRYSTAL_BEAM)
                    {
                        crystal_beam_quads(
                            here,
                            target,
                            camera,
                            age,
                            light as u16,
                            frame.environment.cardinal_light,
                            beam_tex,
                            &mut self.lit_quads[LIT_CUTOUT_REPEAT],
                        );
                    }
                    shadow = Some(BLOCK_SHADOW);
                }
                Look::WindCharge => {
                    let Some(texture) = usable(self, WIND_CHARGE) else {
                        continue;
                    };
                    let u_scroll = (age * 0.03).rem_euclid(1.0);
                    self.add_model(
                        Model::WindCharge,
                        base,
                        (
                            REPEAT_TRANSLUCENT,
                            texture,
                            WHITE,
                            Glint::scroll(u_scroll, 0.0),
                        ),
                        light | UNSHADED,
                        |name, m| wind_charge_part(name, m, age),
                    );
                }
                Look::LlamaSpit => {
                    self.add_llama_spit(base, turned(e, partial), light, textures);
                }
                Look::ShulkerBullet => {
                    self.add_shulker_bullet(base, age, turned(e, partial), light, textures);
                }
                Look::ArmorStand(s) => {
                    let s: &Stand = s;
                    let (y, _) = turned(e, partial);
                    let since_hit = frame.game_time.saturating_sub(s.last_hit) as f32 + partial;
                    let at = stand_at(base, y, since_hit);
                    let seen_stand = e.flags & shared::INVISIBLE == 0;
                    self.add_armour_stand_cached(
                        e.id,
                        s,
                        at,
                        y,
                        seen_stand,
                        partial,
                        light,
                        atlases,
                        atlases_key,
                        glint_active,
                        glint_item_ready,
                        textures,
                    );
                }
                Look::Boat(b) => {
                    self.add_boat(e, b, base, partial, light, textures);
                    shadow = Some(super::vehicles::BOAT_SHADOW);
                }
                Look::Minecart(m) => {
                    self.add_minecart(
                        e, m, here, base, partial, light, table, atlases, atlas_size, textures,
                    );
                    shadow = Some(super::vehicles::MINECART_SHADOW);
                }
                Look::Tnt { fuse, state } => {
                    let fuse = *fuse as f32 - partial + 1.0;
                    let light = light | if flashes(fuse) { FLASH } else { 0 };
                    let at = tnt_at(base, fuse);
                    self.add_entity_block(*state, at, light, table, atlases, atlas_size, textures);
                    shadow = Some(BLOCK_SHADOW);
                }
                Look::FallingBlock { state, start } => {
                    // Not where the level has that very block (as it starts to fall,
                    // and as it has landed).
                    let stands = e.position.map(|c| c.floor() as i32);
                    let info = table.state(*state);
                    if probes
                        .probe(stands)
                        .is_some_and(|p| u32::from(p.block) == *state)
                        || info.flags & StateInfo::DRAWN == 0
                    {
                        continue;
                    }
                    let Some(atlas_tex) = atlases.blocks else {
                        continue;
                    };
                    // `FallingBlockRenderer.extractRenderState`: sample light, biome and
                    // offset at `(x, boundingBox.maxY, z)`.
                    let pos = [
                        e.position[0].floor() as i32,
                        (e.position[1] + f64::from(e.size[1])).floor() as i32,
                        e.position[2].floor() as i32,
                    ];
                    let seed = ruthenium_sim::blocks::seed(start[0], start[1], start[2]);
                    let mut block_parts = Vec::new();
                    table.models.parts(*state, seed, &mut block_parts);
                    if block_parts.is_empty() {
                        continue;
                    }
                    let offset = table
                        .offsets
                        .get(usize::from(info.offset))
                        .filter(|_| info.offset != 0)
                        .map_or([0.0; 3], |o| {
                            block_offset(pos, o.vertical, o.max_horizontal, o.max_vertical)
                                .map(|c| c as f32)
                        });
                    let origin = [
                        from[0] - 0.5 + offset[0],
                        from[1] + offset[1],
                        from[2] - 0.5 + offset[2],
                    ];
                    let biome = terrain.biome_at(pos);
                    let cardinal = frame.environment.cardinal_light;
                    let use_ao = smooth_lighting
                        && info.light_emission == 0
                        && block_parts[0].ambient_occlusion;
                    let emissive = info.flags & StateInfo::EMISSIVE != 0;
                    let collision_full = info.flags & StateInfo::COLLISION_FULL != 0;
                    let self_flags = (if info.flags & StateInfo::DARK != 0 {
                        Cell::DARK
                    } else {
                        0
                    }) | (if info.flags & StateInfo::PERMEABLE != 0 {
                        Cell::PERMEABLE
                    } else {
                        0
                    }) | (if info.flags & StateInfo::SOLID_RENDER != 0 {
                        Cell::SOLID
                    } else {
                        0
                    });
                    // `MovingBlockRenderState`: returns `this.blockState` at `pos` and
                    // `Blocks.AIR` everywhere else, while reading the real world light.
                    let cell = |d: [i32; 3]| -> Cell {
                        let p = [pos[0] + d[0], pos[1] + d[1], pos[2] + d[2]];
                        let is_self = d == [0, 0, 0];
                        let (block, sky) = if is_self && emissive {
                            (15, 15)
                        } else {
                            let (b, s) = terrain
                                .probe(p)
                                .map_or((0, 15), |pr| (pr.block_light, pr.sky_light));
                            if is_self {
                                (b.max(info.light_emission), s)
                            } else {
                                (b, s)
                            }
                        };
                        Cell {
                            block,
                            sky,
                            flags: if is_self { self_flags } else { Cell::PERMEABLE },
                        }
                    };
                    for part in &block_parts {
                        for q in part.all() {
                            if let Some(i) = q.animated_sprite {
                                self.active_block_animated |=
                                    ruthenium_assets::anim_bit(usize::from(i));
                            }
                            let dir = usize::from(q.direction.min(5));
                            let shade = falling_quad_shade(q, cardinal);
                            let tint = world_block_tint(
                                table,
                                biomes,
                                biome,
                                info.tints,
                                q.tint_index,
                                pos,
                            );
                            let q_pos = q.positions();
                            let (brightness, lights) = if use_ao {
                                let face = Face::of(&q_pos, dir, collision_full);
                                let lit = smooth::smooth(&face, dir, shade, cell);
                                let ls = lit.light.map(|l| {
                                    let [b, s] = smooth::with_emission(l, q.light_emission);
                                    u16::from(b) | (u16::from(s) << 8)
                                });
                                (lit.grey.map(|g| f32::from(g) / 255.0), ls)
                            } else {
                                let face = Face::of(&q_pos, dir, collision_full);
                                let at = if face.cubic { STEPS[dir] } else { [0; 3] };
                                let c = cell(at);
                                let [b, s] = smooth::with_emission(
                                    [c.block << 4, c.sky << 4],
                                    q.light_emission,
                                );
                                let packed = u16::from(b) | (u16::from(s) << 8);
                                ([shade; 4], [packed; 4])
                            };
                            let bucket = match q.layer {
                                Layer::Solid => LIT_SOLID,
                                Layer::Cutout => LIT_CUTOUT,
                                Layer::Translucent => LIT_TRANSLUCENT,
                            };
                            self.lit_quads[bucket].push(LitQuad {
                                corners: q_pos.map(|p| {
                                    [p[0] + origin[0], p[1] + origin[1], p[2] + origin[2]]
                                }),
                                uvs: q.uvs().map(|[u, v]| [u / atlas_size[0], v / atlas_size[1]]),
                                colours: brightness.map(|b| shaded_tint(tint, b)),
                                lights,
                                texture: atlas_tex,
                            });
                        }
                    }
                    shadow = Some(BLOCK_SHADOW);
                }
                Look::FishingHook { owner, .. } => {
                    let Some(hand_pos) = fishing_hand_pos(*owner, frame, seen, partial) else {
                        continue;
                    };
                    if let Some(texture) = usable(self, FISHING_HOOK) {
                        self.add_model(
                            Model::FishingHook,
                            base.scale([0.5; 3]).then_inner(facing),
                            (CUTOUT, texture, WHITE, Glint::None),
                            light,
                            |_, _| true,
                        );
                    }
                    // 16-segment sagged black fishing line (`FishingHookRenderer.java:50-63`).
                    let xa = (hand_pos[0] - here[0]) as f32;
                    let ya = (hand_pos[1] - (here[1] + 0.25)) as f32;
                    let za = (hand_pos[2] - here[2]) as f32;
                    let lw = crate::block_marks::line_width(seen.screen[0]);
                    let point = |t: f32| {
                        [
                            from[0] + xa * t,
                            from[1] + ya * (t * t + t) * 0.5 + 0.25,
                            from[2] + za * t,
                        ]
                    };
                    let mut prev = point(0.0);
                    for i in 1..=16 {
                        let next = point(i as f32 / 16.0);
                        self.world_lines.push(WorldLine {
                            from: prev,
                            to: next,
                            width: lw,
                            colour: 0xFF00_0000,
                        });
                        prev = next;
                    }
                }
                Look::ItemFrame {
                    direction,
                    item,
                    rotation,
                    glow,
                    ..
                } => {
                    let frame_at = item_frame_transform(base, *direction);
                    let frame_light = if *glow {
                        record_light(block.max(5), sky)
                    } else {
                        light
                    };
                    let item_light = if *glow {
                        record_light(15, 15)
                    } else {
                        frame_light
                    };
                    let invisible = e.flags & shared::INVISIBLE != 0;
                    let map = self.framed_map(item, &frame.maps);
                    if !invisible && let Some(items) = self.items.take() {
                        // (The map frame once the map's data is known.)
                        let frame_slot = if *glow { 2 } else { 0 } + usize::from(map.is_some());
                        if let Some(mesh_id) = items.frame_meshes[frame_slot]
                            && let Some(model) = items.mesh(mesh_id)
                        {
                            let mut placed = frame_at.translate([-0.5, -0.5, -0.5]);
                            for row in &mut placed.0 {
                                *row = row.map(|c| c * AWAY_FROM_CAMERA);
                            }
                            self.add_item(
                                mesh_id,
                                model,
                                placed,
                                |_| WHITE,
                                frame_light,
                                Glint::None,
                                atlases,
                                textures,
                            );
                        }
                        self.items = Some(items);
                    }
                    let z_off = if invisible { 0.5 } else { 0.4375 };
                    if let Some((id, data)) = map {
                        let at = super::maps::on_frame(frame_at, z_off, *rotation);
                        let light = if *glow {
                            super::maps::GLOWING
                        } else {
                            frame_light
                        };
                        self.add_map(id, &data, at, light);
                    } else if !item.is_empty() {
                        let item_at = frame_at
                            .translate([0.0, 0.0, z_off])
                            .rotate_z(f32::from(*rotation) * 45.0 * DEGREES)
                            .scale([0.5; 3]);
                        let assets_rev = self.held_assets_rev;
                        let skins_rev = self.skins.revision();
                        let hit = self.cached_item_frames.get(&e.id).is_some_and(|c| {
                            c.assets_rev == assets_rev
                                && c.skins_rev == skins_rev
                                && c.atlases == atlases_key
                                && c.glint_item_ready == glint_item_ready
                                && c.local_time.is_none_or(|lt| lt == self.local_time)
                                && c.slot.matches(item)
                        });
                        if hit {
                            let c = &self.cached_item_frames[&e.id];
                            self.active_block_animated |= c.block_animated;
                            Self::emit_cached_parts_into(
                                &mut self.instances,
                                &mut self.sorted,
                                &c.parts,
                                item_at,
                                item_light,
                            );
                        } else {
                            let uses_time = item.c.item_model.as_deref().is_some_and(|id| {
                                self.items.as_ref().is_some_and(|i| i.uses_local_time(id))
                            });
                            let start_inst = self.instances.len();
                            let start_sorted = self.sorted.len();
                            let start_items_wanted = self.items_wanted.len();
                            let start_unsettled = self.unsettled.get();
                            let start_mobs_wanted = self.mob_textures_wanted.borrow().len();
                            let prev_anim = self.active_block_animated;
                            self.active_block_animated = 0;
                            let _ = self.add_stack_in_context(
                                item,
                                Affine::IDENTITY,
                                UNHELD,
                                ItemContext::Fixed,
                                0,
                                atlases,
                                textures,
                            );
                            let block_animated = self.active_block_animated;
                            self.active_block_animated |= prev_anim;
                            let settled = self.items_wanted.len() == start_items_wanted
                                && self.unsettled.get() == start_unsettled
                                && self.mob_textures_wanted.borrow().len() == start_mobs_wanted;
                            self.sorted.truncate(start_sorted);
                            let mut parts = Vec::with_capacity(self.instances.len() - start_inst);
                            let mut has_scroll = false;
                            let mut plain_light = true;
                            for inst in self.instances.drain(start_inst..) {
                                if inst.glint.scroll_bits().is_some() {
                                    has_scroll = true;
                                }
                                if inst.light & 0xFFFF != 0 || inst.hurt {
                                    plain_light = false;
                                }
                                parts.push(CachedHeldPart {
                                    batch: inst.batch,
                                    quads: inst.quads,
                                    local: inst.transform,
                                    light_flags: inst.light,
                                    colour: inst.colour,
                                    texture: inst.texture,
                                    glint: inst.glint,
                                    source: inst.source,
                                });
                            }
                            if !plain_light {
                                let _ = self.add_stack_in_context(
                                    item,
                                    item_at,
                                    UNHELD,
                                    ItemContext::Fixed,
                                    item_light,
                                    atlases,
                                    textures,
                                );
                            } else {
                                Self::emit_cached_parts_into(
                                    &mut self.instances,
                                    &mut self.sorted,
                                    &parts,
                                    item_at,
                                    item_light,
                                );
                                if settled && !has_scroll && !parts.is_empty() {
                                    self.cached_item_frames.insert(
                                        e.id,
                                        CachedItemFrame {
                                            slot: HeldSlotKey::from_stack(item),
                                            assets_rev,
                                            skins_rev,
                                            atlases: atlases_key,
                                            glint_item_ready,
                                            local_time: uses_time.then_some(self.local_time),
                                            block_animated,
                                            parts,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                Look::Painting {
                    direction,
                    width,
                    height,
                    asset_id,
                    ..
                } => {
                    self.want_painting_atlas = true;
                    let Some(atlas_tex) = self.painting_atlas.filter(|t| textures.is_ready(*t))
                    else {
                        continue;
                    };
                    let dir = (*direction).clamp(2, 5);
                    let w = (*width).clamp(1, 16);
                    let h = (*height).clamp(1, 16);
                    // `PaintingRenderer.submit`: `180 - direction.get2DDataValue() * 90`.
                    let y_rot = match dir {
                        2 => 0.0_f32,
                        3 => 180.0,
                        4 => 90.0,
                        _ => -90.0,
                    };
                    let rot = Affine::IDENTITY.rotate_y(y_rot * DEGREES);
                    let mut paint_at = base.then_inner(rot);
                    for row in &mut paint_at.0 {
                        *row = row.map(|c| c * AWAY_FROM_CAMERA);
                    }
                    let front = self
                        .painting_sprites
                        .get(asset_id.as_str())
                        .copied()
                        .unwrap_or(self.painting_missing);
                    let back = self
                        .painting_sprites
                        .get("minecraft:back")
                        .copied()
                        .unwrap_or(self.painting_missing);
                    let u_of = |s: [f32; 4], t: f32| s[0] + (s[2] - s[0]) * t;
                    let v_of = |s: [f32; 4], t: f32| s[1] + (s[3] - s[1]) * t;
                    let [back_u0, back_v0, back_u1, back_v1] = back;
                    let tb_v1 = v_of(back, 0.0625);
                    let lr_u1 = u_of(back, 0.0625);
                    let offset_x = -(w as f32) * 0.5;
                    let offset_y = -(h as f32) * 0.5;
                    let delta_u = 1.0 / f64::from(w);
                    let delta_v = 1.0 / f64::from(h);
                    let cardinal = frame.environment.cardinal_light;
                    let face_colour = |nx: f32, ny: f32, nz: f32| -> u32 {
                        let wn = rot.point([nx, ny, nz]);
                        shaded_tint(0x00FF_FFFF, entity_shade(wn, cardinal))
                    };
                    let col_front = face_colour(0.0, 0.0, -1.0);
                    let col_back = face_colour(0.0, 0.0, 1.0);
                    let col_top = face_colour(0.0, 1.0, 0.0);
                    let col_bottom = face_colour(0.0, -1.0, 0.0);
                    // Matches `PaintingRenderer.java:164-174` edge normals.
                    let col_right = face_colour(-1.0, 0.0, 0.0);
                    let col_left = face_colour(1.0, 0.0, 0.0);
                    const Z: f32 = 0.03125;
                    let mut push_quad =
                        |pts: [[f32; 3]; 4], uvs: [[f32; 2]; 4], col: u32, packed: u16| {
                            self.lit_quads[LIT_SOLID].push(LitQuad {
                                corners: pts.map(|p| paint_at.point(p)),
                                uvs,
                                colours: [col; 4],
                                lights: [packed; 4],
                                texture: atlas_tex,
                            });
                        };
                    for segment_x in 0..w {
                        for segment_y in 0..h {
                            // Per-segment light (`PaintingRenderer.extractRenderState`).
                            let seg_off_x = f64::from(segment_x as f32 + offset_x + 0.5);
                            let seg_off_y = f64::from(segment_y as f32 + offset_y + 0.5);
                            let mut bx = here[0].floor() as i32;
                            let by = (here[1] + seg_off_y).floor() as i32;
                            let mut bz = here[2].floor() as i32;
                            match dir {
                                2 => bx = (here[0] + seg_off_x).floor() as i32,
                                4 => bz = (here[2] - seg_off_x).floor() as i32,
                                3 => bx = (here[0] - seg_off_x).floor() as i32,
                                _ => bz = (here[2] + seg_off_x).floor() as i32,
                            }
                            let (bl, sl) = probes
                                .probe([bx, by, bz])
                                .map_or((0, 15), |p| (p.block_light, p.sky_light));
                            let packed = u16::from(bl << 4) | (u16::from(sl << 4) << 8);
                            let x0 = offset_x + (segment_x + 1) as f32;
                            let x1 = offset_x + segment_x as f32;
                            let y0 = offset_y + (segment_y + 1) as f32;
                            let y1 = offset_y + segment_y as f32;
                            let front_u0 = u_of(front, (delta_u * f64::from(w - segment_x)) as f32);
                            let front_u1 =
                                u_of(front, (delta_u * f64::from(w - (segment_x + 1))) as f32);
                            let front_v0 = v_of(front, (delta_v * f64::from(h - segment_y)) as f32);
                            let front_v1 =
                                v_of(front, (delta_v * f64::from(h - (segment_y + 1))) as f32);
                            // Front face.
                            push_quad(
                                [[x0, y1, -Z], [x1, y1, -Z], [x1, y0, -Z], [x0, y0, -Z]],
                                [
                                    [front_u1, front_v0],
                                    [front_u0, front_v0],
                                    [front_u0, front_v1],
                                    [front_u1, front_v1],
                                ],
                                col_front,
                                packed,
                            );
                            // Back face.
                            push_quad(
                                [[x0, y0, Z], [x1, y0, Z], [x1, y1, Z], [x0, y1, Z]],
                                [
                                    [back_u1, back_v0],
                                    [back_u0, back_v0],
                                    [back_u0, back_v1],
                                    [back_u1, back_v1],
                                ],
                                col_back,
                                packed,
                            );
                            if segment_y == h - 1 {
                                push_quad(
                                    [[x0, y0, -Z], [x1, y0, -Z], [x1, y0, Z], [x0, y0, Z]],
                                    [
                                        [back_u0, back_v0],
                                        [back_u1, back_v0],
                                        [back_u1, tb_v1],
                                        [back_u0, tb_v1],
                                    ],
                                    col_top,
                                    packed,
                                );
                            }
                            if segment_y == 0 {
                                push_quad(
                                    [[x0, y1, Z], [x1, y1, Z], [x1, y1, -Z], [x0, y1, -Z]],
                                    [
                                        [back_u0, back_v0],
                                        [back_u1, back_v0],
                                        [back_u1, tb_v1],
                                        [back_u0, tb_v1],
                                    ],
                                    col_bottom,
                                    packed,
                                );
                            }
                            if segment_x == w - 1 {
                                push_quad(
                                    [[x0, y0, Z], [x0, y1, Z], [x0, y1, -Z], [x0, y0, -Z]],
                                    [
                                        [lr_u1, back_v0],
                                        [lr_u1, back_v1],
                                        [back_u0, back_v1],
                                        [back_u0, back_v0],
                                    ],
                                    col_right,
                                    packed,
                                );
                            }
                            if segment_x == 0 {
                                push_quad(
                                    [[x1, y0, -Z], [x1, y1, -Z], [x1, y1, Z], [x1, y0, Z]],
                                    [
                                        [lr_u1, back_v0],
                                        [lr_u1, back_v1],
                                        [back_u0, back_v1],
                                        [back_u0, back_v0],
                                    ],
                                    col_left,
                                    packed,
                                );
                            }
                        }
                    }
                }
                Look::Display(shared) => {
                    let d: &DisplayState = shared;
                    if !d.has_state {
                        continue;
                    }
                    // Fast path for settled scale-1 CENTER text displays (e.g. `crowd` holograms):
                    // skips `display_laid` hash probes, `d.progress`, `prev_xform == cur_xform`,
                    // `bg`/`op` calculation, `laid.shows`, and `Affine` matrix scaling.
                    if let Some(ti) = te_idx
                        && let DisplaySub::Text { flags, .. } = &d.sub
                        && {
                            let te = &entity_tick.items[ti];
                            te.display_settled
                                && te.display_simple_center
                                && te.display_slot != u32::MAX
                        }
                    {
                        let te = &entity_tick.items[ti];
                        let slot = te.display_slot;
                        let mut light_pair = if d.brightness != -1 {
                            (
                                ((d.brightness >> 4) & 15) as u8,
                                ((d.brightness >> 20) & 15) as u8,
                            )
                        } else {
                            (block, sky)
                        };
                        if d.cur_shadow_radius > 0.0 {
                            shadow = Some((d.cur_shadow_radius, d.cur_shadow_strength));
                        }
                        let laid = &mut self.display_laid_arena[slot as usize];
                        if defer_display_probe {
                            let eye_block = if pos_stationary {
                                te.eye_block
                            } else {
                                [
                                    here[0].floor() as i32,
                                    (here[1] + f64::from(e.eye_height)).floor() as i32,
                                    here[2].floor() as i32,
                                ]
                            };
                            let probed = match laid.light_cache {
                                Some((ep, st, blk, lv))
                                    if ep == terrain_epoch
                                        && st == terrain_stamp
                                        && blk == eye_block =>
                                {
                                    lv
                                }
                                _ => {
                                    let lv = probes
                                        .probe(eye_block)
                                        .map_or((0, 15), |p| (p.block_light, p.sky_light));
                                    laid.light_cache =
                                        Some((terrain_epoch, terrain_stamp, eye_block, lv));
                                    lv
                                }
                            };
                            light_pair = (
                                if e.flags & shared::ON_FIRE != 0 {
                                    15
                                } else {
                                    probed.0
                                },
                                probed.1,
                            );
                        }
                        if self.pages.arrived(laid.newest) && !laid.glyphs.is_empty() {
                            let tx = 1.0 - laid.size[0] * 0.5;
                            let ty = -laid.size[1];
                            let tr = d.cur_xform.translation;
                            let has_tr = tr != [0.0; 3];
                            let mut m = [[0.0f32; 4]; 3];
                            for r in 0..3 {
                                let b = center_text_basis[r];
                                m[r][0] = b[0];
                                m[r][1] = b[1];
                                m[r][2] = b[2];
                                let mut w3 = from[r];
                                if has_tr {
                                    let cb = center_billboard.0[r];
                                    w3 += cb[0] * tr[0] + cb[1] * tr[1] + cb[2] * tr[2];
                                }
                                m[r][3] = w3 + b[0] * tx + b[1] * ty;
                            }
                            self.display_texts.push(DisplayTextRun {
                                transform: Affine(m),
                                light: light_pair,
                                see_through: *flags & text_display::SEE_THROUGH != 0,
                                opacity: laid.opacity,
                                has_bg: laid.has_bg,
                                away: away as f32,
                                entity_id: e.id,
                                slot,
                                glyphs_ptr: laid.glyphs.as_ptr() as usize,
                                glyphs_len: laid.glyphs.len() as u32,
                                single_page: laid.single_page,
                                text_single_page: laid.text_single_page,
                            });
                        }
                    } else {
                        let prog = d.progress(e.age, partial);
                        let orient = if d.billboard == 3 {
                            center_billboard
                        } else {
                            display_orientation(
                                d.billboard,
                                turned(e, partial),
                                (seen.camera.y_rot, seen.camera.x_rot),
                            )
                        };
                        let slerped;
                        let xf = if prog >= 1.0 || d.prev_xform == d.cur_xform {
                            &d.cur_xform
                        } else {
                            slerped = d.prev_xform.slerp(&d.cur_xform, prog);
                            &slerped
                        };
                        let mut at = add_world_translation(orient, from);
                        if xf.left_rot == ID_ROT && xf.right_rot == ID_ROT {
                            if xf.translation != [0.0; 3] {
                                at = at.translate(xf.translation);
                            }
                            if xf.scale != [1.0; 3] {
                                at = at.scale(xf.scale);
                            }
                        } else {
                            at = at.then_inner(Affine(xf.matrix()));
                        }
                        let mut light_pair = if d.brightness != -1 {
                            (
                                ((d.brightness >> 4) & 15) as u8,
                                ((d.brightness >> 20) & 15) as u8,
                            )
                        } else {
                            (block, sky)
                        };
                        let sr = if prog >= 1.0 {
                            d.cur_shadow_radius
                        } else {
                            mth::lerp(prog, d.prev_shadow_radius, d.cur_shadow_radius)
                        };
                        if sr > 0.0 {
                            let ss = if prog >= 1.0 {
                                d.cur_shadow_strength
                            } else {
                                mth::lerp(prog, d.prev_shadow_strength, d.cur_shadow_strength)
                            };
                            shadow = Some((sr, ss));
                        }
                        match &d.sub {
                            DisplaySub::Block { state } => {
                                // Its block model and what it shows beside it (a chest's model,
                                // which its block model, a particle picture, has no faces for),
                                // in the display's light or the block's own where that is more.
                                let light = record_light(light_pair.0, light_pair.1);
                                self.add_block_at(
                                    *state, at, light, table, atlases, atlas_size, textures,
                                );
                            }
                            DisplaySub::Item { stack, display } => {
                                if !stack.is_empty() {
                                    let disp_light = record_light(light_pair.0, light_pair.1);
                                    let _ = self.add_stack_in_context(
                                        stack,
                                        at.rotate_y(std::f32::consts::PI),
                                        UNHELD,
                                        ItemContext::from_id(*display),
                                        disp_light,
                                        atlases,
                                        textures,
                                    );
                                }
                            }
                            DisplaySub::Text {
                                text,
                                line_width,
                                background,
                                prev_background,
                                opacity,
                                prev_opacity,
                                flags,
                            } => {
                                // (`(int)(backgroundAlpha * 255.0F) << 24`.)
                                let bg = if *flags & text_display::DEFAULT_BACKGROUND != 0 {
                                    let alpha =
                                        (self.text_background.clamp(0.0, 1.0) * 255.0) as u32;
                                    (alpha << 24) as i32
                                } else if prog >= 1.0 {
                                    *background
                                } else {
                                    argb_lerp(prog, *prev_background, *background)
                                };
                                let op = if prog >= 1.0 {
                                    *opacity as u8
                                } else {
                                    (i32::from(*prev_opacity)
                                        + (prog
                                            * (i32::from(*opacity) - i32::from(*prev_opacity))
                                                as f32)
                                            .floor()
                                            as i32) as i8 as u8
                                };
                                // Its lines are laid out when its state, its ground or its
                                // opacity is another than it was last drawn with, and every
                                // frame while some of its characters change.
                                let hinted_slot = te_idx
                                    .map(|ti| entity_tick.items[ti].display_slot)
                                    .filter(|&s| s != u32::MAX);
                                let slot = if let Some(slot) =
                                    hinted_slot.or_else(|| self.display_laid.get(&e.id).copied())
                                {
                                    if !self.display_laid_arena[slot as usize].shows(shared, bg, op)
                                    {
                                        let laid = self.lay_out_display_text(
                                            shared,
                                            (text, *line_width, *flags),
                                            bg,
                                            op,
                                        );
                                        self.display_rev = self.display_rev.wrapping_add(1);
                                        self.display_laid_arena[slot as usize] = laid;
                                    }
                                    slot
                                } else {
                                    let laid = self.lay_out_display_text(
                                        shared,
                                        (text, *line_width, *flags),
                                        bg,
                                        op,
                                    );
                                    let slot = self.display_laid_arena.len() as u32;
                                    self.display_laid_arena.push(laid);
                                    self.display_laid.insert(e.id, slot);
                                    self.display_rev = self.display_rev.wrapping_add(1);
                                    slot
                                };
                                let laid = &mut self.display_laid_arena[slot as usize];
                                if let Some(ti) = te_idx {
                                    let te = &mut entity_tick.items[ti];
                                    te.display_slot = slot;
                                    let interp_done = d.interp_duration <= 0
                                        || i64::from(e.age) - d.interp_start_tick
                                            >= i64::from(d.interp_duration);
                                    if interp_done && !laid.obfuscated {
                                        te.display_settled = true;
                                        if te.display_simple_center
                                            && te.text_idx == u32::MAX
                                            && e.name.is_none()
                                            && e.outline.is_none()
                                            && d.cur_shadow_radius <= 0.0
                                        {
                                            let r_base = f64::from(d.view_range) * 64.0;
                                            let tr = d.cur_xform.translation;
                                            let tidx = entity_tick.text_displays.len() as u32;
                                            entity_tick.text_displays.push(TickTextDisplay {
                                                entity_id: e.id,
                                                pos: e.position,
                                                reach_sq_base: r_base * r_base,
                                                half_w: f64::from(d.width) * 0.5,
                                                height: f64::from(d.height),
                                                eye_height: e.eye_height,
                                                no_cull: d.width == 0.0 || d.height == 0.0,
                                                on_fire: e.flags & shared::ON_FIRE != 0,
                                                translation: tr,
                                                has_tr: tr != [0.0; 3],
                                                brightness: d.brightness,
                                                see_through: *flags & text_display::SEE_THROUGH
                                                    != 0,
                                                tx: 1.0 - laid.size[0] * 0.5,
                                                ty: -laid.size[1],
                                                opacity: laid.opacity,
                                                has_bg: laid.has_bg,
                                                newest: laid.newest,
                                                glyphs_ptr: laid.glyphs.as_ptr() as usize,
                                                glyphs_len: laid.glyphs.len() as u32,
                                                single_page: laid.single_page,
                                                text_single_page: laid.text_single_page,
                                            });
                                            te.text_idx = tidx;
                                        }
                                    }
                                }
                                if defer_display_probe {
                                    let eye_block = if pos_stationary && let Some(ti) = te_idx {
                                        entity_tick.items[ti].eye_block
                                    } else {
                                        [
                                            here[0].floor() as i32,
                                            (here[1] + f64::from(e.eye_height)).floor() as i32,
                                            here[2].floor() as i32,
                                        ]
                                    };
                                    let probed = match laid.light_cache {
                                        Some((ep, st, blk, lv))
                                            if ep == terrain_epoch
                                                && st == terrain_stamp
                                                && blk == eye_block =>
                                        {
                                            lv
                                        }
                                        _ => {
                                            let lv = probes
                                                .probe(eye_block)
                                                .map_or((0, 15), |p| (p.block_light, p.sky_light));
                                            laid.light_cache =
                                                Some((terrain_epoch, terrain_stamp, eye_block, lv));
                                            lv
                                        }
                                    };
                                    light_pair = (
                                        if e.flags & shared::ON_FIRE != 0 {
                                            15
                                        } else {
                                            probed.0
                                        },
                                        probed.1,
                                    );
                                }
                                if self.pages.arrived(laid.newest) && !laid.glyphs.is_empty() {
                                    // `rotate_y(PI) * scale(-0.025)` = `scale(0.025, -0.025, 0.025)`,
                                    // followed by `translate([1.0 - size[0] / 2.0, -size[1], 0.0])`.
                                    let tx = 1.0 - laid.size[0] * 0.5;
                                    let ty = -laid.size[1];
                                    let mut m = at.0;
                                    for row in &mut m {
                                        row[0] *= 0.025;
                                        row[1] *= -0.025;
                                        row[2] *= 0.025;
                                        row[3] += row[0] * tx + row[1] * ty;
                                    }
                                    self.display_texts.push(DisplayTextRun {
                                        transform: Affine(m),
                                        light: light_pair,
                                        see_through: *flags & text_display::SEE_THROUGH != 0,
                                        opacity: laid.opacity,
                                        has_bg: laid.has_bg,
                                        away: away as f32,
                                        entity_id: e.id,
                                        slot,
                                        glyphs_ptr: laid.glyphs.as_ptr() as usize,
                                        glyphs_len: laid.glyphs.len() as u32,
                                        single_page: laid.single_page,
                                        text_single_page: laid.text_single_page,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            self.stats.entities += 1;
            if let Some((radius, strength)) = shadow
                && e.flags & shared::INVISIBLE == 0
            {
                self.add_shadow(
                    e.id,
                    pos_stationary,
                    terrain_epoch,
                    terrain_stamp,
                    here,
                    from,
                    radius,
                    strength,
                    away,
                    frame,
                    &mut probes,
                    table,
                    seen,
                );
            }
        }
        if !frame.frozen {
            entity_tick.display_rev = self.display_rev;
        }
        self.entity_tick = entity_tick;
        if use_partition {
            self.non_avatar_entities = non_avatars;
        }
        self.outline_from(None);
        // The tumbles of items that are gone go with them.
        if !self.tumbles.is_empty() {
            let mark = self.tumble_mark;
            self.tumbles.retain(|_, t| t.seen == mark);
        }
    }

    /// Lays out a text display's lines (`TextDisplayRenderer`, `TextDisplay.splitLines`)
    /// on a ground of `background` (ARGB) with its characters `opacity` of 255 opaque,
    /// and makes its records.
    fn lay_out_display_text(
        &mut self,
        state: &Arc<DisplayState>,
        (text, line_width, flags): (&nbt::Tag, i32, u8),
        background: i32,
        opacity: u8,
    ) -> LaidDisplayText {
        let mut styled: Vec<(char, Style)> = StyledText::from_nbt_in(text, &*self.lang)
            .spans
            .iter()
            .flat_map(|s| s.text.chars().map(|c| (c, s.style)))
            .collect();
        // (Nick Hider: a hologram that names the player.)
        if let Some(nick) = &self.nick {
            nick.apply(&mut styled);
        }
        let lines = wrap_text(&styled, line_width.max(1) as f32, &self.font);
        let width = lines.iter().map(|(_, w)| *w).fold(0.0_f32, f32::max).ceil();
        let height = (lines.len() as f32) * 10.0 - 1.0;
        let bg_alpha = ((background as u32) >> 24) as u8;
        let has_shadow = flags & text_display::SHADOW != 0;
        let mut quads = Vec::new();
        if bg_alpha > 0 {
            quads.push(sign::TextQuad {
                place: [-1.0, -1.0, width, height],
                slant: [0.0; 2],
                nearer: -0.01,
                colour: (background as u32) & 0xFF_FFFF,
                alpha: bg_alpha,
                ink: sign::Ink::Bar,
                around: 0.0,
            });
        }
        let mut obfuscated = false;
        let random = &mut self.random;
        let mut pick = |below: usize| next_random(random, below);
        for (row, (line, line_w)) in lines.iter().enumerate() {
            let x_off = if flags & text_display::ALIGN_LEFT != 0 {
                0.0
            } else if flags & text_display::ALIGN_RIGHT != 0 {
                width - *line_w
            } else {
                (width - *line_w) * 0.5
            };
            let y_off = (row * 10) as f32;
            let mut layout = sign::TextLayout::default();
            sign::line(
                &mut layout,
                line,
                &self.font,
                &mut pick,
                [x_off, y_off],
                0xFF_FFFF,
            );
            obfuscated |= layout.obfuscated;
            if has_shadow {
                for q in &layout.text {
                    quads.push(sign::TextQuad {
                        place: [
                            q.place[0] + 1.0,
                            q.place[1] + 1.0,
                            q.place[2] + 1.0,
                            q.place[3] + 1.0,
                        ],
                        nearer: -0.005,
                        colour: (q.colour >> 2) & 0x3F_3F3F,
                        alpha: opacity,
                        ..*q
                    });
                }
            }
            for mut q in layout.text {
                q.alpha = opacity;
                quads.push(q);
            }
        }
        // What changes every frame does not wait for its pictures.
        let (glyphs, newest) = sign::records(&quads, &mut self.pages, &self.font, obfuscated);
        let has_bg = bg_alpha > 0;
        let single_page = single_glyph_page(&glyphs);
        let text_single_page = if has_bg {
            single_glyph_page(glyphs.get(1..).unwrap_or(&[]))
        } else {
            single_page
        };
        LaidDisplayText {
            state: state.clone(),
            background,
            opacity,
            has_bg,
            size: [width, height],
            single_page,
            text_single_page,
            glyphs: glyphs.into(),
            newest,
            obfuscated,
            light_cache: None,
        }
    }

    /// How a dropped item is turned now with the Item Physics module on (where it takes
    /// the item's own x, y and z): its tumble brought to `clock` (none while the game is
    /// frozen) by how it moved in its last tick, begun when it is first seen. `yaw` is
    /// its own (`bobOffs`, random for each item), which one first seen lying keeps.
    /// Emits cached local-space parts at `parent` with `light`, preserving translucent sorting.
    #[inline]
    fn emit_cached_parts_into(
        instances: &mut Vec<Instance>,
        sorted: &mut Vec<(f32, std::ops::Range<usize>)>,
        parts: &[CachedHeldPart],
        parent: Affine,
        light: u32,
    ) {
        let mut i = 0;
        while i < parts.len() {
            let layer = parts[i].batch.0;
            let first = instances.len();
            while i < parts.len() && parts[i].batch.0 == layer {
                let p = &parts[i];
                instances.push(Instance {
                    batch: p.batch,
                    quads: p.quads,
                    transform: parent.then_inner(p.local),
                    light: light | p.light_flags,
                    colour: p.colour,
                    texture: p.texture,
                    hurt: false,
                    glint: p.glint,
                    source: p.source,
                });
                i += 1;
            }
            if matches!(
                layer,
                SKIN_SORTED | SKIN_INVISIBLE | ITEM_SORTED | REPEAT_TRANSLUCENT
            ) && let Some(inst) = instances.get(first)
            {
                let away = inst.transform.0.iter().map(|row| row[3] * row[3]).sum();
                sorted.push((away, first..instances.len()));
            }
        }
    }

    /// Cached front-end for [`Self::add_armour_stand`]: caches resolved stand body + worn +
    /// head + held parts local to `at` across frames when pose and equipment are unchanged.
    #[allow(clippy::too_many_arguments)]
    fn add_armour_stand_cached(
        &mut self,
        entity_id: i32,
        s: &Stand,
        at: Affine,
        y: f32,
        seen: bool,
        partial: f32,
        light: u32,
        atlases: Atlases,
        atlases_key: (Option<TextureId>, Option<TextureId>),
        glint_active: bool,
        glint_item_ready: bool,
        textures: &TextureTable,
    ) {
        let has_wings = !s.worn[1].is_empty()
            && s.worn[1]
                .c
                .equippable
                .is_some_and(|eq| eq.slot == EquipmentSlot::Chest)
            && s.worn[1].c.equipment_asset.as_deref().is_some_and(|asset| {
                self.equipment
                    .get(asset)
                    .is_some_and(|w| !w.wings.is_empty())
            });
        if has_wings {
            self.add_armour_stand(s, at, y, seen, partial, light, atlases, textures);
            return;
        }
        let yaw_bits = y.to_bits();
        let pose_bits = s.poses.map(|p| p.map(f32::to_bits));
        let assets_rev = self.held_assets_rev;
        let trims_rev = self.trims.revision();
        let skins_rev = self.skins.revision();
        let hit = self.cached_stands.get(&entity_id).is_some_and(|c| {
            c.small == s.small
                && c.seen == seen
                && c.yaw_bits == yaw_bits
                && c.pose_bits == pose_bits
                && c.show_arms == s.arms
                && c.no_base_plate == !s.plate
                && c.assets_rev == assets_rev
                && c.trims_rev == trims_rev
                && c.skins_rev == skins_rev
                && c.atlases == atlases_key
                && c.glint_active == glint_active
                && c.glint_item_ready == glint_item_ready
                && c.local_time.is_none_or(|lt| lt == self.local_time)
                && (0..4).all(|i| c.worn[i].matches(&s.worn[i]))
                && c.head.matches(&s.worn[0])
                && (0..2).all(|i| c.held[i].matches(&s.held[i]))
        });
        if hit {
            let c = &self.cached_stands[&entity_id];
            self.active_block_animated |= c.block_animated;
            Self::emit_cached_parts_into(
                &mut self.instances,
                &mut self.sorted,
                &c.parts,
                at,
                light,
            );
            return;
        }
        let uses_time = [&s.worn[0], &s.held[0], &s.held[1]].iter().any(|st| {
            st.c.item_model
                .as_deref()
                .is_some_and(|id| self.items.as_ref().is_some_and(|i| i.uses_local_time(id)))
        });
        let start_inst = self.instances.len();
        let start_sorted = self.sorted.len();
        let start_items_wanted = self.items_wanted.len();
        let start_unsettled = self.unsettled.get();
        let start_mobs_wanted = self.mob_textures_wanted.borrow().len();
        let prev_anim = self.active_block_animated;
        self.active_block_animated = 0;
        self.add_armour_stand(s, Affine::IDENTITY, y, seen, partial, 0, atlases, textures);
        let block_animated = self.active_block_animated;
        self.active_block_animated |= prev_anim;
        let settled = self.items_wanted.len() == start_items_wanted
            && self.unsettled.get() == start_unsettled
            && self.mob_textures_wanted.borrow().len() == start_mobs_wanted;
        self.sorted.truncate(start_sorted);
        let mut parts = Vec::with_capacity(self.instances.len() - start_inst);
        let mut has_scroll = false;
        let mut plain_light = true;
        for inst in self.instances.drain(start_inst..) {
            if inst.glint.scroll_bits().is_some() {
                has_scroll = true;
            }
            if inst.light & 0xFFFF != 0 || inst.hurt {
                plain_light = false;
            }
            parts.push(CachedHeldPart {
                batch: inst.batch,
                quads: inst.quads,
                local: inst.transform,
                light_flags: inst.light,
                colour: inst.colour,
                texture: inst.texture,
                glint: inst.glint,
                source: inst.source,
            });
        }
        if !plain_light {
            self.add_armour_stand(s, at, y, seen, partial, light, atlases, textures);
            return;
        }
        Self::emit_cached_parts_into(&mut self.instances, &mut self.sorted, &parts, at, light);
        if settled && !has_scroll && !parts.is_empty() {
            self.cached_stands.insert(
                entity_id,
                CachedArmourStand {
                    small: s.small,
                    seen,
                    yaw_bits,
                    pose_bits,
                    show_arms: s.arms,
                    no_base_plate: !s.plate,
                    worn: std::array::from_fn(|i| WornSlotKey::from_stack(&s.worn[i])),
                    head: HeldSlotKey::from_stack(&s.worn[0]),
                    held: std::array::from_fn(|i| HeldSlotKey::from_stack(&s.held[i])),
                    assets_rev,
                    trims_rev,
                    skins_rev,
                    atlases: atlases_key,
                    glint_active,
                    glint_item_ready,
                    local_time: uses_time.then_some(self.local_time),
                    block_animated,
                    parts,
                },
            );
        }
    }

    /// Gathers an armour stand placed at `at` (from [`stand_at`]) with what it wears
    /// and holds (`ArmorStandRenderer` with its layers); `y`: its yaw (`yRot`), which
    /// its base plate is turned back by; `seen`: the stand itself is drawn (one that is
    /// invisible is not, but for what it wears and holds).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_armour_stand(
        &mut self,
        s: &Stand,
        at: Affine,
        y: f32,
        seen: bool,
        partial: f32,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
    ) {
        let model = Model::ArmorStand { small: s.small };
        if seen && let Some(texture) = self.mob_texture(ARMOR_STAND, textures) {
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
        // `CustomHeadLayer`: skulls and non-armour head items (pumpkins, etc.).
        if !s.worn[0].is_empty()
            && let Some(on_head) = self.models.part_transform(model, "head", |name, m| {
                stand_part(name, m, s, y, true);
            })
        {
            self.add_head_item(
                at.then_inner(on_head),
                &s.worn[0],
                0.0,
                light,
                atlases,
                textures,
            );
        }
        // `WingsLayer`: elytra on the armour stand's back.
        if !s.worn[1].is_empty() {
            self.add_wings(
                at,
                &s.worn[1],
                s.small,
                false,
                s.elytra.at(partial),
                None,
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

    fn item_physics_turn(
        &mut self,
        e: &EntityRecord,
        yaw: f32,
        shape: tumble::Shape,
        clock: Option<f64>,
    ) -> [[f32; 3]; 3] {
        let motion = tumble::Motion {
            velocity: std::array::from_fn(|i| (e.position[i] - e.old_position[i]) as f32),
            on_ground: e.on_ground,
        };
        let strength = self.item_physics_tumble;
        let mark = self.tumble_mark;
        let t = self.tumbles.entry(e.id).or_insert_with(|| {
            let start = clock.unwrap_or(0.0);
            tumble::Tumble::new(e.id, yaw, shape, motion, start, strength)
        });
        t.seen = mark;
        if let Some(clock) = clock {
            t.advance(clock, motion, shape, strength);
        }
        tumble::columns(t.turn())
    }

    /// Draws one block state `state` at `at` as a mob carries or wears it (an enderman's
    /// carried block, a snow golem's pumpkin: `BlockModelRenderState.submit`), its faces
    /// shaded as the level's blocks are: its block model, then the model it shows beside
    /// it, if any (`display_block.rs`), in `light` or the block's own where that is more.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_block_at(
        &mut self,
        state: u32,
        at: Affine,
        light: u32,
        table: &BlockTable,
        atlases: Atlases,
        atlas_size: [f32; 2],
        textures: &TextureTable,
    ) {
        let info = table.state(state);
        let light = display_light(light, info);
        self.add_display_block_entity(state, at, light, textures);
        if info.flags & StateInfo::DRAWN == 0 {
            return;
        }
        let Some((id, mesh)) = self.block_mesh(state, MODEL_SEED, table, atlas_size) else {
            return;
        };
        let tints = info.tints;
        self.add_item(
            id,
            &mesh,
            at,
            |tint| block_tint(table, tints, tint),
            light | AS_BLOCK,
            Glint::None,
            atlases,
            textures,
        );
    }

    /// Draws one block state at `at` as primed TNT's is drawn and what a minecart carries
    /// (`BlockModelRenderState.submit` from their renderers): its faces shaded as an
    /// entity's are, not as the level's blocks; then the model it shows beside them, if
    /// any (`display_block.rs`); in `light` or the block's own where that is more.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_entity_block(
        &mut self,
        state: u32,
        at: Affine,
        light: u32,
        table: &BlockTable,
        atlases: Atlases,
        atlas_size: [f32; 2],
        textures: &TextureTable,
    ) {
        let info = table.state(state);
        let light = display_light(light, info);
        self.add_display_block_entity(state, at, light, textures);
        if info.flags & StateInfo::DRAWN == 0 {
            return;
        }
        let Some((id, mesh)) = self.block_mesh(state, MODEL_SEED, table, atlas_size) else {
            return;
        };
        let tints = info.tints;
        self.add_item(
            id,
            &mesh,
            at,
            |tint| block_tint(table, tints, tint),
            light,
            Glint::None,
            atlases,
            textures,
        );
    }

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
        let mut block_animated = 0u128;
        let mut quads: Vec<(bool, bool, i32, ItemQuad)> = parts
            .iter()
            .flat_map(|p| p.all())
            .map(|q| {
                if let Some(i) = q.animated_sprite {
                    block_animated |= ruthenium_assets::anim_bit(usize::from(i));
                }
                let quad = ItemQuad {
                    positions: q.positions(),
                    uvs: q.uvs().map(|[u, v]| [u / atlas_size[0], v / atlas_size[1]]),
                    direction: q.direction,
                };
                (
                    q.layer == Layer::Translucent,
                    q.layer == Layer::Solid,
                    q.tint_index,
                    quad,
                )
            })
            .collect();
        quads.sort_by_key(|(translucent, opaque, tint, _)| (*translucent, *opaque, *tint));
        let mut mesh = ItemMesh {
            block_animated,
            ..ItemMesh::default()
        };
        for (translucent, opaque, tint_index, quad) in quads {
            match mesh.runs.last_mut() {
                Some(run)
                    if (run.translucent, run.opaque, run.tint_index)
                        == (translucent, opaque, tint_index) =>
                {
                    run.count += 1;
                }
                _ => mesh.runs.push(Run {
                    block_atlas: true,
                    translucent,
                    opaque,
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
    pub(super) fn add_model(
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
        let local_time = self.local_time;
        let items = self.items.take()?;
        let has = |name: &str, _ignore_default: bool| has_component(stack, name);
        let held = held(stack, UNHELD, ItemContext::Ground, &has, local_time);
        let mut bounds: Option<([f32; 3], [f32; 3])> = None;
        let mut include = |p: [f32; 3]| include(&mut bounds, p);
        let mut any = false;
        let (models, parts) = (&self.models, &mut self.parts);
        let [all, edges] = &mut self.ground_points;
        all.clear();
        edges.clear();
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
                    // A flat picture's sides (all but its front and back, which face
                    // north and south) are around what it shows.
                    let first = edges.len();
                    for quad in &model.quads {
                        let side = !matches!(quad.direction, 2 | 3);
                        for p in quad.positions {
                            let p = placed.point(p);
                            include(p);
                            all.push(p);
                            if side {
                                edges.push(p);
                            }
                        }
                    }
                    if edges.len() == first {
                        edges.extend_from_slice(&all[all.len() - 4 * model.quads.len()..]);
                    }
                }
                // The game's own model of it, as [`Self::add_special`] places it.
                Some(special) => {
                    parts.clear();
                    super::draw_special_parts(models, special, parts);
                    for part in parts.iter() {
                        let to = placed.then_inner(part.transform);
                        let quads =
                            part.first_quad as usize..(part.first_quad + part.quads) as usize;
                        for face in &models.quads()[quads] {
                            for [x, y, z, ..] in face.corners {
                                let p = to.point([x / 16.0, y / 16.0, z / 16.0]);
                                include(p);
                                all.push(p);
                                edges.push(p);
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

    /// The points of the last [`Self::ground_bounds`]'s model that can be its lowest as it
    /// tumbles: a flat picture's edges, a thick model's corners.
    fn ground_outline(&self, shape: tumble::Shape) -> &[[f32; 3]] {
        let [all, edges] = &self.ground_points;
        match shape {
            tumble::Shape::Flat => edges,
            _ => all,
        }
    }

    /// Adds the shadow of an entity at `here` (`from` the camera), as the players' are
    /// added (`EntityRenderer.extractShadow`).
    #[allow(clippy::too_many_arguments)]
    fn add_shadow(
        &mut self,
        entity_id: i32,
        stationary: bool,
        terrain_epoch: u64,
        terrain_stamp: u64,
        here: [f64; 3],
        from: [f32; 3],
        radius: f32,
        strength: f32,
        away: f64,
        frame: &Frame,
        probes: &mut ruthenium_sim::scene::ProbeCache<'_>,
        table: &BlockTable,
        seen: &PlayerView<'_>,
    ) {
        if !self.show_shadows || self.shadow_picture.is_none() || away >= 256.0 {
            return;
        }
        let power = shadow::power(away, strength);
        let pos_bits = here.map(f64::to_bits);
        let radius_bits = radius.to_bits();
        let power_bits = power.to_bits();
        let ambient_bits = frame.environment.ambient_light.to_bits();
        if stationary
            && let Some(sc) = self.entity_shadows.get(&entity_id)
            && sc.terrain_epoch == terrain_epoch
            && sc.terrain_stamp == terrain_stamp
            && sc.sky_darken == seen.sky_darken
            && sc.pos_bits == pos_bits
            && sc.radius_bits == radius_bits
            && sc.power_bits == power_bits
            && sc.ambient_bits == ambient_bits
        {
            let room = MAX_SHADOW_PIECES.saturating_sub(self.shadows.len());
            self.stats.overflowed += sc.pieces.len().saturating_sub(room) as u64;
            let clamped = radius.min(32.0);
            self.shadows
                .extend(sc.pieces.iter().take(room).map(|&piece| ShadowRun {
                    origin: from,
                    radius: clamped,
                    piece,
                }));
            return;
        }
        let ground = |pos: [i32; 3]| {
            let below = probes.probe([pos[0], pos[1] - 1, pos[2]])?;
            let bounds = table.shadow_ground(u32::from(below.block))?;
            let over = probes.probe(pos)?;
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
            power,
            frame.environment.ambient_light,
            ground,
            &mut self.pieces,
        );
        if stationary {
            let sc = self.entity_shadows.entry(entity_id).or_default();
            sc.terrain_epoch = terrain_epoch;
            sc.terrain_stamp = terrain_stamp;
            sc.sky_darken = seen.sky_darken;
            sc.pos_bits = pos_bits;
            sc.radius_bits = radius_bits;
            sc.power_bits = power_bits;
            sc.ambient_bits = ambient_bits;
            sc.pieces.clear();
            sc.pieces.extend_from_slice(&self.pieces);
        }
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
pub(super) mod tests {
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
            mob: None,
            avatar: None,
            name: None,
            outline: None,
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

    /// The first-person fishing line leaves the rod where the FOV option and the
    /// player's own eyes put it: sprinting's wider view and a crouch's easing camera
    /// don't move it.
    #[test]
    fn the_first_person_line_leaves_from_the_options_near_plane_at_the_eyes() {
        let mut frame = Frame::new(
            std::time::Instant::now(),
            Arc::default(),
            Arc::from("minecraft:overworld"),
        );
        let p = &mut frame.player;
        p.entity_id = 7;
        p.old_position = [10.0, 64.0, 20.0];
        p.position = [10.0, 64.0, 21.0];
        p.eye_height = 1.27;
        p.first_person.held[0] = Stack {
            item: 1,
            count: 1,
            c: Arc::new(ruthenium_sim::item::Components {
                name: "minecraft:fishing_rod",
                ..Default::default()
            }),
            ..Stack::empty()
        };
        let partial = 0.25;
        // Looking south, level, with the rod still: from the eyes, 0.05 ahead, a tenth
        // of the plane's height down and 0.525 of its width to the right (west), all
        // times 960 / 70. At 70 degrees the plane is tan(35°) * 0.05 high, and 16:9
        // as wide.
        let height = (35.0_f64).to_radians().tan() * 0.05;
        let scale = 960.0 / 70.0;
        let want = [
            10.0 - 0.525 * height * 16.0 / 9.0 * scale,
            64.0 + 1.27 - 0.1 * height * scale,
            20.25 + 0.05 * scale,
        ];
        // The camera as drawn: sprinting at 77 degrees, or crouching, its eyes
        // easing down from 1.62.
        for (fov, eye) in [(70.0, 1.27), (77.0, 1.27), (70.0, 1.5), (77.0, 1.4)] {
            let camera = CameraPose {
                position: [10.0, 64.0 + eye, 20.25],
                y_rot: 0.0,
                x_rot: 0.0,
                fov,
            };
            let view = View::new(&camera, 16.0 / 9.0);
            let seen = PlayerView {
                camera: &camera,
                fov_option: 70.0,
                view: &view,
                view_distance: 8,
                entity_distance: 1.0,
                partial,
                sky_darken: 0,
                screen: [1600.0, 900.0],
            };
            let got = fishing_hand_pos(7, &frame, &seen, partial).expect("the local player");
            for axis in 0..3 {
                assert!(
                    (got[axis] - want[axis]).abs() < 1e-5,
                    "fov {fov}, eye {eye}: {got:?}, not {want:?}"
                );
            }
        }
        // Out of the first person (F5) the line leaves the body's hand, as another
        // player's: from the player as the frame has it to draw, and none without it.
        frame.camera_type = ruthenium_sim::perspective::CameraType::ThirdPersonBack;
        let camera = CameraPose {
            position: [10.0, 65.27, 16.25],
            y_rot: 0.0,
            x_rot: 0.0,
            fov: 70.0,
        };
        let view = View::new(&camera, 16.0 / 9.0);
        let seen = PlayerView {
            camera: &camera,
            fov_option: 70.0,
            view: &view,
            view_distance: 8,
            entity_distance: 1.0,
            partial,
            sky_darken: 0,
            screen: [1600.0, 900.0],
        };
        assert_eq!(fishing_hand_pos(7, &frame, &seen, partial), None);
    }

    use std::collections::BTreeMap;

    use ruthenium_prepare::exporters::ModelPart as LayerPart;

    use super::super::entity_golden as golden;
    use crate::terrain::CameraPose;

    /// The models with the game's parts where they rest, and no faces.
    pub(crate) fn models() -> ModelSet {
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

    pub(crate) fn close(got: Affine, want: &[f32; 12], what: &str) {
        for (i, (g, w)) in got.0.as_flattened().iter().zip(want).enumerate() {
            assert!(
                (g - w).abs() < 2e-4,
                "{what}: {i}: {g} is not {w}\n{got:?}\n{want:?}"
            );
        }
    }

    /// A posed model's parts against the game's, each found by the last name of its path.
    pub(crate) fn parts_are(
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
            scale: [1.0; 3],
            skip_draw: false,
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

    /// Item Physics: the game's items (the golden stacks) on the ground: at rest, the
    /// lowest point of the pile just clear of the ground, a flat one on its back, its
    /// front up, a thick one standing, each turned by its own yaw; turned any way as they
    /// tumble, still never in the ground, and about the middle of the pile.
    #[test]
    fn tumbled_items_lie_on_the_ground_and_never_in_it() {
        let (mut flat, mut thick) = (0, 0);
        for (n, ([_, bob, count, seed], ground, corners, _)) in golden::ITEMS.iter().enumerate() {
            let ground = placing(ground);
            let placed = place_item(Affine::IDENTITY, ground, false);
            let mut bounds = None;
            for p in *corners {
                include(&mut bounds, placed.point(*p));
            }
            let (low, high) = bounds.unwrap();
            let (depth, amount) = (high[2] - low[2], *count as usize);
            let mut places = Vec::new();
            scatter(amount, *seed as i32, depth, |at| places.push(at));
            let shape = if depth > FLAT {
                tumble::Shape::Thick
            } else {
                tumble::Shape::Flat
            };
            // The lowest point of all its copies, drawn at \`pose\`.
            let lowest = |pose: Affine| {
                let mut y = f32::MAX;
                for at in &places {
                    let m = place_item(pose.translate(*at), ground, false);
                    for p in *corners {
                        y = y.min(m.point(*p)[1]);
                    }
                }
                y
            };
            let what = format!("item {n}");
            let rest = tumble::columns(tumble::rest(*bob, shape));
            let settled = item_tumbled(Affine::IDENTITY, rest, (low, high), &[], &places);
            let least = lowest(settled);
            assert!((least - SETTLED_CLEAR).abs() < 1e-5, "{what}: {least}");
            if depth > FLAT {
                thick += 1;
                // Standing: up is up.
                let (o, up) = (settled.point([0.0; 3]), settled.point([0.0, 1.0, 0.0]));
                assert!((up[1] - o[1] - 1.0).abs() < 1e-5, "{what}");
            } else {
                flat += 1;
                // On its back: its own z is up, and it is no thicker than its pile.
                let (o, z) = (settled.point([0.0; 3]), settled.point([0.0, 0.0, 1.0]));
                assert!((z[1] - o[1] - 1.0).abs() < 1e-5, "{what}");
                let step = depth * 1.5 * amount.saturating_sub(1) as f32;
                let mut top = f32::MIN;
                for at in &places {
                    let m = place_item(settled.translate(*at), ground, false);
                    for p in *corners {
                        top = top.max(m.point(*p)[1]);
                    }
                }
                assert!(
                    top - least <= depth + step + 1e-5,
                    "{what}: {}",
                    top - least
                );
            }
            // Its yaw is its own: another turns it, nothing else does.
            let other = tumble::columns(tumble::rest(*bob + 1.0, shape));
            assert_ne!(
                item_tumbled(Affine::IDENTITY, other, (low, high), &[], &places),
                settled,
                "{what}"
            );
            // Turned any way, it is not in the ground, and the middle of its pile stays
            // over where the entity is.
            let middle: [f32; 3] = std::array::from_fn(|i| {
                let (a, b) = places.iter().fold((f32::MAX, f32::MIN), |(a, b), at| {
                    (a.min(low[i] + at[i]), b.max(high[i] + at[i]))
                });
                (a + b) / 2.0
            });
            for k in 0..12 {
                let a = k as f32 * 0.7;
                let turn = Affine::IDENTITY
                    .rotate_y(a)
                    .rotate_x(a * 1.3)
                    .rotate_z(a * 0.4);
                let at = |v: [f32; 3]| turn.point(v);
                let pose = item_tumbled(
                    Affine::IDENTITY,
                    [
                        at([1.0, 0.0, 0.0]),
                        at([0.0, 1.0, 0.0]),
                        at([0.0, 0.0, 1.0]),
                    ],
                    (low, high),
                    &[],
                    &places,
                );
                assert!(lowest(pose) >= SETTLED_CLEAR - 1e-5, "{what}, turn {k}");
                let m = pose.point(middle);
                assert!(m[0].abs() < 1e-5 && m[2].abs() < 1e-5, "{what}, turn {k}");
            }
        }
        assert!(flat > 0 && thick > 0, "{flat} flat, {thick} thick");
    }

    /// A flat picture that shows nothing in its frame's corners (a diamond) rests on
    /// what it shows when it stands on a corner of its frame: the frame's corner would
    /// lift it by a quarter of its width and more.
    #[test]
    fn a_tumbled_picture_rests_on_what_it_shows_not_its_frame() {
        let z = 1.0 / 32.0;
        let bounds = ([0.0, 0.0, -z], [1.0, 1.0, z]);
        let mut outline = Vec::new();
        for p in [[0.5, 0.0], [1.0, 0.5], [0.5, 1.0], [0.0, 0.5]] {
            outline.extend([[p[0], p[1], -z], [p[0], p[1], z]]);
        }
        // Up on the frame's corner, turned an eighth about its front.
        let turn = Affine::IDENTITY.rotate_z(std::f32::consts::FRAC_PI_4);
        let at = |v: [f32; 3]| turn.point(v);
        let turn = [
            at([1.0, 0.0, 0.0]),
            at([0.0, 1.0, 0.0]),
            at([0.0, 0.0, 1.0]),
        ];
        let lowest = |pose: Affine| {
            outline
                .iter()
                .map(|p| pose.point(*p)[1])
                .fold(f32::MAX, f32::min)
        };
        let pose = item_tumbled(Affine::IDENTITY, turn, bounds, &outline, &[[0.0; 3]]);
        assert!(
            (lowest(pose) - SETTLED_CLEAR).abs() < 1e-5,
            "{}",
            lowest(pose)
        );
        let framed = item_tumbled(Affine::IDENTITY, turn, bounds, &[], &[[0.0; 3]]);
        assert!(lowest(framed) - SETTLED_CLEAR > 0.2, "{}", lowest(framed));
        // A pile is as one: the lowest copy's point on the ground.
        let places = [[0.0; 3], [0.1, -0.2, 0.0625]];
        let pose = item_tumbled(Affine::IDENTITY, turn, bounds, &outline, &places);
        let least = places
            .iter()
            .map(|at| lowest(pose.translate(*at)))
            .fold(f32::MAX, f32::min);
        assert!((least - SETTLED_CLEAR).abs() < 1e-5, "{least}");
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
            scale: [1.0; 3],
            skip_draw: false,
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

    #[test]
    fn crystal_beam_emits_eight_tapered_quads_with_scrolling_v() {
        let mut out = Vec::new();
        let tex = TextureId::MISSING;
        crystal_beam_quads(
            [0.0, 10.0, 0.0],
            [0, 18, 0],
            [0.0, 10.0, 0.0],
            12.0,
            0xF0F0,
            CardinalLight::Default,
            tex,
            &mut out,
        );
        assert_eq!(out.len(), 8);
        for q in &out {
            assert_eq!(q.texture, tex);
            // Far end (target) is black; near end (crystal) is white-shaded.
            assert_eq!(q.colours[0] & 0x00FF_FFFF, 0);
            assert_eq!(q.colours[3] & 0x00FF_FFFF, 0);
            assert!(q.colours[1] & 0xFF > 100);
            assert!(q.uvs[1][1] > q.uvs[0][1], "V increases along beam length");
        }
    }

    #[test]
    fn display_orientation_covers_all_billboard_modes() {
        let fixed = display_orientation(0, (90.0, 0.0), (0.0, 0.0));
        let p = fixed.point([0.0, 0.0, 1.0]);
        assert!((p[0] + 1.0).abs() < 1e-5 && p[2].abs() < 1e-5);
        for mode in 0..=3u8 {
            let m = display_orientation(mode, (45.0, 15.0), (120.0, -30.0));
            for row in m.0 {
                assert!(row.iter().all(|c| c.is_finite()));
            }
        }
    }

    /// The first state of block `name` with `properties`.
    fn block_state(name: &str, properties: &[(&str, &str)]) -> u32 {
        use ruthenium_data::v26_3::blocks::{BlockState, STATE_COUNT};
        (0..STATE_COUNT as u32)
            .find(|&id| {
                BlockState::from_id(id).unwrap().block().name() == name
                    && properties
                        .iter()
                        .all(|(p, v)| ruthenium_sim::block::state::get(id, p) == Some(*v))
            })
            .unwrap()
    }

    #[test]
    fn block_displays_show_the_block_entity_models_of_their_states() {
        let models = |name: &str, properties: &[(&str, &str)]| {
            let state = block_state(name, properties);
            Kind::of(state).map(|kind| display_models(kind, state))
        };
        let chest = |half| models("minecraft:chest", &[("facing", "east"), ("type", half)]);
        assert_eq!(chest("single"), Some(vec![(Model::Chest, Pose::Rest)]));
        assert_eq!(chest("left"), Some(vec![(Model::ChestLeft, Pose::Rest)]));
        assert_eq!(
            models("minecraft:ender_chest", &[]),
            Some(vec![(Model::Chest, Pose::Rest)])
        );
        assert_eq!(
            models("minecraft:red_shulker_box", &[]),
            Some(vec![(Model::Shulker, Pose::Shulker(0.0))])
        );
        assert_eq!(
            models("minecraft:zombie_wall_head", &[]),
            Some(vec![(Model::Skull(Skull::Zombie), Pose::Skull(0.0))])
        );
        assert_eq!(
            models("minecraft:white_wall_banner", &[]),
            Some(vec![
                (Model::WallBanner, Pose::Rest),
                (Model::WallFlag, Pose::Flag(0.0))
            ])
        );
        // A player's head has no owner here; a sign's text is not its model; a block of
        // its own model has none.
        assert_eq!(models("minecraft:player_head", &[]), Some(Vec::new()));
        assert_eq!(models("minecraft:oak_sign", &[]), Some(Vec::new()));
        assert_eq!(models("minecraft:stone", &[]), None);
    }

    /// The lines `text` is wrapped into at `max_width`, where every character is 6 wide but
    /// a space, which is 4 (as in the game's font for `A` and ` `).
    fn wrapped(text: &str, max_width: f32) -> Vec<(String, f32)> {
        let space = Glyph {
            advance: 4.0,
            ..Glyph::MISSING
        };
        let font = Font::of_glyphs([(' ', space)]);
        let chars: Vec<(char, Style)> = text.chars().map(|c| (c, Style::default())).collect();
        wrap_text(&chars, max_width, &font)
            .into_iter()
            .map(|(line, width)| (line.into_iter().map(|(c, _)| c).collect(), width))
            .collect()
    }

    /// (Each case's lines are those 26.3's `StringSplitter.splitLines` gives with the same
    /// widths.)
    #[test]
    fn wrap_text_splits_lines_as_the_games_string_splitter() {
        let lines = |text, max_width| -> Vec<String> {
            wrapped(text, max_width)
                .into_iter()
                .map(|(l, _)| l)
                .collect()
        };
        assert_eq!(lines("", 200.0), Vec::<String>::new());
        assert_eq!(lines("A", 200.0), ["A"]);
        // A newline at the end leaves an empty line after it.
        assert_eq!(lines("A\n", 200.0), ["A", ""]);
        assert_eq!(lines("A\n\n", 200.0), ["A", "", ""]);
        assert_eq!(lines("\nA", 200.0), ["", "A"]);
        // A space that would go past the width ends the line, and goes with it.
        assert_eq!(lines("A ", 6.0), ["A"]);
        assert_eq!(lines("A B", 6.0), ["A", "B"]);
        // Words wrap at their last space; one too long is cut where it does not fit.
        assert_eq!(lines("AA BB", 20.0), ["AA", "BB"]);
        assert_eq!(lines("AAAAA", 20.0), ["AAA", "AA"]);
        assert_eq!(lines("A AAAA", 20.0), ["A", "AAA", "A"]);
        // The first character always fits.
        assert_eq!(lines("AA", 1.0), ["A", "A"]);
        assert_eq!(wrapped("AA B", 200.0), [("AA B".to_owned(), 22.0)]);
    }

    #[test]
    fn skull_of_item_recognises_all_skulls_and_excludes_pumpkins() {
        for name in [
            "minecraft:skeleton_skull",
            "minecraft:wither_skeleton_skull",
            "minecraft:player_head",
            "minecraft:zombie_head",
            "minecraft:creeper_head",
            "minecraft:piglin_head",
            "minecraft:dragon_head",
        ] {
            assert!(BlockEntityRenderer::skull_of_item(name).is_some(), "{name}");
        }
        assert!(BlockEntityRenderer::skull_of_item("minecraft:carved_pumpkin").is_none());
        assert!(BlockEntityRenderer::skull_of_item("minecraft:diamond_helmet").is_none());
    }

    #[test]
    fn a_falling_blocks_faces_are_shaded_by_their_own_direction_or_their_override() {
        let quad = |direction: u8, shade_direction: Option<u8>| {
            BakedQuad::new(
                [[0.0; 3]; 4],
                [[0.0; 2]; 4],
                direction,
                -1,
                shade_direction,
                0,
                Layer::Solid,
                false,
                None,
            )
        };
        // `CardinalLighting.DEFAULT` and `NETHER`, by `Direction`: down, up, north, south,
        // west, east.
        let usual = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];
        let nether = [0.9, 0.9, 0.8, 0.8, 0.6, 0.6];
        for d in 0..6 {
            let own = quad(d as u8, None);
            assert_eq!(falling_quad_shade(&own, CardinalLight::Default), usual[d]);
            assert_eq!(falling_quad_shade(&own, CardinalLight::Nether), nether[d]);
            // (`shade_direction_override`: the side of a block shaded as its top.)
            let over = quad(d as u8, Some(1));
            assert_eq!(falling_quad_shade(&over, CardinalLight::Default), 1.0);
        }
    }

    #[test]
    fn entity_shade_matches_overworld_and_nether_lights() {
        let up = entity_shade([0.0, 1.0, 0.0], CardinalLight::Default);
        let down = entity_shade([0.0, -1.0, 0.0], CardinalLight::Default);
        assert!((up - 1.0).abs() < 1e-5, "up face is fully lit: {up}");
        assert!(
            (down - 0.4).abs() < 1e-5,
            "down face has only ambient: {down}"
        );
        let nether_down = entity_shade([0.0, -1.0, 0.0], CardinalLight::Nether);
        assert!(
            nether_down > down,
            "nether second light illuminates bottom face: {nether_down} vs {down}"
        );
    }

    #[test]
    fn item_frame_transform_places_back_on_wall_for_all_six_directions() {
        // Matches `ItemFrameRenderer.submit` + `template_item_frame.json` (back face at z = 15.5/16)
        // for block_pos = [10, 64, 20] across all 6 facing directions.
        for dir in 0..6u8 {
            let step = STEPS[usize::from(dir)];
            let entity_pos = [
                10.5 - step[0] as f32 * 0.46875,
                64.5 - step[1] as f32 * 0.46875,
                20.5 - step[2] as f32 * 0.46875,
            ];
            let base = Affine::IDENTITY.translate(entity_pos);
            let frame_at = item_frame_transform(base, dir);
            let placed = frame_at.translate([-0.5, -0.5, -0.5]);
            // `template_item_frame.json` back centre `[0.5, 0.5, 15.5/16]` sits at `entity_pos`.
            let back_center = placed.point([0.5, 0.5, 15.5 / 16.0]);
            for a in 0..3 {
                assert!(
                    (back_center[a] - entity_pos[a]).abs() < 1e-5,
                    "dir={dir} axis={a}: got {} want {}",
                    back_center[a],
                    entity_pos[a]
                );
            }
            // The outer wall face (`z = 16/16`) sits flush on the supporting block face.
            let wall_face = placed.point([0.5, 0.5, 1.0]);
            let want_wall = [
                10.5 - step[0] as f32 * 0.5,
                64.5 - step[1] as f32 * 0.5,
                20.5 - step[2] as f32 * 0.5,
            ];
            for a in 0..3 {
                assert!(
                    (wall_face[a] - want_wall[a]).abs() < 1e-5,
                    "dir={dir} wall axis={a}: got {} want {}",
                    wall_face[a],
                    want_wall[a]
                );
            }
        }
    }
}
