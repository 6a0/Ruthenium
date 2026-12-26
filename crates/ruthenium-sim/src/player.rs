//! The local player: its movement each tick, ported from vanilla's `LocalPlayer`,
//! `Player`, `LivingEntity` and `Entity` so the same inputs give the same doubles,
//! and the movement packets it sends (`LocalPlayer.sendChanges`).
//!
//! Covered so far: walking, sprinting, sneaking and jumping on land and in the air,
//! block collisions with step-up, block friction and speed and jump factors, bouncing,
//! the push out of suffocating blocks, poses, climbing, water and lava (depth, eyes
//! under the surface, currents, swimming, swim sprinting, jumping and sinking in
//! fluids), entities as solid as blocks (boats, shulkers; [`Env::colliders`]); other
//! entities' pushes come from their ticks ([`crate::entity`]). Flight: the abilities
//! the game mode and the server give, double-tapping jump, flying speeds, landing, and
//! spectators going through everything. The effects that move the player (jump boost,
//! levitation, slow falling, dolphin's grace, blindness stopping a sprint), and the
//! server's copy of the player's entity data, which overrides the client's own (its
//! sprinting flag, pose, no-gravity). Using items: the hands, the use the client
//! predicts and the server's living flags start and stop, the slowdown and the sprint
//! it blocks, food, cooldowns ([`crate::interact`] starts and releases uses). The
//! blocks the player moves through: cobwebs, berry bushes and powder snow holding it,
//! bubble columns pushing and pulling, sliding down honey. Dying: no input, then out
//! of the level 20 ticks later; a respawn is a new player ([`LocalPlayer::respawned`]).
//! Elytra flight (starting it, the glide, a rocket's boost from [`crate::entity`]) and a
//! riptide trident's launch and spin. Riding ([`Riding`]): a passenger's tick (no
//! crouching, sprinting only on a vehicle that can, the fluids a boat leaves it in), a
//! horse's charged jump, and `sendChanges` sending the rotation and the vehicle's place
//! instead of the position. The world border ([`crate::border`]) stops it as a block
//! does when it is near it. The scale attribute sizes the box, the eyes and the
//! attachment points (a new scale takes effect as the next tick ends; the step
//! height doesn't scale). Not yet: a spin hitting an entity.

// Negated float comparisons (`!(a < b)`) are kept as the game writes them: they differ
// from the plain comparison when a value is NaN.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

use ruthenium_data::v26_3::blocks::BlockState;
use ruthenium_data::v26_3::registries::{Item, MobEffect};
use ruthenium_javamath::mth;
use ruthenium_protocol::packets::play::{self, DataValue, PlayerPosition};
use ruthenium_protocol::wire;

use crate::block::Class;
use crate::blocks::{BlockTags, Blocks, Who};
use crate::effect::{Effect, Effects};
use crate::entity::{EntityTypes, Touched};
use crate::fluid::FluidInteraction;
use crate::inventory::{Cooldowns, Hand, Inventory};
use crate::item::{EquipmentSlot, Food, Stack};
use crate::shape::{Aabb, Axis, EPSILON, Placed, Shape, collide_all};
use crate::world::Level;

mod auto_jump;
mod bundle;
mod sounds;

pub use bundle::{BUNDLE_USE_DURATION, bundle_drops_on};

/// `Relative` bits.
const X: u32 = 1 << 0;
const Y: u32 = 1 << 1;
const Z: u32 = 1 << 2;
const Y_ROT: u32 = 1 << 3;
const X_ROT: u32 = 1 << 4;
const DELTA_X: u32 = 1 << 5;
const DELTA_Y: u32 = 1 << 6;
const DELTA_Z: u32 = 1 << 7;
const ROTATE_DELTA: u32 = 1 << 8;

/// Java's `Math.toRadians` constant, and the game's float degrees-to-radians.
/// Ticks with the eyes in water until the player sees there as well as it gets.
const WATER_VISION_TICKS: i32 = 600;

const DEGREES_TO_RADIANS: f64 = 0.017453292519943295;
pub(crate) const DEG_TO_RAD_F: f32 = 0.017453292;

/// The keys the game reads for movement (`Input`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Keys {
    pub forward: bool,
    pub backward: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub shift: bool,
    pub sprint: bool,
}

impl Keys {
    /// `ServerboundPlayerInputPacket`'s flags.
    pub fn bits(self) -> u8 {
        u8::from(self.forward)
            | u8::from(self.backward) << 1
            | u8::from(self.left) << 2
            | u8::from(self.right) << 3
            | u8::from(self.jump) << 4
            | u8::from(self.shift) << 5
            | u8::from(self.sprint) << 6
    }
}

/// `Pose`, in network id order. The player itself takes standing, crouching and
/// swimming; the others come from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    Standing,
    FallFlying,
    Sleeping,
    Swimming,
    SpinAttack,
    Crouching,
    LongJumping,
    Dying,
    Croaking,
    UsingTongue,
    Sitting,
    Roaring,
    Sniffing,
    Emerging,
    Digging,
    Sliding,
    Shooting,
    Inhaling,
}

impl Pose {
    const ALL: [Pose; 18] = [
        Pose::Standing,
        Pose::FallFlying,
        Pose::Sleeping,
        Pose::Swimming,
        Pose::SpinAttack,
        Pose::Crouching,
        Pose::LongJumping,
        Pose::Dying,
        Pose::Croaking,
        Pose::UsingTongue,
        Pose::Sitting,
        Pose::Roaring,
        Pose::Sniffing,
        Pose::Emerging,
        Pose::Digging,
        Pose::Sliding,
        Pose::Shooting,
        Pose::Inhaling,
    ];

    /// `Pose.BY_ID`: an id out of range is standing.
    pub fn from_id(id: i32) -> Pose {
        usize::try_from(id)
            .ok()
            .and_then(|i| Pose::ALL.get(i))
            .copied()
            .unwrap_or(Pose::Standing)
    }

    pub fn id(self) -> i32 {
        self as i32
    }

    /// By the Java constant's name (`CROUCHING`), as traces record it.
    pub fn from_name(name: &str) -> Option<Pose> {
        const NAMES: [&str; 18] = [
            "STANDING",
            "FALL_FLYING",
            "SLEEPING",
            "SWIMMING",
            "SPIN_ATTACK",
            "CROUCHING",
            "LONG_JUMPING",
            "DYING",
            "CROAKING",
            "USING_TONGUE",
            "SITTING",
            "ROARING",
            "SNIFFING",
            "EMERGING",
            "DIGGING",
            "SLIDING",
            "SHOOTING",
            "INHALING",
        ];
        NAMES.iter().position(|n| *n == name).map(|i| Pose::ALL[i])
    }

    /// Width, height and eye height at scale 1 (`Avatar.POSES` and
    /// `LivingEntity.SLEEPING_DIMENSIONS`; the poses it doesn't list stand).
    fn unscaled(self) -> (f32, f32, f32) {
        match self {
            Pose::Sleeping => (0.2, 0.2, 0.2),
            Pose::FallFlying | Pose::Swimming | Pose::SpinAttack => (0.6, 0.6, 0.4),
            Pose::Crouching => (0.6, 1.5, 1.27),
            Pose::Dying => (0.2, 0.2, 1.62),
            _ => (0.6, 1.8, 1.62),
        }
    }

    /// `getDimensions(pose)` for a player of scale `scale` (`EntityDimensions.scale`):
    /// sleeping and dying have fixed sizes and a scale of 1 changes nothing; else the
    /// sizes are multiplied in floats and the attachment points in doubles.
    pub fn dimensions(self, scale: f32) -> Dimensions {
        let (width, height, eye_height) = self.unscaled();
        // The standing dimensions' vehicle point (crouching has it too); the other
        // listed poses have the fallback at the feet.
        let vehicle_point = match self {
            Pose::Sleeping | Pose::FallFlying | Pose::Swimming | Pose::SpinAttack | Pose::Dying => {
                0.0
            }
            _ => 0.6,
        };
        // The passenger point's fallback: the box's height.
        let passenger_point = f64::from(height);
        if matches!(self, Pose::Sleeping | Pose::Dying) || scale == 1.0 {
            return Dimensions {
                width,
                height,
                eye_height,
                vehicle_point,
                passenger_point,
            };
        }
        Dimensions {
            width: width * scale,
            height: height * scale,
            eye_height: eye_height * scale,
            vehicle_point: vehicle_point * f64::from(scale),
            passenger_point: passenger_point * f64::from(scale),
        }
    }
}

/// The player's `EntityDimensions` in a pose: its box, its eyes and where it sits on
/// a vehicle and seats a passenger.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dimensions {
    pub width: f32,
    pub height: f32,
    pub eye_height: f32,
    /// The height of `EntityAttachment.VEHICLE`.
    pub vehicle_point: f64,
    /// The height of `EntityAttachment.PASSENGER`.
    pub passenger_point: f64,
}

impl Dimensions {
    /// `EntityDimensions.makeBoundingBox`: half the width in floats.
    pub fn bounding_box(&self, p: [f64; 3]) -> Aabb {
        let w = f64::from(self.width / 2.0);
        let h = f64::from(self.height);
        Aabb {
            min: [p[0] - w, p[1], p[2] - w],
            max: [p[0] + w, p[1] + h, p[2] + w],
        }
    }
}

/// An attribute modifier (`AttributeModifier`): operation 0 adds, 1 adds a multiple of
/// the base, 2 multiplies the total.
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub id: String,
    pub amount: f64,
    pub operation: u8,
}

/// One attribute's base and modifiers (`AttributeInstance`), clamped to its range.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub base: f64,
    pub modifiers: Vec<Modifier>,
    min: f64,
    max: f64,
}

impl Attribute {
    pub(crate) fn new(base: f64, min: f64, max: f64) -> Attribute {
        Attribute {
            base,
            modifiers: Vec::new(),
            min,
            max,
        }
    }

    /// `AttributeInstance.calculateValue`.
    pub fn value(&self) -> f64 {
        let mut base = self.base;
        for m in self.modifiers.iter().filter(|m| m.operation == 0) {
            base += m.amount;
        }
        let mut result = base;
        for m in self.modifiers.iter().filter(|m| m.operation == 1) {
            result += base * m.amount;
        }
        for m in self.modifiers.iter().filter(|m| m.operation == 2) {
            result *= 1.0 + m.amount;
        }
        result.clamp(self.min, self.max)
    }

    fn remove(&mut self, id: &str) {
        self.modifiers.retain(|m| m.id != id);
    }

    /// The value as if the modifier `id` were not there (the FOV Changer's split of the
    /// sprint from the rest of the speed).
    pub fn value_without(&self, id: &str) -> f64 {
        let mut without = self.clone();
        without.remove(id);
        without.value()
    }
}

/// The sprinting modifier's id (`LivingEntity.SPRINTING_MODIFIER_ID`).
pub(crate) const SPRINTING: &str = "minecraft:sprinting";

/// The player's movement attributes, with the player's defaults and vanilla's ranges.
#[derive(Debug, Clone, PartialEq)]
pub struct Attributes {
    pub movement_speed: Attribute,
    pub jump_strength: Attribute,
    pub gravity: Attribute,
    pub step_height: Attribute,
    pub sneaking_speed: Attribute,
    pub friction_modifier: Attribute,
    pub air_drag_modifier: Attribute,
    pub movement_efficiency: Attribute,
    pub water_movement_efficiency: Attribute,
    pub bounciness: Attribute,
    /// A flying mob's speed (a happy ghast's).
    pub flying_speed: Attribute,
    pub block_interaction_range: Attribute,
    pub entity_interaction_range: Attribute,
    /// Attacks per second at full strength (sent by the server, with the held item's
    /// modifiers). The attack damage and knockback attributes aren't sent to clients,
    /// so the client keeps the player's defaults (see [`LocalPlayer::attack`]).
    pub attack_speed: Attribute,
    /// Added to a tool's speed on blocks it is fast on (efficiency).
    pub mining_efficiency: Attribute,
    pub block_break_speed: Attribute,
    /// The mining speed's factor with the eyes under water (aqua affinity).
    pub submerged_mining_speed: Attribute,
    /// The player's size: its box, its eyes and its attachment points.
    pub scale: Attribute,
    /// What the HUD shows of the player: how many hearts it can have and how much
    /// armour it wears.
    pub max_health: Attribute,
    pub armor: Attribute,
    /// How far the player falls before it hurts, and how much a fall hurts: they
    /// decide the fall sounds ([`crate::sound::living`]).
    pub safe_fall_distance: Attribute,
    pub fall_damage_multiplier: Attribute,
    /// How far a detached camera stands from the entity's eyes
    /// ([`crate::perspective::camera_distance`]).
    pub camera_distance: Attribute,
    /// How long it burns once lit, of the usual time.
    pub burning_time: Attribute,
}

impl Default for Attributes {
    fn default() -> Attributes {
        Attributes {
            movement_speed: Attribute::new(0.10000000149011612, 0.0, 1024.0),
            jump_strength: Attribute::new(0.41999998688697815, 0.0, 32.0),
            gravity: Attribute::new(0.08, -1.0, 1.0),
            step_height: Attribute::new(0.6, 0.0, 10.0),
            sneaking_speed: Attribute::new(0.3, 0.0, 1.0),
            friction_modifier: Attribute::new(1.0, 0.0, 2048.0),
            air_drag_modifier: Attribute::new(1.0, 0.0, 2048.0),
            movement_efficiency: Attribute::new(0.0, 0.0, 1.0),
            water_movement_efficiency: Attribute::new(0.0, 0.0, 1.0),
            bounciness: Attribute::new(0.0, 0.0, 1.0),
            flying_speed: Attribute::new(0.4, 0.0, 1024.0),
            block_interaction_range: Attribute::new(4.5, 0.0, 64.0),
            entity_interaction_range: Attribute::new(3.0, 0.0, 64.0),
            attack_speed: Attribute::new(4.0, 0.0, 1024.0),
            mining_efficiency: Attribute::new(0.0, 0.0, 1024.0),
            block_break_speed: Attribute::new(1.0, 0.0, 1024.0),
            submerged_mining_speed: Attribute::new(0.2, 0.0, 20.0),
            scale: Attribute::new(1.0, 0.0625, 16.0),
            max_health: Attribute::new(20.0, 1.0, 1024.0),
            armor: Attribute::new(0.0, 0.0, 30.0),
            safe_fall_distance: Attribute::new(3.0, -1024.0, 1024.0),
            fall_damage_multiplier: Attribute::new(1.0, 0.0, 100.0),
            // (Attributes.java:36.)
            camera_distance: Attribute::new(4.0, 0.0, 32.0),
            burning_time: Attribute::new(1.0, 0.0, 1024.0),
        }
    }
}

impl Attributes {
    /// An attribute by its registry name, if movement uses it.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Attribute> {
        Some(match name {
            "minecraft:movement_speed" => &mut self.movement_speed,
            "minecraft:jump_strength" => &mut self.jump_strength,
            "minecraft:gravity" => &mut self.gravity,
            "minecraft:step_height" => &mut self.step_height,
            "minecraft:sneaking_speed" => &mut self.sneaking_speed,
            "minecraft:friction_modifier" => &mut self.friction_modifier,
            "minecraft:air_drag_modifier" => &mut self.air_drag_modifier,
            "minecraft:movement_efficiency" => &mut self.movement_efficiency,
            "minecraft:water_movement_efficiency" => &mut self.water_movement_efficiency,
            "minecraft:bounciness" => &mut self.bounciness,
            "minecraft:flying_speed" => &mut self.flying_speed,
            "minecraft:block_interaction_range" => &mut self.block_interaction_range,
            "minecraft:entity_interaction_range" => &mut self.entity_interaction_range,
            "minecraft:attack_speed" => &mut self.attack_speed,
            "minecraft:mining_efficiency" => &mut self.mining_efficiency,
            "minecraft:block_break_speed" => &mut self.block_break_speed,
            "minecraft:submerged_mining_speed" => &mut self.submerged_mining_speed,
            "minecraft:scale" => &mut self.scale,
            "minecraft:max_health" => &mut self.max_health,
            "minecraft:armor" => &mut self.armor,
            "minecraft:safe_fall_distance" => &mut self.safe_fall_distance,
            "minecraft:fall_damage_multiplier" => &mut self.fall_damage_multiplier,
            "minecraft:camera_distance" => &mut self.camera_distance,
            "minecraft:burning_time" => &mut self.burning_time,
            _ => return None,
        })
    }

    /// `assignBaseValues`: each attribute's base value, without modifiers.
    fn base_values(&self) -> Attributes {
        let mut a = self.clone();
        for attribute in [
            &mut a.movement_speed,
            &mut a.jump_strength,
            &mut a.gravity,
            &mut a.step_height,
            &mut a.sneaking_speed,
            &mut a.friction_modifier,
            &mut a.air_drag_modifier,
            &mut a.movement_efficiency,
            &mut a.water_movement_efficiency,
            &mut a.bounciness,
            &mut a.flying_speed,
            &mut a.block_interaction_range,
            &mut a.entity_interaction_range,
            &mut a.attack_speed,
            &mut a.mining_efficiency,
            &mut a.block_break_speed,
            &mut a.submerged_mining_speed,
            &mut a.scale,
            &mut a.max_health,
            &mut a.armor,
            &mut a.safe_fall_distance,
            &mut a.fall_damage_multiplier,
            &mut a.camera_distance,
            &mut a.burning_time,
        ] {
            attribute.modifiers.clear();
        }
        a
    }

    /// `LivingEntity.setSprinting`: the sprint modifier off, then on if sprinting.
    fn set_sprinting(&mut self, on: bool) {
        self.movement_speed.remove(SPRINTING);
        if on {
            self.movement_speed.modifiers.push(Modifier {
                id: SPRINTING.into(),
                amount: 0.30000001192092896,
                operation: 2,
            });
        }
    }
}

/// What the player may do (`Abilities`): set from the game mode, then by the server.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Abilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub may_build: bool,
    pub flying_speed: f32,
    /// What the server says the walking speed is (the field of view follows it; the
    /// movement speed is an attribute).
    pub walking_speed: f32,
}

impl Default for Abilities {
    fn default() -> Abilities {
        Abilities {
            invulnerable: false,
            flying: false,
            may_fly: false,
            instabuild: false,
            may_build: true,
            flying_speed: 0.05,
            walking_speed: 0.1,
        }
    }
}

impl Abilities {
    /// `GameType.updatePlayerAbilities`: creative may fly, a spectator flies, other
    /// modes stop flying; adventure and spectator may not build.
    pub fn set_game_type(&mut self, game_type: i32) {
        match game_type {
            play::CREATIVE => {
                self.may_fly = true;
                self.instabuild = true;
                self.invulnerable = true;
            }
            play::SPECTATOR => {
                self.may_fly = true;
                self.instabuild = false;
                self.invulnerable = true;
                self.flying = true;
            }
            _ => {
                self.may_fly = false;
                self.instabuild = false;
                self.invulnerable = false;
                self.flying = false;
            }
        }
        self.may_build = !matches!(game_type, play::ADVENTURE | play::SPECTATOR);
    }

    /// `handlePlayerAbilities`: everything but `may_build`.
    pub fn apply(&mut self, flags: u8, flying_speed: f32, walking_speed: f32) {
        self.invulnerable = flags & play::ABILITY_INVULNERABLE != 0;
        self.flying = flags & play::ABILITY_FLYING != 0;
        self.may_fly = flags & play::ABILITY_MAY_FLY != 0;
        self.instabuild = flags & play::ABILITY_INSTABUILD != 0;
        self.flying_speed = flying_speed;
        self.walking_speed = walking_speed;
    }
}

/// The shared flags' bits (`Entity.FLAG_*`).
pub mod flag {
    pub const ON_FIRE: u8 = 1;
    pub const SHIFT_KEY_DOWN: u8 = 1 << 1;
    pub const SPRINTING: u8 = 1 << 3;
    pub const SWIMMING: u8 = 1 << 4;
    pub const INVISIBLE: u8 = 1 << 5;
    pub const GLOWING: u8 = 1 << 6;
    pub const FALL_FLYING: u8 = 1 << 7;
}

/// The player's synched entity data besides its pose, health and the sprinting and
/// swimming flags (which are [`LocalPlayer`]'s own fields): the values the server
/// sends back in `set_entity_data`, which replace the client's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerData {
    /// `DATA_SHARED_FLAGS_ID` without the sprinting and swimming bits ([`flag`]). The
    /// shift bit is the server's: the local player reads its own keys.
    pub flags: u8,
    pub air_supply: i32,
    pub no_gravity: bool,
    pub ticks_frozen: i32,
    /// `DATA_LIVING_ENTITY_FLAGS`: using an item (1), with the off hand (2), riptide
    /// (4).
    pub living_flags: u8,
    pub absorption: f32,
    pub score: i32,
    /// `SLEEPING_POS_ID`: the bed the player sleeps in (`isSleeping` while set).
    pub sleeping_pos: Option<[i32; 3]>,
    /// `DATA_SILENT`.
    pub silent: bool,
}

impl Default for PlayerData {
    fn default() -> PlayerData {
        PlayerData {
            flags: 0,
            air_supply: 300,
            no_gravity: false,
            ticks_frozen: 0,
            living_flags: 0,
            absorption: 0.0,
            score: 0,
            sleeping_pos: None,
            silent: false,
        }
    }
}

/// `ServerboundPlayerCommandPacket.Action.STOP_SLEEPING`: the bed screen's Leave Bed.
pub const PLAYER_COMMAND_STOP_SLEEPING: i32 = 0;

/// `ServerboundPlayerCommandPacket.Action.START_FALL_FLYING`.
const PLAYER_COMMAND_START_FALL_FLYING: i32 = 6;

/// `handleRespawn`'s `dataToKeep` bits.
pub const KEEP_ATTRIBUTES: u8 = 1;
pub const KEEP_ENTITY_DATA: u8 = 2;

/// `LivingEntity.computeModifiedFriction`.
pub(crate) fn modified_friction(friction: f32, modifier: f32) -> f32 {
    (1.0 - (1.0 - friction) * modifier).clamp(0.0, 1.0)
}

/// What the movement code reads from the level.
#[derive(Debug, Clone, Copy)]
pub struct Env<'a> {
    pub level: &'a Level,
    pub blocks: &'a Blocks,
    pub tags: &'a BlockTags,
    /// The boxes of the entities the player collides with (boats, shulkers:
    /// `canBeCollidedWith`), as solid as blocks.
    pub colliders: &'a [Aabb],
    /// The level's other entities, for what a riptide spin touches: only there while
    /// the player ticks.
    pub others: Option<Others<'a>>,
}

/// The other entities of the level the player ticks in, and the player list that says
/// which of them are spectators.
#[derive(Debug, Clone, Copy)]
pub struct Others<'a> {
    pub entities: &'a crate::entity::Entities,
    pub players: &'a crate::entity::PlayerInfos,
    /// The items' data, for what a bundle in use throws out ([`bundle`]); none in a
    /// tick that doesn't need it.
    pub items: Option<&'a crate::item::Items>,
}

impl<'a> Env<'a> {
    pub(crate) fn state(&self, p: [i32; 3]) -> u32 {
        self.level.block(p[0], p[1], p[2])
    }

    /// The block shapes an entity (`who`) may meet in `b`.
    pub(crate) fn collisions(&self, b: &Aabb, who: Option<Who>) -> Vec<Placed<'_>> {
        self.level
            .block_collisions_for(self.blocks, b, None, who)
            .into_iter()
            .map(|(_, p)| p)
            .collect()
    }

    /// `noCollision`: no block shape and no entity in the way.
    pub(crate) fn no_collision(&self, b: &Aabb) -> bool {
        self.no_collision_for(b, None)
    }

    /// `noCollision(entity, box)`: the same for an entity's own query, which the world
    /// border also stops when the entity is near it (`noBorderCollision`).
    pub(crate) fn no_collision_for(&self, b: &Aabb, who: Option<Who>) -> bool {
        self.collisions(b, who).is_empty()
            && self.entity_colliders(b).next().is_none()
            && who.is_none_or(|w| self.no_border_collision(b, w))
    }

    /// `noBorderCollision`: the border's shape, when the entity is close to it inside,
    /// doesn't overlap `b`.
    fn no_border_collision(&self, b: &Aabb, who: Who) -> bool {
        let border = &self.level.border;
        if !border.is_inside_close_to_border(who.xz, b) {
            return true;
        }
        let shape = border.collision_shape();
        !Placed {
            shape: &shape,
            offset: None,
            pos: [0.0; 3],
        }
        .overlaps(b)
    }

    /// The world border's shape when an entity (`who`) moving through `area` collides
    /// with it (`isInsideCloseToBorder`).
    fn border_collision(&self, area: &Aabb, who: Who) -> Option<Shape> {
        let border = &self.level.border;
        border
            .is_inside_close_to_border(who.xz, area)
            .then(|| border.collision_shape())
    }

    /// `getEntityCollisions`: the colliders touching the area (grown by 1e-7), none
    /// for a vanishing area.
    fn entity_colliders<'b>(&'b self, area: &Aabb) -> impl Iterator<Item = &'a Aabb> + 'b {
        let size = (0..3).map(|i| area.max[i] - area.min[i]).sum::<f64>() / 3.0;
        let grown = area.inflate([1.0E-7; 3]);
        let colliders: &'a [Aabb] = if size < 1.0E-7 { &[] } else { self.colliders };
        colliders.iter().filter(move |c| c.intersects(&grown))
    }

    pub(crate) fn has_chunk_at(&self, p: [i32; 3]) -> bool {
        self.level.has_chunk(p[0] >> 4, p[2] >> 4)
    }
}

