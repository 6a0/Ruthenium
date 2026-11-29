//! Client-side animation and render state for living mobs (every `LivingEntity` that is
//! neither an avatar nor an armour stand).
//!
//! Tracks the subset of `LivingEntity.tick` / `aiStep` that drives drawing — body and head
//! yaw smoothing, `WalkAnimationState`, hurt flash, death fall, hand swing, worn and held
//! equipment, and mob-specific synched fields (creeper swell/charged, slime squish, sheep
//! wool, wolf/cat collar, enderman carried block/screaming, shulker peek/attach face, iron
//! golem attack swing, horse coat/markings, etc.).

use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::play::{self, DataValue};

use crate::avatar::{ElytraAnim, Swing, SwingState};
use crate::entity::pose;
use crate::item::Stack;

/// Ticks in powder snow after which a living entity shakes (`Entity.TICKS_REQUIRED_TO_FREEZE`).
const FULLY_FROZEN: i32 = 140;
/// `Creeper.MAX_SWELL`.
const CREEPER_MAX_SWELL: i32 = 30;

/// Synched-data field ids for living mobs, looked up from `entity_dimensions.bin`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MobFields {
    pub living_flags: Option<u8>,
    pub ticks_frozen: Option<u8>,
    pub sleeping_pos: Option<u8>,
    pub creeper_swell_dir: Option<u8>,
    pub creeper_powered: Option<u8>,
    pub sheep_wool: Option<u8>,
    pub wolf_collar: Option<u8>,
    pub wolf_anger: Option<u8>,
    pub cat_collar: Option<u8>,
    pub enderman_carry: Option<u8>,
    pub enderman_creepy: Option<u8>,
    pub ghast_charging: Option<u8>,
    pub snow_golem_pumpkin: Option<u8>,
    pub shulker_attach: Option<u8>,
    pub shulker_peek: Option<u8>,
    pub shulker_color: Option<u8>,
    pub bee_flags: Option<u8>,
    pub bee_anger: Option<u8>,
    pub phantom_size: Option<u8>,
    pub wither_invuln: Option<u8>,
    pub vex_flags: Option<u8>,
    pub spell_casting: Option<u8>,
    pub horse_variant: Option<u8>,
    pub llama_variant: Option<u8>,
    pub has_chest: Option<u8>,
    pub pufferfish_puff: Option<u8>,
    pub mooshroom_type: Option<u8>,
    pub villager_data: Option<u8>,
}

impl MobFields {
    pub(crate) fn of(d: &EntityTypeData) -> MobFields {
        MobFields {
            living_flags: d.field("LivingEntity.DATA_LIVING_ENTITY_FLAGS"),
            ticks_frozen: d.field("Entity.DATA_TICKS_FROZEN"),
            sleeping_pos: d.field("LivingEntity.SLEEPING_POS_ID"),
            creeper_swell_dir: d.field("Creeper.DATA_SWELL_DIR"),
            creeper_powered: d.field("Creeper.DATA_IS_POWERED"),
            sheep_wool: d.field("Sheep.DATA_WOOL_ID"),
            wolf_collar: d.field("Wolf.DATA_COLLAR_COLOR"),
            wolf_anger: d.field("Wolf.DATA_ANGER_END_TIME"),
            cat_collar: d.field("Cat.DATA_COLLAR_COLOR"),
            enderman_carry: d.field("Enderman.DATA_CARRY_STATE"),
            enderman_creepy: d.field("Enderman.DATA_CREEPY"),
            ghast_charging: d.field("Ghast.DATA_IS_CHARGING"),
            snow_golem_pumpkin: d.field("SnowGolem.DATA_PUMPKIN_ID"),
            shulker_attach: d.field("Shulker.DATA_ATTACH_FACE_ID"),
            shulker_peek: d.field("Shulker.DATA_PEEK_ID"),
            shulker_color: d.field("Shulker.DATA_COLOR_ID"),
            bee_flags: d.field("Bee.DATA_FLAGS_ID"),
            bee_anger: d.field("Bee.DATA_ANGER_END_TIME"),
            phantom_size: d.field("Phantom.ID_SIZE"),
            wither_invuln: d.field("WitherBoss.DATA_ID_INV"),
            vex_flags: d.field("Vex.DATA_FLAGS_ID"),
            spell_casting: d.field("SpellcasterIllager.DATA_SPELL_CASTING_ID"),
            horse_variant: d.field("Horse.DATA_ID_TYPE_VARIANT"),
            llama_variant: d.field("Llama.DATA_VARIANT_ID"),
            has_chest: d.field("AbstractChestedHorse.DATA_ID_CHEST"),
            pufferfish_puff: d.field("Pufferfish.PUFF_STATE"),
            mooshroom_type: d.field("MushroomCow.DATA_TYPE"),
            villager_data: d
                .field("Villager.DATA_VILLAGER_DATA")
                .or_else(|| d.field("ZombieVillager.DATA_VILLAGER_DATA")),
        }
    }
}

