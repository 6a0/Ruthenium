//! What block displays, minecarts, endermen and primed TNT draw of a block state
//! (`BlockModelRenderState.submit` after `BlockModelResolver.update`): its block model's
//! faces, then the model `BuiltInBlockModels` draws beside them for a block whose block
//! entity is drawn by code (a `SpecialBlockModelWrapper` in a `CompositeBlockModel`):
//! chests shut, shulker boxes closed, heads still (a player's with the default skin),
//! banners without patterns, bells, conduits' shells, decorated pots with plain sides,
//! copper golem statues, the enchanting table's book shut, and the end portal's and end
//! gateway's cubes. Both in the entity's light, or the block's own where that is more.

use std::f32::consts::{FRAC_PI_2, PI};

use ruthenium_assets::item::{CopperGolemPose, EndCubeEffect};
use ruthenium_data::v26_3::blocks::BlockState;
use ruthenium_sim::block::state::{get, get_dir};
use ruthenium_sim::direction::Direction;

use super::entities::DEGREES;
use super::*;
use crate::terrain::table::StateInfo;

/// A model `BuiltInBlockModels` draws for a block state beside its block model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum DisplaySpecial {
    /// A chest, shulker box, mob's head or banner: the world's block entity model
    /// ([`Kind`]), shut, at rest, without patterns.
    Entity(Kind),
    /// A player's head with the default skin (`PlayerHeadSpecialRenderer` without a
    /// profile).
    PlayerHead,
    Bell,
    Conduit,
    /// With plain sides (`DecoratedPotSpecialRenderer` without decorations).
    DecoratedPot,
    /// A copper golem statue: how far it has weathered (0 to 3) and its pose.
    CopperGolem {
        weather: u8,
        pose: CopperGolemPose,
    },
    /// The enchanting table's book, shut (`BookSpecialRenderer(0, 0, 0)`).
    Book,
    EndCube(EndCubeEffect),
}

/// The copper golem statues' pictures below `textures/entity`, by how far they have
/// weathered (`CopperGolemOxidationLevels`).
const COPPER_GOLEMS: [&str; 4] = [
    "copper_golem/copper_golem",
    "copper_golem/copper_golem_exposed",
    "copper_golem/copper_golem_weathered",
    "copper_golem/copper_golem_oxidized",
];

/// The model a block state's built-in block model draws beside its block model, and where
/// in the block (the wrapper's transformation, the block's corner at the origin), if it
/// has one (`BuiltInBlockModels.addDefaults`).
pub(super) fn display_special(state: u32) -> Option<(DisplaySpecial, Affine)> {
    let i = Affine::IDENTITY;
    if let Some(kind) = Kind::of(state) {
        let special = match kind {
            Kind::Skull {
                skull: Skull::Player,
                ..
            } => DisplaySpecial::PlayerHead,
            // A sign's board is its block model; its text is not drawn.
            Kind::Sign { .. } => return None,
            // `createEnchantingTable`: over the table, on its back.
            Kind::EnchantingTable => {
                let t = i
                    .translate([0.5, 0.8125, 0.5])
                    .rotate_z(PI)
                    .rotate_x(FRAC_PI_2);
                return Some((DisplaySpecial::Book, t));
            }
            kind => DisplaySpecial::Entity(kind),
        };
        // (The same transformations as the block entities' own renderers.)
        return Some((special, place::transform(kind, state)));
    }
    let name = BlockState::from_id(state)?.block().name();
    let name = name.strip_prefix("minecraft:")?;
    let facing = || get_dir(state, "facing").unwrap_or(Direction::North);
    match name {
        "bell" => Some((DisplaySpecial::Bell, i)),
        // `ConduitRenderer.DEFAULT_TRANSFORMATION`.
        "conduit" => Some((DisplaySpecial::Conduit, i.translate([0.5; 3]))),
        // `DecoratedPotRenderer.modelTransformation`: turned about the block's middle.
        "decorated_pot" => {
            let angle = (180.0 - facing().to_y_rot()) * DEGREES;
            let t = i.translate([0.5; 3]).rotate_y(angle).translate([-0.5; 3]);
            Some((DisplaySpecial::DecoratedPot, t))
        }
        // `TheEndPortalRenderer.TRANSFORMATION`: the portal's slab.
        "end_portal" => {
            let t = i.translate([0.0, 0.375, 0.0]).scale([1.0, 0.375, 1.0]);
            Some((DisplaySpecial::EndCube(EndCubeEffect::Portal), t))
        }
        "end_gateway" => Some((DisplaySpecial::EndCube(EndCubeEffect::Gateway), i)),
        _ => {
            let rest = name.strip_prefix("waxed_").unwrap_or(name);
            let weather = match rest.strip_suffix("copper_golem_statue")? {
                "" => 0,
                "exposed_" => 1,
                "weathered_" => 2,
                "oxidized_" => 3,
                _ => return None,
            };
            let pose = match get(state, "copper_golem_pose")? {
                "standing" => CopperGolemPose::Standing,
                "sitting" => CopperGolemPose::Sitting,
                "running" => CopperGolemPose::Running,
                "star" => CopperGolemPose::Star,
                _ => return None,
            };
            // `CopperGolemStatueBlockRenderer.modelTransformation`.
            let angle = -facing().opposite().to_y_rot() * DEGREES;
            let t = i.translate([0.5, 0.0, 0.5]).rotate_y(angle);
            Some((DisplaySpecial::CopperGolem { weather, pose }, t))
        }
    }
}