/// Sounds the player keeps for the session at most (see [`LocalPlayer::sounds`]).
pub const MAX_SOUNDS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct LocalPlayer {
    pub entity_id: i32,
    pub position: [f64; 3],
    pub delta: [f64; 3],
    pub y_rot: f32,
    pub x_rot: f32,
    /// `yHeadRot`: the yaw as the last tick left it, turned with a boat; an item's
    /// attack range is aimed along it.
    pub head_y_rot: f32,
    /// The same as the tick before left it (`yHeadRotO`), which its head is drawn from.
    old_head_y_rot: f32,
    pub on_ground: bool,
    pub horizontal_collision: bool,
    pub minor_horizontal_collision: bool,
    pub vertical_collision: bool,
    pub vertical_collision_below: bool,
    pub fall_distance: f64,
    /// `wasFallFlying`: gliding as the last `aiStep` left its start (LocalPlayer.java:872).
    was_fall_flying: bool,
    /// The shared flags' sprinting bit (`isSprinting`): set by the client, and by the
    /// server's echo, which leaves the sprint speed modifier as it is.
    pub sprinting: bool,
    /// The shared flags' swimming bit, as set (`isSwimming` also needs the player not
    /// flying and not a spectator).
    pub swimming: bool,
    pub pose: Pose,
    /// `dimensions` and `eyeHeight`: the pose's at the scale they were last refreshed
    /// with. A pose change refreshes them at once; a new scale only at the end of the
    /// player's next tick (`refreshDirtyAttributes`).
    dimensions: Dimensions,
    /// The scale attribute changed since the dimensions were last refreshed by a tick
    /// (its instance in `getAttributesToUpdate`).
    scale_dirty: bool,
    pub attributes: Attributes,
    pub food: i32,
    /// `getHealth` (`set_health` and the entity data). At 0 or below the player is
    /// dead or dying (`isDeadOrDying`).
    pub health: f32,
    /// `deathTime`: the ticks since the player died (`LocalPlayer.tickDeath`).
    pub death_time: i32,
    /// `isRemoved`: 20 ticks after dying the client takes the player out of the level
    /// (`remove(KILLED)`), so it no longer ticks or sends its changes, until a respawn
    /// brings a new player.
    pub removed: bool,
    /// `shouldShowDeathScreen`: the login's flag and the `IMMEDIATE_RESPAWN` game
    /// event's (false: dying asks to respawn at once).
    pub show_death_screen: bool,
    /// The client's game mode (`MultiPlayerGameMode.localPlayerMode`): the abilities
    /// follow it, and in spectator mode the player always flies.
    game_type: i32,
    /// The game mode the player was in before (`previousLocalPlayerMode`): the login's
    /// or the respawn's word for it, or the one a change of game mode left; the game
    /// mode switcher opens on it.
    pub previous_game_type: Option<i32>,
    /// `isSpectator`: the player list's game mode for this player, which can lag
    /// behind [`Self::game_type`]. Spectators go through everything.
    pub spectator: bool,
    /// `isCreative`: the player list's game mode for this player is creative.
    pub creative: bool,
    /// The operator level the server gave (entity events 24 to 28: 0 to 4).
    pub permission_level: i32,
    pub abilities: Abilities,
    pub effects: Effects,
    pub data: PlayerData,
    /// Ticks left to double-tap jump (`jumpTriggerTime`).
    jump_trigger_time: i32,
    /// `noPhysics`: moves without collisions (spectators).
    no_physics: bool,
    /// Packets the tick sent before `sendChanges` (abilities), sent first.
    outbox: Vec<Vec<u8>>,
    /// `LocalPlayer.crouching`.
    crouching: bool,
    /// The keys read this tick (`ClientInput.keyPresses`) and the move vector.
    keys: Keys,
    move_vector: (f32, f32),
    xxa: f32,
    zza: f32,
    jumping: bool,
    no_jump_delay: i32,
    sprint_trigger_time: i32,
    /// The Sprint Window option: ticks within which forward pressed again sprints
    /// (`Options.sprintWindow`, 7 unless set; 0: never).
    pub sprint_window: i32,
    /// The Auto-Jump option (`Options.autoJump`, off unless set), which the player takes
    /// as it sends its position (`autoJumpEnabled`: on for a new player until then), and
    /// the jump it made for the next tick (`autoJumpTime`). See [`auto_jump`].
    pub auto_jump: bool,
    auto_jump_enabled: bool,
    auto_jump_time: i32,
    supporting_block: Option<[i32; 3]>,
    on_ground_no_blocks: bool,
    /// The fluids the player's box is in, as last updated.
    fluids: FluidInteraction,
    /// `wasTouchingWater` (`isInWater`).
    in_water: bool,
    /// `LocalPlayer.wasUnderwater`: the eyes were in water at the start of the tick.
    was_underwater: bool,
    /// How used to seeing under water the eyes are (`waterVisionTime`).
    water_vision_time: i32,
    first_tick: bool,
    /// `tickCount`, and how far the player has gone for its steps (`moveDist`,
    /// `flyDist`, `nextStep`).
    tick_count: i32,
    move_dist: f32,
    fly_dist: f32,
    next_step: f32,
    /// The amethyst chime's loudness and when it last sounded
    /// (`crystalSoundIntensity`, `lastCrystalSoundPlayTick`).
    crystal_sound_intensity: f32,
    last_crystal_sound_tick: i32,
    /// The sounds the player made since the session last took them (at most
    /// [`MAX_SOUNDS`]).
    pub sounds: Vec<crate::sound::PlayerSound>,
    // `sendChanges` state.
    last_sent_keys: Keys,
    last_sent: [f64; 3],
    last_sent_rot: (f32, f32),
    last_on_ground: bool,
    last_horizontal_collision: bool,
    was_sprinting: bool,
    position_reminder: i32,
    /// Where the player was and how it was turned as its last tick began
    /// (`xo`, `yRotO`...): the camera and the crosshair's pick interpolate from them.
    /// The mouse turns both rotations ([`Self::turn`]), so its turns show at once.
    pub old_position: [f64; 3],
    pub old_rot: (f32, f32),
    /// The inventory and the hands.
    pub inventory: Inventory,
    /// The inventory's menu and any other open over it (`inventoryMenu`,
    /// `containerMenu`).
    pub menus: crate::menu::Menus,
    /// `ItemCooldowns`.
    pub cooldowns: Cooldowns,
    /// `FoodData.saturationLevel` (`set_health`, and eating).
    pub saturation: f32,
    /// `experienceProgress` (how far the bar is filled, 0 to 1), `experienceLevel` and
    /// `totalExperience`, as the server set them.
    pub experience_progress: f32,
    pub experience_level: i32,
    pub total_experience: i32,
    /// `damageCooldownTime`: set when the server changes the health (20 for less, 10
    /// for more), counted down by the ticks. The HUD's hearts blink by it.
    pub damage_cooldown: i32,
    /// `LivingEntity.useItem` and `useItemRemaining`; `LocalPlayer.startedUsingItem`
    /// and `usingItemHand` (kept after the use ends, as vanilla keeps it).
    use_item: Stack,
    use_remaining: i32,
    started_using: bool,
    using_hand: Option<Hand>,
    /// `attackStrengthTicker` and `itemSwapTicker`: ticks since the last attack and
    /// since the main hand last changed item.
    pub(crate) attack_strength_ticker: i32,
    pub(crate) item_swap_ticker: i32,
    /// `lastItemInMainHand`: a copy of the main hand as the last tick left it.
    last_item_in_main_hand: Stack,
    /// `stuckSpeedMultiplier`: set by a cobweb, a berry bush or powder snow the
    /// player moved through, it scales the next move, which then starts from rest.
    stuck_speed_multiplier: [f64; 3],
    /// `movementThisTick`: each move of the tick, for the blocks it passed through.
    movement_this_tick: Vec<Movement>,
    /// `pistonDeltas` and the game time they are for: how far pistons have moved the
    /// player along each axis this tick (at most 0.51 either way).
    piston_deltas: [f64; 3],
    piston_deltas_game_time: i64,
    /// `isInPowderSnow` (set by the blocks moved through) and `wasInPowderSnow` (as
    /// the tick began).
    in_powder_snow: bool,
    was_in_powder_snow: bool,
    /// `remainingFireTicks` over 0: this tick's blocks set the player alight. The server
    /// says so (the shared flag) a second later, and stops saying it later.
    lit: bool,
    /// Something of `#minecraft:freeze_immune_wearables` is worn (`LivingEntity.canFreeze`
    /// reads the armour slots): the session says before each tick, from the server's
    /// item tags.
    pub freeze_immune_wearer: bool,
    /// `autoSpinAttackTicks`: a riptide spin's ticks left.
    pub auto_spin_attack_ticks: i32,
    /// `autoSpinAttackDmg`: the damage of the last spin started here (the client never
    /// clears it).
    auto_spin_attack_dmg: f32,
    /// The vehicle the player rides (`isPassenger`).
    pub riding: Option<Riding>,
    /// `LocalPlayer.handsBusy`: paddling a boat keeps the hands from using or
    /// attacking.
    pub hands_busy: bool,
    /// `jumpRidingTicks` and `jumpRidingScale`: the charge of a horse's jump.
    jump_riding_ticks: i32,
    pub jump_riding_scale: f32,
    /// A riding jump let go this tick: the strength the vehicle's `onPlayerJump` gets.
    pub(crate) riding_jump: Option<i32>,
    /// What of the player is only drawn: its hands' swings and heights, its view's bob
    /// and tilt.
    pub first_person: crate::first_person::FirstPerson,
    /// The nether portal it stands in, and the effect's intensity.
    pub portal: crate::portal::PortalState,
    /// What the portal did at the start of the last `aiStep`; the session takes it
    /// (a screen not allowed in portals closes).
    pub portal_tick: crate::portal::PortalTick,
    /// How the view spins under Nausea or in a portal (`tickSpinningEffect`).
    pub spinning: crate::effect::Spinning,
}

/// Where the vehicle the player controls is, for `ServerboundMoveVehiclePacket`
/// (`getClientPositionAndRotation`: where it is heading while it interpolates).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleMove {
    pub position: [f64; 3],
    pub y_rot: f32,
    pub x_rot: f32,
    pub on_ground: bool,
}

/// What the player's tick needs of the vehicle it rides (`getVehicle`), as the
/// entities see it when the player ticks ([`crate::entity::Entities::sync_riding`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Riding {
    /// The vehicle's entity id.
    pub vehicle: i32,
    /// `getControlledVehicle`: the player is the vehicle's controlling passenger.
    pub controls: bool,
    /// `jumpableVehicle`: a vehicle the player controls that jumps when told
    /// (`PlayerRideableJumping.canJump`: a saddled horse, camel or nautilus; a camel
    /// not sitting down or getting up).
    pub jumpable: bool,
    /// The vehicle's `getJumpCooldown`: a camel's or nautilus's dash recharging; no
    /// jump charges meanwhile.
    pub jump_cooldown: i32,
    /// `vehicleCanSprint`: the vehicle can sprint and the player controls it.
    pub can_sprint: bool,
    /// `modifyPassengerFluidInteractionBox` of a boat not under water: the box the
    /// fluids are looked for in starts at the boat's top (none when it is above the
    /// player's).
    pub fluids_above: Option<f64>,
}

/// `Entity.Movement`: a move from one place to another, with the movement asked for
/// (when it came from `move`), whose axes order the walk through the blocks.
/// `MoverType`: what moves an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoverType {
    /// `SELF`: its own travel.
    SelfMove,
    /// `PLAYER`.
    Player,
    Piston,
    ShulkerBox,
    Shulker,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Movement {
    pub(crate) from: [f64; 3],
    pub(crate) to: [f64; 3],
    pub(crate) asked: Option<[f64; 3]>,
}

/// What a block the player moves through does to it (`entityInside`), for the
/// blocks whose effect moves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inside {
    Cobweb,
    BerryBush,
    PowderSnow,
    BubbleColumn,
    Honey,
    /// `NetherPortalBlock.entityInside`: the player's portal process.
    NetherPortal,
}

/// `Entity.turn` on a rotation: the mouse's turn for one frame (from
/// [`crate::input::turn_amount`]) added in floats, the pitch kept within straight down
/// and straight up, a value that isn't finite dropped (`setXRot`, `setYRot`). Returns
/// the new yaw and pitch.
pub fn turned(y_rot: f32, x_rot: f32, xo: f64, yo: f64) -> (f32, f32) {
    let set_x = |old: f32, new: f32| {
        if new.is_finite() {
            (new % 360.0).clamp(-90.0, 90.0)
        } else {
            old
        }
    };
    let x_delta = yo as f32 * 0.15;
    let y_delta = xo as f32 * 0.15;
    let x = set_x(x_rot, x_rot + x_delta);
    let y = if (y_rot + y_delta).is_finite() {
        y_rot + y_delta
    } else {
        y_rot
    };
    (y, set_x(x, mth_clamp(x, -90.0, 90.0)))
}

impl LocalPlayer {
    /// A new player (`handleLogin` turns it to face -180).
    pub fn new() -> LocalPlayer {
        LocalPlayer {
            entity_id: 0,
            position: [0.0; 3],
            delta: [0.0; 3],
            y_rot: -180.0,
            x_rot: 0.0,
            head_y_rot: -180.0,
            old_head_y_rot: -180.0,
            on_ground: false,
            horizontal_collision: false,
            minor_horizontal_collision: false,
            vertical_collision: false,
            vertical_collision_below: false,
            fall_distance: 0.0,
            was_fall_flying: false,
            sprinting: false,
            swimming: false,
            pose: Pose::Standing,
            dimensions: Pose::Standing.dimensions(1.0),
            scale_dirty: false,
            attributes: Attributes::default(),
            food: 20,
            health: 20.0,
            death_time: 0,
            removed: false,
            show_death_screen: true,
            game_type: play::SURVIVAL,
            previous_game_type: None,
            spectator: false,
            creative: false,
            permission_level: 0,
            abilities: Abilities::default(),
            effects: Effects::default(),
            data: PlayerData::default(),
            jump_trigger_time: 0,
            no_physics: false,
            outbox: Vec::new(),
            crouching: false,
            keys: Keys::default(),
            move_vector: (0.0, 0.0),
            xxa: 0.0,
            zza: 0.0,
            jumping: false,
            no_jump_delay: 0,
            sprint_trigger_time: 0,
            sprint_window: 7,
            auto_jump: false,
            auto_jump_enabled: true,
            auto_jump_time: 0,
            supporting_block: None,
            on_ground_no_blocks: false,
            fluids: FluidInteraction::default(),
            in_water: false,
            was_underwater: false,
            water_vision_time: 0,
            first_tick: true,
            tick_count: 0,
            move_dist: 0.0,
            fly_dist: 0.0,
            next_step: 1.0,
            crystal_sound_intensity: 0.0,
            last_crystal_sound_tick: 0,
            sounds: Vec::new(),
            last_sent_keys: Keys::default(),
            last_sent: [0.0; 3],
            last_sent_rot: (0.0, 0.0),
            last_on_ground: false,
            last_horizontal_collision: false,
            was_sprinting: false,
            position_reminder: 0,
            old_position: [0.0; 3],
            old_rot: (-180.0, 0.0),
            inventory: Inventory::default(),
            menus: crate::menu::Menus::default(),
            cooldowns: Cooldowns::default(),
            saturation: 5.0,
            experience_progress: 0.0,
            experience_level: 0,
            total_experience: 0,
            damage_cooldown: 0,
            use_item: Stack::empty(),
            use_remaining: 0,
            started_using: false,
            using_hand: None,
            attack_strength_ticker: 0,
            item_swap_ticker: 0,
            last_item_in_main_hand: Stack::empty(),
            stuck_speed_multiplier: [0.0; 3],
            movement_this_tick: Vec::new(),
            piston_deltas: [0.0; 3],
            piston_deltas_game_time: 0,
            in_powder_snow: false,
            was_in_powder_snow: false,
            lit: false,
            freeze_immune_wearer: false,
            auto_spin_attack_ticks: 0,
            auto_spin_attack_dmg: 0.0,
            riding: None,
            hands_busy: false,
            jump_riding_ticks: 0,
            jump_riding_scale: 0.0,
            riding_jump: None,
            first_person: crate::first_person::FirstPerson::default(),
            portal: crate::portal::PortalState::default(),
            portal_tick: crate::portal::PortalTick::default(),
            spinning: crate::effect::Spinning::default(),
        }
    }

    /// A player standing still on the ground where it is, as after a few idle ticks:
    /// resting vertical motion, the supporting block found, the send state settled.
    pub fn stand(&mut self, env: &Env<'_>) {
        self.on_ground = true;
        self.vertical_collision = true;
        self.vertical_collision_below = true;
        self.delta = [0.0, -0.0784000015258789, 0.0];
        self.check_supporting_block(env, Some([0.0; 3]));
        self.mark_sent();
    }

    /// Ticks since the last position was sent (the heartbeat sends one at 20).
    pub fn set_position_reminder(&mut self, ticks: i32) {
        self.position_reminder = ticks;
    }

    /// Settles the send state as if the current values had just been sent (a player
    /// standing still, as a replay starts).
    pub fn mark_sent(&mut self) {
        self.last_sent = self.position;
        self.last_sent_rot = (self.y_rot, self.x_rot);
        self.last_on_ground = self.on_ground;
        self.last_horizontal_collision = self.horizontal_collision;
        self.was_sprinting = self.sprinting;
        self.last_sent_keys = self.keys;
    }

    pub fn bounding_box(&self) -> Aabb {
        self.dimensions.bounding_box(self.position)
    }

    /// `dimensions`: the box's size, the eye height and the attachment points as the
    /// player has them now.
    pub fn dimensions(&self) -> Dimensions {
        self.dimensions
    }

    /// `getScale`.
    pub fn scale(&self) -> f32 {
        self.attributes.scale.value() as f32
    }

    /// `getDimensions(pose)`: a pose's dimensions at the scale the attribute has now.
    fn dimensions_for(&self, pose: Pose) -> Dimensions {
        pose.dimensions(self.scale())
    }

    /// `refreshDimensions` (a player is never nudged to fit).
    fn refresh_dimensions(&mut self) {
        self.dimensions = self.dimensions_for(self.pose);
    }

    /// `setPose`: the entity data only calls back (refreshing the dimensions) when the
    /// pose changes.
    fn set_pose(&mut self, pose: Pose) {
        if pose != self.pose {
            self.pose = pose;
            self.refresh_dimensions();
        }
    }

    /// `handleRespawn`'s new player. With [`KEEP_ENTITY_DATA`] it keeps the entity data,
    /// the motion, the rotation, the last input sent and whether it was sprinting; else it
    /// faces -180 (where it is doesn't matter: the server's teleport places it). With
    /// [`KEEP_ATTRIBUTES`] the attributes and their modifiers, else their base values.
    /// Effects and abilities start afresh; the game mode's are set next.
    pub fn respawned(&self, keep: u8) -> LocalPlayer {
        let mut p = LocalPlayer::new();
        p.entity_id = self.entity_id;
        if keep & KEEP_ENTITY_DATA != 0 {
            p.last_sent_keys = self.last_sent_keys;
            p.was_sprinting = self.sprinting;
            // `getNonDefaultValues`, assigned.
            p.sprinting = self.sprinting;
            p.swimming = self.swimming;
            // `assignValues` calls back for the pose before the attributes are
            // assigned: its dimensions at the new player's scale of 1.
            p.pose = self.pose;
            p.refresh_dimensions();
            p.health = self.health;
            p.data = self.data;
            p.delta = self.delta;
            p.y_rot = self.y_rot;
            p.x_rot = self.x_rot;
        }
        p.attributes = if keep & KEEP_ATTRIBUTES != 0 {
            self.attributes.clone()
        } else {
            self.attributes.base_values()
        };
        // `replaceFrom` always marks the scale dirty, `setBaseValue` when it differs
        // from the new player's: its first tick refreshes the dimensions.
        p.scale_dirty = keep & KEEP_ATTRIBUTES != 0 || p.attributes.scale.base != 1.0;
        p.spectator = self.spectator;
        p.creative = self.creative;
        p.show_death_screen = self.show_death_screen;
        p.set_game_type(self.game_type);
        p.previous_game_type = self.previous_game_type;
        // (An option, not the player's: the new player still has Auto-Jump on until it
        // first sends its position.)
        p.auto_jump = self.auto_jump;
        // The old player's portal effect (the cooldown is the spawn info's: the
        // session's to set).
        p.portal = self.portal.respawned(0);
        p
    }

    /// `isDeadOrDying`: no health left (the client never sets `dead` for a player).
    pub fn is_dead_or_dying(&self) -> bool {
        self.health <= 0.0
    }

    /// Not taken out of the level. Vanilla's `LivingEntity.isAlive` also wants health
    /// left: where it is asked (`isPushable`), add `!is_dead_or_dying()`.
    pub fn is_alive(&self) -> bool {
        !self.removed
    }

    pub fn game_type(&self) -> i32 {
        self.game_type
    }

    /// `setLocalMode` (and `adjustPlayer`): the game mode and its abilities.
    /// `setLocalMode(GameType)`: the game mode a change of game mode gives, the one the
    /// player leaves kept as the previous one when it is another.
    pub fn set_game_type_noting_previous(&mut self, game_type: i32) {
        if game_type != self.game_type {
            self.previous_game_type = Some(self.game_type);
        }
        self.set_game_type(game_type);
    }

    pub fn set_game_type(&mut self, game_type: i32) {
        self.game_type = game_type;
        self.abilities.set_game_type(game_type);
    }

    /// `onGameModeChanged`: the player list says the player's game mode changed;
    /// becoming a spectator stops it rising or falling.
    pub fn on_game_mode_changed(&mut self, game_mode: i32) {
        if game_mode == play::SPECTATOR {
            self.delta[1] = 0.0;
        }
    }

    /// `Entity.absSnapTo`: moved there, with no interpolation from where it was (the
    /// horizontal position clamped to the world's limits).
    pub fn abs_snap_to(&mut self, pos: [f64; 3]) {
        let x = pos[0].clamp(-3.0e7, 3.0e7);
        let z = pos[2].clamp(-3.0e7, 3.0e7);
        self.position = [x, pos[1], z];
        self.old_position = self.position;
    }

    /// `isEyeInFluid(WATER)`, as the last fluid update left it.
    pub fn is_eye_in_water(&self) -> bool {
        self.fluids.eye_in(true)
    }

    /// The eyes get used to the water they are in, over 30 seconds (a spectator's ten
    /// times as fast), and lose it ten times as fast out of it.
    fn tick_water_vision(&mut self) {
        let change = if !self.is_eye_in_water() {
            -10
        } else if self.spectator {
            10
        } else {
            1
        };
        self.water_vision_time = (self.water_vision_time + change).clamp(0, WATER_VISION_TICKS);
    }

    /// How well the player sees under water (`getWaterVision`): 0 with the eyes out of
    /// it, 0.6 of the way within the first 5 seconds in it, 1 after 30.
    pub fn water_vision(&self) -> f32 {
        if !self.is_eye_in_water() {
            return 0.0;
        }
        if self.water_vision_time >= WATER_VISION_TICKS {
            return 1.0;
        }
        let time = self.water_vision_time as f32;
        let soon = (time / 100.0).clamp(0.0, 1.0);
        let later = ((time - 100.0) / 500.0).clamp(0.0, 1.0);
        // The game's constant: a little under 0.4.
        soon * 0.6 + later * 0.399_999_98
    }

    /// The ticks the player has been in the level for (`tickCount`).
    pub fn tick_count(&self) -> i32 {
        self.tick_count
    }

    /// `handleUpdateMobEffect`.
    pub fn update_effect(&mut self, e: Effect) {
        self.effects.update(e);
    }

    /// `handleRemoveMobEffect`.
    pub fn remove_effect(&mut self, id: i32) {
        self.effects.remove(id);
    }

    /// `handleSetEntityData` for the local player: the server's values replace the
    /// client's, the sprinting flag without its speed modifier (`assignValues` doesn't go
    /// through `setSprinting`), the pose with its box. Returns whether a bed was set
    /// to sleep in: the caller then lays the player in it ([`LocalPlayer::move_to_bed`]).
    pub fn set_data(&mut self, values: &[(u8, DataValue)], types: &EntityTypes) -> bool {
        let f = types.player_fields();
        let mut to_bed = false;
        for (field, value) in values {
            let field = Some(*field);
            match *value {
                DataValue::Byte(b) if field == f.shared_flags => {
                    let b = b as u8;
                    self.sprinting = b & flag::SPRINTING != 0;
                    self.swimming = b & flag::SWIMMING != 0;
                    self.data.flags = b & !(flag::SPRINTING | flag::SWIMMING);
                    self.on_shared_flags();
                }
                DataValue::Boolean(b) if field == f.silent => self.data.silent = b,
                DataValue::Int(n) if field == f.air_supply => self.data.air_supply = n,
                DataValue::Boolean(b) if field == f.no_gravity => self.data.no_gravity = b,
                // `assignValues` calls back for every value it assigns, even an
                // unchanged pose: the dimensions take the scale the attribute has now.
                DataValue::Pose(p) if field == f.pose => {
                    self.pose = Pose::from_id(p);
                    self.refresh_dimensions();
                }
                DataValue::Int(n) if field == f.ticks_frozen => self.data.ticks_frozen = n,
                DataValue::Byte(b) if field == f.living_flags => {
                    self.data.living_flags = b as u8;
                    self.on_living_flags();
                }
                DataValue::Float(h) if field == f.health => self.health = h,
                DataValue::Float(a) if field == f.absorption => self.data.absorption = a,
                DataValue::Int(n) if field == f.score => self.data.score = n,
                DataValue::OptionalBlockPos(p) if field == f.sleeping_pos => {
                    self.data.sleeping_pos = p;
                    to_bed |= p.is_some();
                }
                _ => {}
            }
        }
        to_bed
    }