/// Mob-specific visual state carried to the renderer.
#[derive(Debug, Clone, PartialEq)]
pub enum MobExtra {
    None,
    Creeper {
        swell: i32,
        swell_old: i32,
        swell_dir: i32,
        powered: bool,
    },
    CubeMob {
        size: i32,
        squish: f32,
        squish_old: f32,
    },
    Sheep {
        colour: u8,
        sheared: bool,
        jeb: bool,
    },
    Wolf {
        collar: u8,
        angry: bool,
        sitting: bool,
        tame: bool,
    },
    Cat {
        collar: u8,
        sitting: bool,
        tame: bool,
    },
    Enderman {
        /// Carried block state id, or 0 when empty.
        carry: u32,
        creepy: bool,
    },
    Ghast {
        charging: bool,
    },
    SnowGolem {
        pumpkin: bool,
    },
    Shulker {
        /// `Direction` ordinal (0=down, 1=up, 2=north, 3=south, 4=west, 5=east).
        attach_face: u8,
        /// Current and previous peek progress (`0.0..=1.0`).
        peek: f32,
        peek_old: f32,
        peek_target: u8,
        /// `Some(dye 0..15)` or `None` for the default purple shulker.
        colour: Option<u8>,
    },
    Bee {
        angry: bool,
        has_nectar: bool,
        has_stinger: bool,
    },
    Phantom {
        size: i32,
    },
    Wither {
        invuln: i32,
    },
    Vex {
        charging: bool,
    },
    Illager {
        spellcasting: bool,
    },
    Horse {
        coat: u8,
        markings: u8,
    },
    Chested {
        variant: u8,
        has_chest: bool,
    },
    IronGolem {
        attack_ticks: i32,
    },
    Strider {
        cold: bool,
    },
    Pufferfish {
        puff: i32,
    },
    Mooshroom {
        brown: bool,
    },
    /// Villagers and zombie villagers: `VillagerData` as registry ids (type, profession)
    /// and the level.
    Villager {
        data: [i32; 3],
    },
}

impl MobExtra {
    /// Default mob-specific state for an entity type key (`minecraft:<name>`).
    pub(crate) fn for_key(key: &str) -> MobExtra {
        match key {
            "minecraft:creeper" => MobExtra::Creeper {
                swell: 0,
                swell_old: 0,
                swell_dir: -1,
                powered: false,
            },
            "minecraft:slime" | "minecraft:magma_cube" | "minecraft:sulfur_cube" => {
                MobExtra::CubeMob {
                    size: 1,
                    squish: 0.0,
                    squish_old: 0.0,
                }
            }
            "minecraft:sheep" => MobExtra::Sheep {
                colour: 0,
                sheared: false,
                jeb: false,
            },
            "minecraft:wolf" => MobExtra::Wolf {
                collar: 14, // red
                angry: false,
                sitting: false,
                tame: false,
            },
            "minecraft:cat" => MobExtra::Cat {
                collar: 14, // red
                sitting: false,
                tame: false,
            },
            "minecraft:enderman" => MobExtra::Enderman {
                carry: 0,
                creepy: false,
            },
            "minecraft:ghast" => MobExtra::Ghast { charging: false },
            "minecraft:snow_golem" => MobExtra::SnowGolem { pumpkin: true },
            "minecraft:shulker" => MobExtra::Shulker {
                attach_face: 0, // Down
                peek: 0.0,
                peek_old: 0.0,
                peek_target: 0,
                colour: None,
            },
            "minecraft:bee" => MobExtra::Bee {
                angry: false,
                has_nectar: false,
                has_stinger: true,
            },
            "minecraft:phantom" => MobExtra::Phantom { size: 0 },
            "minecraft:wither" => MobExtra::Wither { invuln: 0 },
            "minecraft:vex" => MobExtra::Vex { charging: false },
            "minecraft:evoker" | "minecraft:illusioner" => MobExtra::Illager {
                spellcasting: false,
            },
            "minecraft:horse" => MobExtra::Horse {
                coat: 0,
                markings: 0,
            },
            "minecraft:donkey"
            | "minecraft:mule"
            | "minecraft:llama"
            | "minecraft:trader_llama" => MobExtra::Chested {
                variant: 0,
                has_chest: false,
            },
            "minecraft:iron_golem" => MobExtra::IronGolem { attack_ticks: 0 },
            "minecraft:strider" => MobExtra::Strider { cold: false },
            "minecraft:pufferfish" => MobExtra::Pufferfish { puff: 0 },
            "minecraft:mooshroom" => MobExtra::Mooshroom { brown: false },
            // `VillagerData`'s default: plains, no profession, level 1.
            "minecraft:villager" | "minecraft:zombie_villager" => {
                MobExtra::Villager { data: [2, 0, 1] }
            }
            _ => MobExtra::None,
        }
    }
}

