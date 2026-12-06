//! Boats, rafts and minecarts (`BoatRenderer`, `RaftRenderer`, `MinecartRenderer`,
//! `TntMinecartRenderer`): their models from the game's layers, turned and wobbled as the
//! game's renderers turn them, a boat's paddles rowing, its water patch (depth only, so
//! that no water is drawn inside it) and what a minecart carries.

use std::sync::LazyLock;

use ruthenium_javamath::mth;
use ruthenium_sim::entity::rail::{self, OnRail};
use ruthenium_sim::entity::vehicle_look::{BoatLook, CartKind, Hurt, MinecartLook, Wood};
use ruthenium_sim::scene::EntityRecord;

use super::entities::{DEGREES, FLASH, flashes, swell};
use super::*;
use crate::block_entity::model::Moved;

/// The minecarts' one picture, below `textures/entity`.
const MINECART: &str = "minecart/minecart";
/// `AbstractBoatRenderer`'s and `AbstractMinecartRenderer`'s `shadowRadius`.
pub(super) const BOAT_SHADOW: (f32, f32) = (0.8, 1.0);
pub(super) const MINECART_SHADOW: (f32, f32) = (0.7, 1.0);
/// The water patch's layer (`ModelLayers.BOAT_WATER_PATCH`).
const WATER_PATCH: &str = "minecraft:boat#water_patch";

/// Each wood's boat and chest boat: their layers and pictures (`EntityRenderers`:
/// `ModelLayers.<WOOD>_BOAT`, `<WOOD>_CHEST_BOAT`; the picture is named as the layer).
static BOATS: LazyLock<Vec<[(String, String); 2]>> = LazyLock::new(|| {
    Wood::ALL
        .iter()
        .map(|w| {
            ["boat", "chest_boat"].map(|kind| {
                let path = format!("{kind}/{}", w.name());
                (format!("minecraft:{path}#main"), path)
            })
        })
        .collect()
});

/// The pictures boats and minecarts need, by their path below `textures/entity`.
pub(super) fn texture_paths() -> impl Iterator<Item = String> {
    BOATS
        .iter()
        .flatten()
        .map(|(_, path)| path.clone())
        .chain([MINECART.to_owned()])
}

/// A boat's layer and picture.
fn boat_model(wood: Wood, chest: bool) -> (&'static str, &'static str) {
    let i = Wood::ALL.iter().position(|w| *w == wood).unwrap_or(0);
    let (layer, path) = &BOATS[i][usize::from(chest)];
    (layer, path)
}

/// A minecart's layer (`EntityRenderers`: `ModelLayers.MINECART`, `CHEST_MINECART` ...).
fn minecart_layer(kind: CartKind) -> &'static str {
    match kind {
        CartKind::Plain => "minecraft:minecart#main",
        CartKind::Chest => "minecraft:chest_minecart#main",
        CartKind::CommandBlock => "minecraft:command_block_minecart#main",
        CartKind::Furnace => "minecraft:furnace_minecart#main",
        CartKind::Hopper => "minecraft:hopper_minecart#main",
        CartKind::Spawner => "minecraft:spawner_minecart#main",
        CartKind::Tnt => "minecraft:tnt_minecart#main",
    }
}

/// `Mth.equal` (floats).
fn equal(a: f32, b: f32) -> bool {
    (b - a).abs() < 1.0e-5
}

/// `Mth.clampedLerp` (floats).
fn clamped_lerp(factor: f32, min: f32, max: f32) -> f32 {
    if factor < 0.0 {
        min
    } else if factor > 1.0 {
        max
    } else {
        mth::lerp(factor, min, max)
    }
}

/// `Entity.getYRot(partial)` and `getXRot(partial)`.
fn turned_at(e: &EntityRecord, partial: f32) -> (f32, f32) {
    if partial == 1.0 {
        (e.y_rot, e.x_rot)
    } else {
        (
            mth::rot_lerp(partial, e.old_rot.0, e.y_rot),
            mth::lerp(partial, e.old_rot.1, e.x_rot),
        )
    }
}

/// What `AbstractBoatRenderer` draws a boat by (`BoatRenderState`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BoatPose {
    pub y_rot: f32,
    pub hurt_time: f32,
    pub hurt_dir: i32,
    pub damage_time: f32,
    pub bubble_angle: f32,
    pub under_water: bool,
    /// The left and the right paddle's rowing time.
    pub rowing: [f32; 2],
}