    /// The bed screen's Leave Bed (and Escape): `STOP_SLEEPING`, sent outside a tick.
    pub fn stop_sleeping_packet(&self) -> Vec<u8> {
        self.player_command(PLAYER_COMMAND_STOP_SLEEPING)
    }

    /// `isSleeping`: the server has put the player in a bed.
    pub fn is_sleeping(&self) -> bool {
        self.data.sleeping_pos.is_some()
    }

    /// `LivingEntity.setPosToBed` (on the client, as the bed is set): the player lies
    /// at the middle of the bed, an eighth above its top, if a bed is there.
    pub fn move_to_bed(&mut self, env: &Env<'_>) {
        let Some(pos) = self.data.sleeping_pos else {
            return;
        };
        let state = env.state(pos);
        if !env
            .blocks
            .is_class(state, crate::block::Class::AbstractBedBlock)
        {
            return;
        }
        // `getSleepHeight`: the top of the bed's shape (none when it has no shape).
        let Some(b) = env.blocks.outline_shape(state).bounds() else {
            return;
        };
        self.position = [
            f64::from(pos[0]) + 0.5,
            f64::from(pos[1]) + b.max[1] + 0.125,
            f64::from(pos[2]) + 0.5,
        ];
    }

    /// `isImmobile`: dying or asleep, the player takes no input.
    fn is_immobile(&self) -> bool {
        self.is_dead_or_dying() || self.is_sleeping()
    }

    /// `Entity.isOnFire`: the server says so, or the player is in what sets it alight.
    pub fn is_on_fire(&self) -> bool {
        self.lit || self.data.flags & flag::ON_FIRE != 0
    }

    /// The shared flags as drawing takes them.
    pub fn shown_flags(&self) -> u8 {
        self.data.flags | if self.lit { flag::ON_FIRE } else { 0 }
    }

    /// `Entity.isInRain`: rain falls where the player's feet are or at the top of its
    /// box.
    pub fn is_in_rain(&self, env: &Env<'_>) -> bool {
        let sky = crate::weather::Sky {
            level: env.level,
            weather: env.level.weather,
            blocks: env.blocks,
            tags: env.tags,
        };
        let feet = self.block_position();
        let top = [feet[0], mth::floor(self.bounding_box().max[1]), feet[2]];
        sky.is_raining_at(feet) || sky.is_raining_at(top)
    }

    /// `isInWaterOrRain`.
    pub fn is_in_water_or_rain(&self, env: &Env<'_>) -> bool {
        self.in_water || self.is_in_rain(env)
    }

    /// `isFallFlying`: the shared flag, which the client sets as it starts gliding
    /// and the server's entity data sets and clears.
    pub fn fall_flying(&self) -> bool {
        self.data.flags & flag::FALL_FLYING != 0
    }

    fn set_fall_flying(&mut self, on: bool) {
        let was = self.fall_flying();
        if on {
            self.data.flags |= flag::FALL_FLYING;
        } else {
            self.data.flags &= !flag::FALL_FLYING;
        }
        // `setSharedFlag`: the data's callback runs on a change only.
        if was != on {
            self.on_shared_flags();
        }
    }

    /// `isAutoSpinAttack`: the server's living flag (a riptide spin).
    pub fn is_auto_spin_attack(&self) -> bool {
        self.data.living_flags & 4 != 0
    }

    /// `Player.canGlide`: not flying, in the air, not riding, without
    /// levitation, with a glider worn where it is equipped that won't break.
    fn can_glide(&self) -> bool {
        if self.abilities.flying
            || self.on_ground
            || self.riding.is_some()
            || self.effects.has(MobEffect::Levitation)
        {
            return false;
        }
        EquipmentSlot::VALUES.iter().any(|&slot| {
            let s = self.inventory.get(self.inventory.slot_of(slot));
            s.c.glider
                && s.c.equippable.is_some_and(|e| e.slot == slot)
                && !s.next_damage_will_break()
        })
    }

    /// `Player.tryToStartFallFlying`: not in a liquid.
    fn try_to_start_fall_flying(&mut self) -> bool {
        if !self.fall_flying() && self.can_glide() && !self.in_water && !self.in_lava() {
            self.set_fall_flying(true);
            true
        } else {
            false
        }
    }

    /// A firework rocket attached to the gliding player pushes it along the look
    /// (`FireworkRocketEntity.tick`).
    pub(crate) fn rocket_boost(&mut self) {
        let look = self.look_angle();
        let m = self.delta;
        self.delta = [
            m[0] + (look[0] * 0.1 + (look[0] * 1.5 - m[0]) * 0.5),
            m[1] + (look[1] * 0.1 + (look[1] * 1.5 - m[1]) * 0.5),
            m[2] + (look[2] * 0.1 + (look[2] * 1.5 - m[2]) * 0.5),
        ];
    }

    /// `getLookAngle` (`calculateViewVector`, in floats).
    fn look_angle(&self) -> [f64; 3] {
        let x = self.x_rot * DEG_TO_RAD_F;
        let y = -self.y_rot * DEG_TO_RAD_F;
        let (y_cos, y_sin) = (mth::cos(f64::from(y)), mth::sin(f64::from(y)));
        let (x_cos, x_sin) = (mth::cos(f64::from(x)), mth::sin(f64::from(x)));
        [
            f64::from(y_sin * x_cos),
            f64::from(-x_sin),
            f64::from(y_cos * x_cos),
        ]
    }

    /// `getEyePosition()`: where the eyes are now.
    pub fn eye_position(&self) -> [f64; 3] {
        let p = self.position;
        [p[0], p[1] + f64::from(self.dimensions.eye_height), p[2]]
    }

    /// `getEyePosition(1.0)`, as the crosshair's pick takes it: interpolated all the way
    /// from where the last tick began (`Mth.lerp`, which can round).
    pub fn pick_eye_position(&self) -> [f64; 3] {
        let (o, p) = (self.old_position, self.position);
        let lerp = |a: f64, b: f64| a + 1.0 * (b - a);
        [
            lerp(o[0], p[0]),
            lerp(o[1], p[1]) + f64::from(self.dimensions.eye_height),
            lerp(o[2], p[2]),
        ]
    }

    /// `getItemInHand`.
    pub fn hand(&self, hand: Hand) -> &Stack {
        self.inventory.hand(hand)
    }

    /// `LocalPlayer.isUsingItem`: the client's own idea, which the server's living
    /// flags start and stop.
    pub fn is_using_item(&self) -> bool {
        self.started_using
    }

    /// `getUsedItemHand`: the hand last used (the main hand before any).
    pub fn used_hand(&self) -> Hand {
        self.using_hand.unwrap_or(Hand::Main)
    }

    /// `getActiveItem`: the item in use, else the main hand's; a spectator has none.
    pub fn active_item(&self) -> &Stack {
        static NONE: std::sync::LazyLock<Stack> = std::sync::LazyLock::new(Stack::empty);
        if self.spectator {
            &NONE
        } else if self.started_using {
            &self.use_item
        } else {
            self.hand(Hand::Main)
        }
    }

    /// `getUseItem`.
    pub fn use_item(&self) -> &Stack {
        &self.use_item
    }

    /// `getUseItemRemainingTicks`.
    pub fn use_remaining(&self) -> i32 {
        self.use_remaining
    }

    /// `hasInfiniteMaterials`: creative's instant building.
    pub fn infinite_materials(&self) -> bool {
        self.abilities.instabuild
    }

    /// `isSecondaryUseActive` (`isShiftKeyDown`): sneak held as the last tick read it.
    pub fn secondary_use(&self) -> bool {
        self.keys.shift
    }

    /// Holds sneak as if the last tick had read it (for clicks in tests).
    #[cfg(test)]
    pub(crate) fn set_shift(&mut self, shift: bool) {
        self.keys.shift = shift;
    }

    /// `Player.canEat`.
    pub fn can_eat(&self, can_always_eat: bool) -> bool {
        self.abilities.invulnerable || can_always_eat || self.food < 20
    }

    /// `FoodData.eat(FoodProperties)`.
    pub fn eat(&mut self, food: Food) {
        self.food = (food.nutrition + self.food).clamp(0, 20);
        let s = food.saturation + self.saturation;
        // Mth.clamp(float): a NaN passes through.
        let max = self.food as f32;
        self.saturation = if s < 0.0 { 0.0 } else { s.min(max) };
    }

    /// `isSlowDueToUsingItem`, riding or not: only forgetting a double tap
    /// (`aiStep`) leaves out a passenger.
    fn slow_due_to_using_item(&self) -> bool {
        self.started_using && !self.use_item.c.use_effects().can_sprint
    }

    /// `LocalPlayer.startUsingItem`: the item in the hand, if any, unless already using
    /// one.
    pub fn start_using_item(&mut self, hand: Hand) {
        let stack = self.hand(hand).clone();
        if !stack.is_empty() && !self.started_using {
            // LivingEntity.startUsingItem (its own checks pass by now).
            self.use_remaining = stack.c.use_duration;
            self.use_item = stack;
            self.started_using = true;
            self.using_hand = Some(hand);
        }
    }

    /// `LocalPlayer.stopUsingItem`.
    pub fn stop_using_item(&mut self) {
        self.use_item = Stack::empty();
        self.use_remaining = 0;
        self.started_using = false;
    }

    /// `LivingEntity.releaseUsingItem` on the client (the release packet is the
    /// caller's): a riptide trident launches the player, a crossbow updates once more.
    pub fn release_using_item(&mut self, env: &Env<'_>) {
        let held = self.hand(self.used_hand()).clone();
        if !self.use_item.is_empty() && held.same_item(&self.use_item) {
            self.use_item = held;
            self.release_using(env);
            if self.use_item.c.use_on_release() {
                self.updating_using_item(env);
            }
        }
        self.stop_using_item();
    }

    /// `Item.releaseUsing` for the item in use, as the client runs it: only a riptide
    /// trident (`TridentItem.releaseUsing`) does anything here, but for the sound of a
    /// spyglass put down. Held 10 ticks or more,
    /// in water or rain, not riding and not about to break, it
    /// pushes the player along the look by its spin strength and starts a 20-tick spin,
    /// lifting a player on the ground by 1.2 first.
    fn release_using(&mut self, env: &Env<'_>) {
        self.spyglass_put_down();
        let item = &self.use_item;
        if item.c.class != crate::item::Class::Trident
            || item.c.use_duration - self.use_remaining < 10
        {
            return;
        }
        let strength = item.c.spin_attack_strength;
        if !(strength > 0.0)
            || !(self.is_in_water_or_rain(env) && self.riding.is_none())
            || item.next_damage_will_break()
        {
            return;
        }
        let (y, x) = (self.y_rot * DEG_TO_RAD_F, self.x_rot * DEG_TO_RAD_F);
        let mut xd = -mth::sin(f64::from(y)) * mth::cos(f64::from(x));
        let mut yd = -mth::sin(f64::from(x));
        let mut zd = mth::cos(f64::from(y)) * mth::cos(f64::from(x));
        // Mth.sqrt(float).
        let dist = f64::from(xd * xd + yd * yd + zd * zd).sqrt() as f32;
        xd *= strength / dist;
        yd *= strength / dist;
        zd *= strength / dist;
        // Entity.push: only finite pushes.
        let (xd, yd, zd) = (f64::from(xd), f64::from(yd), f64::from(zd));
        if xd.is_finite() && yd.is_finite() && zd.is_finite() {
            self.delta = [self.delta[0] + xd, self.delta[1] + yd, self.delta[2] + zd];
        }
        // Player.startAutoSpinAttack: the living flag is the server's.
        self.auto_spin_attack_ticks = 20;
        self.auto_spin_attack_dmg = 8.0;
        if self.on_ground {
            self.do_move(env, [0.0, 1.1999999284744263, 0.0]);
        }
    }

    /// `LivingEntity.updatingUsingItem`: the use goes on while the hand holds the same
    /// item, else it stops. The client never finishes it itself. `ItemStack.onUseTick`
    /// runs first: a consumable's sounds, then the item's own (a bundle's throws, a
    /// brush's strokes).
    fn updating_using_item(&mut self, env: &Env<'_>) {
        if !self.started_using {
            return;
        }
        let held = self.hand(self.used_hand());
        if held.same_item(&self.use_item) {
            self.use_item = held.clone();
            self.use_tick_sounds();
            self.bundle_use_tick(env.others.as_ref().and_then(|o| o.items));
            self.brush_use_tick(env);
            if !self.started_using {
                return;
            }
            self.use_remaining -= 1;
        } else {
            self.stop_using_item();
        }
    }

    /// `completeUsingItem`, on the server's `USE_ITEM_COMPLETE` event: unless the
    /// hand's stack was replaced since the last tick (then it is only released), the
    /// item is finished: eaten, drunk, turned into its remainder.
    pub fn complete_using_item(&mut self, env: &Env<'_>) {
        if !self.started_using {
            return;
        }
        let hand = self.used_hand();
        if !self.use_item.same_object(self.hand(hand)) {
            self.release_using_item(env);
            return;
        }
        if !self.use_item.is_empty() {
            self.finish_using_item(hand);
            self.stop_using_item();
        }
    }

    /// `ItemStack.finishUsingItem` on the stack in a hand: `Item.finishUsingItem`
    /// (consumables are consumed, food eaten) and `applyAfterUseComponentSideEffects`.
    fn finish_using_item(&mut self, hand: Hand) {
        let infinite = self.infinite_materials();
        let before = self.hand(hand).clone();
        self.spyglass_put_down();
        if let Some(c) = &before.c.consumable {
            self.consumed(c, &before);
            if let Some(food) = before.c.food {
                self.eat(food);
            }
            self.inventory.hand_mut(hand).consume(1, infinite);
        }
        self.after_use(hand, &before);
    }

    /// `applyAfterUseComponentSideEffects` for the stack now in `hand`, given the stack
    /// as it was before the use: the use remainder, the use cooldown.
    pub fn after_use(&mut self, hand: Hand, before: &Stack) {
        if let Some(remainder) = before.c.remainder.clone() {
            let used = self.hand(hand);
            // (Of a stack with some left it is the server's to hand out:
            // `handleExtraItemsCreatedOnUse` does nothing on the client.)
            if !self.infinite_materials() && used.count < before.count && used.is_empty() {
                self.inventory.set_hand(hand, remainder.copy());
            }
        }
        if let Some(cd) = &before.c.use_cooldown {
            self.cooldowns.add(&before.cooldown_group(), cd.ticks());
        }
    }

    /// The living flags changed (`onSyncedDataUpdated`): `LivingEntity`'s part keeps
    /// the use item in step, then `LocalPlayer`'s starts or stops using as the server
    /// says.
    fn on_living_flags(&mut self) {
        if self.started_using && self.use_item.is_empty() {
            self.use_item = self.hand(self.used_hand()).clone();
            if !self.use_item.is_empty() {
                self.use_remaining = self.use_item.c.use_duration;
            }
        } else if !self.started_using && !self.use_item.is_empty() {
            self.use_item = Stack::empty();
            self.use_remaining = 0;
        }
        let flags = self.data.living_flags;
        let using = flags & 1 != 0;
        let hand = if flags & 2 != 0 {
            Hand::Off
        } else {
            Hand::Main
        };
        if using && !self.started_using {
            self.start_using_item(hand);
        } else if !using && self.started_using {
            self.stop_using_item();
        }
    }

    /// Applies a teleport (`PositionMoveRotation.calculateAbsolute`, then set without
    /// interpolation).
    pub fn teleport(&mut self, t: &PlayerPosition) {
        // A passenger stays where its vehicle seats it (`handleMovePlayer`).
        if self.riding.is_some() {
            return;
        }
        (self.position, self.delta, self.y_rot, self.x_rot) = calculate_absolute(
            self.position,
            self.delta,
            self.y_rot,
            self.x_rot,
            t.position,
            t.delta,
            t.y_rot,
            t.x_rot,
            t.relatives,
        );
        // The old position and rotation move with it (no interpolation).
        let (old, _, old_y, old_x) = calculate_absolute(
            self.old_position,
            [0.0; 3],
            self.old_rot.0,
            self.old_rot.1,
            t.position,
            t.delta,
            t.y_rot,
            t.x_rot,
            t.relatives,
        );
        self.old_position = old;
        self.old_rot = (old_y, old_x);
        self.movement_this_tick.clear();
    }

    /// `handleRotatePlayer` (`ClientPacketListener.java:825`): the server turns the
    /// player, riding or not (`calculateAbsolute` with the rotation's relatives, the
    /// pitch clamped), and the old rotation goes with it (`setOldRot`).
    pub fn rotate(&mut self, y_rot: f32, relative_y: bool, x_rot: f32, relative_x: bool) {
        let relatives = u32::from(relative_y) << 3 | u32::from(relative_x) << 4;
        let (_, _, y, x) = calculate_absolute(
            self.position,
            self.delta,
            self.y_rot,
            self.x_rot,
            self.position,
            self.delta,
            y_rot,
            x_rot,
            relatives,
        );
        // `setYRot` and `setXRot` leave a rotation that isn't finite alone.
        if y.is_finite() {
            self.y_rot = y;
        }
        if x.is_finite() {
            self.x_rot = x;
        }
        self.old_rot = (self.y_rot, self.x_rot);
    }

    /// `handleUpdateAttributes`: each attribute's base, and its modifiers replaced by
    /// the server's.
    pub fn apply_attributes(
        &mut self,
        attributes: &[ruthenium_protocol::packets::play::AttributeSnapshot],
    ) {
        for a in attributes {
            let Some(name) = u32::try_from(a.attribute)
                .ok()
                .and_then(ruthenium_data::v26_3::registries::Attribute::from_id)
            else {
                continue;
            };
            if let Some(instance) = self.attributes.get_mut(name.name()) {
                // `setBaseValue` marks it dirty when the base changes, removing and
                // adding modifiers whenever there are any.
                let dirty = instance.base != a.base
                    || !instance.modifiers.is_empty()
                    || !a.modifiers.is_empty();
                self.scale_dirty |= dirty && name.name() == "minecraft:scale";
                instance.base = a.base;
                instance.modifiers = a
                    .modifiers
                    .iter()
                    .map(|(id, amount, operation)| Modifier {
                        id: id.clone(),
                        amount: *amount,
                        operation: *operation,
                    })
                    .collect();
            }
        }
    }

    /// `Entity.turn`: the mouse's turn for one frame (from [`crate::input::turn_amount`]),
    /// in floats, of the rotation and of the last tick's.
    pub fn turn(&mut self, xo: f64, yo: f64) {
        (self.y_rot, self.x_rot) = turned(self.y_rot, self.x_rot, xo, yo);
        self.old_rot = turned(self.old_rot.0, self.old_rot.1, xo, yo);
    }

    /// The chunk the camera (the player's block position) is in.
    pub fn chunk(&self) -> (i32, i32) {
        (
            mth::floor(self.position[0]) >> 4,
            mth::floor(self.position[2]) >> 4,
        )
    }

    fn block_position(&self) -> [i32; 3] {
        [
            mth::floor(self.position[0]),
            mth::floor(self.position[1]),
            mth::floor(self.position[2]),
        ]
    }

    fn set_sprinting(&mut self, on: bool) {
        let was = self.sprinting;
        self.sprinting = on;
        self.attributes.set_sprinting(on);
        if was != on {
            self.on_shared_flags();
        }
    }

    /// `getCurrentItemAttackStrengthDelay`: ticks from an attack to full strength.
    pub fn attack_strength_delay(&self) -> f32 {
        (1.0 / self.attributes.attack_speed.value() * 20.0) as f32
    }

    /// `getAttackStrengthScale`: how charged an attack would be, `a` ticks on.
    pub fn attack_strength_scale(&self, a: f32) -> f32 {
        mth_clamp(
            (self.attack_strength_ticker as f32 + a) / self.attack_strength_delay(),
            0.0,
            1.0,
        )
    }

    /// `cannotAttackWithItem`: the item needs more charge (`minimum_attack_charge`)
    /// than the attack would have, `tolerance` ticks on.
    pub fn cannot_attack_with_item(&self, stack: &Stack, tolerance: i32) -> bool {
        let required = stack.c.minimum_attack_charge;
        let optimistic =
            (self.attack_strength_ticker + tolerance) as f32 / self.attack_strength_delay();
        required > 0.0 && optimistic < required
    }

    /// `resetAttackStrengthTicker`.
    pub fn reset_attack_strength_ticker(&mut self) {
        self.attack_strength_ticker = 0;
        self.item_swap_ticker = 0;
    }

    /// `onAttack` (a spear's jab): only the attack strength starts over.
    pub fn on_attack(&mut self) {
        self.attack_strength_ticker = 0;
    }

    /// `Player.attack` as it runs on the client, after `MultiPlayerGameMode.attack`
    /// sent the packet. Damage, sounds, particles and the target's own knockback are
    /// left to the server; what the client does to itself is `causeExtraKnockback`'s
    /// slowdown.
    ///
    /// `hurts` is whether the target can be attacked (`cannotAttack` false) and its
    /// `hurtClient` takes the hit: on the client that holds for other players,
    /// vehicles, shulker bullets and end crystals, not for mobs. The client's attack
    /// damage is the player's base of 1 and its attack knockback 0 (neither attribute
    /// is sent to clients, and only the server applies equipment and effect
    /// modifiers), and a spin's its own (none while the server says the player spins
    /// but no spin ever started here), so the knockback is the sprint's alone:
    /// a sprinting hit at more than 0.9 strength slows the attacker to 0.6 across and
    /// ends the sprint. `onAttack`'s reset is the caller's (`resetAttackStrengthTicker`
    /// follows at once).
    pub fn attack(&mut self, hurts: bool) {
        let scale = self.attack_strength_scale(0.5);
        let no_damage = self.is_auto_spin_attack() && !(self.auto_spin_attack_dmg > 0.0);
        if !hurts || no_damage {
            return;
        }
        let full_strength = scale > 0.9;
        let knockback_attack = self.sprinting && full_strength;
        // `getKnockback`: the attribute halved, on the client.
        let knockback = 0.0f32 / 2.0 + if knockback_attack { 0.5 } else { 0.0 };
        if knockback > 0.0 {
            self.delta = [
                self.delta[0] * 0.6,
                self.delta[1] * 1.0,
                self.delta[2] * 0.6,
            ];
            self.set_sprinting(false);
        }
    }

    /// `Player.hasEnoughFoodToDoExhaustiveManoeuvres`.
    fn enough_food(&self) -> bool {
        self.food > 6 || self.abilities.may_fly
    }

    /// `Player.isSwimming`: the flag, unless flying or a spectator.
    fn is_swimming(&self) -> bool {
        !self.abilities.flying && !self.spectator && self.swimming
    }

    /// `Player.isAffectedByFluids` (and `isPushedByFluid`): not while flying.
    fn affected_by_fluids(&self) -> bool {
        !self.abilities.flying
    }

    /// `getGravity`: none with the no-gravity flag.
    fn gravity(&self) -> f64 {
        if self.data.no_gravity {
            0.0
        } else {
            self.attributes.gravity.value()
        }
    }

    /// `LivingEntity.getEffectiveGravity`: slow falling caps it at 0.01 while falling.
    fn effective_gravity(&self) -> f64 {
        let falling = self.delta[1] <= 0.0;
        if falling && self.effects.has(MobEffect::SlowFalling) {
            self.gravity().min(0.01)
        } else {
            self.gravity()
        }
    }

    /// `Player.getFlyingSpeed`: the speed in the air, faster flying.
    fn flying_speed(&self) -> f32 {
        if self.abilities.flying && self.riding.is_none() {
            if self.sprinting {
                self.abilities.flying_speed * 2.0
            } else {
                self.abilities.flying_speed
            }
        } else if self.sprinting {
            0.025999999
        } else {
            0.02
        }
    }

    /// `LivingEntity.getJumpBoostPower`.
    fn jump_boost_power(&self) -> f32 {
        match self.effects.get(MobEffect::JumpBoost) {
            Some(e) => 0.1 * (e.amplifier as f32 + 1.0),
            None => 0.0,
        }
    }

    /// `LocalPlayer.onUpdateAbilities`: tells the server whether the player flies.
    fn on_update_abilities(&mut self) {
        self.outbox
            .push(play::player_abilities(self.abilities.flying));
    }

    /// `canPlayerFitWithinBlocksAndEntitiesWhen`: the pose's box at the scale the
    /// attribute has now.
    fn can_fit(&self, env: &Env<'_>, pose: Pose) -> bool {
        env.no_collision_for(
            &self
                .dimensions_for(pose)
                .bounding_box(self.position)
                .inflate([-EPSILON; 3]),
            Some(self.who()),
        )
    }