/// Client-side per-tick simulation state of a living mob.
#[derive(Debug, Clone)]
pub(crate) struct MobSim {
    pub old_rot: (f32, f32),
    pub body_rot: f32,
    pub body_rot_old: f32,
    pub head_rot: f32,
    pub head_rot_old: f32,
    head_target: f32,
    head_steps: i32,
    walk_speed_old: f32,
    walk_speed: f32,
    walk_position: f32,
    pub hurt_time: i32,
    pub death_time: i32,
    pub swing: SwingState,
    pub living_flags: u8,
    pub frozen_ticks: i32,
    pub sleeping_pos: Option<[i32; 3]>,
    pub left_handed: bool,
    pub aggressive: bool,
    pub held: [Stack; 2],
    pub worn: [Stack; 4],
    pub body_item: Stack,
    pub saddle_item: Stack,
    pub elytra: ElytraAnim,
    pub max_health: f32,
    pub extra: MobExtra,
    was_on_ground: bool,
    omnidirectional_walk: bool,
}

/// Inputs from `Entity` into `MobSim::tick`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MobTickInput {
    pub position: [f64; 3],
    pub old_position: [f64; 3],
    pub delta: [f64; 3],
    pub y_rot: f32,
    pub x_rot: f32,
    pub on_ground: bool,
    pub pose: i32,
    pub shared_flags: u8,
    pub health: f32,
    pub passenger: bool,
    pub simulated: bool,
    pub suffocating: bool,
    pub tame: bool,
    pub sitting: bool,
}

/// Snapshot of a mob published in [`crate::scene::EntityRecord`] for rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct MobRecord {
    pub body_rot: (f32, f32),
    pub head_rot: (f32, f32),
    pub rot_old: (f32, f32),
    pub walk_speed: (f32, f32),
    pub walk_position: f32,
    pub swing: (f32, f32),
    pub swing_off_hand: bool,
    pub hurt: bool,
    pub death_time: i32,
    pub scale: f32,
    pub health_ratio: f32,
    pub upside_down: bool,
    pub shaking: bool,
    pub hidden: bool,
    pub invisible: bool,
    pub left_handed: bool,
    pub aggressive: bool,
    pub saddled: bool,
    pub held: [Stack; 2],
    pub worn: [Stack; 4],
    pub body_item: Stack,
    pub elytra: ElytraAnim,
    pub vehicle_body: Option<(f32, f32)>,
    pub extra: MobExtra,
}