impl BoatPose {
    /// `AbstractBoatRenderer.extractRenderState`.
    pub(super) fn of(e: &EntityRecord, b: &BoatLook, partial: f32) -> BoatPose {
        let (hurt_time, damage_time) = b.hurt.at(partial);
        BoatPose {
            y_rot: turned_at(e, partial).0,
            hurt_time,
            hurt_dir: b.hurt.dir,
            damage_time,
            bubble_angle: b.bubble_angle(partial),
            under_water: b.under_water,
            rowing: [b.rowing_time(0, partial), b.rowing_time(1, partial)],
        }
    }
}

/// The bubble column's rock: a turn by `radians` about (1, 0, 1), as JOML makes it of
/// `Quaternionf.setAngleAxis`, whose axis it does not make of length one (so it scales a
/// little too), and `Matrix4f.rotate`.
fn bubble_rock(radians: f32) -> Affine {
    let half = radians * 0.5;
    let s = half.sin();
    let (x, y, z, w) = (s, 0.0f32, s, half.cos());
    let (w2, x2, y2, z2) = (w * w, x * x, y * y, z * z);
    let (zw, xy, xz, yw, yz, xw) = (z * w, x * y, x * z, y * w, y * z, x * w);
    let (dzw, dxy, dxz, dyw, dyz, dxw) = (zw + zw, xy + xy, xz + xz, yw + yw, yz + yz, xw + xw);
    // (JOML's `rmIJ`: column I, row J.)
    let m00 = w2 + x2 - z2 - y2;
    let m01 = dxy + dzw;
    let m02 = dxz - dyw;
    let m10 = -dzw + dxy;
    let m11 = y2 - z2 + w2 - x2;
    let m12 = dyz + dxw;
    let m20 = dyw + dxz;
    let m21 = dyz - dxw;
    let m22 = z2 - y2 - x2 + w2;
    Affine([
        [m00, m10, m20, 0.0],
        [m01, m11, m21, 0.0],
        [m02, m12, m22, 0.0],
    ])
}

/// Where a boat's model is drawn (`AbstractBoatRenderer.submit`), from its place.
pub(super) fn boat_at(base: Affine, s: &BoatPose) -> Affine {
    let mut at = base
        .translate([0.0, 0.375, 0.0])
        .rotate_y((180.0 - s.y_rot) * DEGREES);
    if let Some(turn) = Hurt::wobble(s.hurt_time, s.damage_time, s.hurt_dir) {
        at = at.rotate_x(turn * DEGREES);
    }
    if !s.under_water && !equal(s.bubble_angle, 0.0) {
        at = at.then_inner(bubble_rock(s.bubble_angle * DEGREES));
    }
    at.scale([-1.0, -1.0, 1.0]).rotate_y(90.0 * DEGREES)
}

/// Whether a boat's water patch is drawn: a boat's (`BoatRenderer.submitTypeAdditions`),
/// not a raft's, while it is not under water.
pub(super) fn boat_water_patch(wood: Wood, under_water: bool) -> bool {
    wood != Wood::Bamboo && !under_water
}

/// Turns a paddle as far round as it has rowed (`AbstractBoatModel.animatePaddle`); side
/// 0 is the left. (The game's own literals.)
#[allow(clippy::approx_constant)]
pub(super) fn boat_paddle(time: f32, side: usize, m: &mut Moved) {
    m.rotation[0] = clamped_lerp(
        (mth::sin(f64::from(-time)) + 1.0) / 2.0,
        -1.047_197_6,
        -0.261_799_4,
    );
    let y = clamped_lerp(
        (mth::sin(f64::from(-time + 1.0)) + 1.0) / 2.0,
        -0.785_398_2,
        0.785_398_2,
    );
    m.rotation[1] = if side == 1 { 3.141_592_7 - y } else { y };
}

/// Poses a boat's part: its paddles row.
pub(super) fn boat_part(name: &str, m: &mut Moved, s: &BoatPose) -> bool {
    match name {
        "left_paddle" => boat_paddle(s.rowing[0], 0, m),
        "right_paddle" => boat_paddle(s.rowing[1], 1, m),
        _ => {}
    }
    true
}