    /// `isMovingSlowly`: crouching, or crawling: visually swimming out of water. A
    /// living entity swims visually in the swimming pose, and in the gliding pose once
    /// it no longer glides (`LivingEntity.isVisuallySwimming`): the tick after the
    /// server ends a glide, before the pose follows, walks at the sneaking speed. (A
    /// vanilla server sends the standing pose with the flag, which moves the pose at
    /// once; CultAC takes the pose out of the player's own entity data.)
    fn moving_slowly(&self) -> bool {
        self.crouching
            || (self.pose == Pose::Swimming || self.pose == Pose::FallFlying && !self.fall_flying())
                && !self.in_water
    }

    /// `isInWater`.
    pub fn in_water(&self) -> bool {
        self.in_water
    }

    /// `isUnderWater`: the eyes were in water at the start of the tick, and the body
    /// is in it.
    pub fn is_under_water(&self) -> bool {
        self.was_underwater && self.in_water
    }

    /// `isInLava` (never on the first tick).
    pub fn in_lava(&self) -> bool {
        !self.first_tick && self.fluids.is_in(false)
    }

    /// `isInShallowWater`, with `LocalPlayer.isUnderWater`.
    fn in_shallow_water(&self) -> bool {
        self.in_water && !self.was_underwater
    }

    /// `LocalPlayer.isSprintingPossible`: not blind (`isMobilityRestricted`), fed enough
    /// (riding: on a vehicle that can sprint and that the player controls), and not in
    /// shallow water unless allowed.
    fn sprinting_possible(&self, allowed_in_shallow_water: bool) -> bool {
        !self.effects.has(MobEffect::Blindness)
            && self
                .riding
                .map_or_else(|| self.enough_food(), |r| r.can_sprint)
            && (allowed_in_shallow_water || !self.in_shallow_water())
    }

    fn eye_y(&self) -> f64 {
        self.position[1] + f64::from(self.dimensions.eye_height)
    }

    /// `getFluidJumpThreshold`.
    fn fluid_jump_threshold(&self) -> f64 {
        if f64::from(self.dimensions.eye_height) < 0.4 {
            0.0
        } else {
            0.4
        }
    }

    fn has_forward_impulse(&self) -> bool {
        self.move_vector.1 > 1.0E-5
    }

    /// One client tick of the player (`LocalPlayer.tick`, only called once the player
    /// has loaded into the level). `keys` are the movement keys held.
    pub fn tick(&mut self, env: &Env<'_>, keys: Keys) {
        // Level.tickNonPassenger: setOldPosAndRot, and the tick count.
        self.old_position = self.position;
        self.old_rot = (self.y_rot, self.x_rot);
        self.old_head_y_rot = self.head_y_rot;
        self.tick_count += 1;
        // AbstractClientPlayer.tick: what is only drawn starts its tick too.
        self.first_person.begin_tick();
        self.first_person
            .tick_avatar_state(self.position, self.delta);
        // Player.tick: spectators go through everything and are never on the ground;
        // updateIsUnderwater, from the fluids as last updated.
        self.no_physics = self.spectator;
        if self.spectator || self.riding.is_some() {
            self.on_ground = false;
        }
        self.was_underwater = self.fluids.eye_in(true);
        self.base_tick(env);
        // LivingEntity.tick: a player taken out of the level this tick (dying) doesn't
        // move any more.
        self.updating_using_item(env);
        if !self.removed {
            self.ai_step(env, keys);
        }
        // A sleeper looks straight ahead.
        if self.is_sleeping() {
            self.x_rot = 0.0;
        }
        // `refreshDirtyAttributes`: a new scale reaches the box and the eyes.
        if std::mem::take(&mut self.scale_dirty) {
            self.refresh_dimensions();
        }
        let clamp = |v: f64| v.clamp(-2.9999999E7, 2.9999999E7);
        self.position[0] = clamp(self.position[0]);
        self.position[2] = clamp(self.position[2]);
        // The attack strength builds up; a new item in the main hand starts it over.
        self.attack_strength_ticker += 1;
        self.item_swap_ticker += 1;
        let main = self.inventory.hand(Hand::Main).clone();
        if !self.last_item_in_main_hand.matches(&main) {
            if !self.last_item_in_main_hand.same_item(&main) {
                self.reset_attack_strength_ticker();
            }
            self.last_item_in_main_hand = main.copy();
        }
        self.cooldowns.tick();
        self.update_pose(env);
        // LocalPlayer.tick, after the rest: the hands take up what they are to hold.
        let swap_scale = self.item_swap_scale(1.0);
        let (main, off) = (
            self.inventory.hand(Hand::Main),
            self.inventory.hand(Hand::Off),
        );
        self.first_person
            .tick_hands([main, off], self.hands_busy, swap_scale);
        // AbstractClientPlayer.rideTick: a rider's view does not bob.
        if self.riding.is_some() {
            self.first_person.reset_bob();
        }
        let visually_swimming =
            self.pose == Pose::Swimming || (self.pose == Pose::FallFlying && !self.fall_flying());
        self.first_person.tick_body(
            self.position,
            self.old_position,
            self.y_rot,
            self.delta,
            self.fall_flying(),
            self.pose == Pose::Crouching,
            visually_swimming,
            self.riding.is_none() && !self.is_dead_or_dying(),
        );
    }

    /// What drawing needs of the local player's avatar (the inventory preview).
    pub fn fill_avatar(
        &self,
        skin: &std::sync::Arc<crate::avatar::SkinSource>,
        parts: u8,
        left_handed: bool,
        name: &str,
        sees_invisible: bool,
        out: &mut crate::avatar::AvatarRecord,
    ) {
        let main = self.hand(Hand::Main);
        let off = self.hand(Hand::Off);
        // `Inventory.EQUIPMENT_SLOT_MAPPING`: feet(0), legs(1), chest(2), head(3).
        let worn = [
            &self.inventory.equipment[3],
            &self.inventory.equipment[2],
            &self.inventory.equipment[1],
            &self.inventory.equipment[0],
        ];
        let using_hand = self.is_using_item().then(|| self.used_hand() == Hand::Off);
        let using = using_hand
            .map(|off_hand| (self.use_item.c.use_duration - self.use_remaining, off_hand));
        if !std::sync::Arc::ptr_eq(&out.skin, skin) {
            out.skin = skin.clone();
        }
        out.parts = parts;
        out.left_handed = left_handed;
        out.on_fire = self.is_on_fire();
        out.invisible = self.data.flags & flag::INVISIBLE != 0;
        out.fall_flying = self.fall_flying();
        out.spin_attack = self.is_auto_spin_attack();
        out.shaking = self.data.ticks_frozen >= 140;
        out.spectator = self.spectator;
        out.in_water = self.in_water;
        out.bed = None;
        out.upside_down = parts & 1 != 0 && matches!(name, "Dinnerbone" | "Grumm");
        // One invisible is not drawn, unless its team sees its invisible members:
        // then it is see-through (`isInvisibleTo` the player itself).
        out.hidden = out.invisible && !sees_invisible;
        out.alive = !self.removed && !self.is_dead_or_dying();
        out.old_rot = self.old_rot;
        out.head_rot = (self.old_head_y_rot, self.head_y_rot);
        out.death_time = self.death_time;
        self.first_person.fill_avatar_anim(out);
        out.chest = crate::avatar::chest_of(worn[crate::avatar::WORN_CHEST]);
        let (left_arm, right_arm) = crate::avatar::arm_poses(
            main,
            off,
            left_handed,
            out.swing,
            using_hand,
            self.use_remaining,
        );
        out.left_arm = left_arm;
        out.right_arm = right_arm;
        out.using = using;
        out.use_remaining = self.use_remaining;
        out.age = self.tick_count;
        out.scale = self.scale();
        out.size = [self.dimensions.width, self.dimensions.height];
        out.eye_height = self.dimensions.eye_height;
        out.vehicle_body = None;
        if out.held[0] != *main {
            out.held[0] = main.clone();
        }
        if out.held[1] != *off {
            out.held[1] = off.clone();
        }
        for (dst, src) in out.worn.iter_mut().zip(worn) {
            if *dst != *src {
                *dst = src.clone();
            }
        }
    }

    /// Creates a new [`crate::avatar::AvatarRecord`] from the local player's state.
    pub fn avatar_record(
        &self,
        skin: &std::sync::Arc<crate::avatar::SkinSource>,
        parts: u8,
        left_handed: bool,
        name: &str,
        sees_invisible: bool,
    ) -> crate::avatar::AvatarRecord {
        let mut r = crate::avatar::AvatarRecord {
            skin: skin.clone(),
            parts: 0,
            left_handed: false,
            on_fire: false,
            invisible: false,
            fall_flying: false,
            spin_attack: false,
            shaking: false,
            spectator: false,
            in_water: false,
            bed: None,
            upside_down: false,
            hidden: false,
            alive: true,
            old_rot: (0.0, 0.0),
            body_rot: (0.0, 0.0),
            head_rot: (0.0, 0.0),
            walk_speed: (0.0, 0.0),
            walk_position: 0.0,
            swing: None,
            swing_progress: (0.0, 0.0),
            swim: (0.0, 0.0),
            hurt: false,
            death_time: 0,
            fall_fly_ticks: 0,
            movement: ([0.0; 3], [0.0; 3]),
            cloak: ([0.0; 3], [0.0; 3]),
            chest: crate::avatar::Chest::Bare,
            left_arm: crate::avatar::ArmPose::Empty,
            right_arm: crate::avatar::ArmPose::Empty,
            using: None,
            use_remaining: 0,
            age: 0,
            scale: 1.0,
            size: [0.6, 1.8],
            eye_height: 1.62,
            vehicle_body: None,
            held: [Stack::empty(), Stack::empty()],
            worn: std::array::from_fn(|_| Stack::empty()),
            elytra: crate::avatar::ElytraAnim::default(),
        };
        self.fill_avatar(skin, parts, left_handed, name, sees_invisible, &mut r);
        r
    }

    /// `getItemSwapScale`: how far the main hand has recovered from its last attack or
    /// change of item, 0 to 1.
    pub fn item_swap_scale(&self, a: f32) -> f32 {
        ((self.item_swap_ticker as f32 + a) / self.attack_strength_delay()).clamp(0.0, 1.0)
    }

    /// `LivingEntity.swing`: a hand swings, as its item says (`animation`: the kind
    /// and its ticks), faster with haste and slower with mining fatigue
    /// (`getModifiedSwingDuration`).
    pub fn swing(&mut self, hand: Hand, animation: (i32, i32)) {
        let (kind, mut duration) = animation;
        let haste = self.effects.get(MobEffect::Haste).map(|e| e.amplifier);
        let conduit = self
            .effects
            .get(MobEffect::ConduitPower)
            .map(|e| e.amplifier);
        if haste.is_some() || conduit.is_some() {
            duration -= 1 + haste.unwrap_or(0).max(conduit.unwrap_or(0));
        } else if let Some(fatigue) = self.effects.get(MobEffect::MiningFatigue) {
            duration += (1 + fatigue.amplifier) * 2;
        }
        self.first_person.swing(crate::avatar::Swing {
            off_hand: hand == Hand::Off,
            kind,
            duration,
        });
    }

    /// `LocalPlayer.hurtTo`: the health the server sets; less than before is a hurt
    /// to flinch from, but for the first it sends.
    pub fn hurt_to(&mut self, health: f32) {
        // But for the first health the server sends: a loss holds off the next for 20
        // ticks, a gain for 10.
        if self.first_person.health_was_set() {
            let damage = self.health - health;
            if damage > 0.0 {
                self.damage_cooldown = 20;
            } else if damage < 0.0 {
                self.damage_cooldown = 10;
            }
        }
        self.first_person.health_set(self.health, health);
        self.health = health;
    }

    /// `LivingEntity.handleDamageEvent` (LivingEntity.java:2049) for the local player: a
    /// flinch, and the next hurt held off for 20 ticks. The cooldown is what makes the
    /// hearts blink (Hud.java:771): a server sends the lower health in the player's
    /// entity data as well, and when that comes before `set_health` (`/damage`, a
    /// player's hit), `hurtTo` sees no loss and leaves the cooldown alone.
    pub fn handle_damage_event(&mut self) {
        self.damage_cooldown = 20;
        self.first_person.hurt(None);
    }

    /// `isScoping`: looking through a spyglass.
    pub fn is_scoping(&self) -> bool {
        self.is_using_item() && self.use_item.c.class == crate::item::Class::Spyglass
    }

    /// `Entity.baseTick`'s movement parts: the fluids, swimming, lava halving the fall.
    fn base_tick(&mut self, env: &Env<'_>) {
        // LivingEntity.baseTick begins with the swing.
        self.first_person.tick_swing();
        self.was_in_powder_snow = self.in_powder_snow;
        self.in_powder_snow = false;
        // `clearFire`: the client's own idea of it lasts a tick.
        self.lit = false;
        self.update_fluid_interaction(env);
        self.update_swimming(env);
        if self.in_lava() {
            self.fall_distance *= 0.5;
        }
        self.first_tick = false;
        self.first_person.tick_hurt();
        if self.damage_cooldown > 0 {
            self.damage_cooldown -= 1;
        }
        // LivingEntity.baseTick: tickDeath (the client level ticks deaths within the
        // simulation distance of the player, which the player always is), then
        // tickEffects. After the removal the tick goes on without `aiStep`.
        if self.is_dead_or_dying() {
            self.death_time += 1;
            if self.death_time == 20 {
                self.removed = true;
            }
        }
        self.effects.tick();
    }

    /// `Entity.updateFluidInteraction`: what the box is in, the fall reset in water,
    /// and the currents (players not flying are pushed by fluids).
    fn update_fluid_interaction(&mut self, env: &Env<'_>) {
        let pushed = self.affected_by_fluids();
        let b = self.bounding_box();
        let eye = (
            mth::floor(self.position[0]),
            self.eye_y(),
            mth::floor(self.position[2]),
        );
        // getFluidInteractionBox: a boat cuts the passenger's box at its top.
        let mut fluid_box = Some(b.inflate([-0.001; 3]));
        if let Some(top) = self.riding.and_then(|r| r.fluids_above) {
            fluid_box = fluid_box.filter(|f| top < f.max[1]).map(|mut f| {
                f.min[1] = f.min[1].max(top);
                f
            });
        }
        self.fluids
            .update_box(env, fluid_box, b.min[1], eye, !pushed);
        let in_water = self.fluids.is_in(true);
        let in_lava = self.fluids.is_in(false);
        if in_water {
            self.fall_distance = 0.0;
            // `Player.doWaterSplashEffect`: not for spectators.
            if !self.in_water && !self.first_tick && !self.spectator {
                self.water_splash();
            }
        }
        self.in_water = in_water;
        if !pushed {
            return;
        }
        if in_water {
            self.fluids.apply_current(true, &mut self.delta, 0.014);
        }
        if in_lava {
            let scale = if env.level.fast_lava() {
                0.007
            } else {
                0.0023333333333333335
            };
            self.fluids.apply_current(false, &mut self.delta, scale);
        }
    }

    /// `Player.updateSwimming`: never while flying; else `Entity.updateSwimming` keeps
    /// swimming while sprinting in water and starts with the eyes under water (as the
    /// tick began) in a water block.
    fn update_swimming(&mut self, env: &Env<'_>) {
        if self.abilities.flying {
            if self.swimming {
                self.swimming = false;
                self.on_shared_flags();
            }
            return;
        }
        let riding = self.riding.is_some();
        let was = self.swimming;
        self.swimming = if self.is_swimming() {
            self.sprinting && self.in_water && !riding
        } else {
            self.sprinting
                && self.was_underwater
                && !riding
                && env.fluid(self.block_position()).fluid.is_water()
        };
        if was != self.swimming {
            self.on_shared_flags();
        }
    }

    /// `Player.updatePlayerPose`: a spectator takes the pose it wants.
    fn update_pose(&mut self, env: &Env<'_>) {
        if self.can_fit(env, Pose::Swimming) {
            let desired = if self.is_sleeping() {
                Pose::Sleeping
            } else if self.is_swimming() {
                Pose::Swimming
            } else if self.fall_flying() {
                Pose::FallFlying
            } else if self.is_auto_spin_attack() {
                Pose::SpinAttack
            } else if self.keys.shift && !self.abilities.flying {
                Pose::Crouching
            } else {
                Pose::Standing
            };
            let pose = if self.spectator || self.riding.is_some() || self.can_fit(env, desired) {
                desired
            } else if self.can_fit(env, Pose::Crouching) {
                Pose::Crouching
            } else {
                Pose::Swimming
            };
            self.set_pose(pose);
        }
    }

    /// `LocalPlayer.aiStep`.
    fn ai_step(&mut self, env: &Env<'_>, keys: Keys) {
        if self.sprint_trigger_time > 0 {
            self.sprint_trigger_time -= 1;
        }
        // `handlePortalTransitionEffect` and `processPortalCooldown` (the level loading
        // screen is gone: the player only ticks once loaded).
        self.portal_tick = self.portal.tick();
        if self.portal_tick.trigger_sound {
            self.sound(crate::sound::PlayerSound::PortalTrigger);
        }
        // `tickSpinningEffect` (LocalPlayer.java:790, 984), by Nausea's blend as of
        // this tick.
        let nausea = self
            .effects
            .blend_factor(ruthenium_data::v26_3::registries::MobEffect::Nausea, 1.0);
        self.spinning.tick(self.portal.effect_intensity, nausea);
        let was_jumping = self.keys.jump;
        let was_shift = self.keys.shift;
        let had_forward = self.has_forward_impulse();
        self.crouching = !self.abilities.flying
            && !self.is_swimming()
            && self.riding.is_none()
            && self.can_fit(env, Pose::Crouching)
            && (self.keys.shift || !self.is_sleeping() && !self.can_fit(env, Pose::Standing));
        // KeyboardInput.tick.
        self.keys = keys;
        let impulse = |pos: bool, neg: bool| {
            if pos == neg {
                0.0f32
            } else if pos {
                1.0
            } else {
                -1.0
            }
        };
        let (x, y) = (
            impulse(keys.left, keys.right),
            impulse(keys.forward, keys.backward),
        );
        let dist = (f64::from(x * x + y * y)).sqrt() as f32;
        self.move_vector = if dist < 1.0E-4 {
            (0.0, 0.0)
        } else {
            (x / dist, y / dist)
        };
        // A jump Auto-Jump made last tick: jump is held this tick (`makeJump`).
        let was_auto_jump = self.auto_jump_take();
        let keys = self.keys;

        // Push out of blocks the player is stuck in.
        if !self.no_physics && self.riding.is_none() {
            let w = f64::from(self.dimensions.width) * 0.35;
            let (px, pz) = (self.position[0], self.position[2]);
            for (x, z) in [
                (px - w, pz + w),
                (px - w, pz - w),
                (px + w, pz - w),
                (px + w, pz + w),
            ] {
                self.move_towards_closest_space(env, x, z);
            }
        }
        let slow_using = self.slow_due_to_using_item();
        if was_shift || slow_using && self.riding.is_none() || keys.backward {
            self.sprint_trigger_time = 0;
        }
        let flying = self.abilities.flying;
        let can_start_sprinting = !self.sprinting
            && self.has_forward_impulse()
            && self.sprinting_possible(flying)
            && !slow_using
            && (!self.fall_flying() || self.was_underwater)
            && (!self.moving_slowly() || self.was_underwater);
        if can_start_sprinting {
            if !had_forward {
                if self.sprint_trigger_time > 0 {
                    self.set_sprinting(true);
                } else {
                    // The double-tap window (`Options.sprintWindow`).
                    self.sprint_trigger_time = self.sprint_window;
                }
            }
            if keys.sprint {
                self.set_sprinting(true);
            }
        }
        if self.sprinting {
            let stop = if self.is_swimming() {
                // shouldStopSwimSprinting.
                !self.sprinting_possible(true)
                    || !self.in_water
                    || !self.has_forward_impulse() && !self.on_ground && !keys.shift
            } else {
                // shouldStopRunSprinting.
                !self.sprinting_possible(self.abilities.flying)
                    || !self.has_forward_impulse()
                    || self.horizontal_collision && !self.minor_horizontal_collision
            };
            if stop {
                self.set_sprinting(false);
            }
        }
        // Creative flight: a spectator always flies; otherwise a second press of jump
        // within 7 ticks of the first toggles it.
        let mut just_toggled_flight = false;
        if self.abilities.may_fly {
            if self.game_type == play::SPECTATOR {
                if !self.abilities.flying {
                    self.abilities.flying = true;
                    just_toggled_flight = true;
                    self.on_update_abilities();
                }
            } else if !was_jumping && keys.jump && !was_auto_jump {
                if self.jump_trigger_time == 0 {
                    self.jump_trigger_time = 7;
                } else if !self.is_swimming() && self.riding.is_none_or(|r| r.jumpable) {
                    self.abilities.flying = !self.abilities.flying;
                    if self.abilities.flying && self.on_ground {
                        self.jump_from_ground(env);
                    }
                    just_toggled_flight = true;
                    self.on_update_abilities();
                    self.jump_trigger_time = 0;
                }
            }
        }
        // A fresh press of jump in the air starts gliding.
        if keys.jump
            && !just_toggled_flight
            && !was_jumping
            && !self.on_climbable(env)
            && self.try_to_start_fall_flying()
        {
            self.outbox
                .push(self.player_command(PLAYER_COMMAND_START_FALL_FLYING));
        }
        self.was_fall_flying = self.fall_flying();
        // goDownInWater.
        if self.in_water && keys.shift && self.affected_by_fluids() {
            self.delta[1] += -0.03999999910593033;
        }
        self.tick_water_vision();
        // Flying up and down.
        if self.abilities.flying {
            let ya = i32::from(keys.jump) - i32::from(keys.shift);
            if ya != 0 {
                self.delta[1] += f64::from(ya as f32 * self.abilities.flying_speed * 3.0);
            }
        }
        // A horse's jump charges while jump is held and goes when it is let go.
        self.riding_jump = None;
        if self
            .riding
            .is_some_and(|r| r.jumpable && r.jump_cooldown == 0)
        {
            if self.jump_riding_ticks < 0 {
                self.jump_riding_ticks += 1;
                if self.jump_riding_ticks == 0 {
                    self.jump_riding_scale = 0.0;
                }
            }
            if was_jumping && !keys.jump {
                self.jump_riding_ticks = -10;
                let strength = mth::floor(f64::from(self.jump_riding_scale * 100.0));
                self.riding_jump = Some(strength);
                self.outbox.push(play::player_command(
                    self.entity_id,
                    play::PLAYER_COMMAND_START_RIDING_JUMP,
                    strength,
                ));
            } else if !was_jumping && keys.jump {
                self.jump_riding_ticks = 0;
                self.jump_riding_scale = 0.0;
            } else if was_jumping {
                self.jump_riding_ticks += 1;
                self.jump_riding_scale = if self.jump_riding_ticks < 10 {
                    self.jump_riding_ticks as f32 * 0.1
                } else {
                    0.8 + 2.0 / (self.jump_riding_ticks - 9) as f32 * 0.1
                };
            }
        } else {
            self.jump_riding_scale = 0.0;
        }
        // AbstractClientPlayer.aiStep: the view bobs with the speed over the ground.
        let bob = if self.on_ground && !self.is_dead_or_dying() && !self.is_swimming() {
            let [dx, _, dz] = self.delta;
            ((dx * dx + dz * dz).sqrt() as f32).min(0.1)
        } else {
            0.0
        };
        self.first_person.update_bob(bob);
        // Player.aiStep.
        if self.jump_trigger_time > 0 {
            self.jump_trigger_time -= 1;
        }
        if self.abilities.flying && self.riding.is_none() {
            self.fall_distance = 0.0;
        }
        self.living_ai_step(env);
        self.head_y_rot = self.y_rot;
        // Landing ends creative flight.
        if self.on_ground && self.abilities.flying && self.game_type != play::SPECTATOR {
            self.abilities.flying = false;
            self.on_update_abilities();
        }
    }

    /// `LocalPlayer.moveTowardsClosestSpace`.
    fn move_towards_closest_space(&mut self, env: &Env<'_>, x: f64, z: f64) {
        let pos = [mth::floor(x), mth::floor(self.position[1]), mth::floor(z)];
        if !self.suffocates_at(env, pos) {
            return;
        }
        let xd = x - f64::from(pos[0]);
        let zd = z - f64::from(pos[2]);
        // West, east, north, south.
        let dirs: [([i32; 3], f64); 4] = [
            ([-1, 0, 0], xd),
            ([1, 0, 0], 1.0 - xd),
            ([0, 0, -1], zd),
            ([0, 0, 1], 1.0 - zd),
        ];
        let mut best: Option<[i32; 3]> = None;
        let mut closest = f64::MAX;
        for (d, dist) in dirs {
            let next = [pos[0] + d[0], pos[1], pos[2] + d[2]];
            if dist < closest && !self.suffocates_at(env, next) {
                closest = dist;
                best = Some(d);
            }
        }
        if let Some(d) = best {
            if d[0] != 0 {
                self.delta[0] = 0.1 * f64::from(d[0]);
            } else {
                self.delta[2] = 0.1 * f64::from(d[2]);
            }
        }
    }