impl MobSim {
    pub(crate) fn new(
        key: &str,
        rot: (f32, f32),
        head_rot: f32,
        max_health: f32,
        on_ground: bool,
    ) -> MobSim {
        let omnidirectional_walk = matches!(
            key,
            "minecraft:bee"
                | "minecraft:parrot"
                | "minecraft:allay"
                | "minecraft:vex"
                | "minecraft:bat"
                | "minecraft:phantom"
                | "minecraft:ghast"
                | "minecraft:happy_ghast"
                | "minecraft:blaze"
                | "minecraft:cod"
                | "minecraft:salmon"
                | "minecraft:pufferfish"
                | "minecraft:tropical_fish"
                | "minecraft:tadpole"
                | "minecraft:squid"
                | "minecraft:glow_squid"
                | "minecraft:dolphin"
                | "minecraft:guardian"
                | "minecraft:elder_guardian"
                | "minecraft:axolotl"
                | "minecraft:turtle"
                | "minecraft:nautilus"
                | "minecraft:zombie_nautilus"
        );
        MobSim {
            old_rot: rot,
            body_rot: head_rot,
            body_rot_old: head_rot,
            head_rot,
            head_rot_old: head_rot,
            head_target: head_rot,
            head_steps: 0,
            walk_speed_old: 0.0,
            walk_speed: 0.0,
            walk_position: 0.0,
            hurt_time: 0,
            death_time: 0,
            swing: SwingState::default(),
            living_flags: 0,
            frozen_ticks: 0,
            sleeping_pos: None,
            left_handed: false,
            aggressive: false,
            held: [Stack::empty(), Stack::empty()],
            worn: [
                Stack::empty(),
                Stack::empty(),
                Stack::empty(),
                Stack::empty(),
            ],
            body_item: Stack::empty(),
            saddle_item: Stack::empty(),
            elytra: ElytraAnim::resting(),
            max_health: max_health.max(1.0),
            extra: MobExtra::for_key(key),
            was_on_ground: on_ground,
            omnidirectional_walk,
        }
    }

    pub(crate) fn set_old_rot(&mut self, y: f32, x: f32) {
        self.old_rot = (y, x);
    }

    pub(crate) fn turn_head(&mut self, y_head_rot: f32) {
        self.head_target = y_head_rot;
        self.head_steps = 3;
    }

    pub(crate) fn damaged(&mut self) {
        self.hurt_time = 10;
    }

    pub(crate) fn hurt(&mut self) {
        self.hurt_time = 10;
    }

    pub(crate) fn swing(&mut self, swing: Swing) {
        self.swing.start(swing);
    }

    pub(crate) fn turned_by_boat(&mut self, body: f32) {
        self.body_rot = body;
    }

    pub(crate) fn body_rots(&self) -> (f32, f32) {
        (self.body_rot_old, self.body_rot)
    }

    pub(crate) fn set_equipment(&mut self, slot: u8, stack: Stack) {
        match slot {
            play::EQUIPMENT_MAINHAND => self.held[0] = stack,
            play::EQUIPMENT_OFFHAND => self.held[1] = stack,
            play::EQUIPMENT_HEAD => self.worn[0] = stack,
            play::EQUIPMENT_CHEST => self.worn[1] = stack,
            play::EQUIPMENT_LEGS => self.worn[2] = stack,
            play::EQUIPMENT_FEET => self.worn[3] = stack,
            play::EQUIPMENT_BODY => self.body_item = stack,
            play::EQUIPMENT_SADDLE => self.saddle_item = stack,
            _ => {}
        }
    }

    pub(crate) fn entity_event(&mut self, event: u8) {
        // `IronGolem.handleEntityEvent(4)`: melee attack swing lasts 10 ticks.
        if event == 4
            && let MobExtra::IronGolem { attack_ticks } = &mut self.extra
        {
            *attack_ticks = 10;
        }
    }

    pub(crate) fn set_mob_flags(&mut self, b: i8) {
        self.left_handed = b & 2 != 0;
        self.aggressive = b & 4 != 0;
    }