/// What `AbstractMinecartRenderer` draws a minecart by (`MinecartRenderState`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CartPose {
    pub id: i32,
    pub new_render: bool,
    /// Where it is drawn (`x`, `y`, `z`).
    pub at: [f64; 3],
    pub x_rot: f32,
    pub y_rot: f32,
    pub hurt_time: f32,
    pub hurt_dir: i32,
    pub damage_time: f32,
    pub offset: i32,
    pub on_rail: Option<OnRail>,
    /// A TNT minecart's fuse left (`fuseRemainingInTicks`), or -1.
    pub fuse: f32,
}

impl CartPose {
    /// `AbstractMinecartRenderer.extractRenderState` (and `TntMinecartRenderer`'s), the
    /// minecart drawn at `at`.
    pub(super) fn of(e: &EntityRecord, m: &MinecartLook, at: [f64; 3], partial: f32) -> CartPose {
        let (hurt_time, damage_time) = m.hurt.at(partial);
        // `newExtractState` without steps to go through: as it is turned now.
        let (y_rot, x_rot) = if m.new_behaviour {
            (e.y_rot, e.x_rot)
        } else {
            turned_at(e, partial)
        };
        let on_rail = m
            .rails
            .filter(|_| !m.new_behaviour)
            .and_then(|patch| rail::on_rail(&|p| patch.at(p), at));
        CartPose {
            id: e.id,
            new_render: m.new_behaviour,
            at,
            x_rot,
            y_rot,
            hurt_time,
            hurt_dir: m.hurt.dir,
            damage_time,
            offset: m.offset,
            on_rail,
            fuse: if m.kind == CartKind::Tnt {
                m.fuse_left(partial)
            } else {
                -1.0
            },
        }
    }
}

/// Where a minecart's model and what it carries are drawn (`AbstractMinecartRenderer.submit`
/// with `newRender` or `oldRender`, and `TntMinecartRenderer.submitMinecartContents`),
/// from its place: the model's place, the block's (a block of one, at its corner), and
/// whether the block is white.
pub(super) fn minecart_at(base: Affine, s: &CartPose) -> (Affine, Affine, bool) {
    // A little apart, each its own way, so that two in one place do not flicker.
    let seed = i64::from(s.id).wrapping_mul(493_286_711);
    let offset_seed = seed
        .wrapping_mul(seed)
        .wrapping_mul(4_392_167_121)
        .wrapping_add(seed.wrapping_mul(98_761));
    let apart = |shift: u32| (((offset_seed >> shift & 7) as f32 + 0.5) / 8.0 - 0.5) * 0.004;
    let mut at = base.translate([apart(16), apart(20), apart(24)]);
    if s.new_render {
        at = at
            .rotate_y(s.y_rot * DEGREES)
            .rotate_z(-s.x_rot * DEGREES)
            .translate([0.0, 0.375, 0.0]);
    } else {
        let (mut x_rot, mut rotation) = (s.x_rot, s.y_rot);
        if let Some(r) = s.on_rail {
            let [x, y, z] = s.at;
            at = at.translate([
                (r.position[0] - x) as f32,
                ((r.front[1] + r.back[1]) / 2.0 - y) as f32,
                (r.position[2] - z) as f32,
            ]);
            let d: [f64; 3] = std::array::from_fn(|i| r.back[i] - r.front[i]);
            let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if length != 0.0 {
                let d = d.map(|c| c / length);
                rotation = (d[2].atan2(d[0]) * 180.0 / std::f64::consts::PI) as f32;
                x_rot = (d[1].atan() * 73.0) as f32;
            }
        }
        at = at
            .translate([0.0, 0.375, 0.0])
            .rotate_y((180.0 - rotation) * DEGREES)
            .rotate_z(-x_rot * DEGREES);
    }
    if let Some(turn) = Hurt::wobble(s.hurt_time, s.damage_time, s.hurt_dir) {
        at = at.rotate_x(turn * DEGREES);
    }
    let mut block = at
        .scale([0.75; 3])
        .translate([-0.5, (s.offset - 8) as f32 / 16.0, 0.5])
        .rotate_y(90.0 * DEGREES);
    if s.fuse > -1.0 && s.fuse < 10.0 {
        let swell = swell(s.fuse);
        block = block
            .translate([-swell * 0.5, 0.0, -swell * 0.5])
            .scale([1.0 + swell; 3]);
    }
    (at.scale([-1.0, -1.0, 1.0]), block, flashes(s.fuse))
}