    fn suffocates_at(&self, env: &Env<'_>, pos: [i32; 3]) -> bool {
        let b = self.bounding_box();
        let area = Aabb::new(
            [f64::from(pos[0]), b.min[1], f64::from(pos[2])],
            [f64::from(pos[0]) + 1.0, b.max[1], f64::from(pos[2]) + 1.0],
        )
        .inflate([-EPSILON; 3]);
        !env.level
            .block_collisions_for(env.blocks, &area, Some(env.tags), Some(self.who()))
            .is_empty()
    }

    /// `ServerboundPlayerCommandPacket`.
    fn player_command(&self, action: i32) -> Vec<u8> {
        use ruthenium_data::v26_3::packets::play::Serverbound as S;
        wire::packet(S::PlayerCommand.id(), |o| {
            wire::write_varint(o, self.entity_id);
            wire::write_varint(o, action);
            wire::write_varint(o, 0);
        })
    }

    /// `LivingEntity.aiStep`, then the travel.
    fn living_ai_step(&mut self, env: &Env<'_>) {
        if self.no_jump_delay > 0 {
            self.no_jump_delay -= 1;
        }
        let [mut dx, mut dy, mut dz] = self.delta;
        if dx * dx + dz * dz < 9.0E-6 {
            dx = 0.0;
            dz = 0.0;
        }
        if dy.abs() < 0.003 {
            dy = 0.0;
        }
        self.delta = [dx, dy, dz];
        // LocalPlayer.applyInput.
        let (mx, my) = self.modify_input(self.move_vector);
        self.xxa = mx;
        self.zza = my;
        self.jumping = self.keys.jump;
        if !self.is_immobile() {
            self.first_person.follow_view(self.x_rot, self.y_rot);
        }
        if self.is_immobile() {
            self.jumping = false;
            self.xxa = 0.0;
            self.zza = 0.0;
        }
        if self.jumping && self.affected_by_fluids() {
            let in_lava = self.in_lava();
            let height = self.fluids.height(!in_lava);
            let in_water_with_height = self.in_water && height > 0.0;
            let threshold = self.fluid_jump_threshold();
            if !in_water_with_height || self.on_ground && !(height > threshold) {
                if !in_lava || self.on_ground && self.fluids.height(false) <= threshold {
                    if (self.on_ground || in_water_with_height && height <= threshold)
                        && self.no_jump_delay == 0
                    {
                        self.jump_from_ground(env);
                        self.no_jump_delay = 10;
                    }
                } else {
                    // jumpInLiquid(LAVA).
                    self.delta[1] += 0.03999999910593033;
                }
            } else {
                // jumpInLiquid(WATER).
                self.delta[1] += 0.03999999910593033;
            }
        } else {
            self.no_jump_delay = 0;
        }
        // updateFallFlying: on the client, only checkFallDistanceAccumulation.
        if self.fall_flying() && self.delta[1] > -0.5 && self.fall_distance > 1.0 {
            self.fall_distance = 1.0;
        }
        let before_travel = self.bounding_box();
        if self.effects.has(MobEffect::SlowFalling) || self.effects.has(MobEffect::Levitation) {
            self.fall_distance = 0.0;
        }
        self.travel(env);
        self.apply_effects_from_blocks(env);
        if self.auto_spin_attack_ticks > 0 {
            self.auto_spin_attack_ticks -= 1;
            self.check_auto_spin_attack(env, &before_travel);
        }
    }

    /// `checkAutoSpinAttack` on the client (LivingEntity.java:3239): the first living
    /// entity touched on the way (from the box before the move to the one after) is
    /// attacked, without a packet, ends the spin and bounces the player back at a fifth
    /// of its motion. Touching nothing at all, running into a wall ends the spin;
    /// touching anything else (an item, an arrow, an ender dragon's part) doesn't.
    pub(crate) fn check_auto_spin_attack(&mut self, env: &Env<'_>, before: &Aabb) {
        let area = before.minmax(&self.bounding_box());
        let touched = env
            .others
            .map(|o| o.entities.touching(&area, o.players))
            .unwrap_or_default();
        if touched.is_empty() {
            if self.horizontal_collision {
                self.auto_spin_attack_ticks = 0;
            }
        } else if let Some(e) = touched.iter().find_map(|t| match t {
            Touched::Entity(e) if e.info().living => Some(*e),
            _ => None,
        }) {
            // `Player.doAutoAttackOnTouch`: `attack`, with `onAttack`.
            self.attack(e.info().hurt_by_attack);
            self.on_attack();
            self.auto_spin_attack_ticks = 0;
            self.delta = self.delta.map(|d| d * -0.2);
        }
    }

    /// `Entity.applyEffectsFromBlocks`: the block stood on (`stepOn`), then the blocks
    /// the tick's moves passed through (`checkInsideBlocks`); a last move to where the
    /// player is now when the moves don't end there (or there were none).
    fn apply_effects_from_blocks(&mut self, env: &Env<'_>) {
        let mut movements = std::mem::take(&mut self.movement_this_tick);
        match movements.last() {
            None => movements.push(Movement {
                from: self.old_position,
                to: self.position,
                asked: None,
            }),
            Some(last) if distance_sqr(last.to, self.position) > 9.999999439624929E-11 => movements
                .push(Movement {
                    from: last.to,
                    to: self.position,
                    asked: None,
                }),
            Some(_) => {}
        }
        self.apply_effects_of(env, &movements);
    }

    /// `applyEffectsFromBlocks(from, to)`: the blocks one move passed through, as a
    /// piston's push applies them.
    pub fn apply_effects_between(&mut self, env: &Env<'_>, from: [f64; 3], to: [f64; 3]) {
        self.apply_effects_of(
            env,
            &[Movement {
                from,
                to,
                asked: None,
            }],
        );
    }

    /// `removeLatestMovementRecording`.
    pub fn remove_latest_movement_recording(&mut self) {
        self.movement_this_tick.pop();
    }

    /// `mainSupportingBlockPos`: the block the player stands on.
    pub fn supporting_block(&self) -> Option<[i32; 3]> {
        self.supporting_block
    }

    /// `applyEffectsFromBlocks(movements)`.
    fn apply_effects_of(&mut self, env: &Env<'_>, movements: &[Movement]) {
        // isAffectedByBlocks.
        if self.no_physics {
            return;
        }
        if self.on_ground {
            let state = env.state(self.on_pos(env, 0.2));
            // SlimeBlock.stepOn: slow walking (not when stepping carefully). The other
            // blocks' stepOn only does things on the server (or shows particles).
            if env.blocks.is_class(state, Class::SlimeBlock) && !self.keys.shift {
                let dy = self.delta[1].abs();
                if dy < 0.1 {
                    let scale = 0.4 + dy * 0.2;
                    self.delta = [self.delta[0] * scale, self.delta[1], self.delta[2] * scale];
                }
            }
        }
        self.check_inside_blocks(env, movements);
        self.lit = self.lit && !self.is_in_rain(env);
    }

    /// `Entity.checkInsideBlocks`: walks each move through the blocks, axis by axis
    /// for a move that asked for one (at most 16 steps a move, then where it ended),
    /// each block's effect at most once a tick. Ported are the effects that move the
    /// player, and what the client knows of itself before the server's next word: powder
    /// snow's freezing as far as `isInPowderSnow` and the ticks frozen (the powder snow
    /// overlay and the frozen hearts read them), and whether the player burns. All damage
    /// is the server's.
    fn check_inside_blocks(&mut self, env: &Env<'_>, movements: &[Movement]) {
        // The `InsideBlockEffectType`s, applied once the walk is done (if alive).
        let met = check_inside_blocks(self, env, movements);
        if self.health <= 0.0 {
            return;
        }
        if let Some(lit) = met.lit {
            self.lit = lit && self.attributes.burning_time.value() > 0.0;
        }
        if met.froze {
            self.in_powder_snow = true;
            // `canFreeze` (LivingEntity.java:3972): not a spectator, nothing worn that
            // keeps the cold out; then one more tick, at most `getTicksRequiredToFreeze`.
            if !self.spectator && !self.freeze_immune_wearer {
                self.data.ticks_frozen = self
                    .data
                    .ticks_frozen
                    .wrapping_add(1)
                    .min(crate::hud::TICKS_TO_FREEZE);
            }
        }
    }

    /// `entityInside` of the blocks whose effects move the player.
    fn entity_inside(
        &mut self,
        env: &Env<'_>,
        pos: [i32; 3],
        state: u32,
        kind: Inside,
        precise: bool,
        froze: &mut bool,
    ) {
        match kind {
            Inside::Cobweb => {
                let m = if self.effects.has(MobEffect::Weaving) {
                    [0.5, 0.25, 0.5]
                } else {
                    [0.25, 0.05000000074505806, 0.25]
                };
                self.make_stuck_in_block(m);
            }
            Inside::BerryBush => {
                self.make_stuck_in_block([0.800000011920929, 0.75, 0.800000011920929]);
            }
            Inside::PowderSnow => {
                // Living entities only sink in while their feet are in it.
                if env
                    .blocks
                    .is_class(env.state(self.block_position()), Class::PowderSnowBlock)
                {
                    self.make_stuck_in_block([0.8999999761581421, 1.5, 0.8999999761581421]);
                }
                *froze = true;
            }
            Inside::BubbleColumn => {
                if !precise || self.abilities.flying {
                    return;
                }
                let drag = BlockState::from_id(state).and_then(|s| s.value("drag")) == Some("true");
                let above_pos = [pos[0], pos[1] + 1, pos[2]];
                let above = env.state(above_pos);
                // The shape above, from the empty context, at the column's position.
                let nothing_above =
                    env.blocks.collision(above, pos).is_none() && env.fluid(above_pos).is_empty();
                let dy = self.delta[1];
                self.delta[1] = if nothing_above {
                    // onAboveBubbleColumn.
                    if drag {
                        (dy - 0.03).max(-0.9)
                    } else {
                        (dy + 0.1).min(1.8)
                    }
                } else {
                    // onInsideBubbleColumn.
                    self.fall_distance = 0.0;
                    if drag {
                        (dy - 0.03).max(-0.3)
                    } else {
                        (dy + 0.06).min(0.7)
                    }
                };
            }
            Inside::NetherPortal => {
                // `canUsePortal(false)`: not riding (the walk stops for the dead).
                if self.riding.is_none() {
                    self.portal.set_as_inside(pos);
                }
            }
            Inside::Honey => {
                if self.sliding_down_honey(pos) {
                    // doSlideMovement.
                    let old_dy = self.delta[1] / 0.9800000190734863 + 0.08;
                    let new_dy = (-0.05 - 0.08) * 0.9800000190734863;
                    if old_dy < -0.13 {
                        let reduce = -0.05 / old_dy;
                        self.delta = [self.delta[0] * reduce, new_dy, self.delta[2] * reduce];
                    } else {
                        self.delta[1] = new_dy;
                    }
                    self.fall_distance = 0.0;
                }
            }
        }
    }

    /// `HoneyBlock.isSlidingDown`: falling (faster than gravity alone from rest) past
    /// the honey's side, below its top.
    fn sliding_down_honey(&self, pos: [i32; 3]) -> bool {
        if self.on_ground
            || self.position[1] > f64::from(pos[1]) + 0.9375 - 1.0E-7
            || self.delta[1] / 0.9800000190734863 + 0.08 >= -0.08
        {
            return false;
        }
        let dx = (f64::from(pos[0]) + 0.5 - self.position[0]).abs();
        let dz = (f64::from(pos[2]) + 0.5 - self.position[2]).abs();
        let overlap = 0.4375 + f64::from(self.dimensions.width / 2.0);
        dx + 1.0E-7 > overlap || dz + 1.0E-7 > overlap
    }

    /// `Player.makeStuckInBlock`: not while flying.
    fn make_stuck_in_block(&mut self, multiplier: [f64; 3]) {
        if !self.abilities.flying {
            self.fall_distance = 0.0;
            self.stuck_speed_multiplier = multiplier;
        }
    }

    /// `PowderSnowBlock.canEntityWalkOnPowderSnow`: leather boots on.
    fn walks_on_powder_snow(&self) -> bool {
        let feet = self.inventory.slot_of(EquipmentSlot::Feet);
        self.inventory.get(feet).item == Item::LeatherBoots.id() as i32
    }

    /// `Player.travel`: swimming follows the look, and flying damps the vertical
    /// motion; `LivingEntity.travel` in between.
    fn travel(&mut self, env: &Env<'_>) {
        if self.riding.is_some() {
            self.living_travel(env);
            return;
        }
        if self.is_swimming() {
            // getLookAngle().y.
            let look_y = f64::from(-mth::sin(f64::from(self.x_rot * DEG_TO_RAD_F)));
            let multiplier = if look_y < -0.2 { 0.085 } else { 0.06 };
            let above = [
                mth::floor(self.position[0]),
                mth::floor(self.position[1] + 1.0 - 0.1),
                mth::floor(self.position[2]),
            ];
            if look_y <= 0.0 || self.jumping || !env.fluid(above).is_empty() {
                self.delta[1] += (look_y - self.delta[1]) * multiplier;
            }
        }
        if self.abilities.flying {
            let original_y = self.delta[1];
            self.living_travel(env);
            self.delta[1] = original_y * 0.6;
        } else {
            self.living_travel(env);
        }
    }

    /// `LivingEntity.travel`.
    fn living_travel(&mut self, env: &Env<'_>) {
        // shouldTravelInFluid: players never stand on fluids.
        if (self.in_water || self.in_lava()) && self.affected_by_fluids() {
            self.travel_in_fluid(env);
        } else if self.fall_flying() {
            self.travel_fall_flying(env);
        } else {
            self.travel_in_air(env);
        }
    }

    /// `travelFallFlying`: a climbable block ends the glide (`stopFallFlying`).
    /// Flying into a wall hurts on the server only.
    fn travel_fall_flying(&mut self, env: &Env<'_>) {
        if self.on_climbable(env) {
            self.travel_in_air(env);
            self.set_fall_flying(false);
        } else {
            self.delta = self.fall_flying_movement(self.delta);
            self.do_move(env, self.delta);
        }
    }

    /// `updateFallFlyingMovement`: lift from the pitch, gravity turned into speed
    /// along the look, a climb paid for with speed, and the heading pulled towards
    /// the look; then drag.
    fn fall_flying_movement(&self, movement: [f64; 3]) -> [f64; 3] {
        let [mut x, mut y, mut z] = movement;
        let look = self.look_angle();
        let lean = self.x_rot * DEG_TO_RAD_F;
        let look_hor = (look[0] * look[0] + look[2] * look[2]).sqrt();
        let move_hor = (x * x + z * z).sqrt();
        let gravity = self.effective_gravity();
        let lift = {
            let c = mth::java_cos(f64::from(lean));
            c * c
        };
        y += gravity * (-1.0 + lift * 0.75);
        if y < 0.0 && look_hor > 0.0 {
            let convert = y * -0.1 * lift;
            x += look[0] * convert / look_hor;
            y += convert;
            z += look[2] * convert / look_hor;
        }
        if lean < 0.0 && look_hor > 0.0 {
            let convert = move_hor * f64::from(-mth::sin(f64::from(lean))) * 0.04;
            x += -look[0] * convert / look_hor;
            y += convert * 3.2;
            z += -look[2] * convert / look_hor;
        }
        if look_hor > 0.0 {
            x += (look[0] / look_hor * move_hor - x) * 0.1;
            z += (look[2] / look_hor * move_hor - z) * 0.1;
        }
        [
            x * 0.9900000095367432,
            y * 0.9800000190734863,
            z * 0.9900000095367432,
        ]
    }

    /// `LivingEntity.travelInFluid`.
    fn travel_in_fluid(&mut self, env: &Env<'_>) {
        let is_falling = self.delta[1] <= 0.0;
        let old_y = self.position[1];
        let gravity = self.effective_gravity();
        if self.in_water {
            self.travel_in_water(env, gravity, is_falling, old_y);
        } else {
            self.travel_in_lava(env, gravity, is_falling, old_y);
        }
    }

    /// `LivingEntity.travelInWater`.
    fn travel_in_water(&mut self, env: &Env<'_>, gravity: f64, is_falling: bool, old_y: f64) {
        let mut slow_down: f32 = if self.sprinting { 0.9 } else { 0.8 };
        let mut speed: f32 = 0.02;
        let mut water_walker = self.attributes.water_movement_efficiency.value() as f32;
        if !self.on_ground {
            water_walker *= 0.5;
        }
        if water_walker > 0.0 {
            slow_down += (0.54600006 - slow_down) * water_walker;
            let own = self.attributes.movement_speed.value() as f32;
            speed += (own - speed) * water_walker;
        }
        if self.effects.has(MobEffect::DolphinsGrace) {
            slow_down = 0.96;
        }
        self.move_relative(speed);
        self.do_move(env, self.delta);
        let mut m = self.delta;
        if self.horizontal_collision && self.on_climbable(env) {
            m[1] = 0.2;
        }
        let s = f64::from(slow_down);
        let m = [m[0] * s, m[1] * 0.800000011920929, m[2] * s];
        self.delta = self.fluid_falling_adjusted(gravity, is_falling, m);
        self.jump_out_of_fluid(env, old_y);
    }

    /// `LivingEntity.travelInLava`.
    fn travel_in_lava(&mut self, env: &Env<'_>, gravity: f64, is_falling: bool, old_y: f64) {
        self.move_relative(0.02);
        self.do_move(env, self.delta);
        let d = self.delta;
        if self.fluids.height(false) <= self.fluid_jump_threshold() {
            let m = [d[0] * 0.5, d[1] * 0.800000011920929, d[2] * 0.5];
            self.delta = self.fluid_falling_adjusted(gravity, is_falling, m);
        } else {
            self.delta = [d[0] * 0.5, d[1] * 0.5, d[2] * 0.5];
        }
        if gravity != 0.0 {
            self.delta[1] += -gravity / 4.0;
        }
        self.jump_out_of_fluid(env, old_y);
    }

    /// `LivingEntity.getFluidFallingAdjustedMovement`.
    fn fluid_falling_adjusted(&self, gravity: f64, is_falling: bool, m: [f64; 3]) -> [f64; 3] {
        if gravity != 0.0 && !self.sprinting {
            let y = if is_falling
                && (m[1] - 0.005).abs() >= 0.003
                && (m[1] - gravity / 16.0).abs() < 0.003
            {
                -0.003
            } else {
                m[1] - gravity / 16.0
            };
            [m[0], y, m[2]]
        } else {
            m
        }
    }

    /// `LivingEntity.jumpOutOfFluid`: against a wall with room above, hop out.
    fn jump_out_of_fluid(&mut self, env: &Env<'_>, old_y: f64) {
        let m = self.delta;
        if self.horizontal_collision
            && self.is_free(
                env,
                [
                    m[0],
                    m[1] + 0.6000000238418579 - self.position[1] + old_y,
                    m[2],
                ],
            )
        {
            self.delta[1] = 0.30000001192092896;
        }
    }

    /// `Entity.isFree`: no collision and no fluid in the box moved by `d`.
    fn is_free(&self, env: &Env<'_>, d: [f64; 3]) -> bool {
        let b = self.bounding_box().moved(d);
        env.no_collision_for(&b, Some(self.who())) && !env.contains_any_liquid(&b)
    }

    /// `LocalPlayer.modifyInput`.
    fn modify_input(&self, (x, y): (f32, f32)) -> (f32, f32) {
        if x * x + y * y == 0.0 {
            return (x, y);
        }
        let (mut x, mut y) = (x * 0.98, y * 0.98);
        if self.started_using && self.riding.is_none() {
            let f = self.use_item.c.use_effects().speed_multiplier;
            x *= f;
            y *= f;
        }
        if self.moving_slowly() {
            let f = self.attributes.sneaking_speed.value() as f32;
            x *= f;
            y *= f;
        }
        // modifyInputSpeedForSquareMovement.
        let length = (f64::from(x * x + y * y)).sqrt() as f32;
        if length <= 0.0 {
            return (x, y);
        }
        let inv = 1.0 / length;
        let (dx, dy) = (x * inv, y * inv);
        let (ax, ay) = (dx.abs(), dy.abs());
        let tan = if ay > ax { ax / ay } else { ay / ax };
        let to_square = (f64::from(1.0 + tan * tan)).sqrt() as f32;
        let modified = (length * to_square).min(1.0);
        (dx * modified, dy * modified)
    }

    /// `LivingEntity.jumpFromGround`.
    fn jump_from_ground(&mut self, env: &Env<'_>) {
        let power =
            self.attributes.jump_strength.value() as f32 * 1.0 * self.block_jump_factor(env)
                + self.jump_boost_power();
        if power > 1.0E-5 {
            self.delta[1] = f64::from(power).max(self.delta[1]);
            if self.sprinting {
                let angle = self.y_rot * DEG_TO_RAD_F;
                self.delta[0] += f64::from(-mth::sin(f64::from(angle))) * 0.2;
                self.delta[2] += f64::from(mth::cos(f64::from(angle))) * 0.2;
            }
        }
    }

    /// `LivingEntity.travelInAir`.
    fn travel_in_air(&mut self, env: &Env<'_>) {
        let below = self.block_pos_below_affecting_movement(env);
        let block_friction = if self.on_ground {
            modified_friction(
                env.blocks.friction(env.state(below)),
                self.attributes.friction_modifier.value() as f32,
            )
        } else {
            1.0
        };
        // handleRelativeFrictionAndCalculateMovement; `Player.getSpeed` reads the
        // attribute itself, so a change applies this tick.
        let own = self.attributes.movement_speed.value() as f32;
        let speed = if self.on_ground {
            if f64::from(block_friction) > 0.6 {
                own * (0.21600002 / (block_friction * block_friction * block_friction))
            } else {
                own
            }
        } else {
            self.flying_speed()
        };
        self.move_relative(speed);
        let climbing = self.on_climbable(env);
        if climbing {
            // handleOnClimbable.
            self.fall_distance = 0.0;
            let max = 0.15000000596046448;
            let mut d = self.delta;
            d[0] = d[0].clamp(-max, max);
            d[2] = d[2].clamp(-max, max);
            d[1] = d[1].max(-max);
            let in_scaffolding =
                env.blocks.name(env.state(self.block_position())) == "minecraft:scaffolding";
            // LocalPlayer.isSuppressingSlidingDownLadder.
            if d[1] < 0.0 && !in_scaffolding && !self.abilities.flying && self.keys.shift {
                d[1] = 0.0;
            }
            self.delta = d;
        }
        self.do_move(env, self.delta);
        let mut movement = self.delta;
        // Pushing against the ladder or jumping climbs, as it does in powder snow for
        // a player in leather boots.
        if (self.horizontal_collision || self.jumping)
            && (self.on_climbable(env) || self.was_in_powder_snow && self.walks_on_powder_snow())
        {
            movement[1] = 0.2;
        }
        let movement_y = if let Some(levitation) = self.effects.get(MobEffect::Levitation) {
            movement[1] + (0.05 * f64::from(levitation.amplifier + 1) - movement[1]) * 0.2
        } else if env.has_chunk_at(below) {
            movement[1] - self.effective_gravity()
        } else if self.position[1] > f64::from(env.level.min_y()) {
            -0.1
        } else {
            0.0
        };
        let air_drag = modified_friction(0.91, self.attributes.air_drag_modifier.value() as f32);
        let friction = block_friction * air_drag;
        let vertical = modified_friction(0.98, self.attributes.air_drag_modifier.value() as f32);
        self.delta = [
            movement[0] * f64::from(friction),
            movement_y * f64::from(vertical),
            movement[2] * f64::from(friction),
        ];
    }

    /// `LivingEntity.onClimbable`: the block the player is in is climbable, or an open
    /// trapdoor above a ladder facing the same way; never while flying or for a
    /// spectator.
    pub(crate) fn on_climbable(&self, env: &Env<'_>) -> bool {
        if self.abilities.flying || self.spectator {
            return false;
        }
        let pos = self.block_position();
        let state = env.state(pos);
        if self.fall_flying() && env.tags.is(state, "minecraft:can_glide_through") {
            return false;
        }
        if env.tags.climbable(state) {
            return true;
        }
        let Some(s) = ruthenium_data::v26_3::BlockState::from_id(state) else {
            return false;
        };
        if !s.block().name().ends_with("_trapdoor") || s.value("open") != Some("true") {
            return false;
        }
        let below =
            ruthenium_data::v26_3::BlockState::from_id(env.state([pos[0], pos[1] - 1, pos[2]]));
        below.is_some_and(|b| {
            b.block().name() == "minecraft:ladder" && b.value("facing") == s.value("facing")
        })
    }

    /// `Entity.moveRelative` with `getInputVector`.
    fn move_relative(&mut self, speed: f32) {
        let input = [f64::from(self.xxa), 0.0, f64::from(self.zza)];
        let length = input[0] * input[0] + input[1] * input[1] + input[2] * input[2];
        if length < 1.0E-7 {
            // `getInputVector` gives `Vec3.ZERO`, still added: -0.0 becomes 0.0.
            self.delta = self.delta.map(|v| v + 0.0);
            return;
        }
        let v = if length > 1.0 {
            let l = length.sqrt();
            if l < f64::from(1.0E-5f32) {
                [0.0; 3]
            } else {
                [input[0] / l, input[1] / l, input[2] / l]
            }
        } else {
            input
        };
        let s = f64::from(speed);
        let m = [v[0] * s, v[1] * s, v[2] * s];
        let sin = f64::from(mth::sin(f64::from(self.y_rot * DEG_TO_RAD_F)));
        let cos = f64::from(mth::cos(f64::from(self.y_rot * DEG_TO_RAD_F)));
        self.delta[0] += m[0] * cos - m[2] * sin;
        self.delta[1] += m[1];
        self.delta[2] += m[2] * cos + m[0] * sin;
    }