    pub(crate) fn set_data(&mut self, f: &MobFields, field: u8, value: &DataValue, game_time: i64) {
        let is = |id: Option<u8>| id == Some(field);
        match value {
            DataValue::Byte(b) if is(f.living_flags) => self.living_flags = *b as u8,
            DataValue::Int(n) if is(f.ticks_frozen) => self.frozen_ticks = *n,
            DataValue::OptionalBlockPos(p) if is(f.sleeping_pos) => self.sleeping_pos = *p,
            DataValue::Int(dir) if is(f.creeper_swell_dir) => {
                if let MobExtra::Creeper { swell_dir, .. } = &mut self.extra {
                    *swell_dir = *dir;
                }
            }
            DataValue::Boolean(p) if is(f.creeper_powered) => {
                if let MobExtra::Creeper { powered, .. } = &mut self.extra {
                    *powered = *p;
                }
            }
            DataValue::Byte(w) if is(f.sheep_wool) => {
                if let MobExtra::Sheep {
                    colour, sheared, ..
                } = &mut self.extra
                {
                    *colour = (*w as u8) & 0x0F;
                    *sheared = (*w as u8) & 0x10 != 0;
                }
            }
            DataValue::Int(c) if is(f.wolf_collar) => {
                if let MobExtra::Wolf { collar, .. } = &mut self.extra {
                    *collar = (*c).clamp(0, 15) as u8;
                }
            }
            DataValue::Long(end) if is(f.wolf_anger) => {
                if let MobExtra::Wolf { angry, .. } = &mut self.extra {
                    *angry = *end > game_time;
                }
            }
            DataValue::Int(c) if is(f.cat_collar) => {
                if let MobExtra::Cat { collar, .. } = &mut self.extra {
                    *collar = (*c).clamp(0, 15) as u8;
                }
            }
            DataValue::BlockState(state) if is(f.enderman_carry) => {
                if let MobExtra::Enderman { carry, .. } = &mut self.extra {
                    *carry = (*state).max(0) as u32;
                }
            }
            DataValue::Boolean(c) if is(f.enderman_creepy) => {
                if let MobExtra::Enderman { creepy, .. } = &mut self.extra {
                    *creepy = *c;
                }
            }
            DataValue::Boolean(c) if is(f.ghast_charging) => {
                if let MobExtra::Ghast { charging } = &mut self.extra {
                    *charging = *c;
                }
            }
            DataValue::Byte(b) if is(f.snow_golem_pumpkin) => {
                if let MobExtra::SnowGolem { pumpkin } = &mut self.extra {
                    *pumpkin = (*b as u8) & 16 != 0;
                }
            }
            DataValue::Id(dir) if is(f.shulker_attach) => {
                if let MobExtra::Shulker { attach_face, .. } = &mut self.extra {
                    *attach_face = (*dir).clamp(0, 5) as u8;
                }
            }
            DataValue::Byte(p) if is(f.shulker_peek) => {
                if let MobExtra::Shulker { peek_target, .. } = &mut self.extra {
                    *peek_target = *p as u8;
                }
            }
            DataValue::Byte(c) if is(f.shulker_color) => {
                if let MobExtra::Shulker { colour, .. } = &mut self.extra {
                    let v = *c as u8;
                    *colour = (v < 16).then_some(v);
                }
            }
            DataValue::Byte(b) if is(f.bee_flags) => {
                if let MobExtra::Bee {
                    has_nectar,
                    has_stinger,
                    ..
                } = &mut self.extra
                {
                    let bits = *b as u8;
                    *has_stinger = bits & 4 == 0;
                    *has_nectar = bits & 8 != 0;
                }
            }
            DataValue::Long(end) if is(f.bee_anger) => {
                if let MobExtra::Bee { angry, .. } = &mut self.extra {
                    *angry = *end > game_time;
                }
            }
            DataValue::Int(s) if is(f.phantom_size) => {
                if let MobExtra::Phantom { size } = &mut self.extra {
                    *size = (*s).clamp(0, 64);
                }
            }
            DataValue::Int(inv) if is(f.wither_invuln) => {
                if let MobExtra::Wither { invuln } = &mut self.extra {
                    *invuln = (*inv).max(0);
                }
            }
            DataValue::Byte(b) if is(f.vex_flags) => {
                if let MobExtra::Vex { charging } = &mut self.extra {
                    *charging = (*b as u8) & 1 != 0;
                }
            }
            DataValue::Byte(s) if is(f.spell_casting) => {
                if let MobExtra::Illager { spellcasting } = &mut self.extra {
                    *spellcasting = *s != 0;
                }
            }
            DataValue::Int(v) if is(f.horse_variant) => {
                if let MobExtra::Horse { coat, markings } = &mut self.extra {
                    *coat = (*v & 0xFF) as u8;
                    *markings = ((*v >> 8) & 0xFF) as u8;
                }
            }
            DataValue::Int(v) if is(f.llama_variant) => {
                if let MobExtra::Chested { variant, .. } = &mut self.extra {
                    *variant = (*v).clamp(0, 3) as u8;
                }
            }
            DataValue::Boolean(c) if is(f.has_chest) => {
                if let MobExtra::Chested { has_chest, .. } = &mut self.extra {
                    *has_chest = *c;
                }
            }
            DataValue::Int(p) if is(f.pufferfish_puff) => {
                if let MobExtra::Pufferfish { puff } = &mut self.extra {
                    *puff = (*p).clamp(0, 2);
                }
            }
            DataValue::Int(t) if is(f.mooshroom_type) => {
                if let MobExtra::Mooshroom { brown } = &mut self.extra {
                    *brown = *t == 1;
                }
            }
            DataValue::VillagerData(v) if is(f.villager_data) => {
                if let MobExtra::Villager { data } = &mut self.extra {
                    *data = *v;
                }
            }
            _ => {}
        }
    }

