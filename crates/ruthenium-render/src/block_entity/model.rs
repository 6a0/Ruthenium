//! The models block entities are drawn from, made flat: one list of quads for all of them,
//! and per model its parts with their places in that list and in each other.

use ruthenium_prepare::exporters::{Animations, ModelFace, ModelLayers, ModelPart};

use super::FastMap;
use super::affine::Affine;

/// A skull's kind (`SkullBlock.Types`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Skull {
    Skeleton,
    WitherSkeleton,
    Player,
    Zombie,
    Creeper,
    Piglin,
    Dragon,
}

/// A model, from one of the game's model layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Model {
    Chest,
    ChestLeft,
    ChestRight,
    Shulker,
    Skull(Skull),
    StandingBanner,
    StandingFlag,
    WallBanner,
    WallFlag,
    /// A player with wide arms, and one with thin ones.
    Player,
    PlayerSlim,
    /// A cape, at its place on a player's body.
    Cape,
    /// A piece of armour on a player with thin arms or not: on the head, the chest, the
    /// legs or the feet (0 to 3).
    Armour {
        slim: bool,
        piece: u8,
    },
    /// What is held that the game draws from models of its own.
    Shield,
    Trident,
    /// Entities that are neither avatars nor mobs.
    Arrow,
    EndCrystal,
    WindCharge,
    /// Llama spit and a shulker bullet (`LlamaSpitModel`, `ShulkerBulletModel`).
    LlamaSpit,
    ShulkerBullet,
    /// The knot of the leashes on a fence (`LeashKnotModel`).
    LeashKnot,
    /// An experience orb: one square turned to the camera, with one of the eleven
    /// pictures of its sheet (0 to 10).
    Orb(u8),
    /// An armour stand, large or small, and a piece of armour on one: on the head, the
    /// chest, the legs or the feet (0 to 3).
    ArmorStand {
        small: bool,
    },
    StandArmour {
        small: bool,
        piece: u8,
    },
    /// Elytra wings, adult or baby (also used by small armour stands).
    Elytra {
        baby: bool,
    },
    /// A fishing bobber: one square turned to the camera (`FishingHookRenderer`).
    FishingHook,
    /// A unit cube `[0, 1]^3` for end portal and end gateway special item renderers
    /// (`AbstractEndPortalRenderer`).
    EndCube,
}

/// The pictures an experience orb has.
pub const ORBS: u8 = 11;

impl Model {
    pub const ALL: [Model; 59] = [
        Model::Chest,
        Model::ChestLeft,
        Model::ChestRight,
        Model::Shulker,
        Model::Skull(Skull::Skeleton),
        Model::Skull(Skull::WitherSkeleton),
        Model::Skull(Skull::Player),
        Model::Skull(Skull::Zombie),
        Model::Skull(Skull::Creeper),
        Model::Skull(Skull::Piglin),
        Model::Skull(Skull::Dragon),
        Model::StandingBanner,
        Model::StandingFlag,
        Model::WallBanner,
        Model::WallFlag,
        Model::Player,
        Model::PlayerSlim,
        Model::Cape,
        Model::Armour {
            slim: false,
            piece: 0,
        },
        Model::Armour {
            slim: false,
            piece: 1,
        },
        Model::Armour {
            slim: false,
            piece: 2,
        },
        Model::Armour {
            slim: false,
            piece: 3,
        },
        Model::Armour {
            slim: true,
            piece: 0,
        },
        Model::Armour {
            slim: true,
            piece: 1,
        },
        Model::Armour {
            slim: true,
            piece: 2,
        },
        Model::Armour {
            slim: true,
            piece: 3,
        },
        Model::Shield,
        Model::Trident,
        Model::Arrow,
        Model::EndCrystal,
        Model::WindCharge,
        Model::LlamaSpit,
        Model::ShulkerBullet,
        Model::Orb(0),
        Model::Orb(1),
        Model::Orb(2),
        Model::Orb(3),
        Model::Orb(4),
        Model::Orb(5),
        Model::Orb(6),
        Model::Orb(7),
        Model::Orb(8),
        Model::Orb(9),
        Model::Orb(10),
        Model::ArmorStand { small: false },
        Model::ArmorStand { small: true },
        Model::StandArmour {
            small: false,
            piece: 0,
        },
        Model::StandArmour {
            small: false,
            piece: 1,
        },
        Model::StandArmour {
            small: false,
            piece: 2,
        },
        Model::StandArmour {
            small: false,
            piece: 3,
        },
        Model::StandArmour {
            small: true,
            piece: 0,
        },
        Model::StandArmour {
            small: true,
            piece: 1,
        },
        Model::StandArmour {
            small: true,
            piece: 2,
        },
        Model::StandArmour {
            small: true,
            piece: 3,
        },
        Model::Elytra { baby: false },
        Model::Elytra { baby: true },
        Model::FishingHook,
        Model::EndCube,
        Model::LeashKnot,
    ];