    /// `Entity.getOnPos(offset)`.
    fn on_pos(&self, env: &Env<'_>, offset: f32) -> [i32; 3] {
        match self.supporting_block {
            Some(p) => {
                if !(offset > 1.0E-5) {
                    return p;
                }
                // Fences (for offsets up to half a block), walls and fence gates keep
                // the supporting block: they stand taller than a block.
                let below = env.state(p);
                let tall = offset <= 0.5 && env.tags.is(below, "minecraft:fences")
                    || env.tags.is(below, "minecraft:walls")
                    || env.blocks.is_class(below, Class::FenceGateBlock);
                if tall {
                    p
                } else {
                    [p[0], mth::floor(self.position[1] - f64::from(offset)), p[2]]
                }
            }
            None => [
                mth::floor(self.position[0]),
                mth::floor(self.position[1] - f64::from(offset)),
                mth::floor(self.position[2]),
            ],
        }
    }

    fn block_pos_below_affecting_movement(&self, env: &Env<'_>) -> [i32; 3] {
        self.on_pos(env, 0.500001)
    }

    /// `Entity.getBlockSpeedFactor` (with `LivingEntity`'s movement efficiency lerp);
    /// none while flying.
    fn block_speed_factor(&self, env: &Env<'_>) -> f32 {
        if self.abilities.flying || self.fall_flying() {
            return 1.0;
        }
        let here_state = env.state(self.block_position());
        let here = env.blocks.speed_factor(here_state);
        let name = env.blocks.name(here_state);
        let base = if name != "minecraft:water" && name != "minecraft:bubble_column" {
            if f64::from(here) == 1.0 {
                env.blocks
                    .speed_factor(env.state(self.block_pos_below_affecting_movement(env)))
            } else {
                here
            }
        } else {
            here
        };
        let e = self.attributes.movement_efficiency.value() as f32;
        base + e * (1.0 - base)
    }

    fn block_jump_factor(&self, env: &Env<'_>) -> f32 {
        let here = env.blocks.jump_factor(env.state(self.block_position()));
        let below = env
            .blocks
            .jump_factor(env.state(self.block_pos_below_affecting_movement(env)));
        if f64::from(here) == 1.0 { below } else { here }
    }

    /// `Entity.move` for the player moving itself; a spectator just goes there.
    fn do_move(&mut self, env: &Env<'_>, delta: [f64; 3]) {
        self.move_by(env, MoverType::SelfMove, delta, 0);
    }

    /// `LocalPlayer.move`: the player moved by itself or by something else. A piston's
    /// moves are cut to 0.51 an axis in a game tick (`limitPistonMovement`, by
    /// `game_time`) and aren't slowed by cobwebs; only the player's own moves back off
    /// edges while sneaking.
    pub fn move_by(&mut self, env: &Env<'_>, kind: MoverType, delta: [f64; 3], game_time: i64) {
        let (x, z) = (self.position[0], self.position[2]);
        self.entity_move(env, kind, delta, game_time);
        // How far that went over the ground counts as walked.
        let (dx, dz) = ((self.position[0] - x) as f32, (self.position[2] - z) as f32);
        self.update_auto_jump(env, dx, dz);
        self.first_person
            .walked(f64::from(dx * dx + dz * dz).sqrt() as f32 * 0.6);
    }

    /// `Entity.move`.
    fn entity_move(&mut self, env: &Env<'_>, kind: MoverType, delta: [f64; 3], game_time: i64) {
        if self.no_physics {
            self.position = [
                self.position[0] + delta[0],
                self.position[1] + delta[1],
                self.position[2] + delta[2],
            ];
            self.horizontal_collision = false;
            self.vertical_collision = false;
            self.vertical_collision_below = false;
            self.minor_horizontal_collision = false;
            return;
        }
        let mut delta = delta;
        if kind == MoverType::Piston {
            delta = self.limit_piston_movement(delta, game_time);
            // `delta.equals(Vec3.ZERO)`.
            if delta.iter().all(|v| v.to_bits() == 0) {
                return;
            }
        }
        let stuck = self.stuck_speed_multiplier;
        if stuck[0] * stuck[0] + stuck[1] * stuck[1] + stuck[2] * stuck[2] > 1.0E-7 {
            if kind != MoverType::Piston {
                delta = [
                    delta[0] * stuck[0],
                    delta[1] * stuck[1],
                    delta[2] * stuck[2],
                ];
            }
            self.stuck_speed_multiplier = [0.0; 3];
            self.delta = [0.0; 3];
        }
        let delta = if matches!(kind, MoverType::SelfMove | MoverType::Player) {
            self.back_off_from_edge(env, delta)
        } else {
            delta
        };
        let movement = self.collide(env, delta);
        let len = movement[0] * movement[0] + movement[1] * movement[1] + movement[2] * movement[2];
        let dlen = delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2];
        if len > 1.0E-7 || dlen - len < 1.0E-7 {
            let from = self.position;
            self.position = [
                self.position[0] + movement[0],
                self.position[1] + movement[1],
                self.position[2] + movement[2],
            ];
            // addMovementThisTick: at most 100, the first two merged to make room.
            if self.movement_this_tick.len() >= 100 {
                let second = self.movement_this_tick.remove(1);
                let first = &mut self.movement_this_tick[0];
                *first = Movement {
                    from: first.from,
                    to: second.to,
                    asked: None,
                };
            }
            self.movement_this_tick.push(Movement {
                from,
                to: self.position,
                asked: Some(delta),
            });
        }
        let equal = |a: f64, b: f64| (b - a).abs() < 9.999999747378752E-6;
        let x_collision = !equal(delta[0], movement[0]);
        let z_collision = !equal(delta[2], movement[2]);
        self.horizontal_collision = x_collision || z_collision;
        // The local player is authoritative, so this always runs.
        self.vertical_collision = delta[1] != movement[1];
        self.vertical_collision_below = self.vertical_collision && delta[1] < 0.0;
        self.on_ground = self.vertical_collision_below;
        self.check_supporting_block(env, Some(movement));
        self.minor_horizontal_collision =
            self.horizontal_collision && self.horizontal_collision_minor(movement);
        let effect_pos = self.on_pos(env, 0.2);
        let effect_state = env.state(effect_pos);
        // LivingEntity.checkFallDamage: out of water the fluids are updated again
        // (currents and all), then Entity.checkFallDamage.
        if !self.in_water {
            self.update_fluid_interaction(env);
        }
        if !self.in_water && movement[1] < 0.0 {
            self.fall_distance -= f64::from(movement[1] as f32);
        }
        if self.on_ground {
            if self.fall_distance > 0.0 {
                self.fall_on(env, effect_state);
            }
            self.fall_distance = 0.0;
        }
        let moved_vertically = delta[1].abs() > 0.0;
        if moved_vertically && self.vertical_collision || self.horizontal_collision {
            self.restitute(env, effect_state, x_collision, z_collision, movement);
        }
        // `Player.getMovementEmission`: nothing while flying or sneaking on the ground;
        // a passenger makes none.
        let emits = !(self.abilities.flying || self.on_ground && self.keys.shift);
        if emits && self.riding.is_none() {
            self.movement_emission(env, movement, effect_pos, effect_state);
        }
        let f = f64::from(self.block_speed_factor(env));
        self.delta = [self.delta[0] * f, self.delta[1], self.delta[2] * f];
    }

    /// Keeps a sound for the session (bounded: nothing takes them in tests).
    pub(crate) fn sound(&mut self, s: crate::sound::PlayerSound) {
        if self.sounds.len() < MAX_SOUNDS {
            self.sounds.push(s);
        }
    }

    /// `isStateClimbable`: climbable, or powder snow.
    fn state_climbable(env: &Env<'_>, state: u32) -> bool {
        env.tags.climbable(state) || env.blocks.is_class(state, Class::PowderSnowBlock)
    }

    /// `Entity.applyMovementEmissionAndPlaySound`: the distance walked (climbed, on a
    /// climbable block), and a step each time it passes the next whole block.
    fn movement_emission(
        &mut self,
        env: &Env<'_>,
        movement: [f64; 3],
        effect_pos: [i32; 3],
        effect_state: u32,
    ) {
        let length =
            (movement[0] * movement[0] + movement[1] * movement[1] + movement[2] * movement[2])
                .sqrt();
        let horizontal = (movement[0] * movement[0] + movement[2] * movement[2]).sqrt();
        let moved = (length * 0.6000000238418579) as f32;
        let moved_horizontally = (horizontal * 0.6000000238418579) as f32;
        let supporting_pos = self.on_pos(env, 1.0E-5);
        let supporting = env.state(supporting_pos);
        let climbing = Self::state_climbable(env, supporting);
        self.move_dist += if climbing { moved } else { moved_horizontally };
        self.fly_dist += moved;
        if self.move_dist > self.next_step && !env.blocks.is_air(supporting) {
            let only_effect = supporting_pos == effect_pos;
            let mut produced = self.step_effects(env, effect_pos, effect_state, true, movement);
            if !only_effect {
                produced |= self.step_effects(env, supporting_pos, supporting, false, movement);
            }
            if produced {
                self.next_step = self.move_dist as i32 as f32 + 1.0;
            } else if self.in_water {
                self.next_step = self.move_dist as i32 as f32 + 1.0;
                self.water_swim_sound();
            }
        }
    }

    /// `vibrationAndSoundEffectsFromBlock`: on the ground, climbing, or sneaking without
    /// moving up or down, and not swimming, the block steps.
    fn step_effects(
        &mut self,
        env: &Env<'_>,
        pos: [i32; 3],
        state: u32,
        sound: bool,
        movement: [f64; 3],
    ) -> bool {
        if env.blocks.is_air(state) {
            return false;
        }
        let crouching = self.pose == Pose::Crouching;
        let stepping =
            self.on_ground || Self::state_climbable(env, state) || crouching && movement[1] == 0.0;
        if !stepping || self.is_swimming() {
            return false;
        }
        if sound {
            self.walking_step_sound(env, pos, state);
        }
        true
    }

    /// `walkingStepSound` with `Player.playStepSound`: in water the swim and a muffled
    /// step; else the block above when it sounds for steps (carpet, snow), alone or
    /// with a muffled step of the block under it; and amethyst's chime.
    fn walking_step_sound(&mut self, env: &Env<'_>, pos: [i32; 3], state: u32) {
        use crate::sound::PlayerSound;
        let at = self.position;
        let muffled = |state| PlayerSound::Step {
            state,
            volume: 0.05,
            pitch: 0.8,
            at,
        };
        if self.in_water {
            self.water_swim_sound();
            self.sound(muffled(state));
        } else {
            let above = [pos[0], pos[1] + 1, pos[2]];
            let above_state = env.state(above);
            let inside = env
                .tags
                .is(above_state, "minecraft:inside_step_sound_blocks");
            let combination = env
                .tags
                .is(above_state, "minecraft:combination_step_sound_blocks");
            if inside || combination {
                self.sound(PlayerSound::Step {
                    state: above_state,
                    volume: 0.15,
                    pitch: 1.0,
                    at,
                });
                if combination {
                    self.sound(muffled(state));
                }
            } else {
                self.sound(PlayerSound::Step {
                    state,
                    volume: 0.15,
                    pitch: 1.0,
                    at,
                });
            }
        }
        // `shouldPlayAmethystStepSound` and `playAmethystStepSound`.
        if env.tags.is(state, "minecraft:crystal_sound_blocks")
            && self.tick_count >= self.last_crystal_sound_tick + 20
        {
            let since = self.tick_count - self.last_crystal_sound_tick;
            self.crystal_sound_intensity *= 0.997f64.powi(since) as f32;
            self.crystal_sound_intensity = (self.crystal_sound_intensity + 0.07).min(1.0);
            self.sound(PlayerSound::Chime {
                volume: 0.1 + self.crystal_sound_intensity * 1.2,
                intensity: self.crystal_sound_intensity,
                at,
            });
            self.last_crystal_sound_tick = self.tick_count;
        }
    }

    /// `Entity.waterSwimSound`: louder the faster (sideways counting a fifth).
    fn water_swim_sound(&mut self) {
        let d = self.delta;
        let speed =
            ((d[0] * d[0] * 0.20000000298023224 + d[1] * d[1] + d[2] * d[2] * 0.20000000298023224)
                .sqrt() as f32
                * 0.35)
                .min(1.0);
        self.sound(crate::sound::PlayerSound::Swim {
            volume: speed,
            at: self.position,
        });
    }

    /// `Entity.doWaterSplashEffect`'s sound: a splash, or a big one from 0.25.
    fn water_splash(&mut self) {
        let d = self.delta;
        let speed =
            ((d[0] * d[0] * 0.20000000298023224 + d[1] * d[1] + d[2] * d[2] * 0.20000000298023224)
                .sqrt() as f32
                * 0.2)
                .min(1.0);
        self.sound(crate::sound::PlayerSound::Splash {
            volume: speed,
            high_speed: speed >= 0.25,
            at: self.position,
        });
    }

    /// `limitPistonMovement`: the first axis the move goes along, cut so that the
    /// tick's piston moves along it add up to at most 0.51 either way; nothing once the
    /// cut leaves less than 1e-5.
    fn limit_piston_movement(&mut self, v: [f64; 3], game_time: i64) -> [f64; 3] {
        if v[0] * v[0] + v[1] * v[1] + v[2] * v[2] <= 1.0E-7 {
            return v;
        }
        if game_time != self.piston_deltas_game_time {
            self.piston_deltas = [0.0; 3];
            self.piston_deltas_game_time = game_time;
        }
        let Some(axis) = (0..3).find(|&i| v[i] != 0.0) else {
            return [0.0; 3];
        };
        let limited = (v[axis] + self.piston_deltas[axis]).clamp(-0.51, 0.51);
        let amount = limited - self.piston_deltas[axis];
        self.piston_deltas[axis] = limited;
        if amount.abs() <= 9.999999747378752E-6 {
            return [0.0; 3];
        }
        let mut out = [0.0; 3];
        out[axis] = amount;
        out
    }

    /// `Entity.restituteMovementAfterCollisions`.
    fn restitute(
        &mut self,
        env: &Env<'_>,
        effect_state: u32,
        x_collision: bool,
        z_collision: bool,
        movement: [f64; 3],
    ) {
        let suppress = self.keys.shift;
        let mut restitution = if suppress {
            0.0
        } else {
            self.attributes.bounciness.value()
        };
        let current = self.delta;
        let mut after = current;
        if x_collision {
            after[0] = -current[0] * restitution;
        }
        if z_collision {
            after[2] = -current[2] * restitution;
        }
        if self.vertical_collision {
            let gravity = self.effective_gravity();
            if self.vertical_collision_below {
                restitution = if !(-current[1] <= gravity)
                    && !suppress
                    && !env.tags.is(effect_state, "minecraft:suppresses_bounce")
                {
                    restitution.max(f64::from(env.blocks.bounce(effect_state)))
                } else {
                    0.0
                };
            }
            let (compensation, drag) = if restitution > 0.0 {
                let portion = movement[1] / current[1];
                let air = f64::from(modified_friction(
                    0.98,
                    self.attributes.air_drag_modifier.value() as f32,
                ));
                (portion * gravity, 1.0 + portion * (air - 1.0))
            } else {
                (0.0, 1.0)
            };
            after[1] = (compensation - current[1]) * drag * restitution;
        }
        self.delta = after;
    }

    /// The keys the player's last tick read.
    pub fn keys(&self) -> Keys {
        self.keys
    }

    /// The input its last tick applied (`xxa`, `zza`, `jumping`), which the vehicle it
    /// controls steers by.
    pub(crate) fn controller_input(&self) -> (f32, f32, bool) {
        (self.xxa, self.zza, self.jumping)
    }

    /// The items in the main and off hands (`isHolding`), 0 for an empty hand.
    pub(crate) fn holding(&self) -> [i32; 2] {
        [Hand::Main, Hand::Off].map(|h| self.inventory.hand(h).item())
    }

    /// A packet sent during the tick before `sendChanges`'s (a boat's paddles).
    pub(crate) fn queue(&mut self, packet: Vec<u8>) {
        self.outbox.push(packet);
    }

    /// The height of its passenger point (`LivingEntity.getPassengerRidingPosition`
    /// takes it from `getDimensions`, at the scale the attribute has now): the top of
    /// its box.
    pub(crate) fn passenger_height(&self) -> f64 {
        self.dimensions_for(self.pose).passenger_point
    }

    /// Its width (`getBbWidth`).
    pub(crate) fn width(&self) -> f32 {
        self.dimensions.width
    }

    /// The player's vehicle attachment point (`EntityAttachment.VEHICLE`): 0.6 up
    /// (scaled) standing or crouching, at the feet gliding, swimming, spinning, sleeping
    /// or dying.
    pub(crate) fn vehicle_attachment(&self) -> [f64; 3] {
        [0.0, self.dimensions.vehicle_point, 0.0]
    }

    /// `LocalPlayer.isHorizontalCollisionMinor`.
    fn horizontal_collision_minor(&self, movement: [f64; 3]) -> bool {
        let r = self.y_rot * DEG_TO_RAD_F;
        let sin = f64::from(mth::sin(f64::from(r)));
        let cos = f64::from(mth::cos(f64::from(r)));
        let (xxa, zza) = (f64::from(self.xxa), f64::from(self.zza));
        let gx = xxa * cos - zza * sin;
        let gz = zza * cos + xxa * sin;
        let a = gx * gx + gz * gz;
        let m = movement[0] * movement[0] + movement[2] * movement[2];
        if a < 9.999999747378752E-6 || m < 9.999999747378752E-6 {
            return false;
        }
        let dot = gx * movement[0] + gz * movement[2];
        (dot / (a * m).sqrt()).acos() < 0.13962633907794952
    }

    /// `Entity.checkSupportingBlock`.
    fn check_supporting_block(&mut self, env: &Env<'_>, movement: Option<[f64; 3]>) {
        if !self.on_ground {
            self.on_ground_no_blocks = false;
            self.supporting_block = None;
            return;
        }
        let b = self.bounding_box();
        let area = Aabb {
            min: [b.min[0], b.min[1] - 1.0E-6, b.min[2]],
            max: [b.max[0], b.min[1], b.max[2]],
        };
        let mut found = self.find_supporting_block(env, &area);
        if found.is_some() || self.on_ground_no_blocks {
            self.supporting_block = found;
        } else if let Some(m) = movement {
            found = self.find_supporting_block(env, &area.moved([-m[0], 0.0, -m[2]]));
            self.supporting_block = found;
        }
        self.on_ground_no_blocks = found.is_none();
    }

    /// `CollisionGetter.findSupportingBlock`: the closest block, ties to the greatest
    /// by y, then z, then x.
    fn find_supporting_block(&self, env: &Env<'_>, area: &Aabb) -> Option<[i32; 3]> {
        find_supporting_block(env, area, self.position, self.who())
    }

    /// `Player.maybeBackOffFromEdge`: sneaking stops at edges.
    fn back_off_from_edge(&self, env: &Env<'_>, delta: [f64; 3]) -> [f64; 3] {
        let max_down = self.attributes.step_height.value() as f32;
        if self.abilities.flying
            || delta[1] > 0.0
            || !self.keys.shift
            || !self.above_ground(env, max_down)
        {
            return delta;
        }
        let max_down = f64::from(max_down);
        let (mut dx, mut dz) = (delta[0], delta[2]);
        let (sx, sz) = (dx.signum() * 0.05, dz.signum() * 0.05);
        let step = |v: f64, s: f64| if v.abs() <= 0.05 { 0.0 } else { v - s };
        while dx != 0.0 && self.can_fall_at_least(env, dx, 0.0, max_down) {
            if dx.abs() <= 0.05 {
                dx = 0.0;
                break;
            }
            dx -= sx;
        }
        while dz != 0.0 && self.can_fall_at_least(env, 0.0, dz, max_down) {
            if dz.abs() <= 0.05 {
                dz = 0.0;
                break;
            }
            dz -= sz;
        }
        while dx != 0.0 && dz != 0.0 && self.can_fall_at_least(env, dx, dz, max_down) {
            dx = step(dx, sx);
            dz = step(dz, sz);
        }
        [dx, delta[1], dz]
    }

    fn above_ground(&self, env: &Env<'_>, max_down: f32) -> bool {
        self.on_ground
            || self.fall_distance < f64::from(max_down)
                && !self.can_fall_at_least(env, 0.0, 0.0, f64::from(max_down) - self.fall_distance)
    }

    fn can_fall_at_least(&self, env: &Env<'_>, dx: f64, dz: f64, min_height: f64) -> bool {
        let b = self.bounding_box();
        env.no_collision_for(
            &Aabb::new(
                [
                    b.min[0] + EPSILON + dx,
                    b.min[1] - min_height - EPSILON,
                    b.min[2] + EPSILON + dz,
                ],
                [b.max[0] - EPSILON + dx, b.min[1], b.max[2] - EPSILON + dz],
            ),
            Some(self.who()),
        )
    }

    /// The local player as a collision query's entity: the bottom of its box now,
    /// and whether it descends (`isDescending` is `isShiftKeyDown`: sneak held).
    pub(crate) fn who(&self) -> Who {
        Who {
            bottom: self.position[1],
            descending: self.keys.shift,
            fall_distance: self.fall_distance,
            walks_on_powder_snow: self.walks_on_powder_snow(),
            stands_on_lava: false,
            xz: [self.position[0], self.position[2]],
        }
    }

    /// `Entity.collide` for the player.
    fn collide(&self, env: &Env<'_>, movement: [f64; 3]) -> [f64; 3] {
        collide(
            env,
            &self.bounding_box(),
            movement,
            self.attributes.step_height.value() as f32,
            self.on_ground,
            self.who(),
        )
    }

    /// The packets `LocalPlayer.sendChanges` sends this tick, in order: the keys if
    /// they changed, the sprint command if it changed, then the movement packet if one
    /// is due (moved more than 2e-4, turned, every 20 ticks, or ground or collision
    /// changed).
    pub fn send_changes(&mut self) -> Vec<Vec<u8>> {
        self.send_changes_riding(None)
    }

    /// `sendChanges` for a player that may ride: a passenger sends its rotation
    /// (with its ground and collision flags) every tick instead of its position and,
    /// when it controls the bottom vehicle, where that is (`vehicle`), then its sprint
    /// command if that changed.
    pub fn send_changes_riding(&mut self, vehicle: Option<VehicleMove>) -> Vec<Vec<u8>> {
        use ruthenium_data::v26_3::packets::play::Serverbound as S;
        let mut out = std::mem::take(&mut self.outbox);
        if self.keys != self.last_sent_keys {
            out.push(wire::packet(S::PlayerInput.id(), |o| {
                o.push(self.keys.bits())
            }));
            self.last_sent_keys = self.keys;
        }
        if self.riding.is_some() {
            let flags = u8::from(self.on_ground) | u8::from(self.horizontal_collision) << 1;
            out.push(wire::packet(S::MovePlayerRot.id(), |o| {
                wire::write_f32(o, self.y_rot);
                wire::write_f32(o, self.x_rot);
                o.push(flags);
            }));
            if let Some(v) = vehicle {
                out.push(play::move_vehicle(
                    v.position,
                    v.y_rot,
                    v.x_rot,
                    v.on_ground,
                ));
                self.send_sprinting_if_needed(&mut out);
            }
            return out;
        }
        self.send_sprinting_if_needed(&mut out);
        self.send_position(out)
    }

    /// `sendIsSprintingIfNeeded`.
    fn send_sprinting_if_needed(&mut self, out: &mut Vec<Vec<u8>>) {
        use ruthenium_data::v26_3::packets::play::Serverbound as S;
        if self.sprinting != self.was_sprinting {
            let action = if self.sprinting { 1 } else { 2 };
            out.push(wire::packet(S::PlayerCommand.id(), |o| {
                wire::write_varint(o, self.entity_id);
                wire::write_varint(o, action);
                wire::write_varint(o, 0);
            }));
            self.was_sprinting = self.sprinting;
        }
    }

    /// `sendPosition`'s movement packet, if one is due.
    fn send_position(&mut self, mut out: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        use ruthenium_data::v26_3::packets::play::Serverbound as S;
        let d = [
            self.position[0] - self.last_sent[0],
            self.position[1] - self.last_sent[1],
            self.position[2] - self.last_sent[2],
        ];
        let dy_rot = f64::from(self.y_rot) - f64::from(self.last_sent_rot.0);
        let dx_rot = f64::from(self.x_rot) - f64::from(self.last_sent_rot.1);
        self.position_reminder += 1;
        let moved = d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > 2.0E-4 * 2.0E-4
            || self.position_reminder >= 20;
        let turned = dy_rot != 0.0 || dx_rot != 0.0;
        let flags = u8::from(self.on_ground) | u8::from(self.horizontal_collision) << 1;
        let pos = |o: &mut Vec<u8>| {
            for v in self.position {
                wire::write_f64(o, v);
            }
        };
        let rot = |o: &mut Vec<u8>| {
            wire::write_f32(o, self.y_rot);
            wire::write_f32(o, self.x_rot);
        };
        if moved && turned {
            out.push(wire::packet(S::MovePlayerPosRot.id(), |o| {
                pos(o);
                rot(o);
                o.push(flags);
            }));
        } else if moved {
            out.push(wire::packet(S::MovePlayerPos.id(), |o| {
                pos(o);
                o.push(flags);
            }));
        } else if turned {
            out.push(wire::packet(S::MovePlayerRot.id(), |o| {
                rot(o);
                o.push(flags);
            }));
        } else if self.last_on_ground != self.on_ground
            || self.last_horizontal_collision != self.horizontal_collision
        {
            out.push(wire::packet(S::MovePlayerStatusOnly.id(), |o| {
                o.push(flags)
            }));
        }
        if moved {
            self.last_sent = self.position;
            self.position_reminder = 0;
        }
        if turned {
            self.last_sent_rot = (self.y_rot, self.x_rot);
        }
        self.last_on_ground = self.on_ground;
        self.last_horizontal_collision = self.horizontal_collision;
        self.auto_jump_enabled = self.auto_jump;
        out
    }
}