/// `LightCoordsUtil.max(light, blockLightCoords)` (`BlockModelRenderState.submit`, with
/// what `BlockModelResolver.update` takes of the state): an entity's light, or the block's
/// own where that is more, all of it for an emissive block and else its light emission as
/// block light. What else `light` says (a flash, block shading) stays.
pub(super) fn display_light(light: u32, info: &StateInfo) -> u32 {
    block_light_max(
        light,
        info.flags & StateInfo::EMISSIVE != 0,
        info.light_emission,
    )
}

/// [`display_light`] for a block that is `emissive` or gives `emission` light.
fn block_light_max(light: u32, emissive: bool, emission: u8) -> u32 {
    let flags = light & !0xFFFF;
    if emissive {
        return record_light(15, 15) | flags;
    }
    let (block, sky) = (((light >> 4) & 15) as u8, ((light >> 12) & 15) as u8);
    record_light(block.max(emission), sky) | flags
}

impl BlockEntityRenderer {
    /// Adds the model a block state shows beside its block model ([`display_special`]),
    /// if it has one, at `at` (the block's corner) in `light`
    /// (`BlockModelRenderState.submitSpecialRenderer`: with no argument, so nothing of a
    /// block entity's own data).
    pub(super) fn add_display_block_entity(
        &mut self,
        state: u32,
        at: Affine,
        light: u32,
        textures: &TextureTable,
    ) {
        let Some((special, place)) = display_special(state) else {
            return;
        };
        let placed = at.then_inner(place);
        let item = match special {
            DisplaySpecial::Entity(kind) => {
                self.add_display_entity_model(kind, state, placed, light, textures);
                return;
            }
            // `CopperGolemStatueSpecialRenderer`: `entityCutout`.
            DisplaySpecial::CopperGolem { weather, pose } => {
                let path = COPPER_GOLEMS[usize::from(weather.min(3))];
                if let Some(t) = self.mob_texture(path, textures) {
                    self.add_layer_parts(
                        copper_golem_statue_layer(pose),
                        placed,
                        light,
                        CUTOUT,
                        t,
                        WHITE,
                        Glint::None,
                        copper_golem_statue_pose,
                    );
                }
                return;
            }
            DisplaySpecial::PlayerHead => Special::PlayerHead,
            DisplaySpecial::Bell => Special::Bell,
            DisplaySpecial::Conduit => Special::Conduit,
            DisplaySpecial::DecoratedPot => Special::DecoratedPot,
            DisplaySpecial::Book => Special::Book {
                open_angle: 0.0,
                page1: 0.0,
                page2: 0.0,
            },
            DisplaySpecial::EndCube(effect) => Special::EndCube { effect },
        };
        // The same special models as items', of an empty stack (no profile, no
        // decorations); none of these reads the item models' names.
        let Some(items) = self.items.take() else {
            return;
        };
        let empty = Stack::default();
        self.add_special(&items, item, placed, &empty, light, false, false, textures);
        self.items = Some(items);
    }