    /// The game's model layer.
    pub fn layer(self) -> &'static str {
        match self {
            Model::Chest => "minecraft:chest#main",
            Model::ChestLeft => "minecraft:double_chest_left#main",
            Model::ChestRight => "minecraft:double_chest_right#main",
            Model::Shulker => "minecraft:shulker_box#main",
            Model::Skull(Skull::Skeleton) => "minecraft:skeleton_skull#main",
            Model::Skull(Skull::WitherSkeleton) => "minecraft:wither_skeleton_skull#main",
            Model::Skull(Skull::Player) => "minecraft:player_head#main",
            Model::Skull(Skull::Zombie) => "minecraft:zombie_head#main",
            Model::Skull(Skull::Creeper) => "minecraft:creeper_head#main",
            Model::Skull(Skull::Piglin) => "minecraft:piglin_head#main",
            Model::Skull(Skull::Dragon) => "minecraft:dragon_skull#main",
            Model::StandingBanner => "minecraft:standing_banner#main",
            Model::StandingFlag => "minecraft:standing_banner#flag",
            Model::WallBanner => "minecraft:wall_banner#main",
            Model::WallFlag => "minecraft:wall_banner#flag",
            Model::Player => "minecraft:player#main",
            Model::PlayerSlim => "minecraft:player_slim#main",
            Model::Cape => "minecraft:player#cape",
            Model::Shield => "minecraft:shield#main",
            Model::Trident => "minecraft:trident#main",
            Model::Arrow => "minecraft:arrow#main",
            Model::EndCrystal => "minecraft:end_crystal#main",
            Model::WindCharge => "minecraft:wind_charge#main",
            Model::LlamaSpit => "minecraft:llama_spit#main",
            Model::ShulkerBullet => "minecraft:shulker_bullet#main",
            Model::LeashKnot => "minecraft:leash_knot#main",
            // (Made here: see [`Model::made`].)
            Model::Orb(_) => "ruthenium:experience_orb#main",
            Model::ArmorStand { small: false } => "minecraft:armor_stand#main",
            Model::ArmorStand { small: true } => "minecraft:armor_stand_small#main",
            Model::StandArmour { small, piece } => {
                const LARGE: [&str; 4] = [
                    "minecraft:armor_stand#helmet",
                    "minecraft:armor_stand#chestplate",
                    "minecraft:armor_stand#leggings",
                    "minecraft:armor_stand#boots",
                ];
                const SMALL: [&str; 4] = [
                    "minecraft:armor_stand_small#helmet",
                    "minecraft:armor_stand_small#chestplate",
                    "minecraft:armor_stand_small#leggings",
                    "minecraft:armor_stand_small#boots",
                ];
                (if small { SMALL } else { LARGE })[usize::from(piece.min(3))]
            }
            Model::Elytra { baby: false } => "minecraft:elytra#main",
            Model::Elytra { baby: true } => "minecraft:elytra_baby#main",
            // (Made here: see [`Model::made`].)
            Model::FishingHook => "ruthenium:fishing_hook#main",
            // (Made here: see [`Model::made`].)
            Model::EndCube => "ruthenium:end_cube#main",
            Model::Armour { slim, piece } => {
                const WIDE: [&str; 4] = [
                    "minecraft:player#helmet",
                    "minecraft:player#chestplate",
                    "minecraft:player#leggings",
                    "minecraft:player#boots",
                ];
                const SLIM: [&str; 4] = [
                    "minecraft:player_slim#helmet",
                    "minecraft:player_slim#chestplate",
                    "minecraft:player_slim#leggings",
                    "minecraft:player_slim#boots",
                ];
                (if slim { SLIM } else { WIDE })[usize::from(piece.min(3))]
            }
        }
    }

    /// A model that is no layer of the game's but geometry its renderer writes out
    /// (`ExperienceOrbRenderer.submit`, `FishingHookRenderer.submit`).
    fn made(self) -> Option<ModelPart> {
        match self {
            Model::Orb(icon) => {
                let icon = icon.min(ORBS - 1);
                let (u0, v0) = (f32::from(icon % 4) / 4.0, f32::from(icon / 4) / 4.0);
                let (u1, v1) = (u0 + 0.25, v0 + 0.25);
                Some(ModelPart {
                    position: [0.0; 3],
                    rotation: [0.0; 3],
                    scale: [1.0; 3],
                    faces: vec![ModelFace {
                        normal: [0.0, 1.0, 0.0],
                        corners: [
                            [-8.0, -4.0, 0.0, u0, v1],
                            [8.0, -4.0, 0.0, u1, v1],
                            [8.0, 12.0, 0.0, u1, v0],
                            [-8.0, 12.0, 0.0, u0, v0],
                        ],
                    }],
                    children: Vec::new(),
                })
            }
            // `FishingHookRenderer.submit`: 1x1 block square centred at origin (scaled 0.5
            // at draw time), normal (0, 1, 0), UVs (0,1)-(1,1)-(1,0)-(0,0).
            Model::FishingHook => Some(ModelPart {
                position: [0.0; 3],
                rotation: [0.0; 3],
                scale: [1.0; 3],
                faces: vec![ModelFace {
                    normal: [0.0, 1.0, 0.0],
                    corners: [
                        [-8.0, -8.0, 0.0, 0.0, 1.0],
                        [8.0, -8.0, 0.0, 1.0, 1.0],
                        [8.0, 8.0, 0.0, 1.0, 0.0],
                        [-8.0, 8.0, 0.0, 0.0, 0.0],
                    ],
                }],
                children: Vec::new(),
            }),
            // `AbstractEndPortalRenderer.FACES` (`FaceInfo`): unit cube `[0, 16]^3` in
            // sixteenths of a block, outward CCW faces.
            Model::EndCube => Some(ModelPart {
                position: [0.0; 3],
                rotation: [0.0; 3],
                scale: [1.0; 3],
                faces: vec![
                    // DOWN (-Y)
                    ModelFace {
                        normal: [0.0, -1.0, 0.0],
                        corners: [
                            [0.0, 0.0, 16.0, 0.0, 0.0],
                            [0.0, 0.0, 0.0, 0.0, 1.0],
                            [16.0, 0.0, 0.0, 1.0, 1.0],
                            [16.0, 0.0, 16.0, 1.0, 0.0],
                        ],
                    },
                    // UP (+Y)
                    ModelFace {
                        normal: [0.0, 1.0, 0.0],
                        corners: [
                            [0.0, 16.0, 0.0, 0.0, 0.0],
                            [0.0, 16.0, 16.0, 0.0, 1.0],
                            [16.0, 16.0, 16.0, 1.0, 1.0],
                            [16.0, 16.0, 0.0, 1.0, 0.0],
                        ],
                    },
                    // NORTH (-Z)
                    ModelFace {
                        normal: [0.0, 0.0, -1.0],
                        corners: [
                            [16.0, 16.0, 0.0, 0.0, 0.0],
                            [16.0, 0.0, 0.0, 0.0, 1.0],
                            [0.0, 0.0, 0.0, 1.0, 1.0],
                            [0.0, 16.0, 0.0, 1.0, 0.0],
                        ],
                    },
                    // SOUTH (+Z)
                    ModelFace {
                        normal: [0.0, 0.0, 1.0],
                        corners: [
                            [0.0, 16.0, 16.0, 0.0, 0.0],
                            [0.0, 0.0, 16.0, 0.0, 1.0],
                            [16.0, 0.0, 16.0, 1.0, 1.0],
                            [16.0, 16.0, 16.0, 1.0, 0.0],
                        ],
                    },
                    // WEST (-X)
                    ModelFace {
                        normal: [-1.0, 0.0, 0.0],
                        corners: [
                            [0.0, 16.0, 0.0, 0.0, 0.0],
                            [0.0, 0.0, 0.0, 0.0, 1.0],
                            [0.0, 0.0, 16.0, 1.0, 1.0],
                            [0.0, 16.0, 16.0, 1.0, 0.0],
                        ],
                    },
                    // EAST (+X)
                    ModelFace {
                        normal: [1.0, 0.0, 0.0],
                        corners: [
                            [16.0, 16.0, 16.0, 0.0, 0.0],
                            [16.0, 0.0, 16.0, 0.0, 1.0],
                            [16.0, 0.0, 0.0, 1.0, 1.0],
                            [16.0, 16.0, 0.0, 1.0, 0.0],
                        ],
                    },
                ],
                children: Vec::new(),
            }),
            _ => None,
        }
    }

    #[inline]
    fn index(self) -> usize {
        match self {
            Model::Chest => 0,
            Model::ChestLeft => 1,
            Model::ChestRight => 2,
            Model::Shulker => 3,
            Model::Skull(Skull::Skeleton) => 4,
            Model::Skull(Skull::WitherSkeleton) => 5,
            Model::Skull(Skull::Player) => 6,
            Model::Skull(Skull::Zombie) => 7,
            Model::Skull(Skull::Creeper) => 8,
            Model::Skull(Skull::Piglin) => 9,
            Model::Skull(Skull::Dragon) => 10,
            Model::StandingBanner => 11,
            Model::StandingFlag => 12,
            Model::WallBanner => 13,
            Model::WallFlag => 14,
            Model::Player => 15,
            Model::PlayerSlim => 16,
            Model::Cape => 17,
            Model::Armour { slim: false, piece } if piece < 4 => 18 + usize::from(piece),
            Model::Armour { slim: true, piece } if piece < 4 => 22 + usize::from(piece),
            Model::Shield => 26,
            Model::Trident => 27,
            Model::Arrow => 28,
            Model::EndCrystal => 29,
            Model::WindCharge => 30,
            Model::LlamaSpit => 31,
            Model::ShulkerBullet => 32,
            Model::Orb(n) if n < ORBS => 33 + usize::from(n),
            Model::ArmorStand { small: false } => 44,
            Model::ArmorStand { small: true } => 45,
            Model::StandArmour {
                small: false,
                piece,
            } if piece < 4 => 46 + usize::from(piece),
            Model::StandArmour { small: true, piece } if piece < 4 => 50 + usize::from(piece),
            Model::Elytra { baby: false } => 54,
            Model::Elytra { baby: true } => 55,
            Model::FishingHook => 56,
            Model::EndCube => 57,
            Model::LeashKnot => 58,
            _ => unreachable!("every model is in Model::ALL"),
        }
    }
}

/// How far a model's moving parts have moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pose {
    Rest,
    /// A chest's lid: its openness, 0 to 1.
    Chest(f32),
    /// A shulker box's lid: its progress, 0 to 1.
    Shulker(f32),
    /// A banner's cloth: its phase, 0 to 1.
    Flag(f32),
    /// A dragon's jaw or a piglin's ears: the ticks they have moved for.
    Skull(f32),
}