/// `Entity.collide`: an entity's box `b` moving by `movement`: block collisions, then
/// stepping up (`step`, from the ground or landing).
pub(crate) fn collide(
    env: &Env<'_>,
    b: &Aabb,
    movement: [f64; 3],
    step: f32,
    on_ground: bool,
    who: Who,
) -> [f64; 3] {
    let b = *b;
    // Entities first, found once for the move and the step up (`Shapes.create` of
    // each box).
    let entity_shapes: Vec<Shape> = env
        .entity_colliders(
            &b.expand_towards(movement)
                .expand_towards([0.0, f64::from(step), 0.0]),
        )
        .map(box_shape)
        .collect();
    // Then the world border's shape (when the entity is near it), then the blocks
    // (`collectColliders`).
    let len = movement[0] * movement[0] + movement[1] * movement[1] + movement[2] * movement[2];
    let result = if len == 0.0 {
        movement
    } else {
        let area = b.expand_towards(movement);
        let border = env.border_collision(&area, who);
        let shapes = entities_then(
            &entity_shapes,
            border.as_ref(),
            env.collisions(&area, Some(who)),
        );
        collide_with_shapes(movement, &b, &shapes)
    };
    let x_c = movement[0] != result[0];
    let y_c = movement[1] != result[1];
    let z_c = movement[2] != result[2];
    let grounded_after = y_c && movement[1] < 0.0;
    if step > 0.0 && (grounded_after || on_ground) && (x_c || z_c) {
        let grounded = if grounded_after {
            b.moved([0.0, result[1], 0.0])
        } else {
            b
        };
        let mut area = grounded.expand_towards([movement[0], f64::from(step), movement[2]]);
        if !grounded_after {
            area = area.expand_towards([0.0, -9.999999747378752E-6, 0.0]);
        }
        let border = env.border_collision(&area, who);
        let shapes = entities_then(
            &entity_shapes,
            border.as_ref(),
            env.collisions(&area, Some(who)),
        );
        let skip = result[1] as f32;
        for h in candidate_step_heights(&grounded, &shapes, step, skip) {
            let stepped =
                collide_with_shapes([movement[0], f64::from(h), movement[2]], &grounded, &shapes);
            if stepped[0] * stepped[0] + stepped[2] * stepped[2]
                > result[0] * result[0] + result[2] * result[2]
            {
                let to_ground = b.min[1] - grounded.min[1];
                return [stepped[0], stepped[1] - to_ground, stepped[2]];
            }
        }
    }
    result
}

/// `CollisionGetter.findSupportingBlock`: of the blocks an entity at `position` collides
/// with in `area`, the closest, ties to the greatest by y, then z, then x.
pub(crate) fn find_supporting_block(
    env: &Env<'_>,
    area: &Aabb,
    position: [f64; 3],
    who: Who,
) -> Option<[i32; 3]> {
    let mut best: Option<([i32; 3], f64)> = None;
    for (p, _) in env
        .level
        .block_collisions_for(env.blocks, area, None, Some(who))
    {
        let d = |i: usize| f64::from(p[i]) + 0.5 - position[i];
        let dist = d(0) * d(0) + d(1) * d(1) + d(2) * d(2);
        let better = match best {
            None => true,
            Some((bp, bd)) => dist < bd || dist == bd && (bp[1], bp[2], bp[0]) < (p[1], p[2], p[0]),
        };
        if better {
            best = Some((p, dist));
        }
    }
    best.map(|(p, _)| p)
}

/// Something moving through blocks whose effects ([`Inside`]) it takes.
pub(crate) trait InsideMover {
    /// Alive (`checkInsideBlocks` stops for the dead).
    fn inside_alive(&self) -> bool;
    /// The box at a position.
    fn inside_box(&self, at: [f64; 3]) -> Aabb;
    /// Who it is to the blocks' shapes (powder snow's).
    fn inside_who(&self) -> Who;
    /// `entityInside` of a block with an effect; `froze` is set by powder snow.
    fn entity_inside(
        &mut self,
        env: &Env<'_>,
        pos: [i32; 3],
        state: u32,
        kind: Inside,
        precise: bool,
        froze: &mut bool,
    );
}

/// What a walk through the blocks did besides moving the entity
/// (`InsideBlockEffectApplier.StepBasedCollector`).
#[derive(Debug, Default)]
pub(crate) struct Met {
    /// Powder snow froze it (`FREEZE`).
    pub froze: bool,
    /// The last word on whether it burns: set alight (`FIRE_IGNITE`, `LAVA_IGNITE`) or
    /// put out (`EXTINGUISH`).
    pub lit: Option<bool>,
    /// The step the walk is at, and what its blocks do.
    step: i32,
    lights: bool,
    douses: bool,
}

impl Met {
    /// `advanceStep`.
    fn at_step(&mut self, step: i32) {
        if self.step != step {
            self.step = step;
            self.end_step();
        }
    }

    /// `flushStep`: within a step what puts out comes after what sets alight.
    fn end_step(&mut self) {
        if std::mem::take(&mut self.lights) {
            self.lit = Some(true);
        }
        if std::mem::take(&mut self.douses) {
            self.lit = Some(false);
        }
    }
}

/// `Entity.checkInsideBlocks`: walks each move through the blocks, axis by axis for
/// a move that asked for one (at most 16 steps a move, then where it ended), each
/// block's effect at most once a tick. Only the effects that move an entity are ported
/// (damage and the rest are the server's), and those of [`Met`], returned.
pub(crate) fn check_inside_blocks<M: InsideMover>(
    m: &mut M,
    env: &Env<'_>,
    movements: &[Movement],
) -> Met {
    let mut visited = std::collections::HashSet::new();
    let mut met = Met {
        step: -1,
        ..Met::default()
    };
    for mv in movements {
        let delta = sub(mv.to, mv.from);
        let mut steps = 16;
        match mv.asked {
            Some(asked) if dot(delta, delta) > 0.0 => {
                let mut pos = mv.from;
                for axis in crate::inside::axis_step_order(asked) {
                    if delta[axis] != 0.0 {
                        let mut to = pos;
                        to[axis] += delta[axis];
                        steps -= check_inside(m, env, pos, to, &mut visited, &mut met, steps);
                        pos = to;
                    }
                }
            }
            _ => steps -= check_inside(m, env, mv.from, mv.to, &mut visited, &mut met, 16),
        }
        if steps <= 0 {
            check_inside(m, env, mv.to, mv.to, &mut visited, &mut met, 1);
        }
    }
    met.end_step();
    met
}

/// One leg of [`check_inside_blocks`]: the steps it took.
fn check_inside<M: InsideMover>(
    m: &mut M,
    env: &Env<'_>,
    from: [f64; 3],
    to: [f64; 3],
    visited: &mut std::collections::HashSet<[i32; 3]>,
    met: &mut Met,
    max_steps: i32,
) -> i32 {
    let target = m.inside_box(to).inflate([-9.999999747378752E-6; 3]);
    let moved_far = distance_sqr(from, to) > 0.9999900000002526 * 0.9999900000002526;
    let mut last = 0;
    crate::inside::for_each_block_intersected_between(from, to, &target, &mut |pos, step| {
        if !m.inside_alive() || step >= max_steps {
            return false;
        }
        last = step;
        let state = env.state(pos);
        if env.blocks.is_air(state) {
            return true;
        }
        let kind = inside_kind(env, state);
        let touches = |boxes: &[Aabb]| {
            crate::inside::collided_along_vector(&m.inside_box(from), sub(to, from), boxes)
        };
        // getEntityInsideCollisionShape: the whole block, but for a full cauldron its own
        // shape and what is in it, and for powder snow the shape the entity collides
        // with, if any.
        let full_to = cauldron_content(env, state);
        let inside_block = if let Some(top) = full_to {
            let at = pos.map(f64::from);
            let shape = env.blocks.collision(state, pos);
            let mut boxes = shape.map_or_else(Vec::new, |p| p.shape.aabbs());
            boxes.push(Aabb {
                min: [0.125, 0.25, 0.125],
                max: [0.875, top, 0.875],
            });
            touches(&boxes.iter().map(|b| b.moved(at)).collect::<Vec<_>>())
        } else {
            kind != Some(Inside::PowderSnow)
                || match env.blocks.collision_for(state, pos, Some(m.inside_who())) {
                    Some(p) if !p.shape.is_block() => {
                        let shape = Aabb {
                            min: [p.pos[0], p.pos[1], p.pos[2]],
                            max: [
                                p.pos[0] + 1.0,
                                p.pos[1] + 0.8999999761581421,
                                p.pos[2] + 1.0,
                            ],
                        };
                        touches(&[shape])
                    }
                    _ => true,
                }
        };
        let fluid = env.fluid(pos);
        let inside_fluid = !fluid.is_empty() && {
            let [x, y, z] = pos.map(f64::from);
            let top = f64::from(pos[1] as f32 + env.fluid_height(pos, fluid));
            touches(&[Aabb {
                min: [x, y, z],
                max: [x + 1.0, top, z + 1.0],
            }])
        };
        if !(inside_block || inside_fluid) || !visited.insert(pos) {
            return true;
        }
        met.at_step(step);
        if inside_block {
            let is = |class| env.blocks.is_class(state, class);
            met.lights |= is(Class::BaseFireBlock) || is(Class::LavaCauldronBlock);
            met.douses |= is(Class::LayeredCauldronBlock) || is(Class::PowderSnowBlock);
            if let Some(kind) = kind {
                let cell = Aabb {
                    min: pos.map(f64::from),
                    max: pos.map(|c| f64::from(c) + 1.0),
                };
                let precise = moved_far || target.intersects(&cell);
                m.entity_inside(env, pos, state, kind, precise, &mut met.froze);
            }
        }
        if inside_fluid {
            met.lights |= fluid.fluid.is_lava();
            met.douses |= fluid.fluid.is_water();
        }
        true
    });
    last + 1
}

impl InsideMover for LocalPlayer {
    fn inside_alive(&self) -> bool {
        self.health > 0.0
    }

    fn inside_box(&self, at: [f64; 3]) -> Aabb {
        self.dimensions.bounding_box(at)
    }

    fn inside_who(&self) -> Who {
        self.who()
    }

    fn entity_inside(
        &mut self,
        env: &Env<'_>,
        pos: [i32; 3],
        state: u32,
        kind: Inside,
        precise: bool,
        froze: &mut bool,
    ) {
        LocalPlayer::entity_inside(self, env, pos, state, kind, precise, froze);
    }
}

impl Default for LocalPlayer {
    fn default() -> LocalPlayer {
        LocalPlayer::new()
    }
}

/// `Entity.collideWithShapes`: y first, then the larger horizontal axis last.
/// `PositionMoveRotation.calculateAbsolute`: the current position, motion and
/// rotation changed by a teleport's, each value absolute or relative as `relatives`
/// says (`Relative` bits); the motion turns with the rotation under `ROTATE_DELTA`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calculate_absolute(
    position: [f64; 3],
    delta: [f64; 3],
    y_rot: f32,
    x_rot: f32,
    change: [f64; 3],
    change_delta: [f64; 3],
    change_y: f32,
    change_x: f32,
    relatives: u32,
) -> ([f64; 3], [f64; 3], f32, f32) {
    let rel = |bit: u32| relatives & bit != 0;
    let off = |bit: u32, v: f64| if rel(bit) { v } else { 0.0 };
    let new_position = [
        off(X, position[0]) + change[0],
        off(Y, position[1]) + change[1],
        off(Z, position[2]) + change[2],
    ];
    let new_y = (if rel(Y_ROT) { y_rot } else { 0.0 }) + change_y;
    let new_x = ((if rel(X_ROT) { x_rot } else { 0.0 }) + change_x).clamp(-90.0, 90.0);
    let mut moving = delta;
    if rel(ROTATE_DELTA) {
        let dy = y_rot - new_y;
        let dx = x_rot - new_x;
        moving = rotate_x(moving, (f64::from(dx) * DEGREES_TO_RADIANS) as f32);
        moving = rotate_y(moving, (f64::from(dy) * DEGREES_TO_RADIANS) as f32);
    }
    let d = |cur: f64, change: f64, bit: u32| if rel(bit) { cur + change } else { change };
    let new_delta = [
        d(moving[0], change_delta[0], DELTA_X),
        d(moving[1], change_delta[1], DELTA_Y),
        d(moving[2], change_delta[2], DELTA_Z),
    ];
    (new_position, new_delta, new_y, new_x)
}

/// How high a cauldron with something in it is full (`getContentHeight`, and a lava
/// cauldron's 15 sixteenths).
fn cauldron_content(env: &Env<'_>, state: u32) -> Option<f64> {
    if env.blocks.is_class(state, Class::LavaCauldronBlock) {
        Some(0.9375)
    } else if env.blocks.is_class(state, Class::LayeredCauldronBlock) {
        let level = BlockState::from_id(state)?.value("level")?;
        Some((6.0 + level.parse::<f64>().ok()? * 3.0) / 16.0)
    } else {
        None
    }
}

/// The entity shapes, then the block shapes (`collideBoundingBox`'s order).
/// The kind of effect a block has on a player moving through it, if it moves it.
pub(crate) fn inside_kind(env: &Env<'_>, state: u32) -> Option<Inside> {
    let is = |class| env.blocks.is_class(state, class);
    if is(Class::WebBlock) {
        Some(Inside::Cobweb)
    } else if is(Class::SweetBerryBushBlock) {
        Some(Inside::BerryBush)
    } else if is(Class::PowderSnowBlock) {
        Some(Inside::PowderSnow)
    } else if is(Class::BubbleColumnBlock) {
        Some(Inside::BubbleColumn)
    } else if is(Class::HoneyBlock) {
        Some(Inside::Honey)
    } else if is(Class::NetherPortalBlock) {
        Some(Inside::NetherPortal)
    } else {
        None
    }
}

pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `Vec3.distanceToSqr`.
pub(crate) fn distance_sqr(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = sub(b, a);
    dot(d, d)
}

fn entities_then<'s>(
    entities: &'s [Shape],
    border: Option<&'s Shape>,
    blocks: Vec<Placed<'s>>,
) -> Vec<Placed<'s>> {
    let mut all: Vec<Placed<'s>> = entities
        .iter()
        .chain(border)
        .map(|shape| Placed {
            shape,
            offset: None,
            pos: [0.0; 3],
        })
        .collect();
    all.extend(blocks);
    all
}

/// `Shapes.create` of an entity's box: one full cell spanning it.
fn box_shape(b: &Aabb) -> Shape {
    Shape::new(&ruthenium_prepare::exporters::ShapeData {
        coords: [
            vec![b.min[0], b.max[0]],
            vec![b.min[1], b.max[1]],
            vec![b.min[2], b.max[2]],
        ],
        full: vec![true],
    })
}