impl BlockEntityRenderer {
    /// Adds a layer's parts, posed by `moves`, as `drawn` says.
    fn vehicle_layer(
        &mut self,
        layer: &str,
        at: Affine,
        (render_layer, texture): (u8, TextureId),
        light: u32,
        moves: impl FnMut(&str, &mut Moved) -> bool,
    ) {
        self.parts.clear();
        if !self.models.draw_layer(layer, &mut self.parts, moves) {
            return;
        }
        for p in &self.parts {
            self.instances.push(Instance {
                batch: (render_layer, 0, p.first_quad),
                quads: p.quads,
                transform: at.then_inner(p.transform),
                light,
                colour: WHITE,
                texture,
                hurt: false,
                glint: Glint::None,
                source: 0,
            });
        }
    }

    /// Adds a boat or raft drawn at `base` (its place, from the camera).
    pub(super) fn add_boat(
        &mut self,
        e: &EntityRecord,
        b: &BoatLook,
        base: Affine,
        partial: f32,
        light: u32,
        textures: &TextureTable,
    ) {
        let (layer, path) = boat_model(b.wood, b.chest);
        let Some(texture) = self
            .textures
            .get(path)
            .copied()
            .filter(|t| textures.is_ready(*t))
        else {
            return;
        };
        let s = BoatPose::of(e, b, partial);
        let at = boat_at(base, &s);
        self.vehicle_layer(layer, at, (CUTOUT_FACES, texture), light, |name, m| {
            boat_part(name, m, &s)
        });
        if boat_water_patch(b.wood, s.under_water) {
            self.vehicle_layer(WATER_PATCH, at, (WATER_MASK, texture), light, |_, _| true);
        }
    }