    /// `LivingEntity.tick` + mob-specific visual ticks.
    pub(crate) fn tick(&mut self, e: &MobTickInput) {
        self.swing.tick();
        if self.hurt_time > 0 {
            self.hurt_time -= 1;
        }
        if e.health <= 0.0 && e.simulated {
            self.death_time += 1;
        }
        self.head_rot_old = self.head_rot;
        self.body_rot_old = self.body_rot;
        if self.head_steps > 0 {
            self.head_rot = mth::rot_lerp_f64(
                1.0 / f64::from(self.head_steps),
                f64::from(self.head_rot),
                f64::from(self.head_target),
            ) as f32;
            self.head_steps -= 1;
        }
        // `WalkAnimationState`: horizontal (or 3D for flyers/swimmers) speed.
        if e.passenger || e.health <= 0.0 {
            self.walk_speed_old = 0.0;
            self.walk_speed = 0.0;
            self.walk_position = 0.0;
        } else {
            let dx = e.position[0] - e.old_position[0];
            let dy = if self.omnidirectional_walk {
                e.position[1] - e.old_position[1]
            } else {
                0.0
            };
            let dz = e.position[2] - e.old_position[2];
            let distance = (dx * dx + dy * dy + dz * dz).sqrt() as f32;
            self.walk_speed_old = self.walk_speed;
            self.walk_speed += ((distance * 4.0).min(1.0) - self.walk_speed) * 0.4;
            self.walk_position += self.walk_speed;
        }
        // Body yaw tracks movement direction or swing direction, clamped within 50° of y_rot.
        let dx = e.position[0] - e.old_position[0];
        let dz = e.position[2] - e.old_position[2];
        let mut target = self.body_rot;
        if (dx * dx + dz * dz) as f32 > 0.002_500_000_2 {
            let way = mth::atan2(dz, dx) as f32 * 57.295776 - 90.0;
            let away = (mth::wrap_degrees(e.y_rot) - way).abs();
            target = if 95.0 < away && away < 265.0 {
                way - 180.0
            } else {
                way
            };
        }
        if self.swing.now > 0.0 {
            target = e.y_rot;
        }
        self.body_rot += mth::wrap_degrees(target - self.body_rot) * 0.3;
        let head = mth::wrap_degrees(e.y_rot - self.body_rot);
        if head.abs() > 50.0 {
            self.body_rot += head - head.signum() * 50.0;
        }
        unwrap(e.y_rot, &mut self.old_rot.0);
        unwrap(self.body_rot, &mut self.body_rot_old);
        unwrap(e.x_rot, &mut self.old_rot.1);
        unwrap(self.head_rot, &mut self.head_rot_old);

        self.elytra.tick(
            e.shared_flags & (1 << 7) != 0,
            e.pose == pose::CROUCHING,
            e.delta,
        );

        // Mob-specific ticks.
        match &mut self.extra {
            MobExtra::Creeper {
                swell,
                swell_old,
                swell_dir,
                ..
            } => {
                *swell_old = *swell;
                *swell = (*swell + *swell_dir).clamp(0, CREEPER_MAX_SWELL);
            }
            MobExtra::CubeMob {
                squish, squish_old, ..
            } => {
                *squish_old = *squish;
                *squish += (0.0 - *squish) * 0.5;
                if e.on_ground && !self.was_on_ground {
                    *squish = -0.5;
                } else if !e.on_ground && self.was_on_ground {
                    *squish = 1.0;
                }
                *squish *= 0.6;
            }
            MobExtra::Shulker {
                peek,
                peek_old,
                peek_target,
                ..
            } => {
                *peek_old = *peek;
                let target = f32::from(*peek_target) * 0.01;
                if *peek != target {
                    if *peek < target {
                        *peek = (*peek + 0.05).min(target);
                    } else {
                        *peek = (*peek - 0.05).max(target);
                    }
                }
            }
            MobExtra::IronGolem { attack_ticks } => {
                if *attack_ticks > 0 {
                    *attack_ticks -= 1;
                }
            }
            MobExtra::Strider { cold } => {
                *cold = e.suffocating;
            }
            MobExtra::Wolf { sitting, tame, .. } | MobExtra::Cat { sitting, tame, .. } => {
                *sitting = e.sitting;
                *tame = e.tame;
            }
            _ => {}
        }
        self.was_on_ground = e.on_ground;
    }