/// A part of a model.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    name: String,
    /// The part it is carried by: an earlier one of the model.
    parent: Option<usize>,
    /// In sixteenths of a block.
    position: [f32; 3],
    /// Radians about x, y and z.
    rotation: [f32; 3],
    scale: [f32; 3],
    /// It is of a skin's second layer.
    over: bool,
    /// Precomputed humanoid limb id (`avatar::limb_index`) and second-layer visibility
    /// bit (`avatar::layer_bit`, 0 if none) for zero-string-match player/armour traversal.
    limb: u8,
    layer_bit: u8,
    /// For `Model::Armour`: resolved humanoid limb id (1..=6) when this part's transform
    /// is identical to the corresponding `Model::Player`/`PlayerSlim` limb.
    cached_limb: u8,
    first_quad: u32,
    quads: u32,
    /// It has quads, or a part it carries has: one that has not is in no draw.
    drawn: bool,
}

/// Where a part is put on what carries it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    /// In sixteenths of a block.
    pub position: [f32; 3],
    /// Radians about x, y and z.
    pub rotation: [f32; 3],
    /// Per-axis scale (`ModelPart.xScale/yScale/zScale`).
    pub scale: [f32; 3],
    /// `ModelPart.skipDraw`: skip this part's own quads while still placing its children.
    pub skip_draw: bool,
    /// Done to the part before it is turned so.
    pub then: Affine,
}

/// A part to draw: its quads, and its place in the model's space (in blocks).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PartDraw {
    pub first_quad: u32,
    pub quads: u32,
    pub transform: Affine,
    /// It is of a skin's second layer.
    pub over: bool,
    /// Precomputed humanoid limb id (`avatar::limb_index`, 1..=6; 0 for other parts).
    pub limb: u8,
}

/// Compact descriptor for direct player model part emission (when `player_overlays_direct`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectPlayerPart {
    pub first_quad: u32,
    pub quads: u32,
    /// Humanoid limb index `1..=6` whose transform this part uses directly.
    pub limb: u8,
    /// Second-layer visibility bit (`0` for primary inner limbs).
    pub layer_bit: u8,
    /// Whether this part belongs to a skin's outer overlay layer.
    pub over: bool,
}

/// Compact descriptor for direct armour model part emission (when `armour_matches_player`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectArmourPart {
    pub first_quad: u32,
    pub quads: u32,
    /// Humanoid limb index `1..=6` whose scaled transform this armour part uses.
    pub cached_limb: u8,
    /// True when `quads == 6` and `quads[first_quad..first_quad + 6]` has been ordered as
    /// `[top (-Y), side0, side1, side2, side3, bottom (+Y)]`, enabling exact empty-face culling.
    pub standard_box: bool,
}

/// Every model's parts and the quads of all of them.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelSet {
    /// Positions in sixteenths of a block, in the part's own space.
    quads: Vec<ModelFace>,
    pub(super) cape_mesh: Option<super::cape::Mesh>,
    /// First `Model::ALL.len()` entries match [`Model::ALL`]; remaining entries are
    /// every other exported layer from `model_layers.bin` (mobs and overlays).
    models: Vec<Vec<Part>>,
    /// Index into `models` by layer string (`minecraft:zombie#main`).
    by_name: FastMap<String, usize>,
    /// Exported keyframe animations from `animations.bin`.
    animations: Animations,
    /// `[wide, slim]`: true when all 6 humanoid limbs sit directly under an identity root.
    player_limbs_direct: [bool; 2],
    /// `[wide, slim]`: true when every `Model::Armour` piece matches the player's limb rest poses.
    armour_matches_player: [bool; 2],
    /// `[wide, slim]`: true when all drawn player parts are direct limbs or identity overlays
    /// and the arms have identity rest scale/rotation.
    player_overlays_direct: [bool; 2],
    /// `[wide, slim]`: precomputed flat list of drawn player parts when `player_overlays_direct`.
    direct_player_parts: [Vec<DirectPlayerPart>; 2],
    /// `[wide, slim]`: rest positions of `[right_arm, left_arm]` in sixteenths of a block.
    player_arm_rest: [[[f32; 3]; 2]; 2],
    /// `[wide, slim]`: rest positions of `[head(1), body(2), right_leg(5), left_leg(6)]` in
    /// sixteenths of a block when all four have identity rest scale and zero rest rotation.
    player_non_arm_rest: [Option<[[f32; 3]; 4]>; 2],
    /// `[wide, slim][piece 0..4]`: precomputed flat list of drawn armour parts when `armour_matches_player`.
    direct_armour_parts: [[Vec<DirectArmourPart>; 4]; 2],
    /// `[standing, wall]`: precomputed `(first_quad, quads, pivot_blocks)` for the single
    /// waving `"flag"` part of `Model::StandingFlag` / `Model::WallFlag`, when it is a
    /// direct root child with identity rest scale and zero Y/Z rotation.
    direct_banner_flag: [Option<(u32, u32, [f32; 3])>; 2],
    /// Pre-baked single-draw merged resting meshes `(first_quad, quads)` for multi-part
    /// rigid block entities and held items: `[Chest, ChestLeft, ChestRight, Shulker,
    /// StandingBanner, WallBanner, Shield, Trident]`.
    merged_resting: [Option<(u32, u32)>; 8],
}

impl ModelSet {
    /// The models from the prepared game's layers; the name of one that is missing as
    /// the error.
    pub fn new(layers: &ModelLayers) -> Result<ModelSet, String> {
        ModelSet::with_animations(layers, Animations::default())
    }