    /// Adds the world's block entity model of `kind` for a block display at `placed`
    /// (the model's space): shut, at rest, a banner's cloth over its dyed ground without
    /// patterns, a mob's head with its kind's picture, in `light`.
    fn add_display_entity_model(
        &mut self,
        kind: Kind,
        state: u32,
        placed: Affine,
        light: u32,
        textures: &TextureTable,
    ) {
        let models = display_models(kind, state);
        // The picture and layer the models are drawn with, as `Self::gather` draws them.
        let (layer, texture) = match kind {
            Kind::Chest(chest) => {
                let half = place::chest_half(state).1;
                match self.chests[chest_index(chest)][usize::from(self.christmas)][half_index(half)]
                {
                    Some((id, opaque)) => (if opaque { SOLID } else { CUTOUT }, Some(id)),
                    None => (CUTOUT, None),
                }
            }
            Kind::Shulker(dye) => match self.shulkers[dye.map_or(0, |d| usize::from(d) + 1)] {
                Some((id, opaque)) => (if opaque { SOLID } else { CUTOUT_FACES }, Some(id)),
                None => (CUTOUT_FACES, None),
            },
            Kind::Skull { skull, .. } => {
                let i = SKULLS.iter().position(|s| *s == skull).unwrap_or(0);
                match self.skulls[i] {
                    Some((id, opaque)) => (
                        if opaque && skull != Skull::Player {
                            SOLID
                        } else {
                            CUTOUT_FACES
                        },
                        Some(id),
                    ),
                    None => (CUTOUT_FACES, None),
                }
            }
            Kind::Banner { .. } => (SOLID, self.mob_texture("banner/banner_base", textures)),
            Kind::Sign { .. } | Kind::EnchantingTable => return,
        };
        let usable = |t: Option<TextureId>| t.filter(|t| textures.is_ready(*t));
        let Some(texture) = usable(texture) else {
            return;
        };
        // A banner's flag has its dye's colour over it (its base pattern).
        let ground = match kind {
            Kind::Banner { dye, .. } => self
                .mob_texture("banner/base", textures)
                .map(|t| (t, record_colour(DYE_COLOURS[usize::from(dye)]))),
            _ => None,
        };
        for (model, pose) in models {
            let flag = matches!(model, Model::StandingFlag | Model::WallFlag);
            self.parts.clear();
            self.models.draw(model, pose, &mut self.parts);
            for p in &self.parts {
                let base = Some((layer, texture, WHITE));
                let over = ground.filter(|_| flag).map(|(t, c)| (PATTERN, t, c));
                for (layer, texture, colour) in [base, over].into_iter().flatten() {
                    self.instances.push(Instance {
                        batch: (layer, u32::from(p.over), p.first_quad),
                        quads: p.quads,
                        transform: placed.then_inner(p.transform),
                        light,
                        colour,
                        texture,
                        hurt: false,
                        glint: Glint::None,
                        source: 0,
                    });
                }
            }
        }
    }
}