    /// Builds the render snapshot for a frame.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &self,
        scale: f32,
        health: f32,
        shared_flags: u8,
        saddled: bool,
        sees_invisible: bool,
        custom_name: Option<&Tag>,
        vehicle_body: Option<(f32, f32)>,
        cube_size: i32,
    ) -> MobRecord {
        let plain = custom_name.map(plain_text);
        let stripped = plain.as_deref().map(strip_formatting);
        let upside_down = matches!(stripped.as_deref(), Some("Dinnerbone" | "Grumm"));
        let mut extra = self.extra.clone();
        match &mut extra {
            MobExtra::Sheep { jeb, .. } => *jeb = plain.as_deref() == Some("jeb_"),
            // Read as it is drawn (`SlimeRenderer.extractRenderState`), not from the last
            // tick: a frozen or just added slime has not ticked.
            MobExtra::CubeMob { size, .. } => *size = cube_size.max(1),
            _ => {}
        }
        let invisible = shared_flags & (1 << 5) != 0;
        let shaking =
            self.frozen_ticks >= FULLY_FROZEN || matches!(extra, MobExtra::Strider { cold: true });
        MobRecord {
            body_rot: (self.body_rot_old, self.body_rot),
            head_rot: (self.head_rot_old, self.head_rot),
            rot_old: self.old_rot,
            walk_speed: (self.walk_speed_old, self.walk_speed),
            walk_position: self.walk_position,
            swing: (self.swing.old, self.swing.now),
            swing_off_hand: self.swing.current.is_some_and(|s| s.off_hand),
            hurt: self.hurt_time > 0 || self.death_time > 0,
            death_time: self.death_time,
            scale,
            health_ratio: (health / self.max_health).clamp(0.0, 1.0),
            upside_down,
            shaking,
            hidden: invisible && !sees_invisible,
            invisible,
            left_handed: self.left_handed,
            aggressive: self.aggressive,
            saddled,
            held: self.held.clone(),
            worn: self.worn.clone(),
            body_item: self.body_item.clone(),
            elytra: self.elytra,
            vehicle_body,
            extra,
        }
    }
}

/// Keeps `old` within 180° of `now` so linear interpolation takes the short arc.
fn unwrap(now: f32, old: &mut f32) {
    while now - *old < -180.0 {
        *old -= 360.0;
    }
    while now - *old >= 180.0 {
        *old += 360.0;
    }
}

/// Flattens an NBT text component into its plain string (`Component.getString`).
pub(crate) fn plain_text(tag: &Tag) -> String {
    let mut out = String::new();
    collect_text(tag, &mut out);
    out
}

fn collect_text(tag: &Tag, out: &mut String) {
    match tag {
        Tag::String(s) => out.push_str(s),
        Tag::Compound(c) => {
            if let Some(s) = c.string("text") {
                out.push_str(s);
            }
            for child in c.list("extra") {
                collect_text(child, out);
            }
        }
        Tag::List(items) => {
            for child in items {
                collect_text(child, out);
            }
        }
        _ => {}
    }
}