pub(crate) fn collide_with_shapes(movement: [f64; 3], b: &Aabb, shapes: &[Placed<'_>]) -> [f64; 3] {
    if shapes.is_empty() {
        return movement;
    }
    let order = if movement[0].abs() < movement[2].abs() {
        [Axis::Y, Axis::Z, Axis::X]
    } else {
        [Axis::Y, Axis::X, Axis::Z]
    };
    let mut resolved = [0.0; 3];
    for axis in order {
        let m = movement[axis as usize];
        if m != 0.0 {
            resolved[axis as usize] = collide_all(axis, &b.moved(resolved), shapes, m);
        }
    }
    resolved
}

/// `Entity.collectCandidateStepUpHeights`: the colliders' y coordinates above the
/// box's bottom, up to the step height, as floats, sorted.
fn candidate_step_heights(b: &Aabb, shapes: &[Placed<'_>], max: f32, skip: f32) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::with_capacity(4);
    for s in shapes {
        for coord in s.coords(Axis::Y) {
            let rel = (coord - b.min[1]) as f32;
            if !(rel < 0.0) && rel != skip {
                if rel > max {
                    break;
                }
                if !out.contains(&rel) {
                    out.push(rel);
                }
            }
        }
    }
    out.sort_by(f32::total_cmp);
    out
}

/// `Vec3.xRot`: float sine and cosine from vanilla's table, products in doubles.
fn rotate_x(v: [f64; 3], radians: f32) -> [f64; 3] {
    let cos = f64::from(mth::cos(f64::from(radians)));
    let sin = f64::from(mth::sin(f64::from(radians)));
    [v[0], v[1] * cos + v[2] * sin, v[2] * cos - v[1] * sin]
}

/// `Vec3.yRot`.
pub(crate) fn rotate_y(v: [f64; 3], radians: f32) -> [f64; 3] {
    let cos = f64::from(mth::cos(f64::from(radians)));
    let sin = f64::from(mth::sin(f64::from(radians)));
    [v[0] * cos + v[2] * sin, v[1], v[2] * cos - v[0] * sin]
}

/// `Mth.clamp` for floats.
fn mth_clamp(v: f32, min: f32, max: f32) -> f32 {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(position: [f64; 3], relatives: u32) -> PlayerPosition {
        PlayerPosition {
            id: 1,
            position,
            delta: [0.0; 3],
            y_rot: 90.0,
            x_rot: 100.0,
            relatives,
        }
    }

    /// Under water for the music is `wasEyeInWater && isInWater`: in water, with the eyes
    /// under at the last tick.
    #[test]
    fn under_water_for_the_music_is_eyes_and_body() {
        let mut p = LocalPlayer::new();
        assert!(!p.is_under_water());
        p.in_water = true;
        assert!(!p.is_under_water());
        p.was_underwater = true;
        assert!(p.is_under_water());
        p.in_water = false;
        assert!(!p.is_under_water());
    }

    #[test]
    fn absolute_and_relative_teleports() {
        let mut p = LocalPlayer::new();
        p.teleport(&at([1.5, -60.0, 9.5], 0));
        assert_eq!(p.position, [1.5, -60.0, 9.5]);
        assert_eq!((p.y_rot, p.x_rot), (90.0, 90.0));
        p.teleport(&at([1.0, 0.0, -1.0], X | Y | Z | Y_ROT));
        assert_eq!(p.position, [2.5, -60.0, 8.5]);
        assert_eq!(p.y_rot, 180.0);
        assert_eq!(p.chunk(), (0, 0));
        p.teleport(&at([-0.5, 0.0, -16.0], 0));
        assert_eq!(p.chunk(), (-1, -1));
    }

    /// Air, and stone (state 1) where the tests put it, in one chunk at the origin.
    pub(super) fn world() -> (Level, Blocks, BlockTags) {
        use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};
        let state = |shape, flags| StatePhysics {
            shape,
            flags,
            friction: 0.6,
            speed_factor: 1.0,
            jump_factor: 1.0,
            bounce: 0.0,
            fluid: 0,
            sturdy: 0,
            offset: None,
            outline: shape,
            interaction_shape: 0,
            interaction: 0,
            destroy_time: 0.0,
            light_dampening: 0,
            light_emission: 0,
            light_shape: false,
            occlusion: [0; 6],
        };
        let blocks = Blocks::new(&BlockPhysics {
            shapes: vec![
                ShapeData {
                    coords: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
                    full: vec![false],
                },
                ShapeData {
                    coords: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
                    full: vec![true],
                },
            ],
            states: vec![state(0, 0), state(1, 0)],
        });
        let mut level = Level::new(-64, 384);
        level.add_empty_chunk(0, 0);
        // A stone floor under y = -60.
        for x in 0..16 {
            for z in 0..16 {
                level.set_block(x, -61, z, 1);
            }
        }
        (level, blocks, BlockTags::new())
    }

    pub(super) fn standing(env: &Env<'_>, game_type: i32) -> LocalPlayer {
        let mut p = LocalPlayer::new();
        p.position = [8.5, -60.0, 8.5];
        p.set_game_type(game_type);
        p.stand(env);
        p
    }

    pub(super) const JUMP: Keys = Keys {
        forward: false,
        backward: false,
        left: false,
        right: false,
        jump: true,
        shift: false,
        sprint: false,
    };
    const SHIFT: Keys = Keys {
        shift: true,
        jump: false,
        ..JUMP
    };
    pub(super) const NONE: Keys = Keys {
        jump: false,
        ..JUMP
    };

    /// Within a step what puts out has the last word, whichever block came first; of two
    /// steps the later one (`StepBasedCollector`).
    #[test]
    fn the_last_step_says_whether_it_burns() {
        let after = |steps: &[(i32, bool, bool)]| {
            let mut met = Met {
                step: -1,
                ..Met::default()
            };
            for &(step, lights, douses) in steps {
                met.at_step(step);
                met.lights |= lights;
                met.douses |= douses;
            }
            met.end_step();
            met.lit
        };
        assert_eq!(after(&[]), None);
        assert_eq!(after(&[(0, false, false)]), None);
        assert_eq!(after(&[(0, true, false)]), Some(true));
        assert_eq!(after(&[(0, false, true), (0, true, false)]), Some(false));
        assert_eq!(after(&[(0, false, true), (1, true, false)]), Some(true));
        assert_eq!(after(&[(0, true, false), (1, false, true)]), Some(false));
    }

    /// `applyMovementEmissionAndPlaySound`: a step each time 0.6 of the distance walked
    /// passes the next whole number, on the block underfoot; none sneaking on the
    /// ground or flying.
    #[test]
    fn walking_steps_on_the_block_underfoot() {
        use crate::sound::PlayerSound;
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let forward = Keys {
            forward: true,
            ..NONE
        };
        let walk = |keys: Keys, flying: bool| {
            let mut p = standing(
                &env,
                if flying {
                    play::CREATIVE
                } else {
                    play::SURVIVAL
                },
            );
            if flying {
                // Off the ground, which ends flying.
                p.abilities.flying = true;
                p.position[1] = -50.0;
                p.on_ground = false;
            }
            let start = p.position;
            let mut steps = Vec::new();
            for _ in 0..40 {
                p.tick(&env, keys);
                steps.append(&mut p.sounds);
            }
            let walked =
                ((p.position[0] - start[0]).powi(2) + (p.position[2] - start[2]).powi(2)).sqrt();
            (steps, walked, p)
        };
        let (steps, walked, p) = walk(forward, false);
        assert!(walked > 3.0, "{walked}");
        assert_eq!(steps.len(), (walked * 0.6) as usize, "{walked}");
        assert!((p.move_dist - (walked * 0.6) as f32).abs() < 1e-3);
        for s in &steps {
            let PlayerSound::Step {
                state,
                volume,
                pitch,
                at,
            } = *s
            else {
                panic!("{s:?}");
            };
            assert_eq!((state, volume, pitch), (1, 0.15, 1.0));
            assert_eq!(at[1], -60.0);
        }
        let sneaking = Keys {
            shift: true,
            ..forward
        };
        assert!(walk(sneaking, false).0.is_empty());
        assert!(walk(NONE, false).0.is_empty());
        // Flying: nothing.
        let (steps, walked, _) = walk(forward, true);
        assert!(steps.is_empty() && walked > 3.0, "{walked}");
        // Jumping in place: the way up and down isn't walked (only climbing counts it).
        let jump = Keys { jump: true, ..NONE };
        let (steps, walked, p) = walk(jump, false);
        assert!(
            steps.is_empty() && walked == 0.0 && p.move_dist == 0.0,
            "{steps:?}"
        );
    }

    #[test]
    fn a_change_of_health_holds_off_the_next_for_ticks_that_count_down() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SURVIVAL);
        // The first health the server sends is where the player starts from.
        p.hurt_to(20.0);
        assert_eq!(p.damage_cooldown, 0);
        p.hurt_to(15.0);
        assert_eq!((p.health, p.damage_cooldown), (15.0, 20));
        p.tick(&env, NONE);
        p.tick(&env, NONE);
        assert_eq!(p.damage_cooldown, 18);
        // Healed: ten ticks, whatever was left; the same health changes nothing.
        p.hurt_to(16.0);
        assert_eq!(p.damage_cooldown, 10);
        p.tick(&env, NONE);
        p.hurt_to(16.0);
        assert_eq!(p.damage_cooldown, 9);
        for _ in 0..20 {
            p.tick(&env, NONE);
        }
        assert_eq!(p.damage_cooldown, 0);
        // What the HUD shows of the worn and the wounded comes from the attributes.
        assert_eq!(p.attributes.max_health.value(), 20.0);
        p.attributes.get_mut("minecraft:armor").unwrap().base = 7.0;
        p.attributes.get_mut("minecraft:max_health").unwrap().base = 30.0;
        let mut record = crate::hud::HudRecord::default();
        record.fill(
            &crate::hud::HudState::default(),
            &p,
            true,
            false,
            false,
            &crate::item::ItemTags::new(),
        );
        assert_eq!((record.armor, record.max_health), (7, 30.0));
        assert!(record.survival && record.hardcore && !record.spectator);
    }

    /// Tapping forward twice sprints if the second tap comes within the Sprint Window
    /// (`LocalPlayer.aiStep`: `sprintTriggerTime` counts down from it).
    #[test]
    fn a_second_tap_of_forward_sprints_within_the_window() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let forward = Keys {
            forward: true,
            ..NONE
        };
        // Forward, `gap` ticks without it, forward again.
        let sprints = |window: i32, gap: usize| {
            let mut p = standing(&env, play::SURVIVAL);
            p.sprint_window = window;
            p.tick(&env, forward);
            for _ in 0..gap {
                p.tick(&env, NONE);
            }
            p.tick(&env, forward);
            p.sprinting
        };
        // Vanilla's default: up to five ticks between.
        assert!(sprints(7, 5) && !sprints(7, 6));
        assert!(sprints(3, 1) && !sprints(3, 2));
        assert!(sprints(10, 8) && !sprints(10, 9));
        // Off: never.
        assert!(!sprints(0, 1));
        assert_eq!(LocalPlayer::new().sprint_window, 7);
    }

    #[test]
    fn creative_flight_starts_on_a_double_tap_and_ends_on_landing() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        // Survival never flies.
        let mut p = standing(&env, play::SURVIVAL);
        for keys in [JUMP, NONE, JUMP] {
            p.tick(&env, keys);
        }
        assert!(!p.abilities.flying);

        let mut p = standing(&env, play::CREATIVE);
        p.tick(&env, JUMP);
        // The first press jumps as usual and opens the window.
        assert!(!p.abilities.flying && !p.on_ground);
        p.send_changes();
        p.tick(&env, NONE);
        p.tick(&env, JUMP);
        assert!(p.abilities.flying);
        let id = ruthenium_data::v26_3::packets::play::Serverbound::PlayerAbilities.id() as u8;
        assert_eq!(p.send_changes()[0], [id, 2]);
        // Holding jump rises by three times the flying speed a tick, damped.
        let y = p.position[1];
        p.tick(&env, JUMP);
        assert!(p.position[1] > y);
        // Sinking onto the floor ends the flight.
        for _ in 0..60 {
            p.tick(&env, SHIFT);
            if !p.abilities.flying {
                break;
            }
        }
        assert!(p.on_ground && !p.abilities.flying);
        assert_eq!(p.send_changes()[0], [id, 0]);
    }

    /// An elytra, as the server sends it: a glider equipped on the chest.
    pub(super) fn elytra() -> Stack {
        use ruthenium_data::v26_3::registries::DataComponentType as K;
        use ruthenium_protocol::item::{Component, ComponentPatch, ItemStack};
        crate::item::Items::default().stack(&ItemStack {
            item: Item::Elytra.id() as i32,
            count: 1,
            patch: ComponentPatch {
                added: vec![
                    (K::Glider.id() as i32, Component::Glider),
                    (
                        K::Equippable.id() as i32,
                        Component::Equippable {
                            slot: 3,
                            asset: None,
                            camera_overlay: None,
                            allowed_entities: None,
                            swappable: true,
                            damage_on_hurt: true,
                            equip_on_interact: false,
                            can_be_sheared: false,
                        },
                    ),
                ],
                removed: Vec::new(),
                ..Default::default()
            },
        })
    }

    #[test]
    fn a_fresh_jump_press_in_the_air_starts_gliding() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SURVIVAL);
        p.entity_id = 7;
        p.inventory.set(38, elytra());
        // Jumping from the ground, and holding jump, never glides.
        p.tick(&env, JUMP);
        p.tick(&env, JUMP);
        assert!(!p.fall_flying());
        p.send_changes();
        p.tick(&env, NONE);
        p.tick(&env, JUMP);
        assert!(p.fall_flying());
        assert_eq!(p.pose, Pose::FallFlying);
        let start = p.player_command(PLAYER_COMMAND_START_FALL_FLYING);
        assert!(p.send_changes().contains(&start));
        // The server ending it (its entity data) is final; landing doesn't end it here.
        let types = player_types();
        let flags = types.player_fields().shared_flags.unwrap();
        p.set_data(&[(flags, DataValue::Byte(0))], &types);
        assert!(!p.fall_flying());
        // Without the elytra a press in the air does nothing.
        let mut p = standing(&env, play::SURVIVAL);
        for keys in [JUMP, NONE, JUMP] {
            p.tick(&env, keys);
        }
        assert!(!p.fall_flying() && !p.on_ground);
    }

    /// The server ends the glide without sending the pose: until the tick's pose update
    /// the player is still in the gliding pose without gliding, which is crawling.
    #[test]
    fn a_glide_ended_by_the_server_crawls_until_the_pose_follows() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SURVIVAL);
        p.entity_id = 7;
        p.inventory.set(38, elytra());
        for keys in [JUMP, NONE, JUMP] {
            p.tick(&env, keys);
        }
        assert!(p.fall_flying() && p.pose == Pose::FallFlying);
        assert!(!p.moving_slowly(), "gliding isn't crawling");
        let types = player_types();
        let flags = types.player_fields().shared_flags.unwrap();
        p.set_data(&[(flags, DataValue::Byte(0))], &types);
        assert!(p.pose == Pose::FallFlying && p.moving_slowly());
        let forward = Keys {
            forward: true,
            ..NONE
        };
        p.tick(&env, forward);
        assert_eq!(p.pose, Pose::Standing);
        assert!(!p.moving_slowly());
    }

    #[test]
    fn the_dead_lie_still_and_leave_after_20_ticks() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let forward = Keys {
            forward: true,
            ..NONE
        };
        let mut p = standing(&env, play::SURVIVAL);
        p.health = 0.0;
        assert!(p.is_dead_or_dying() && p.is_alive());
        let x = p.position;
        for t in 1..=19 {
            p.tick(
                &env,
                Keys {
                    jump: true,
                    ..forward
                },
            );
            assert_eq!((p.death_time, p.removed), (t, false));
        }
        // Keys move nothing (`isImmobile`), but the input is still sent.
        assert_eq!(p.position, x);
        assert!(p.keys.forward);
        p.tick(&env, forward);
        assert_eq!((p.death_time, p.removed), (20, true));
        assert!(!p.is_alive());
        // A respawn brings a new player.
        let q = p.respawned(0);
        assert!(q.is_alive() && !q.is_dead_or_dying() && q.death_time == 0);
    }

    #[test]
    fn the_sleeping_lie_still_and_look_ahead() {
        let (mut level, blocks, tags) = world();
        // A low ceiling: standing wouldn't fit.
        level.set_block(0, -59, 0, 1);
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, 0);
        p.y_rot = -90.0;
        p.x_rot = 40.0;
        p.data.sleeping_pos = Some([0, -60, 0]);
        let held = Keys {
            forward: true,
            jump: true,
            ..Keys::default()
        };
        let (x, z) = (p.position[0], p.position[2]);
        for _ in 0..10 {
            p.tick(&env, held);
        }
        assert_eq!((p.position[0], p.position[2], p.on_ground), (x, z, true));
        assert_eq!(p.x_rot, 0.0);
        assert_eq!(p.pose, Pose::Sleeping);
        assert!(
            !p.crouching,
            "a sleeper isn't crouching under a low ceiling"
        );
        // Where crouching fits but standing doesn't (a ceiling 1.7 up), a sleeper still
        // isn't crouching; awake, it is.
        let mut low = Level::new(-64, 384);
        low.add_empty_chunk(0, 0);
        low.set_block(0, -58, 0, 1);
        let low_env = Env {
            level: &low,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        for (asleep, crouching) in [(true, false), (false, true)] {
            p.data.sleeping_pos = asleep.then_some([0, -60, 0]);
            p.position = [0.5, -59.7, 0.5];
            p.delta = [0.0; 3];
            p.pose = Pose::Standing;
            p.refresh_dimensions();
            p.tick(&low_env, Keys::default());
            assert_eq!(p.crouching, crouching, "asleep {asleep}");
        }
        // Awake, the input works again.
        p.data.sleeping_pos = None;
        p.position = [x, -60.0, z];
        p.delta = [0.0; 3];
        p.on_ground = true;
        p.x_rot = 40.0;
        p.tick(&env, held);
        p.tick(&env, held);
        assert!(p.position[0] > x, "walked east");
        assert_eq!(p.x_rot, 40.0);
    }

    #[test]
    fn spectators_fly_through_blocks() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SPECTATOR);
        p.spectator = true;
        assert!(p.abilities.flying && !p.abilities.may_build);
        for _ in 0..10 {
            p.tick(&env, SHIFT);
        }
        // Down through the floor, standing up (no crouching while flying), never on
        // the ground.
        assert!(p.position[1] < -61.0, "{}", p.position[1]);
        assert_eq!(p.pose, Pose::Standing);
        assert!(!p.on_ground && !p.vertical_collision);
    }

    #[test]
    fn every_tick_out_of_the_water_takes_from_its_vision() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SPECTATOR);
        p.water_vision_time = 100;
        p.tick(&env, Keys::default());
        assert_eq!(p.water_vision_time, 90);
    }

    pub(super) fn player_types() -> EntityTypes {
        use ruthenium_prepare::exporters::EntityTypeData;
        let fields = [
            ("Entity.DATA_SHARED_FLAGS_ID", 0),
            ("Entity.DATA_AIR_SUPPLY_ID", 1),
            ("Entity.DATA_NO_GRAVITY", 5),
            ("Entity.DATA_POSE", 6),
            ("LivingEntity.DATA_HEALTH_ID", 9),
            ("Player.DATA_SCORE_ID", 16),
        ];
        EntityTypes::new(&[EntityTypeData {
            id: 155,
            key: "minecraft:player".into(),
            width: 0.6,
            height: 1.8,
            eye_height: 1.62,
            fixed: false,
            update_interval: 2,
            classes: ["Player", "Avatar", "LivingEntity", "Entity"]
                .map(str::to_owned)
                .to_vec(),
            fields: fields.map(|(n, i)| (n.to_owned(), i, 0)).to_vec(),
            baby: None,
            passenger_points: vec![[0.0, 1.8, 0.0]],
            vehicle_points: vec![[0.0, 0.6, 0.0]],
            attributes: Vec::new(),
        }])
    }

    #[test]
    fn a_damage_event_holds_off_the_next_hurt_when_the_health_came_before() {
        // Live on vanilla and Paper (2026-11-28): after `/damage` the lower health
        // came first in the player's entity data, then the damage event, then
        // `set_health` with the health the player already had.
        let types = player_types();
        let mut p = LocalPlayer::new();
        p.hurt_to(20.0);
        p.set_data(&[(9, DataValue::Float(17.0))], &types);
        assert_eq!((p.health, p.damage_cooldown), (17.0, 0));
        p.handle_damage_event();
        p.hurt_to(17.0);
        assert_eq!((p.health, p.damage_cooldown), (17.0, 20));
        let mut r = crate::first_person::FirstPersonRecord::default();
        p.first_person.record(&mut r);
        assert_eq!(r.hurt_time, 10);
    }

    #[test]
    fn the_servers_entity_data_overrides_the_clients() {
        let types = player_types();
        let mut p = LocalPlayer::new();
        p.set_sprinting(true);
        // The echo of an old "not sprinting" clears the flag but not the speed boost.
        p.set_data(&[(0, DataValue::Byte(flag::ON_FIRE as i8))], &types);
        assert!(!p.sprinting);
        assert_eq!(p.data.flags, flag::ON_FIRE);
        assert_eq!(p.attributes.movement_speed.modifiers.len(), 1);
        p.set_data(
            &[
                (6, DataValue::Pose(Pose::Crouching.id())),
                (5, DataValue::Boolean(true)),
                (1, DataValue::Int(120)),
                (9, DataValue::Float(7.5)),
                (16, DataValue::Int(3)),
            ],
            &types,
        );
        assert_eq!(p.pose, Pose::Crouching);
        assert_eq!(p.bounding_box().max[1], 1.5);
        assert_eq!(p.effective_gravity(), 0.0);
        assert_eq!((p.data.air_supply, p.health, p.data.score), (120, 7.5, 3));
        // An unknown field or a wrong kind changes nothing.
        p.set_data(&[(6, DataValue::Int(3)), (40, DataValue::Int(1))], &types);
        assert_eq!(p.pose, Pose::Crouching);
    }

    #[test]
    fn eyes_get_used_to_the_water() {
        let mut p = LocalPlayer::new();
        // Out of the water there is nothing to get used to.
        p.tick_water_vision();
        assert_eq!((p.water_vision_time, p.water_vision()), (0, 0.0));
        p.fluids = FluidInteraction::with_eyes_in(crate::fluid::Fluid::Water);
        assert_eq!(p.water_vision(), 0.0);
        let mut after = |ticks: i32| {
            for _ in 0..ticks {
                p.tick_water_vision();
            }
            p.water_vision()
        };
        assert_eq!(after(50), 0.5 * 0.6);
        assert_eq!(after(50), 0.6);
        assert_eq!(after(250), 0.6 + 0.5 * 0.399_999_98);
        assert_eq!(after(249), 0.6 + 499.0 / 500.0 * 0.399_999_98);
        assert_eq!(after(1), 1.0);
        assert_eq!(after(100), 1.0);
        // Out of it, ten ticks' worth go each tick, though nothing shows of it.
        p.fluids = FluidInteraction::default();
        p.tick_water_vision();
        assert_eq!((p.water_vision_time, p.water_vision()), (590, 0.0));
        for _ in 0..100 {
            p.tick_water_vision();
        }
        assert_eq!(p.water_vision_time, 0);
        // Lava is nothing to see through.
        p.fluids = FluidInteraction::with_eyes_in(crate::fluid::Fluid::Lava);
        p.tick_water_vision();
        assert_eq!(p.water_vision_time, 0);
        // A spectator's eyes are quicker.
        p.fluids = FluidInteraction::with_eyes_in(crate::fluid::Fluid::FlowingWater);
        p.spectator = true;
        p.tick_water_vision();
        assert_eq!(p.water_vision_time, 10);
        // A new player's eyes know nothing of it.
        assert_eq!(p.respawned(KEEP_ENTITY_DATA).water_vision_time, 0);
    }

    #[test]
    fn effects_change_jumps_and_falls() {
        let mut p = LocalPlayer::new();
        assert_eq!(p.jump_boost_power(), 0.0);
        p.update_effect(Effect {
            id: MobEffect::JumpBoost.id() as i32,
            amplifier: 1,
            duration: 100,
            flags: 0,
        });
        assert_eq!(p.jump_boost_power(), 0.2);
        p.update_effect(Effect {
            id: MobEffect::SlowFalling.id() as i32,
            amplifier: 0,
            duration: 100,
            flags: 0,
        });
        // Slow falling caps gravity only while falling.
        p.delta[1] = -0.5;
        assert_eq!(p.effective_gravity(), 0.01);
        p.delta[1] = 0.1;
        assert_eq!(p.effective_gravity(), 0.08);
        assert!(p.sprinting_possible(false));
        p.update_effect(Effect {
            id: MobEffect::Blindness.id() as i32,
            amplifier: 0,
            duration: 100,
            flags: 0,
        });
        assert!(!p.sprinting_possible(true));
        p.remove_effect(MobEffect::Blindness.id() as i32);
        assert!(p.sprinting_possible(false));
    }

    #[test]
    fn abilities_follow_the_game_mode_and_the_server() {
        let mut a = Abilities::default();
        a.set_game_type(play::CREATIVE);
        assert!(a.may_fly && a.instabuild && a.invulnerable && !a.flying && a.may_build);
        a.flying = true;
        a.set_game_type(play::SURVIVAL);
        assert!(!a.may_fly && !a.flying && a.may_build);
        a.set_game_type(play::ADVENTURE);
        assert!(!a.may_build);
        a.set_game_type(play::SPECTATOR);
        assert!(a.flying && a.may_fly && !a.instabuild && !a.may_build);
        a.apply(play::ABILITY_MAY_FLY, 0.1, 0.2);
        assert!(a.may_fly && !a.flying && !a.invulnerable && !a.may_build);
        assert_eq!((a.flying_speed, a.walking_speed), (0.1, 0.2));
    }

    #[test]
    fn a_respawn_keeps_what_the_server_says() {
        let mut p = LocalPlayer::new();
        p.entity_id = 7;
        p.set_game_type(play::CREATIVE);
        p.abilities.flying = true;
        p.set_sprinting(true);
        p.delta = [0.1, 0.2, 0.3];
        p.y_rot = 45.0;
        p.health = 6.0;
        p.attributes.gravity.base = 0.05;
        p.update_effect(Effect {
            id: MobEffect::Speed.id() as i32,
            amplifier: 0,
            duration: 100,
            flags: 0,
        });
        let fresh = p.respawned(0);
        assert_eq!(fresh.entity_id, 7);
        assert!(!fresh.sprinting && !fresh.was_sprinting && !fresh.abilities.flying);
        assert!(fresh.abilities.may_fly);
        assert_eq!(
            (fresh.delta, fresh.y_rot, fresh.health),
            ([0.0; 3], -180.0, 20.0)
        );
        assert_eq!(fresh.attributes.gravity.base, 0.05);
        assert!(fresh.attributes.movement_speed.modifiers.is_empty());
        assert!(fresh.effects.is_empty());
        let kept = p.respawned(KEEP_ENTITY_DATA | KEEP_ATTRIBUTES);
        assert!(kept.sprinting && kept.was_sprinting);
        assert_eq!((kept.delta, kept.y_rot, kept.health), (p.delta, 45.0, 6.0));
        assert_eq!(kept.attributes, p.attributes);
        assert!(kept.effects.is_empty());
    }

    #[test]
    fn poses_by_id_and_name() {
        assert_eq!(Pose::from_id(5), Pose::Crouching);
        assert_eq!(Pose::from_id(99), Pose::Standing);
        assert_eq!(Pose::from_name("SPIN_ATTACK"), Some(Pose::SpinAttack));
        assert_eq!(Pose::Dying.dimensions(2.0).height, 0.2);
        assert_eq!(Pose::FallFlying.dimensions(1.0).eye_height, 0.4);
    }

    #[test]
    fn a_new_scale_reaches_the_box_as_the_next_tick_ends() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SURVIVAL);
        let scale = |base| play::AttributeSnapshot {
            attribute: ruthenium_data::v26_3::registries::Attribute::Scale.id() as i32,
            base,
            modifiers: Vec::new(),
        };
        p.apply_attributes(&[scale(2.0)]);
        // The packet only marks the scale dirty: the box and the eyes stay as they were.
        assert_eq!(p.dimensions(), Pose::Standing.dimensions(1.0));
        assert_eq!(p.eye_position()[1], -60.0 + f64::from(1.62f32));
        p.tick(&env, NONE);
        assert_eq!(p.dimensions(), Pose::Standing.dimensions(2.0));
        assert_eq!(p.bounding_box().max[1], -60.0 + f64::from(3.6f32));
        assert_eq!(p.vehicle_attachment(), [0.0, 1.2, 0.0]);
        // The same base again marks nothing.
        p.apply_attributes(&[scale(2.0)]);
        assert!(!p.scale_dirty);
        // The fixed sizes don't scale.
        assert_eq!(
            Pose::Sleeping.dimensions(2.0),
            Pose::Sleeping.dimensions(1.0)
        );
        assert_eq!(Pose::Crouching.dimensions(0.5).eye_height, 0.635);
        // A new player takes the old one's base value: its first tick refreshes.
        let fresh = p.respawned(0);
        assert_eq!(fresh.dimensions(), Pose::Standing.dimensions(1.0));
        assert!(fresh.scale_dirty);
    }

    #[test]
    fn sprint_speed_is_vanillas() {
        let mut a = Attributes::default();
        assert_eq!(a.movement_speed.value() as f32, 0.1);
        a.set_sprinting(true);
        a.set_sprinting(true);
        assert_eq!(a.movement_speed.modifiers.len(), 1);
        assert_eq!(
            a.movement_speed.value(),
            0.10000000149011612 * (1.0 + 0.30000001192092896)
        );
        assert_eq!(modified_friction(0.6, 1.0), 0.6);
        assert_eq!(modified_friction(0.91, 1.0), 0.91);
    }

    #[test]
    fn a_charged_sprinting_hit_slows_the_attacker() {
        let mut p = LocalPlayer::new();
        p.set_sprinting(true);
        p.delta = [0.25, -0.08, -0.5];
        // A fist charges in 5 ticks; more than 0.9 (half a tick added) needs all 5.
        assert_eq!(p.attack_strength_delay(), 5.0);
        p.attack_strength_ticker = 4;
        p.attack(true);
        assert!(p.sprinting);
        assert_eq!(p.delta, [0.25, -0.08, -0.5]);
        p.attack_strength_ticker = 5;
        // A mob's `hurtClient` refuses the hit: nothing changes on the client.
        p.attack(false);
        assert!(p.sprinting);
        p.attack(true);
        assert!(!p.sprinting);
        assert!(p.attributes.movement_speed.modifiers.is_empty());
        assert_eq!(p.delta, [0.25 * 0.6, -0.08, -0.5 * 0.6]);
        // While the server says the player spins, a spin that never started here does no
        // damage and one that did does its own.
        p.data.living_flags |= 4;
        for (dmg, slowed) in [(0.0, false), (8.0, true)] {
            p.auto_spin_attack_dmg = dmg;
            p.attack_strength_ticker = 5;
            p.set_sprinting(true);
            p.attack(true);
            assert_eq!(p.sprinting, !slowed);
        }
        p.data.living_flags = 0;
        // Not sprinting any more: the next hit leaves the motion alone.
        let before = p.delta;
        p.attack(true);
        assert_eq!(p.delta, before);
        p.reset_attack_strength_ticker();
        assert_eq!(p.attack_strength_scale(0.0), 0.0);
        assert_eq!(p.attack_strength_scale(2.5), 0.5);
    }

    #[test]
    fn local_player_avatar_record_maps_equipment_and_state() {
        use crate::avatar::{
            ArmPose, Chest, SkinSource, WORN_CHEST, WORN_FEET, WORN_HEAD, WORN_LEGS,
        };
        use std::sync::Arc;

        let mut p = LocalPlayer::new();
        let skin = Arc::new(SkinSource::Player {
            id: 7,
            textures: None,
        });
        let items = crate::item::Items::default();
        let stack = |item: Item| {
            items.stack(&ruthenium_protocol::item::ItemStack {
                item: item.id() as i32,
                count: 1,
                patch: Default::default(),
            })
        };
        p.inventory.set(39, stack(Item::DiamondHelmet));
        p.inventory.set(38, stack(Item::DiamondChestplate));
        p.inventory.set(37, stack(Item::DiamondLeggings));
        p.inventory.set(36, stack(Item::DiamondBoots));
        p.inventory.set(0, stack(Item::DiamondSword));
        p.inventory.set(40, stack(Item::Shield));
        p.inventory.selected = 0;
        p.data.flags |= flag::INVISIBLE;

        let r = p.avatar_record(&skin, 0x7F, false, "Steve", false);
        assert_eq!(r.worn[WORN_HEAD].item(), Item::DiamondHelmet.id() as i32);
        assert_eq!(
            r.worn[WORN_CHEST].item(),
            Item::DiamondChestplate.id() as i32
        );
        assert_eq!(r.worn[WORN_LEGS].item(), Item::DiamondLeggings.id() as i32);
        assert_eq!(r.worn[WORN_FEET].item(), Item::DiamondBoots.id() as i32);
        assert_eq!(r.held[0].item(), Item::DiamondSword.id() as i32);
        assert_eq!(r.held[1].item(), Item::Shield.id() as i32);
        assert_eq!(r.chest, Chest::Armour);
        assert_eq!(r.right_arm, ArmPose::Item);
        assert_eq!(r.left_arm, ArmPose::Item);
        assert!(r.invisible && r.hidden);
        let seen = p.avatar_record(&skin, 0x7F, false, "Steve", true);
        assert!(
            seen.invisible && !seen.hidden,
            "see-through for its own team"
        );
        assert!(!r.upside_down);

        // Elytra switches chest kind to wings; Dinnerbone with cape flips upside down.
        p.inventory.set(38, stack(Item::Elytra));
        p.inventory.set(40, Stack::empty());
        let r = p.avatar_record(&skin, 0x7F, true, "Dinnerbone", false);
        assert_eq!(r.chest, Chest::Wings);
        assert!(r.left_handed);
        assert_eq!(r.left_arm, ArmPose::Item);
        assert_eq!(r.right_arm, ArmPose::Empty);
        assert!(r.upside_down);
        // Without the cape bit, Dinnerbone stays upright.
        let r_no_cape = p.avatar_record(&skin, 0x7E, true, "Dinnerbone", false);
        assert!(!r_no_cape.upside_down);
    }
}