/// The block entity models a block display shows for a state of `kind`, with their poses
/// (`BuiltInBlockModels`): a chest shut, a shulker box closed, a skull still and a
/// banner's cloth hanging as at the start of its wave. None for a player's head (drawn as
/// an item's, [`DisplaySpecial::PlayerHead`]) or a sign, whose text is not part of its
/// model.
pub(super) fn display_models(kind: Kind, state: u32) -> Vec<(Model, Pose)> {
    match kind {
        Kind::Chest(_) => vec![(place::chest_half(state).0, Pose::Rest)],
        Kind::Shulker(_) => vec![(Model::Shulker, Pose::Shulker(0.0))],
        Kind::Skull { skull, .. } if skull != Skull::Player => {
            vec![(Model::Skull(skull), Pose::Skull(0.0))]
        }
        Kind::Banner { wall: false, .. } => vec![
            (Model::StandingBanner, Pose::Rest),
            (Model::StandingFlag, Pose::Flag(0.0)),
        ],
        Kind::Banner { wall: true, .. } => vec![
            (Model::WallBanner, Pose::Rest),
            (Model::WallFlag, Pose::Flag(0.0)),
        ],
        Kind::Skull { .. } | Kind::Sign { .. } | Kind::EnchantingTable => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::display_golden;
    use super::*;
    use ruthenium_data::v26_3::blocks::STATE_COUNT;

    /// How `DisplaySpecialGolden` names a special model and its arguments.
    fn label(special: DisplaySpecial, state: u32) -> String {
        match special {
            DisplaySpecial::Entity(Kind::Chest(chest)) => {
                let (_, half) = place::chest_half(state);
                let kind = get(state, "type").unwrap_or("single");
                format!(
                    "chest {}{half} {kind} 0.0",
                    place::chest_texture(chest, false)
                )
            }
            DisplaySpecial::Entity(Kind::Shulker(dye)) => match dye {
                Some(d) => format!("shulker shulker_{} 0.0", place::DYES[usize::from(d)]),
                None => "shulker shulker 0.0".to_owned(),
            },
            DisplaySpecial::Entity(Kind::Skull { skull, .. }) => {
                let kind = match skull {
                    Skull::Skeleton => "skeleton",
                    Skull::WitherSkeleton => "wither_skeleton",
                    Skull::Player => "player",
                    Skull::Zombie => "zombie",
                    Skull::Creeper => "creeper",
                    Skull::Piglin => "piglin",
                    Skull::Dragon => "dragon",
                };
                format!("skull {kind} false 0.0")
            }
            DisplaySpecial::Entity(Kind::Banner { dye, wall }) => {
                let at = if wall { "wall" } else { "ground" };
                format!("banner {} {at}", place::DYES[usize::from(dye)])
            }
            DisplaySpecial::Entity(other) => format!("{other:?}"),
            DisplaySpecial::PlayerHead => "player_head".to_owned(),
            DisplaySpecial::Bell => "bell".to_owned(),
            DisplaySpecial::Conduit => "conduit".to_owned(),
            DisplaySpecial::DecoratedPot => "decorated_pot".to_owned(),
            DisplaySpecial::CopperGolem { weather, pose } => {
                let pose = match pose {
                    CopperGolemPose::Standing => "standing",
                    CopperGolemPose::Sitting => "sitting",
                    CopperGolemPose::Running => "running",
                    CopperGolemPose::Star => "star",
                };
                let path = COPPER_GOLEMS[usize::from(weather)];
                format!("copper_golem textures/entity/{path}.png {pose}")
            }
            DisplaySpecial::Book => "book 0.0 0.0 0.0".to_owned(),
            DisplaySpecial::EndCube(EndCubeEffect::Portal) => "end_cube portal".to_owned(),
            DisplaySpecial::EndCube(EndCubeEffect::Gateway) => "end_cube gateway".to_owned(),
        }
    }

    /// Every block state against 26.3's own built-in block models (`DisplaySpecialGolden`):
    /// the blocks with a special model are those, each state's is the model it names
    /// with its arguments, and it is where its transformation puts it.
    #[test]
    fn display_specials_are_the_games() {
        let mut with = 0;
        for state in 0..STATE_COUNT as u32 {
            let name = BlockState::from_id(state).unwrap().block().name();
            let listed = display_golden::BLOCKS.contains(&name);
            assert_eq!(display_special(state).is_some(), listed, "{name} ({state})");
            with += usize::from(listed);
        }
        assert!(with > 800, "{with}");
        for (state, name, want, rows) in display_golden::STATES {
            let (special, at) = display_special(*state).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(label(special, *state), *want, "{name} ({state})");
            for (i, (g, w)) in at.0.as_flattened().iter().zip(rows).enumerate() {
                assert!(
                    (g - w).abs() < 1e-5,
                    "{name} ({state}) {i}: {g} is not {w}\n{at:?}\n{rows:?}"
                );
            }
        }
    }

    #[test]
    fn a_displays_light_is_the_blocks_own_where_that_is_more() {
        let lit = record_light(3, 12);
        assert_eq!(block_light_max(lit, false, 0), lit);
        assert_eq!(block_light_max(lit, false, 10), record_light(10, 12));
        assert_eq!(block_light_max(lit, false, 2), lit);
        assert_eq!(block_light_max(lit, true, 0), record_light(15, 15));
        // A flash and block shading go along.
        let flags = super::super::entities::FLASH;
        assert_eq!(
            block_light_max(lit | flags, false, 10),
            record_light(10, 12) | flags
        );
    }
}