/// Removes legacy `§x` formatting codes (`ChatFormatting.stripFormatting`).
fn strip_formatting(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            let _ = chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> MobTickInput {
        MobTickInput {
            position: [0.0; 3],
            old_position: [0.0; 3],
            delta: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            on_ground: true,
            pose: pose::STANDING,
            shared_flags: 0,
            health: 20.0,
            passenger: false,
            simulated: true,
            suffocating: false,
            tame: false,
            sitting: false,
        }
    }

    #[test]
    fn mob_sim_updates_walk_head_hurt_death_and_dinnerbone() {
        let mut sim = MobSim::new("minecraft:zombie", (0.0, 0.0), 0.0, 20.0, true);
        sim.turn_head(90.0);
        sim.damaged();
        let mut input = base_input();
        input.position = [0.25, 0.0, 0.0];
        sim.tick(&input);
        assert_eq!(sim.hurt_time, 9);
        assert!(sim.walk_speed > 0.0 && sim.walk_position > 0.0);
        assert!((sim.head_rot - 30.0).abs() < 1e-4);

        let name = Tag::String("§aDinnerbone".to_owned());
        let rec = sim.record(1.0, 20.0, 0, false, false, Some(&name), None, 1);
        assert!(rec.upside_down);
        assert!(rec.hurt);

        input.health = 0.0;
        sim.tick(&input);
        assert_eq!(sim.death_time, 1);
    }

    #[test]
    fn mob_extras_tick_creeper_sheep_shulker_golem_and_slime() {
        // Creeper swell advances and clamps at 30.
        let mut creeper = MobSim::new("minecraft:creeper", (0.0, 0.0), 0.0, 20.0, true);
        let fields = MobFields {
            creeper_swell_dir: Some(16),
            creeper_powered: Some(17),
            ..MobFields::default()
        };
        creeper.set_data(&fields, 16, &DataValue::Int(1), 0);
        creeper.set_data(&fields, 17, &DataValue::Boolean(true), 0);
        for _ in 0..35 {
            creeper.tick(&base_input());
        }
        assert!(matches!(
            creeper.extra,
            MobExtra::Creeper {
                swell: 30,
                powered: true,
                ..
            }
        ));

        // Sheep wool colour, sheared flag, and `jeb_` rainbow name.
        let mut sheep = MobSim::new("minecraft:sheep", (0.0, 0.0), 0.0, 8.0, true);
        let sf = MobFields {
            sheep_wool: Some(17),
            ..MobFields::default()
        };
        sheep.set_data(&sf, 17, &DataValue::Byte(0x10 | 14), 0); // sheared red
        let jeb = Tag::String("jeb_".to_owned());
        let rec = sheep.record(1.0, 8.0, 0, false, false, Some(&jeb), None, 1);
        assert!(matches!(
            rec.extra,
            MobExtra::Sheep {
                colour: 14,
                sheared: true,
                jeb: true
            }
        ));

        // Shulker peek eases toward target by 0.05 per tick.
        let mut shulker = MobSim::new("minecraft:shulker", (0.0, 0.0), 0.0, 30.0, true);
        let shf = MobFields {
            shulker_peek: Some(17),
            ..MobFields::default()
        };
        shulker.set_data(&shf, 17, &DataValue::Byte(30), 0);
        shulker.tick(&base_input());
        assert!(matches!(
            shulker.extra,
            MobExtra::Shulker { peek, .. } if (peek - 0.05).abs() < 1e-6
        ));

        // Iron golem attack event lasts 10 ticks.
        let mut golem = MobSim::new("minecraft:iron_golem", (0.0, 0.0), 0.0, 100.0, true);
        golem.entity_event(4);
        golem.tick(&base_input());
        assert!(matches!(
            golem.extra,
            MobExtra::IronGolem { attack_ticks: 9 }
        ));

        // Slime landing triggers negative squish.
        let mut slime = MobSim::new("minecraft:slime", (0.0, 0.0), 0.0, 16.0, false);
        let mut inp = base_input();
        inp.on_ground = true;
        slime.tick(&inp);
        assert!(matches!(
            slime.extra,
            MobExtra::CubeMob { squish, .. } if squish < 0.0
        ));
        // Its size is the entity's when drawn, ticked or not.
        assert!(matches!(
            slime
                .record(1.0, 16.0, 0, false, false, None, None, 4)
                .extra,
            MobExtra::CubeMob { size: 4, .. }
        ));
    }
}