    /// The models from `model_layers.bin` together with the keyframe animations from
    /// `animations.bin`.
    pub fn with_animations(
        layers: &ModelLayers,
        animations: Animations,
    ) -> Result<ModelSet, String> {
        let mut set = ModelSet {
            quads: Vec::new(),
            cape_mesh: None,
            models: Vec::new(),
            by_name: FastMap::default(),
            animations,
            player_limbs_direct: [false; 2],
            armour_matches_player: [false; 2],
            player_overlays_direct: [false; 2],
            direct_player_parts: [Vec::new(), Vec::new()],
            player_arm_rest: [[[0.0; 3]; 2]; 2],
            player_non_arm_rest: [None, None],
            direct_armour_parts: [
                [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
                [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            ],
            direct_banner_flag: [None, None],
            merged_resting: [None; 8],
        };
        for model in Model::ALL {
            let made = model.made();
            let root = match &made {
                Some(root) => root,
                None => layers
                    .get(model.layer())
                    .ok_or_else(|| format!("no model layer {}", model.layer()))?,
            };
            let idx = set.models.len();
            let mut parts = Vec::new();
            set.add("", root, None, &mut parts);
            set.models.push(parts);
            set.by_name.insert(model.layer().to_owned(), idx);
        }
        // Bake every remaining exported layer (mobs, mob armor, mob overlays) into the
        // same vertex buffer so any mob can be drawn by layer name.
        for (name, root) in layers.iter() {
            if set.by_name.contains_key(name) {
                continue;
            }
            let idx = set.models.len();
            let mut parts = Vec::new();
            set.add("", root, None, &mut parts);
            set.models.push(parts);
            set.by_name.insert(name.to_owned(), idx);
        }
        set.compute_humanoid_cache();
        set.bake_merged_resting();
        let mut cape = set.models[Model::Cape.index()]
            .iter()
            .filter(|p| p.quads > 0);
        if let Some(part) = cape.next()
            && cape.next().is_none()
            && part.quads == 6
        {
            set.cape_mesh = super::cape::Mesh::bake(&mut set.quads, part.first_quad as usize);
        }
        Ok(set)
    }

    /// Pre-bakes single-part merged vertex ranges for multi-part rigid block entities in
    /// their resting pose (`Chest` 3->1, `Shulker` 2->1, `StandingBanner` 2->1) so static
    /// block-entity scenes cut instance counts and draw calls by 50–65%.
    fn bake_merged_resting(&mut self) {
        const RESTING: [(Model, Pose); 8] = [
            (Model::Chest, Pose::Rest),
            (Model::ChestLeft, Pose::Rest),
            (Model::ChestRight, Pose::Rest),
            (Model::Shulker, Pose::Shulker(0.0)),
            (Model::StandingBanner, Pose::Rest),
            (Model::WallBanner, Pose::Rest),
            (Model::Shield, Pose::Rest),
            (Model::Trident, Pose::Rest),
        ];
        let mut draws = Vec::new();
        for (slot, (model, pose)) in RESTING.into_iter().enumerate() {
            draws.clear();
            self.draw(model, pose, &mut draws);
            if draws.len() <= 1 || draws.iter().any(|d| d.over) {
                continue;
            }
            let first = self.quads.len() as u32;
            let mut merged = Vec::new();
            for d in &draws {
                let start = d.first_quad as usize;
                let end = start + d.quads as usize;
                let m = d.transform.0;
                for face in &self.quads[start..end] {
                    let mut corners = face.corners;
                    for c in &mut corners {
                        let p = d.transform.point([c[0] / 16.0, c[1] / 16.0, c[2] / 16.0]);
                        c[0] = p[0] * 16.0;
                        c[1] = p[1] * 16.0;
                        c[2] = p[2] * 16.0;
                    }
                    let nx = m[0][0] * face.normal[0]
                        + m[0][1] * face.normal[1]
                        + m[0][2] * face.normal[2];
                    let ny = m[1][0] * face.normal[0]
                        + m[1][1] * face.normal[1]
                        + m[1][2] * face.normal[2];
                    let nz = m[2][0] * face.normal[0]
                        + m[2][1] * face.normal[1]
                        + m[2][2] * face.normal[2];
                    let len = (nx * nx + ny * ny + nz * nz).sqrt();
                    let normal = if len > 1e-6 {
                        [nx / len, ny / len, nz / len]
                    } else {
                        face.normal
                    };
                    merged.push(ModelFace { corners, normal });
                }
            }
            let count = merged.len() as u32;
            if count > 0 {
                self.quads.extend(merged);
                self.merged_resting[slot] = Some((first, count));
            }
        }
    }

    /// Pre-baked single-draw `(first_quad, quads)` for a rigid resting block entity or item model.
    #[inline]
    pub fn merged_resting(&self, model: Model) -> Option<(u32, u32)> {
        let slot = match model {
            Model::Chest => 0,
            Model::ChestLeft => 1,
            Model::ChestRight => 2,
            Model::Shulker => 3,
            Model::StandingBanner => 4,
            Model::WallBanner => 5,
            Model::Shield => 6,
            Model::Trident => 7,
            _ => return None,
        };
        self.merged_resting[slot]
    }

    fn compute_humanoid_cache(&mut self) {
        let is_identity =
            |p: &Part| p.position == [0.0; 3] && p.rotation == [0.0; 3] && p.scale == [1.0; 3];
        for slim in [false, true] {
            let player_model = if slim {
                Model::PlayerSlim
            } else {
                Model::Player
            };
            let player_parts = &self.models[player_model.index()];
            let root_ok = player_parts
                .first()
                .is_some_and(|r| r.parent.is_none() && r.limb == 0 && is_identity(r));
            type LimbPose = ([f32; 3], [f32; 3], [f32; 3]);
            let mut player_limbs: [Option<LimbPose>; 7] = [None; 7];
            let mut direct_ok = root_ok;
            if root_ok {
                for p in &player_parts[1..] {
                    if (1..=6).contains(&p.limb) && !p.over {
                        if p.parent == Some(0) {
                            player_limbs[usize::from(p.limb)] =
                                Some((p.position, p.rotation, p.scale));
                        } else {
                            direct_ok = false;
                        }
                    }
                }
            }
            direct_ok &= (1..=6).all(|l| player_limbs[l].is_some());
            self.player_limbs_direct[usize::from(slim)] = direct_ok;
            if !direct_ok {
                continue;
            }
            let v = usize::from(slim);
            let mut overlays_ok = true;
            let mut direct_parts = Vec::with_capacity(player_parts.len());
            let mut part_limb = [0u8; 32];
            if player_parts.len() > part_limb.len() {
                overlays_ok = false;
            } else {
                for (i, p) in player_parts.iter().enumerate() {
                    if i == 0 {
                        continue;
                    }
                    if (1..=6).contains(&p.limb) && !p.over {
                        part_limb[i] = p.limb;
                        if (p.limb == 3 || p.limb == 4)
                            && (p.rotation != [0.0; 3] || p.scale != [1.0; 3])
                        {
                            overlays_ok = false;
                        }
                        if p.quads > 0 {
                            direct_parts.push(DirectPlayerPart {
                                first_quad: p.first_quad,
                                quads: p.quads,
                                limb: p.limb,
                                layer_bit: p.layer_bit,
                                over: false,
                            });
                        }
                    } else if p.limb == 0 {
                        let par_limb = p.parent.map_or(0, |par| part_limb[par]);
                        if is_identity(p) && (1..=6).contains(&par_limb) && p.over {
                            part_limb[i] = par_limb;
                            if p.quads > 0 {
                                direct_parts.push(DirectPlayerPart {
                                    first_quad: p.first_quad,
                                    quads: p.quads,
                                    limb: par_limb,
                                    layer_bit: p.layer_bit,
                                    over: true,
                                });
                            }
                        } else if p.drawn {
                            overlays_ok = false;
                        }
                    } else if p.drawn {
                        overlays_ok = false;
                    }
                }
            }
            if overlays_ok {
                self.player_overlays_direct[v] = true;
                self.direct_player_parts[v] = direct_parts;
                self.player_arm_rest[v] = [
                    player_limbs[3].expect("right_arm checked").0,
                    player_limbs[4].expect("left_arm checked").0,
                ];
                let non_arm_ok = [1usize, 2, 5, 6].into_iter().all(|l| {
                    player_limbs[l].is_some_and(|(_, rot, sc)| rot == [0.0; 3] && sc == [1.0; 3])
                });
                if non_arm_ok {
                    self.player_non_arm_rest[v] = Some([
                        player_limbs[1].expect("head checked").0,
                        player_limbs[2].expect("body checked").0,
                        player_limbs[5].expect("right_leg checked").0,
                        player_limbs[6].expect("left_leg checked").0,
                    ]);
                }
            }
            let mut armour_ok = true;
            for piece in 0..4u8 {
                let armour_parts = &mut self.models[Model::Armour { slim, piece }.index()];
                let a_root_ok = armour_parts
                    .first()
                    .is_some_and(|r| r.parent.is_none() && r.limb == 0 && is_identity(r));
                if !a_root_ok {
                    armour_ok = false;
                    continue;
                }
                let mut piece_direct = Vec::new();
                for i in 1..armour_parts.len() {
                    let limb = armour_parts[i].limb;
                    if (1..=6).contains(&limb) {
                        let p = &armour_parts[i];
                        if p.parent == Some(0)
                            && player_limbs[usize::from(limb)]
                                == Some((p.position, p.rotation, p.scale))
                        {
                            armour_parts[i].cached_limb = limb;
                        } else if p.drawn {
                            armour_ok = false;
                        }
                    } else if limb == 0 {
                        let par_limb = armour_parts[i]
                            .parent
                            .map_or(0, |par| armour_parts[par].cached_limb);
                        if is_identity(&armour_parts[i]) && (1..=6).contains(&par_limb) {
                            armour_parts[i].cached_limb = par_limb;
                        } else if armour_parts[i].drawn {
                            armour_ok = false;
                        }
                    }
                    if armour_parts[i].quads > 0 {
                        if armour_parts[i].cached_limb == 0 {
                            armour_ok = false;
                        } else {
                            let fq = armour_parts[i].first_quad as usize;
                            let qc = armour_parts[i].quads as usize;
                            let mut standard_box = false;
                            if qc == 6 {
                                let slice = &mut self.quads[fq..fq + 6];
                                let mut top = None;
                                let mut bot = None;
                                let mut sides = [0usize; 4];
                                let mut n_sides = 0usize;
                                for (k, f) in slice.iter().enumerate() {
                                    if f.normal[1] < -0.5 {
                                        if top.is_none() {
                                            top = Some(k);
                                        } else {
                                            top = Some(usize::MAX);
                                        }
                                    } else if f.normal[1] > 0.5 {
                                        if bot.is_none() {
                                            bot = Some(k);
                                        } else {
                                            bot = Some(usize::MAX);
                                        }
                                    } else if n_sides < 4 {
                                        sides[n_sides] = k;
                                        n_sides += 1;
                                    } else {
                                        n_sides = 5;
                                    }
                                }
                                if let (Some(t), Some(b)) = (top, bot)
                                    && t < 6
                                    && b < 6
                                    && n_sides == 4
                                {
                                    let reordered = [
                                        slice[t],
                                        slice[sides[0]],
                                        slice[sides[1]],
                                        slice[sides[2]],
                                        slice[sides[3]],
                                        slice[b],
                                    ];
                                    slice.copy_from_slice(&reordered);
                                    standard_box = true;
                                }
                            }
                            piece_direct.push(DirectArmourPart {
                                first_quad: armour_parts[i].first_quad,
                                quads: armour_parts[i].quads,
                                cached_limb: armour_parts[i].cached_limb,
                                standard_box,
                            });
                        }
                    }
                }
                self.direct_armour_parts[v][usize::from(piece)] = piece_direct;
            }
            self.armour_matches_player[v] = armour_ok;
        }
        for (slot, model) in [Model::StandingFlag, Model::WallFlag]
            .into_iter()
            .enumerate()
        {
            let parts = &self.models[model.index()];
            let mut found: Option<(u32, u32, [f32; 3])> = None;
            let mut ok = true;
            for p in parts {
                if p.quads == 0 {
                    // Empty root wrapper: must have identity transform.
                    if p.position != [0.0; 3] || p.rotation != [0.0; 3] || p.scale != [1.0; 3] {
                        ok = false;
                        break;
                    }
                    continue;
                }
                if found.is_some()
                    || p.name != "flag"
                    || p.over
                    || p.rotation[1] != 0.0
                    || p.rotation[2] != 0.0
                    || p.scale != [1.0; 3]
                {
                    ok = false;
                    break;
                }
                found = Some((p.first_quad, p.quads, p.position.map(|c| c / 16.0)));
            }
            if ok {
                self.direct_banner_flag[slot] = found;
            }
        }
    }

    #[inline]
    pub fn direct_banner_flag(&self, wall: bool) -> Option<(u32, u32, [f32; 3])> {
        self.direct_banner_flag[usize::from(wall)]
    }

    #[inline]
    pub fn player_limbs_direct(&self, slim: bool) -> bool {
        self.player_limbs_direct[usize::from(slim)]
    }

    #[inline]
    pub fn armour_matches_player(&self, slim: bool) -> bool {
        self.armour_matches_player[usize::from(slim)]
    }

    #[inline]
    pub fn player_overlays_direct(&self, slim: bool) -> bool {
        self.player_overlays_direct[usize::from(slim)]
    }

    #[inline]
    pub fn direct_player_parts(&self, slim: bool) -> &[DirectPlayerPart] {
        &self.direct_player_parts[usize::from(slim)]
    }

    #[inline]
    pub fn player_arm_rest(&self, slim: bool) -> [[f32; 3]; 2] {
        self.player_arm_rest[usize::from(slim)]
    }

    /// Closed-form standing/walking/turning player pose computation without constructing
    /// `Anim`/`Limbs` or traversing `self.models[Player]`: returns
    /// `(local_stand, [head, body, right_leg, left_leg], [r_arm_x, l_arm_x])`.
    /// Matches `Figure::build_standing_unbobbed` + `pose_player_non_arm_limbs` bit-for-bit.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub fn pose_standing_direct(
        &self,
        slim: bool,
        crouching: bool,
        arm_is_item: u8,
        scale: f32,
        body: f32,
        y_rot: f32,
        x_rot: f32,
        walk_pos: f32,
        walk_speed: f32,
        (leg_s, leg_c): (f32, f32),
    ) -> Option<(Affine, [Affine; 4], [f32; 2])> {
        let rest = self.player_non_arm_rest[usize::from(slim)]?;
        const DEGREE: f32 = std::f32::consts::PI / 180.0;
        let k = scale * 0.9375;
        let (s, c) = ((180.0 - body) * DEGREE).sin_cos();
        let y0 = if crouching { scale * -2.0 / 16.0 } else { 0.0 } + k * 1.501;
        let local_stand = Affine([
            [-k * c, 0.0, k * s, 0.0],
            [0.0, -k, 0.0, y0],
            [k * s, 0.0, k * c, 0.0],
        ]);
        let stride = walk_pos * 0.6662;
        let c0 = ruthenium_javamath::mth::cos(f64::from(stride));
        let c1 = ruthenium_javamath::mth::cos(f64::from(stride + std::f32::consts::PI));
        let r_leg_x = c0 * 1.4 * walk_speed;
        let l_leg_x = c1 * 1.4 * walk_speed;
        let mut r_arm_x = c1 * 2.0 * walk_speed * 0.5;
        let mut l_arm_x = c0 * 2.0 * walk_speed * 0.5;
        if (arm_is_item & 1) != 0 {
            r_arm_x = r_arm_x * 0.5 - 0.314_159_27;
        }
        if (arm_is_item & 2) != 0 {
            l_arm_x = l_arm_x * 0.5 - 0.314_159_27;
        }
        if crouching {
            r_arm_x += 0.4;
            l_arm_x += 0.4;
        }
        let head_pos = [
            rest[0][0],
            rest[0][1] + if crouching { 4.2 } else { 0.0 },
            rest[0][2],
        ];
        let mut head = if head_pos != [0.0; 3] {
            local_stand.translate(head_pos.map(|v| v / 16.0))
        } else {
            local_stand
        };
        if y_rot != 0.0 {
            head = head.rotate_y(y_rot * DEGREE);
        }
        if x_rot != 0.0 {
            head = head.rotate_x(x_rot * DEGREE);
        }
        let body_pos = [
            rest[1][0],
            rest[1][1] + if crouching { 3.2 } else { 0.0 },
            rest[1][2],
        ];
        let mut torso = if body_pos != [0.0; 3] {
            local_stand.translate(body_pos.map(|v| v / 16.0))
        } else {
            local_stand
        };
        if crouching {
            torso = torso.rotate_x(0.5);
        }
        let leg_add_z = if crouching { 4.0 } else { 0.0 };
        let rleg_pos = [rest[2][0], rest[2][1], rest[2][2] + leg_add_z];
        let mut rleg = if rleg_pos != [0.0; 3] {
            local_stand.translate(rleg_pos.map(|v| v / 16.0))
        } else {
            local_stand
        }
        .rotate_z_sc(leg_s, leg_c)
        .rotate_y_sc(leg_s, leg_c);
        if r_leg_x != 0.0 {
            rleg = rleg.rotate_x(r_leg_x);
        }
        let lleg_pos = [rest[3][0], rest[3][1], rest[3][2] + leg_add_z];
        let mut lleg = if lleg_pos != [0.0; 3] {
            local_stand.translate(lleg_pos.map(|v| v / 16.0))
        } else {
            local_stand
        }
        .rotate_z_sc(-leg_s, leg_c)
        .rotate_y_sc(-leg_s, leg_c);
        if l_leg_x != 0.0 {
            lleg = lleg.rotate_x(l_leg_x);
        }
        Some((local_stand, [head, torso, rleg, lleg], [r_arm_x, l_arm_x]))
    }

    #[inline]
    pub fn direct_armour_parts(&self, slim: bool, piece: usize) -> &[DirectArmourPart] {
        &self.direct_armour_parts[usize::from(slim)][piece]
    }

    /// Computes `[head(1), body(2), right_leg(5), left_leg(6)]` in entity-local space
    /// relative to `local_stand` for a direct humanoid player model, plus pre-`rotate_x`
    /// leg bases `[right_leg, left_leg]` when both legs have unit scale & identity `then`
    /// (enabling O(1) walking leg updates without re-traversing the player model).
    pub fn pose_player_non_arm_limbs(
        &self,
        slim: bool,
        local_stand: Affine,
        (leg_s, leg_c): (f32, f32),
        mut place_limb: impl FnMut(u8, &mut Moved),
    ) -> ([Affine; 4], Option<[Affine; 2]>) {
        let model = if slim {
            Model::PlayerSlim
        } else {
            Model::Player
        };
        let mut out = [Affine::IDENTITY; 4];
        let mut leg_bases = [Affine::IDENTITY; 2];
        let mut leg_base_mask = 0u8;
        for part in &self.models[model.index()] {
            if part.over {
                continue;
            }
            let slot = match part.limb {
                1 => 0,
                2 => 1,
                5 => 2,
                6 => 3,
                _ => continue,
            };
            let mut moved = Moved::of(part);
            place_limb(part.limb, &mut moved);
            // Vanilla sets standing/walking leg Y & Z turns to constant ±0.005 rad; reuse
            // precomputed (sin, cos) instead of calling libm sin_cos 4x per walking player.
            let [rx, ry, rz] = moved.rotation;
            if moved.scale == [1.0; 3] && moved.then == Affine::IDENTITY {
                let mut t = if moved.position != [0.0; 3] {
                    local_stand.translate(moved.position.map(|c| c / 16.0))
                } else {
                    local_stand
                };
                if rz == 0.005 {
                    t = t.rotate_z_sc(leg_s, leg_c);
                } else if rz == -0.005 {
                    t = t.rotate_z_sc(-leg_s, leg_c);
                } else if rz != 0.0 {
                    t = t.rotate_z(rz);
                }
                if ry == 0.005 {
                    t = t.rotate_y_sc(leg_s, leg_c);
                } else if ry == -0.005 {
                    t = t.rotate_y_sc(-leg_s, leg_c);
                } else if ry != 0.0 {
                    t = t.rotate_y(ry);
                }
                if slot >= 2 {
                    leg_bases[slot - 2] = t;
                    leg_base_mask |= 1 << (slot - 2);
                }
                if rx != 0.0 {
                    t = t.rotate_x(rx);
                }
                out[slot] = t;
            } else {
                out[slot] = moved.on(local_stand);
            }
        }
        (out, (leg_base_mask == 0b11).then_some(leg_bases))
    }

    /// Whether a layer with `name` (`minecraft:zombie#main`) is present in this set.
    pub fn has_layer(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// Resolves a layer name (`minecraft:zombie#main`) to its dense index in `models`.
    #[inline]
    pub fn layer_index(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// Keyframe animation definitions loaded from `animations.bin`.
    pub fn animations(&self) -> &Animations {
        &self.animations
    }

    /// Initial `PartPose` position (in sixteenths of a block) of the first part named
    /// `part_name` in `layer`.
    pub(crate) fn part_rest_position(&self, layer: &str, part_name: &str) -> Option<[f32; 3]> {
        let &idx = self.by_name.get(layer)?;
        self.models[idx]
            .iter()
            .find(|p| p.name == part_name)
            .map(|p| p.position)
    }

    /// Draws the named layer (`minecraft:zombie#main`), posing each part via `moves`.
    pub fn draw_layer(
        &self,
        name: &str,
        out: &mut Vec<PartDraw>,
        moves: impl FnMut(&str, &mut Moved) -> bool,
    ) -> bool {
        let Some(&idx) = self.by_name.get(name) else {
            return false;
        };
        self.place_index(idx, moves, |part, transform| {
            if part.quads > 0 {
                out.push(PartDraw {
                    first_quad: part.first_quad,
                    quads: part.quads,
                    transform,
                    over: part.over,
                    limb: part.limb,
                });
            }
        });
        true
    }

    /// Like [`ModelSet::draw_layer`], passing this set's [`Animations`] into `moves`.
    pub fn draw_layer_animated(
        &self,
        name: &str,
        out: &mut Vec<PartDraw>,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool,
    ) -> bool {
        let Some(&idx) = self.by_name.get(name) else {
            return false;
        };
        self.draw_layer_index_animated(idx, out, moves);
        true
    }

    /// Like [`ModelSet::draw_layer_animated`], using a pre-resolved layer index from
    /// [`ModelSet::layer_index`] to avoid repeated hash-map lookups.
    pub fn draw_layer_index_animated(
        &self,
        idx: usize,
        out: &mut Vec<PartDraw>,
        mut moves: impl FnMut(&Animations, &str, &mut Moved) -> bool,
    ) {
        let anims = &self.animations;
        self.place_index(
            idx,
            |part, m| moves(anims, part, m),
            |part, transform| {
                if part.quads > 0 {
                    out.push(PartDraw {
                        first_quad: part.first_quad,
                        quads: part.quads,
                        transform,
                        over: part.over,
                        limb: part.limb,
                    });
                }
            },
        );
    }

    /// Where the part `part_name` of the named layer is in model space (in blocks).
    pub fn layer_part_transform(
        &self,
        layer: &str,
        part_name: &str,
        mut moves: impl FnMut(&str, &mut Moved),
    ) -> Option<Affine> {
        let &idx = self.by_name.get(layer)?;
        let mut found = None;
        self.place_index(
            idx,
            |part, m| {
                moves(part, m);
                true
            },
            |part, transform| {
                if part.name == part_name && found.is_none() {
                    found = Some(transform);
                }
            },
        );
        found
    }

    /// Like [`ModelSet::layer_part_transform`], passing this set's [`Animations`].
    pub fn layer_part_transform_animated(
        &self,
        layer: &str,
        part_name: &str,
        mut moves: impl FnMut(&Animations, &str, &mut Moved),
    ) -> Option<Affine> {
        let &idx = self.by_name.get(layer)?;
        let anims = &self.animations;
        let mut found = None;
        self.place_index(
            idx,
            |part, m| {
                moves(anims, part, m);
                true
            },
            |part, transform| {
                if part.name == part_name && found.is_none() {
                    found = Some(transform);
                }
            },
        );
        found
    }

    /// Returns `(slash_path, transform)` for every drawn (visible, non-`skip_draw`,
    /// non-empty) part of `layer`, matching `ModelPart.render` / `visit` for golden tests.
    #[cfg(test)]
    pub(crate) fn layer_drawn_parts(
        &self,
        layer: &str,
        mut moves: impl FnMut(&Animations, &str, &mut Moved) -> bool,
    ) -> Vec<(String, Affine)> {
        let Some(&idx) = self.by_name.get(layer) else {
            return Vec::new();
        };
        let parts = &self.models[idx];
        let mut paths: Vec<String> = Vec::with_capacity(parts.len());
        for p in parts {
            let path = match p.parent {
                None => String::new(),
                Some(parent) => format!("{}/{}", paths[parent], p.name),
            };
            paths.push(path);
        }
        let anims = &self.animations;
        let mut out = Vec::new();
        let mut placed: Vec<Option<Affine>> = vec![None; parts.len()];
        for (i, part) in parts.iter().enumerate() {
            let mut moved = Moved {
                position: part.position,
                rotation: part.rotation,
                scale: part.scale,
                skip_draw: false,
                then: Affine::IDENTITY,
            };
            let shown = moves(anims, &part.name, &mut moved);
            let parent = part.parent.map_or(Some(Affine::IDENTITY), |p| placed[p]);
            let Some(parent) = parent.filter(|_| shown) else {
                continue;
            };
            let mut transform = parent.translate(moved.position.map(|c| c / 16.0));
            let [x, y, z] = moved.rotation;
            if z != 0.0 {
                transform = transform.rotate_z(z);
            }
            if y != 0.0 {
                transform = transform.rotate_y(y);
            }
            if x != 0.0 {
                transform = transform.rotate_x(x);
            }
            if moved.then != Affine::IDENTITY {
                transform = transform.then_inner(moved.then);
            }
            if moved.scale != [1.0; 3] {
                transform = transform.scale(moved.scale);
            }
            placed[i] = Some(transform);
            if !moved.skip_draw && part.quads > 0 {
                out.push((paths[i].clone(), transform));
            }
        }
        out
    }

    fn add(&mut self, name: &str, from: &ModelPart, parent: Option<usize>, to: &mut Vec<Part>) {
        let index = to.len();
        to.push(Part {
            name: name.to_owned(),
            parent,
            position: from.position,
            rotation: from.rotation,
            scale: from.scale,
            over: super::avatar::is_layer(name),
            limb: super::avatar::limb_index(name),
            layer_bit: super::avatar::layer_bit(name).unwrap_or(0),
            cached_limb: 0,
            first_quad: self.quads.len() as u32,
            quads: from.faces.len() as u32,
            drawn: false,
        });
        self.quads.extend_from_slice(&from.faces);
        for (name, child) in &from.children {
            self.add(name, child, Some(index), to);
        }
        // (What it carries, and what those carry, follow it.)
        to[index].drawn = to[index..].iter().any(|p| p.quads > 0);
    }

    pub fn quads(&self) -> &[ModelFace] {
        &self.quads
    }

    /// Adds a model's parts that have quads to `out`, posed.
    pub fn draw(&self, model: Model, pose: Pose, out: &mut Vec<PartDraw>) {
        self.draw_by(model, out, |name, part| {
            move_part(pose, name, &mut part.position, &mut part.rotation);
            true
        });
    }

    /// Where the part `name` of a model is in the model's space (in blocks), each part
    /// moved by `moves`: what the part carries, or holds, is placed by it.
    pub fn part_transform(
        &self,
        model: Model,
        name: &str,
        mut moves: impl FnMut(&str, &mut Moved),
    ) -> Option<Affine> {
        let mut found = None;
        self.place(
            model,
            |part, m| {
                moves(part, m);
                true
            },
            |part, transform| {
                if part.name == name && found.is_none() {
                    found = Some(transform);
                }
            },
        );
        found
    }

    /// [`Self::part_transform`] for a `moves` that does nothing but move the part it is
    /// given: only the part and those that carry it are moved.
    pub fn part_transform_of(
        &self,
        model: Model,
        name: &str,
        moves: impl Fn(&str, &mut Moved),
    ) -> Option<Affine> {
        let parts = &self.models[model.index()];
        let part = parts.iter().position(|p| p.name == name)?;
        // The parts that carry it, from the outermost: each is before what it carries.
        let mut chain = [0usize; 16];
        let mut length = 0;
        let mut at = Some(part);
        while let Some(i) = at {
            if length == chain.len() {
                return self.part_transform(model, name, moves);
            }
            chain[length] = i;
            length += 1;
            at = parts[i].parent;
        }
        let mut transform = Affine::IDENTITY;
        for &i in chain[..length].iter().rev() {
            let part = &parts[i];
            let mut moved = Moved::of(part);
            moves(&part.name, &mut moved);
            transform = moved.on(transform);
        }
        Some(transform)
    }

    /// Fast-path [`Self::draw_quads_by`] for humanoid players and worn armour: passes each
    /// part's precomputed `(limb, layer_bit)` instead of string-matching `&part.name`.
    pub fn draw_humanoid(
        &self,
        model: Model,
        out: &mut Vec<PartDraw>,
        mut moves: impl FnMut(u8, u8, &mut Moved) -> bool,
    ) {
        let mut unused = [None; 7];
        self.draw_humanoid_cached(model, Affine::IDENTITY, out, &mut unused, |l, b, m| {
            moves(l, b, m)
        });
    }

    /// Like [`Self::draw_humanoid`], also recording each posed primary limb's `Affine` into
    /// `limbs[1..=6]` so worn armour, head items, and held items can reuse them without
    /// recomputing Euler rotations.
    pub fn draw_humanoid_cached(
        &self,
        model: Model,
        root: Affine,
        out: &mut Vec<PartDraw>,
        limbs: &mut [Option<Affine>; 7],
        mut moves: impl FnMut(u8, u8, &mut Moved) -> bool,
    ) {
        const FEW: usize = 32;
        let parts = &self.models[model.index()];
        debug_assert!(parts.len() <= FEW);
        let mut few = [const { std::mem::MaybeUninit::<Affine>::uninit() }; FEW];
        let mut present = 0u32;
        for (i, part) in parts.iter().enumerate() {
            if !part.drawn {
                continue;
            }
            let mut moved = Moved::of(part);
            if !moves(part.limb, part.layer_bit, &mut moved) {
                continue;
            }
            let parent = match part.parent {
                None => root,
                Some(p) if (present & (1u32 << p)) != 0 => {
                    // SAFETY: bit `p` is set only after `few[p].write(...)`.
                    unsafe { few[p].assume_init() }
                }
                Some(_) => continue,
            };
            let transform = moved.on(parent);
            few[i].write(transform);
            present |= 1u32 << i;
            if (1..=6).contains(&part.limb) && !part.over {
                limbs[usize::from(part.limb)] = Some(transform);
            }
            if part.quads > 0 && !moved.skip_draw {
                out.push(PartDraw {
                    first_quad: part.first_quad,
                    quads: part.quads,
                    transform,
                    over: part.over,
                    limb: part.limb,
                });
            }
        }
    }

    /// Emits `Model::Armour` parts directly from `limbs` cached during
    /// [`Self::draw_humanoid_cached`] (zero trig or matrix recomputation).
    /// Caller must verify [`Self::armour_matches_player`].
    pub fn draw_armour_cached(
        &self,
        model: Model,
        limbs: &[Option<Affine>; 7],
        out: &mut Vec<PartDraw>,
    ) {
        for part in &self.models[model.index()] {
            if part.quads > 0
                && let Some(transform) = limbs[usize::from(part.cached_limb)]
            {
                out.push(PartDraw {
                    first_quad: part.first_quad,
                    quads: part.quads,
                    transform,
                    over: part.over,
                    limb: part.limb,
                });
            }
        }
    }

    /// [`Self::draw_by`] for a `moves` that does nothing but move the part it is given
    /// and say whether it is shown: the parts that are in no draw (they have no quads,
    /// nor has any part they carry) are not moved.
    pub fn draw_quads_by(
        &self,
        model: Model,
        out: &mut Vec<PartDraw>,
        moves: impl Fn(&str, &mut Moved) -> bool,
    ) {
        self.place_some(
            model.index(),
            |part| part.drawn,
            moves,
            |part, transform| {
                if part.quads > 0 {
                    out.push(PartDraw {
                        first_quad: part.first_quad,
                        quads: part.quads,
                        transform,
                        over: part.over,
                        limb: part.limb,
                    });
                }
            },
        );
    }

    /// The same, with each part moved by `moves`, which says whether it and what it
    /// carries are shown. Parts are given in the model's order, each after the one that
    /// carries it.
    pub fn draw_by(
        &self,
        model: Model,
        out: &mut Vec<PartDraw>,
        moves: impl FnMut(&str, &mut Moved) -> bool,
    ) {
        self.place(model, moves, |part, transform| {
            if part.quads > 0 {
                out.push(PartDraw {
                    first_quad: part.first_quad,
                    quads: part.quads,
                    transform,
                    over: part.over,
                    limb: part.limb,
                });
            }
        });
    }

    /// Places a model's parts that are shown, each given to `placed` with where it is.
    fn place(
        &self,
        model: Model,
        moves: impl FnMut(&str, &mut Moved) -> bool,
        each: impl FnMut(&Part, Affine),
    ) {
        self.place_index(model.index(), moves, each);
    }

    fn place_index(
        &self,
        index: usize,
        moves: impl FnMut(&str, &mut Moved) -> bool,
        each: impl FnMut(&Part, Affine),
    ) {
        self.place_some(index, |_| true, moves, each);
    }

    /// Places the parts of a model that are `wanted` and shown: one that is not wanted
    /// is not moved, and neither it nor what it carries is placed.
    fn place_some(
        &self,
        index: usize,
        wanted: impl Fn(&Part) -> bool,
        mut moves: impl FnMut(&str, &mut Moved) -> bool,
        mut each: impl FnMut(&Part, Affine),
    ) {
        /// As many parts as are placed on the stack without zero-initializing 1.6 KiB of
        /// `Option<Affine>` on every call.
        const FEW: usize = 32;
        let parts = &self.models[index];
        if parts.len() <= FEW {
            let mut few = [const { std::mem::MaybeUninit::<Affine>::uninit() }; FEW];
            let mut present = 0u32;
            for (i, part) in parts.iter().enumerate() {
                if !wanted(part) {
                    continue;
                }
                let mut moved = Moved::of(part);
                let shown = moves(&part.name, &mut moved);
                if !shown {
                    continue;
                }
                let parent = match part.parent {
                    None => Affine::IDENTITY,
                    Some(p) if (present & (1u32 << p)) != 0 => {
                        // SAFETY: bit `p` is set only after `few[p].write(...)`.
                        unsafe { few[p].assume_init() }
                    }
                    Some(_) => continue,
                };
                let transform = moved.on(parent);
                few[i].write(transform);
                present |= 1u32 << i;
                if !moved.skip_draw {
                    each(part, transform);
                }
            }
            return;
        }
        let mut many = vec![None; parts.len()];
        for (i, part) in parts.iter().enumerate() {
            if !wanted(part) {
                continue;
            }
            let mut moved = Moved::of(part);
            let shown = moves(&part.name, &mut moved);
            let parent = part.parent.map_or(Some(Affine::IDENTITY), |p| many[p]);
            let Some(parent) = parent.filter(|_| shown) else {
                continue;
            };
            let transform = moved.on(parent);
            many[i] = Some(transform);
            if !moved.skip_draw {
                each(part, transform);
            }
        }
    }
}

impl Moved {
    /// A part where its model has it.
    fn of(part: &Part) -> Moved {
        Moved {
            position: part.position,
            rotation: part.rotation,
            scale: part.scale,
            skip_draw: false,
            then: Affine::IDENTITY,
        }
    }

    /// Where a part put so is, on what carries it at `parent`.
    #[inline]
    pub(crate) fn on(&self, parent: Affine) -> Affine {
        let mut transform = if self.position != [0.0; 3] {
            parent.translate(self.position.map(|c| c / 16.0))
        } else {
            parent
        };
        let [x, y, z] = self.rotation;
        if z != 0.0 {
            transform = transform.rotate_z(z);
        }
        if y != 0.0 {
            transform = transform.rotate_y(y);
        }
        if x != 0.0 {
            transform = transform.rotate_x(x);
        }
        if self.then != Affine::IDENTITY {
            transform = transform.then_inner(self.then);
        }
        if self.scale != [1.0; 3] {
            transform = transform.scale(self.scale);
        }
        transform
    }
}

/// Moves the part `name` of a model posed so.
fn move_part(pose: Pose, name: &str, position: &mut [f32; 3], rotation: &mut [f32; 3]) {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    match (pose, name) {
        (Pose::Chest(openness), "lid" | "lock") => {
            let shut = 1.0 - openness;
            let eased = 1.0 - shut * shut * shut;
            rotation[0] = -(eased * FRAC_PI_2);
        }
        (Pose::Shulker(progress), "lid") => {
            *position = [0.0, 24.0 - progress * 0.5 * 16.0, 0.0];
            rotation[1] = (270.0 * progress).to_radians();
        }
        (Pose::Flag(phase), "flag") => {
            let wave = ruthenium_javamath::mth::cos(f64::from(TAU * phase));
            rotation[0] = (-0.0125 + 0.01 * wave) * PI;
        }
        (Pose::Skull(ticks), "jaw") => {
            rotation[0] = ((ticks * PI * 0.2).sin() + 1.0) * 0.2;
        }
        (Pose::Skull(ticks), "left_ear") => {
            rotation[2] = -((ticks * PI * 0.2 * 1.2).cos() + 2.5) * 0.2;
        }
        (Pose::Skull(ticks), "right_ear") => {
            rotation[2] = ((ticks * PI * 0.2).cos() + 2.5) * 0.2;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A model whose parts are named for whether they have a quad (`q…`) or not (`e…`):
    /// some that have none carry one that has, some carry nothing that has.
    fn set() -> ModelSet {
        let part = |position: [f32; 3], rotation: [f32; 3], quads: usize, children| ModelPart {
            position,
            rotation,
            scale: [1.0; 3],
            faces: vec![
                ModelFace {
                    corners: [[0.0; 5]; 4],
                    normal: [0.0, 1.0, 0.0],
                };
                quads
            ],
            children,
        };
        let leaf =
            |at: f32, quads| part([at, 2.0 * at, -at], [0.1 * at, 0.0, 0.3], quads, Vec::new());
        let root = part(
            [0.0, 24.0, 0.0],
            [0.0; 3],
            0,
            vec![
                (
                    "q_head".into(),
                    part(
                        [0.0, 1.0, 0.0],
                        [0.2, 0.0, 0.0],
                        2,
                        vec![("q_hat".into(), leaf(1.0, 1))],
                    ),
                ),
                (
                    "e_body".into(),
                    part(
                        [1.0, 0.0, 3.0],
                        [0.0, 0.4, 0.0],
                        0,
                        vec![("q_jacket".into(), leaf(2.0, 3))],
                    ),
                ),
                (
                    "e_arm".into(),
                    part(
                        [5.0, 2.0, 0.0],
                        [0.0, 0.0, 0.7],
                        0,
                        vec![("e_hand".into(), leaf(3.0, 0))],
                    ),
                ),
                ("q_leg".into(), leaf(4.0, 1)),
                ("e_tail".into(), leaf(5.0, 0)),
            ],
        );
        let layers: Vec<(String, ModelPart)> = Model::ALL
            .iter()
            .map(|m| (m.layer().to_owned(), root.clone()))
            .collect();
        ModelSet::new(&layers.into_iter().collect()).unwrap()
    }

    /// Turns every part by its name, and hides the leg.
    fn moves(name: &str, m: &mut Moved) -> bool {
        m.rotation[0] += name.len() as f32 * 0.11;
        m.position[1] -= name.len() as f32;
        if name == "e_body" {
            m.scale = [1.5, 1.0, 0.5];
        }
        name != "q_leg"
    }

    #[test]
    fn parts_in_no_draw_are_not_moved_and_the_rest_are_drawn_the_same() {
        let set = set();
        let (mut all, mut lean) = (Vec::new(), Vec::new());
        set.draw_by(Model::Player, &mut all, moves);
        let asked = RefCell::new(Vec::new());
        set.draw_quads_by(Model::Player, &mut lean, |name, m| {
            asked.borrow_mut().push(name.to_owned());
            moves(name, m)
        });
        let draws = |parts: &[PartDraw]| -> Vec<(u32, u32, Affine, bool)> {
            parts
                .iter()
                .map(|p| (p.first_quad, p.quads, p.transform, p.over))
                .collect()
        };
        // The head, its hat and the jacket: the leg is hidden.
        assert_eq!(all.len(), 3);
        assert_eq!(draws(&lean), draws(&all));
        // The root and the body carry quads; the arm, its hand and the tail do not.
        assert_eq!(
            *asked.borrow(),
            ["", "q_head", "q_hat", "e_body", "q_jacket", "q_leg"]
        );
    }

    #[test]
    fn a_part_alone_is_where_it_is_among_all() {
        let set = set();
        let turn = |name: &str, m: &mut Moved| {
            moves(name, m);
        };
        for name in [
            "q_head", "q_hat", "e_body", "q_jacket", "e_arm", "e_hand", "q_leg", "e_tail",
        ] {
            let among = set.part_transform(Model::Player, name, turn);
            let asked = RefCell::new(Vec::new());
            let alone = set.part_transform_of(Model::Player, name, |part, m| {
                asked.borrow_mut().push(part.to_owned());
                turn(part, m);
            });
            assert!(among.is_some(), "{name}");
            assert_eq!(alone, among, "{name}");
            // Only it and what carries it were moved, from the outermost.
            assert_eq!(
                asked.borrow().first().map(String::as_str),
                Some(""),
                "{name}"
            );
            assert_eq!(
                asked.borrow().last().map(String::as_str),
                Some(name),
                "{name}"
            );
            assert!(asked.borrow().len() <= 3, "{name}");
        }
        assert_eq!(set.part_transform_of(Model::Player, "none", turn), None);
    }
}