    /// Adds a minecart drawn at `base` (its place `at`, from the camera), and what it
    /// carries.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_minecart(
        &mut self,
        e: &EntityRecord,
        m: &MinecartLook,
        at: [f64; 3],
        base: Affine,
        partial: f32,
        light: u32,
        table: &BlockTable,
        atlases: Atlases,
        atlas_size: [f32; 2],
        textures: &TextureTable,
    ) {
        let s = CartPose::of(e, m, at, partial);
        let (model_at, block_at, white) = minecart_at(base, &s);
        // What it carries: a block entity's model (a chest), or the block's.
        let state = m.display_block();
        if Kind::of(state).is_some() {
            self.add_display_block_entity(state, block_at, light, textures);
        } else {
            let light = light | if white { FLASH } else { 0 };
            self.add_entity_block(state, block_at, light, table, atlases, atlas_size, textures);
        }
        if let Some(texture) = self
            .textures
            .get(MINECART)
            .copied()
            .filter(|t| textures.is_ready(*t))
        {
            self.vehicle_layer(
                minecart_layer(m.kind),
                model_at,
                (CUTOUT_FACES, texture),
                light,
                |_, _| true,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ruthenium_prepare::exporters::ModelPart as LayerPart;

    use super::super::vehicle_golden as golden;
    use super::*;

    /// The game's layers with their parts where they rest, and no faces.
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
        // (The set needs its own models' layers too.)
        let mut layers: BTreeMap<String, LayerPart> = Model::ALL
            .iter()
            .map(|m| (m.layer().to_owned(), empty.clone()))
            .collect();
        for (layer, path, _) in golden::REST {
            if path.is_empty() {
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

    /// A posed layer's parts against the game's, each found by the last name of its path.
    fn parts_are(
        set: &ModelSet,
        layer: &str,
        at: Affine,
        want: golden::Parts,
        what: &str,
        mut moves: impl FnMut(&str, &mut Moved),
    ) {
        assert!(!want.is_empty(), "{what}");
        for (path, rows) in want {
            let name = path.rsplit('/').next().unwrap_or_default();
            let part = set
                .layer_part_transform(layer, name, &mut moves)
                .unwrap_or_else(|| panic!("{what}: no part {name}"));
            close(at.then_inner(part), rows, &format!("{what} {path}"));
        }
    }

    #[test]
    fn boats_and_rafts_are_posed_as_the_games() {
        let set = models();
        let layers = [
            "minecraft:boat/oak#main",
            "minecraft:chest_boat/oak#main",
            "minecraft:boat/bamboo#main",
            "minecraft:chest_boat/bamboo#main",
        ];
        let (mut rocked, mut rowed, mut wobbled) = (0, 0, 0);
        for (n, (model, s, want, patch)) in golden::BOATS.iter().enumerate() {
            let pose = BoatPose {
                y_rot: s[0],
                hurt_time: s[1],
                hurt_dir: s[2] as i32,
                damage_time: s[3],
                bubble_angle: s[4],
                under_water: s[5] != 0.0,
                rowing: [s[6], s[7]],
            };
            let at = boat_at(Affine::IDENTITY, &pose);
            let what = format!("boat {n}");
            parts_are(
                &set,
                layers[usize::from(*model)],
                at,
                want,
                &what,
                |name, m| {
                    boat_part(name, m, &pose);
                },
            );
            // The water patch: a boat's (not a raft's), out of the water.
            let wood = if *model < 2 { Wood::Oak } else { Wood::Bamboo };
            let drawn = boat_water_patch(wood, pose.under_water);
            assert_eq!(patch.is_some(), drawn, "{what}");
            if let Some(patch) = patch {
                parts_are(&set, WATER_PATCH, at, patch, &what, |_, _| {});
            }
            rocked += usize::from(!pose.under_water && pose.bubble_angle != 0.0);
            rowed += usize::from(pose.rowing != [0.0; 2]);
            wobbled += usize::from(pose.hurt_time > 0.0 && pose.damage_time > 0.0);
        }
        assert!(
            rocked > 5 && rowed > 5 && wobbled > 5,
            "{rocked} {rowed} {wobbled}"
        );
    }

    #[test]
    fn minecarts_and_what_they_carry_are_posed_as_the_games() {
        let set = models();
        let (mut on_rails, mut new, mut swelled) = (0, 0, 0);
        for (n, (s, want, block, white)) in golden::MINECARTS.iter().enumerate() {
            let on_rail = (s[11] != 0.0).then(|| OnRail {
                position: [s[12], s[13], s[14]],
                front: [s[15], s[16], s[17]],
                back: [s[18], s[19], s[20]],
            });
            let pose = CartPose {
                id: s[0] as i32,
                new_render: s[1] != 0.0,
                at: [s[2], s[3], s[4]],
                x_rot: s[5] as f32,
                y_rot: s[6] as f32,
                hurt_time: s[7] as f32,
                hurt_dir: s[8] as i32,
                damage_time: s[9] as f32,
                offset: s[10] as i32,
                on_rail,
                fuse: s[21] as f32,
            };
            let (model_at, block_at, flash) = minecart_at(Affine::IDENTITY, &pose);
            let what = format!("minecart {n}");
            parts_are(
                &set,
                "minecraft:minecart#main",
                model_at,
                want,
                &what,
                |_, _| {},
            );
            close(block_at, block, &format!("{what} block"));
            assert_eq!(flash, *white, "{what}");
            on_rails += usize::from(on_rail.is_some());
            new += usize::from(pose.new_render);
            swelled += usize::from(pose.fuse > -1.0 && pose.fuse < 10.0);
        }
        assert!(
            on_rails > 5 && new > 3 && swelled > 2,
            "{on_rails} {new} {swelled}"
        );
    }

    #[test]
    fn the_bubble_rock_scales_as_the_games_unmade_quaternion_does() {
        // About (1, 0, 1), not of length one: a quarter turn's quaternion has a length
        // of the square root of 1.5, and so the matrix scales by 1.5 along the axis
        // across it.
        let r = bubble_rock(std::f32::consts::FRAC_PI_2);
        let y = r.point([0.0, 1.0, 0.0]);
        let length = (y[0] * y[0] + y[1] * y[1] + y[2] * y[2]).sqrt();
        assert!((length - 1.5).abs() < 1e-5, "{y:?}");
        let along = r.point([1.0, 0.0, 1.0]);
        // Along the axis, which turns into itself.
        assert!((along[0] - along[2]).abs() < 1e-6, "{along:?}");
        assert!((along[0] - 1.5).abs() < 1e-5, "{along:?}");
    }

    #[test]
    fn every_boat_has_its_layer_and_picture() {
        for wood in Wood::ALL {
            for chest in [false, true] {
                let (layer, path) = boat_model(wood, chest);
                let kind = if chest { "chest_boat" } else { "boat" };
                assert_eq!(path, format!("{kind}/{}", wood.name()));
                assert_eq!(layer, format!("minecraft:{path}#main"));
            }
        }
        assert_eq!(texture_paths().count(), 23);
    }
}
