//! Client-side animation and render state for living mobs (every `LivingEntity` that is
//! neither an avatar nor an armour stand).
//!
//! Tracks the subset of `LivingEntity.tick` / `aiStep` that drives drawing — body and head
//! yaw smoothing, `WalkAnimationState`, hurt flash, death fall, hand swing, worn and held
//! equipment, and mob-specific synched fields, `AnimationState`s, and procedural animation
//! timers.

use std::f32::consts::PI;

use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::play::{self, DataValue};

use crate::avatar::{ElytraAnim, Swing, SwingState};
use crate::entity::pose;
use crate::item::Stack;

/// Ticks in powder snow after which a living entity shakes (`Entity.TICKS_REQUIRED_TO_FREEZE`).
const FULLY_FROZEN: i32 = 140;
/// `Entity.FLAG_SPRINTING`, as a bit of the shared flags.
const SPRINTING: u8 = 1 << 3;
/// `Creeper.MAX_SWELL`.
const CREEPER_MAX_SWELL: i32 = 30;

/// Vanilla `net.minecraft.world.entity.AnimationState`: a single start tick, or
/// `i32::MIN` when stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationState {
    pub start_tick: i32,
}

impl Default for AnimationState {
    fn default() -> Self {
        AnimationState::STOPPED
    }
}

impl AnimationState {
    pub const STOPPED: AnimationState = AnimationState {
        start_tick: i32::MIN,
    };

    #[inline]
    pub fn is_started(self) -> bool {
        self.start_tick != i32::MIN
    }

    #[inline]
    pub fn start(&mut self, tick_count: i32) {
        self.start_tick = tick_count;
    }

    #[inline]
    pub fn start_if_stopped(&mut self, tick_count: i32) {
        if !self.is_started() {
            self.start(tick_count);
        }
    }

    #[inline]
    pub fn stop(&mut self) {
        self.start_tick = i32::MIN;
    }

    #[inline]
    pub fn animate_when(&mut self, condition: bool, tick_count: i32) {
        if condition {
            self.start_if_stopped(tick_count);
        } else {
            self.stop();
        }
    }

    #[inline]
    pub fn fast_forward(&mut self, ticks: i32, time_scale: f32) {
        if self.is_started() {
            self.start_tick = self
                .start_tick
                .wrapping_sub((ticks as f32 * time_scale) as i32);
        }
    }
}

/// Vanilla `net.minecraft.world.entity.BinaryAnimator` (used by `Axolotl`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinaryAnimator {
    pub duration: i32,
    pub ticks: i32,
    pub ticks_old: i32,
}

impl BinaryAnimator {
    pub const fn new(duration: i32) -> BinaryAnimator {
        BinaryAnimator {
            duration,
            ticks: 0,
            ticks_old: 0,
        }
    }

    pub fn tick(&mut self, active: bool) {
        self.ticks_old = self.ticks;
        if active {
            if self.ticks < self.duration {
                self.ticks += 1;
            }
        } else if self.ticks > 0 {
            self.ticks -= 1;
        }
    }

    /// `BinaryAnimator.getFactor` with `EasingType.IN_OUT_SINE`.
    pub fn factor_in_out_sine(self, partial: f32) -> f32 {
        let x = mth::lerp(partial, self.ticks_old as f32, self.ticks as f32) / self.duration as f32;
        -(mth::cos(f64::from(PI * x)) - 1.0) / 2.0
    }
}

/// Vanilla `DragonFlightHistory`: 64-entry ring buffer of `(y, y_rot)` samples.
#[derive(Debug, Clone, PartialEq)]
pub struct DragonFlightHistory {
    samples: [(f64, f32); 64],
    head: i32,
}

impl Default for DragonFlightHistory {
    fn default() -> Self {
        DragonFlightHistory {
            samples: [(0.0, 0.0); 64],
            head: -1,
        }
    }
}

impl DragonFlightHistory {
    pub fn record(&mut self, y: f64, y_rot: f32) {
        let sample = (y, y_rot);
        if self.head < 0 {
            self.samples.fill(sample);
        }
        self.head = if self.head + 1 == 64 {
            0
        } else {
            self.head + 1
        };
        self.samples[self.head as usize] = sample;
    }

    pub fn get(&self, delay: i32) -> (f64, f32) {
        let idx = (self.head.wrapping_sub(delay) & 63) as usize;
        self.samples[idx]
    }

    pub fn get_lerped(&self, delay: i32, partial: f32) -> (f64, f32) {
        let old = self.get(delay + 1);
        let cur = self.get(delay);
        (
            mth::lerp_f64(f64::from(partial), old.0, cur.0),
            mth::rot_lerp(partial, old.1, cur.1),
        )
    }
}

/// The ender dragon's parts (`EnderDragon.subEntities`), in their order: name, width
/// and height (`EnderDragon`'s constructor, EnderDragon.java:93-101). A part's box is
/// its size around where it is (`EntityDimensions.scalable`).
pub const DRAGON_PARTS: [(&str, f32, f32); 8] = [
    ("head", 1.0, 1.0),
    ("neck", 3.0, 3.0),
    ("body", 5.0, 3.0),
    ("tail", 2.0, 2.0),
    ("tail", 2.0, 2.0),
    ("tail", 2.0, 2.0),
    ("wing", 4.0, 2.0),
    ("wing", 4.0, 2.0),
];

/// `EntityDimensions.makeBoundingBox` of part `i` at `p`.
pub fn dragon_part_box(i: usize, p: [f64; 3]) -> crate::shape::Aabb {
    let (_, w, h) = DRAGON_PARTS[i];
    let half = f64::from(w / 2.0);
    crate::shape::Aabb {
        min: [p[0] - half, p[1], p[2] - half],
        max: [p[0] + half, p[1] + f64::from(h), p[2] + half],
    }
}

/// The parts' placing at the end of `EnderDragon.aiStep` (EnderDragon.java:251-312,
/// `tickPart`), as the client does it: around the dragon by its yaw (already wrapped),
/// tilted by how it climbed five to ten ticks ago, the head raised by the last five
/// ticks' climb (lowered by one while sitting), the tail following the flight history.
/// `yRotA` only turns on the server, so the client's head and neck turn with the yaw.
fn place_dragon_parts(
    parts: &mut [[f64; 3]; 8],
    position: [f64; 3],
    y_rot: f32,
    history: &DragonFlightHistory,
    sitting: bool,
) {
    let mut tick_part = |i: usize, x: f32, y: f64, z: f32| {
        parts[i] = [
            position[0] + f64::from(x),
            position[1] + y,
            position[2] + f64::from(z),
        ];
    };
    let tilt = (history.get(5).0 - history.get(10).0) as f32 * 10.0 * 0.017453292;
    let cc_tilt = mth::cos(f64::from(tilt));
    let ss_tilt = mth::sin(f64::from(tilt));
    let rot1 = y_rot * 0.017453292;
    let ss1 = mth::sin(f64::from(rot1));
    let cc1 = mth::cos(f64::from(rot1));
    tick_part(2, ss1 * 0.5, 0.0, -cc1 * 0.5);
    tick_part(6, cc1 * 4.5, 2.0, ss1 * 4.5);
    tick_part(7, cc1 * -4.5, 2.0, ss1 * -4.5);
    let y_rot_a = 0.0_f32;
    let ss2 = mth::sin(f64::from(y_rot * 0.017453292 - y_rot_a * 0.01));
    let cc2 = mth::cos(f64::from(y_rot * 0.017453292 - y_rot_a * 0.01));
    // `getHeadYOffset`.
    let y_offset = if sitting {
        -1.0
    } else {
        (history.get(5).0 - history.get(0).0) as f32
    };
    tick_part(
        0,
        ss2 * 6.5 * cc_tilt,
        f64::from(y_offset + ss_tilt * 6.5),
        -cc2 * 6.5 * cc_tilt,
    );
    tick_part(
        1,
        ss2 * 5.5 * cc_tilt,
        f64::from(y_offset + ss_tilt * 5.5),
        -cc2 * 5.5 * cc_tilt,
    );
    let p1 = history.get(5);
    for i in 0..3 {
        let p0 = history.get(12 + i as i32 * 2);
        // `rotWrap`.
        let wrap = mth::wrap_degrees_f64(f64::from(p0.1 - p1.1)) as f32;
        let rot = y_rot * 0.017453292 + wrap * 0.017453292;
        let ss = mth::sin(f64::from(rot));
        let cc = mth::cos(f64::from(rot));
        let dd = (i + 1) as f32 * 2.0;
        tick_part(
            3 + i,
            -(ss1 * 1.5 + ss * dd) * cc_tilt,
            p0.0 - p1.0 - f64::from((dd + 1.5) * ss_tilt) + 1.5,
            (cc1 * 1.5 + cc * dd) * cc_tilt,
        );
    }
}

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
    pub wither_target_b: Option<u8>,
    pub wither_target_c: Option<u8>,
    pub vex_flags: Option<u8>,
    pub spell_casting: Option<u8>,
    pub horse_variant: Option<u8>,
    pub llama_variant: Option<u8>,
    pub has_chest: Option<u8>,
    pub pufferfish_puff: Option<u8>,
    pub mooshroom_type: Option<u8>,
    pub villager_data: Option<u8>,
    pub warden_anger: Option<u8>,
    pub camel_dash: Option<u8>,
    pub camel_pose_tick: Option<u8>,
    pub bat_flags: Option<u8>,
    pub armadillo_state: Option<u8>,
    pub copper_golem_state: Option<u8>,
    pub copper_golem_weather: Option<u8>,
    pub creaking_can_move: Option<u8>,
    pub creaking_active: Option<u8>,
    pub creaking_tearing_down: Option<u8>,
    pub creaking_home_pos: Option<u8>,
    pub sniffer_state: Option<u8>,
    pub axolotl_playing_dead: Option<u8>,
    pub fox_flags: Option<u8>,
    pub allay_dancing: Option<u8>,
    pub guardian_moving: Option<u8>,
    pub guardian_attack_target: Option<u8>,
    pub dragon_phase: Option<u8>,
    pub turtle_has_egg: Option<u8>,
    pub turtle_laying_egg: Option<u8>,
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
            wither_target_b: d.field("WitherBoss.DATA_TARGET_B"),
            wither_target_c: d.field("WitherBoss.DATA_TARGET_C"),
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
            warden_anger: d.field("Warden.CLIENT_ANGER_LEVEL"),
            camel_dash: d.field("Camel.DASH"),
            camel_pose_tick: d.field("Camel.LAST_POSE_CHANGE_TICK"),
            bat_flags: d.field("Bat.DATA_ID_FLAGS"),
            armadillo_state: d.field("Armadillo.ARMADILLO_STATE"),
            copper_golem_state: d.field("CopperGolem.COPPER_GOLEM_STATE"),
            copper_golem_weather: d.field("CopperGolem.DATA_WEATHER_STATE"),
            creaking_can_move: d.field("Creaking.CAN_MOVE"),
            creaking_active: d.field("Creaking.IS_ACTIVE"),
            creaking_tearing_down: d.field("Creaking.IS_TEARING_DOWN"),
            creaking_home_pos: d.field("Creaking.HOME_POS"),
            sniffer_state: d.field("Sniffer.DATA_STATE"),
            axolotl_playing_dead: d.field("Axolotl.DATA_PLAYING_DEAD"),
            fox_flags: d.field("Fox.DATA_FLAGS_ID"),
            allay_dancing: d.field("Allay.DATA_DANCING"),
            guardian_moving: d.field("Guardian.DATA_ID_MOVING"),
            guardian_attack_target: d.field("Guardian.DATA_ID_ATTACK_TARGET"),
            dragon_phase: d.field("EnderDragon.DATA_PHASE"),
            turtle_has_egg: d.field("Turtle.HAS_EGG"),
            turtle_laying_egg: d.field("Turtle.LAYING_EGG"),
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
        crouching: bool,
        sprinting: bool,
    },
    Ocelot {
        crouching: bool,
        sprinting: bool,
    },
    /// How its wings beat: only off the ground (`Chicken.aiStep`).
    Chicken {
        flap: (f32, f32),
        flap_speed: (f32, f32),
        flapping: f32,
    },
    /// A squid's stroke (`Squid.aiStep`), and how its body is tilted and rolled (degrees);
    /// each as of the tick before and this one.
    Squid {
        stroke: f32,
        stroke_speed: f32,
        tentacles: (f32, f32),
        roll_speed: f32,
        tilt: (f32, f32),
        roll: (f32, f32),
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
        /// Standing still on the ground (`BeeRenderState.isOnGround`).
        landed: bool,
    },
    Phantom {
        size: i32,
    },
    Wither {
        invuln: i32,
        target_b: i32,
        target_c: i32,
        head_x_rot: [f32; 2],
        head_y_rot: [f32; 2],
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
    Frog {
        jump: AnimationState,
        croak: AnimationState,
        tongue: AnimationState,
        swim_idle: AnimationState,
        in_water: bool,
    },
    Warden {
        attack: AnimationState,
        sonic_boom: AnimationState,
        digging: AnimationState,
        emerge: AnimationState,
        roar: AnimationState,
        sniff: AnimationState,
        tendril: i32,
        tendril_old: i32,
        heart: i32,
        heart_old: i32,
        anger: i32,
    },
    Camel {
        sit: AnimationState,
        sit_pose: AnimationState,
        sit_up: AnimationState,
        idle: AnimationState,
        dash: AnimationState,
        dashing: bool,
        dash_cooldown: i32,
        last_pose_change_tick: i64,
        idle_timeout: i32,
    },
    Bat {
        fly: AnimationState,
        rest: AnimationState,
        resting: bool,
    },
    Armadillo {
        roll_out: AnimationState,
        roll_up: AnimationState,
        peek: AnimationState,
        /// `ArmadilloState` ordinal: 0 IDLE, 1 ROLLING, 2 SCARED, 3 UNROLLING.
        state: u8,
        in_state_ticks: i64,
        peek_received: bool,
        hiding_in_shell: bool,
    },
    Breeze {
        idle: AnimationState,
        shoot: AnimationState,
        slide: AnimationState,
        slide_back: AnimationState,
        inhale: AnimationState,
        long_jump: AnimationState,
    },
    CopperGolem {
        idle: AnimationState,
        get_item: AnimationState,
        get_no_item: AnimationState,
        drop_item: AnimationState,
        drop_no_item: AnimationState,
        /// `CopperGolemState`: 0 IDLE, 1 GETTING_ITEM, 2 GETTING_NO_ITEM, 3 DROPPING_ITEM, 4 DROPPING_NO_ITEM.
        state: u8,
        /// `WeatherState`: 0 UNAFFECTED, 1 EXPOSED, 2 WEATHERED, 3 OXIDIZED.
        weather: u8,
        idle_start_tick: i32,
    },
    Creaking {
        attack: AnimationState,
        invulnerable: AnimationState,
        death: AnimationState,
        can_move: bool,
        active: bool,
        tearing_down: bool,
        heart_bound: bool,
        attack_ticks: i32,
        invuln_ticks: i32,
        eyes_glowing: bool,
        next_flicker_time: i32,
    },
    Rabbit {
        hop: AnimationState,
        idle_head_tilt: AnimationState,
        jump_ticks: i32,
        jump_duration: i32,
        idle_timeout: i32,
    },
    Sniffer {
        digging: AnimationState,
        sniffing: AnimationState,
        rising: AnimationState,
        feeling_happy: AnimationState,
        scenting: AnimationState,
        /// `Sniffer.State`: 0 IDLING, 1 FEELING_HAPPY, 2 SCENTING, 3 SNIFFING, 4 SEARCHING, 5 DIGGING, 6 RISING.
        state: u8,
    },
    Axolotl {
        playing_dead: bool,
        playing_dead_anim: BinaryAnimator,
        in_water_anim: BinaryAnimator,
        on_ground_anim: BinaryAnimator,
        moving_anim: BinaryAnimator,
        baby_swim: AnimationState,
        baby_walk: AnimationState,
        baby_walk_underwater: AnimationState,
        baby_idle_ground: AnimationState,
        baby_idle_water_ground: AnimationState,
        baby_idle_water: AnimationState,
        baby_play_dead: AnimationState,
    },
    Fox {
        /// `Fox.DATA_FLAGS_ID` bitmask (1 sitting, 4 crouching, 8 interested, 16 pouncing, 32 sleeping, 64 faceplanted).
        flags: u8,
        interested_angle: f32,
        interested_angle_old: f32,
        crouch_amount: f32,
        crouch_amount_old: f32,
    },
    Allay {
        dancing: bool,
        dancing_ticks: f32,
        holding_ticks: f32,
        holding_ticks_old: f32,
        spinning_ticks: f32,
        spinning_ticks_old: f32,
    },
    Dolphin {
        moving: bool,
    },
    Guardian {
        elder: bool,
        moving: bool,
        attack_target: i32,
        tail: f32,
        tail_old: f32,
        tail_speed: f32,
        spikes: f32,
        spikes_old: f32,
        attack_time: i32,
        eye_pos: [f64; 3],
        look_dir: [f64; 3],
        look_at: Option<[f64; 3]>,
    },
    EnderDragon {
        phase: i32,
        flap_time: f32,
        flap_time_old: f32,
        dragon_death_time: i32,
        flight_history: Box<DragonFlightHistory>,
        /// Where its parts are (`EnderDragonPart`s, in [`DRAGON_PARTS`]' order): at the
        /// origin, where `Entity`'s constructor puts them, until the dragon's first
        /// `aiStep` with its AI on and alive places them.
        parts: Box<[[f64; 3]; 8]>,
    },
    Parrot {
        flap: f32,
        flap_old: f32,
        flap_speed: f32,
        flap_speed_old: f32,
        flapping: f32,
        sitting: bool,
        flying: bool,
        party: bool,
    },
    Turtle {
        has_egg: bool,
        laying_egg: bool,
        on_land: bool,
    },
}

impl MobExtra {
    /// Default mob-specific state for an entity type key (`minecraft:<name>`).
    pub fn for_key(key: &str) -> MobExtra {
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
                crouching: false,
                sprinting: false,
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
                landed: false,
            },
            "minecraft:ocelot" => MobExtra::Ocelot {
                crouching: false,
                sprinting: false,
            },
            "minecraft:chicken" => MobExtra::Chicken {
                flap: (0.0, 0.0),
                flap_speed: (0.0, 0.0),
                flapping: 1.0,
            },
            "minecraft:squid" | "minecraft:glow_squid" => MobExtra::Squid {
                stroke: 0.0,
                stroke_speed: 0.2,
                tentacles: (0.0, 0.0),
                roll_speed: 0.0,
                tilt: (0.0, 0.0),
                roll: (0.0, 0.0),
            },
            "minecraft:phantom" => MobExtra::Phantom { size: 0 },
            "minecraft:wither" => MobExtra::Wither {
                invuln: 0,
                target_b: 0,
                target_c: 0,
                head_x_rot: [0.0; 2],
                head_y_rot: [0.0; 2],
            },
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
            "minecraft:frog" => MobExtra::Frog {
                jump: AnimationState::STOPPED,
                croak: AnimationState::STOPPED,
                tongue: AnimationState::STOPPED,
                swim_idle: AnimationState::STOPPED,
                in_water: false,
            },
            "minecraft:warden" => MobExtra::Warden {
                attack: AnimationState::STOPPED,
                sonic_boom: AnimationState::STOPPED,
                digging: AnimationState::STOPPED,
                emerge: AnimationState::STOPPED,
                roar: AnimationState::STOPPED,
                sniff: AnimationState::STOPPED,
                tendril: 0,
                tendril_old: 0,
                heart: 0,
                heart_old: 0,
                anger: 0,
            },
            "minecraft:camel" | "minecraft:camel_husk" => MobExtra::Camel {
                sit: AnimationState::STOPPED,
                sit_pose: AnimationState::STOPPED,
                sit_up: AnimationState::STOPPED,
                idle: AnimationState::STOPPED,
                dash: AnimationState::STOPPED,
                dashing: false,
                dash_cooldown: 0,
                last_pose_change_tick: 0,
                idle_timeout: 0,
            },
            "minecraft:bat" => MobExtra::Bat {
                fly: AnimationState::STOPPED,
                rest: AnimationState::STOPPED,
                resting: false,
            },
            "minecraft:armadillo" => MobExtra::Armadillo {
                roll_out: AnimationState::STOPPED,
                roll_up: AnimationState::STOPPED,
                peek: AnimationState::STOPPED,
                state: 0,
                in_state_ticks: 0,
                peek_received: false,
                hiding_in_shell: false,
            },
            "minecraft:breeze" => MobExtra::Breeze {
                idle: AnimationState::STOPPED,
                shoot: AnimationState::STOPPED,
                slide: AnimationState::STOPPED,
                slide_back: AnimationState::STOPPED,
                inhale: AnimationState::STOPPED,
                long_jump: AnimationState::STOPPED,
            },
            "minecraft:copper_golem" => MobExtra::CopperGolem {
                idle: AnimationState::STOPPED,
                get_item: AnimationState::STOPPED,
                get_no_item: AnimationState::STOPPED,
                drop_item: AnimationState::STOPPED,
                drop_no_item: AnimationState::STOPPED,
                state: 0,
                weather: 0,
                idle_start_tick: 0,
            },
            "minecraft:creaking" => MobExtra::Creaking {
                attack: AnimationState::STOPPED,
                invulnerable: AnimationState::STOPPED,
                death: AnimationState::STOPPED,
                can_move: true,
                active: false,
                tearing_down: false,
                heart_bound: false,
                attack_ticks: 0,
                invuln_ticks: 0,
                eyes_glowing: false,
                next_flicker_time: 0,
            },
            "minecraft:rabbit" => MobExtra::Rabbit {
                hop: AnimationState::STOPPED,
                idle_head_tilt: AnimationState::STOPPED,
                jump_ticks: 0,
                jump_duration: 0,
                idle_timeout: 180,
            },
            "minecraft:sniffer" => MobExtra::Sniffer {
                digging: AnimationState::STOPPED,
                sniffing: AnimationState::STOPPED,
                rising: AnimationState::STOPPED,
                feeling_happy: AnimationState::STOPPED,
                scenting: AnimationState::STOPPED,
                state: 0,
            },
            "minecraft:axolotl" => MobExtra::Axolotl {
                playing_dead: false,
                playing_dead_anim: BinaryAnimator::new(10),
                in_water_anim: BinaryAnimator::new(10),
                on_ground_anim: BinaryAnimator::new(10),
                moving_anim: BinaryAnimator::new(10),
                baby_swim: AnimationState::STOPPED,
                baby_walk: AnimationState::STOPPED,
                baby_walk_underwater: AnimationState::STOPPED,
                baby_idle_ground: AnimationState::STOPPED,
                baby_idle_water_ground: AnimationState::STOPPED,
                baby_idle_water: AnimationState::STOPPED,
                baby_play_dead: AnimationState::STOPPED,
            },
            "minecraft:fox" => MobExtra::Fox {
                flags: 0,
                interested_angle: 0.0,
                interested_angle_old: 0.0,
                crouch_amount: 0.0,
                crouch_amount_old: 0.0,
            },
            "minecraft:allay" => MobExtra::Allay {
                dancing: false,
                dancing_ticks: 0.0,
                holding_ticks: 0.0,
                holding_ticks_old: 0.0,
                spinning_ticks: 0.0,
                spinning_ticks_old: 0.0,
            },
            "minecraft:dolphin" => MobExtra::Dolphin { moving: false },
            "minecraft:guardian" => MobExtra::Guardian {
                elder: false,
                moving: false,
                attack_target: 0,
                tail: 0.0,
                tail_old: 0.0,
                tail_speed: 0.0,
                spikes: 0.0,
                spikes_old: 0.0,
                attack_time: 0,
                eye_pos: [0.0; 3],
                look_dir: [0.0, 0.0, 1.0],
                look_at: None,
            },
            "minecraft:elder_guardian" => MobExtra::Guardian {
                elder: true,
                moving: false,
                attack_target: 0,
                tail: 0.0,
                tail_old: 0.0,
                tail_speed: 0.0,
                spikes: 0.0,
                spikes_old: 0.0,
                attack_time: 0,
                eye_pos: [0.0; 3],
                look_dir: [0.0, 0.0, 1.0],
                look_at: None,
            },
            "minecraft:ender_dragon" => MobExtra::EnderDragon {
                phase: 10, // HOVERING
                flap_time: 0.0,
                flap_time_old: 0.0,
                dragon_death_time: 0,
                flight_history: Box::default(),
                parts: Box::new([[0.0; 3]; 8]),
            },
            "minecraft:parrot" => MobExtra::Parrot {
                flap: 0.0,
                flap_old: 0.0,
                flap_speed: 0.0,
                flap_speed_old: 0.0,
                flapping: 1.0,
                sitting: false,
                flying: false,
                party: false,
            },
            "minecraft:turtle" => MobExtra::Turtle {
                has_egg: false,
                laying_egg: false,
                on_land: false,
            },
            _ => MobExtra::None,
        }
    }
}

/// Whose `createBodyControl` a mob has, where that isn't told by its [`MobExtra`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyControl {
    Mob,
    /// Turned as a whole while anything rides it.
    HappyGhast,
    /// Its head goes where its body was.
    Phantom,
    /// Never turned.
    Shulker,
    /// A silverfish or endermite, whose body is turned the mob's way before each tick.
    Crawler,
}

/// `BodyRotationControl`.
#[derive(Debug, Clone, Copy)]
struct Turning {
    control: BodyControl,
    /// `getMaxHeadYRot`: how far the head turns from the body.
    most: f32,
    /// `lastStableYHeadRot` and `headStableTime`.
    stable_head: f32,
    stable_ticks: i32,
}

impl Turning {
    fn of(key: &str) -> Turning {
        Turning {
            control: match key {
                "minecraft:happy_ghast" => BodyControl::HappyGhast,
                "minecraft:phantom" => BodyControl::Phantom,
                "minecraft:shulker" => BodyControl::Shulker,
                "minecraft:silverfish" | "minecraft:endermite" => BodyControl::Crawler,
                _ => BodyControl::Mob,
            },
            most: match key {
                "minecraft:sniffer" => 50.0,
                "minecraft:ravager" => 45.0,
                "minecraft:armadillo" => 32.0,
                "minecraft:camel" | "minecraft:camel_husk" | "minecraft:breeze" => 30.0,
                "minecraft:goat" => 15.0,
                "minecraft:frog" => 5.0,
                "minecraft:axolotl" | "minecraft:dolphin" => 1.0,
                _ => 75.0,
            },
            stable_head: 0.0,
            stable_ticks: 0,
        }
    }
}

/// Client-side per-tick simulation state of a living mob.
#[derive(Debug, Clone)]
pub(crate) struct MobSim {
    turning: Turning,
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
    in_water: bool,
    ridden: bool,
    omnidirectional_walk: bool,
    rng: u64,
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
    pub in_water: bool,
    pub baby: bool,
    pub no_ai: bool,
    pub scale: f32,
    pub eye_height: f32,
    pub tick_count: i32,
    pub game_time: i64,
    pub pose: i32,
    pub shared_flags: u8,
    pub health: f32,
    pub passenger: bool,
    /// `isVehicle`, and whether the first of its passengers is a mob.
    pub carries: bool,
    pub carries_mob: bool,
    pub simulated: bool,
    pub suffocating: bool,
    pub tame: bool,
    pub sitting: bool,
    pub camera_eye: [f64; 3],
    pub guardian_target_eye: Option<[f64; 3]>,
    pub wither_targets: [Option<[f64; 3]>; 2],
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
    pub in_water: bool,
    /// Something rides it (`isVehicle`).
    pub ridden: bool,
    pub extra: MobExtra,
}

impl MobSim {
    pub(crate) fn new(
        key: &str,
        rot: (f32, f32),
        head_rot: f32,
        max_health: f32,
        on_ground: bool,
        seed: u64,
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
        let mut rng = seed ^ 0x9E37_79B9_7F4A_7C15;
        let mut extra = MobExtra::for_key(key);
        match &mut extra {
            MobExtra::Guardian { tail, tail_old, .. } => {
                let init = lcg_f32(&mut rng);
                *tail = init;
                *tail_old = init;
            }
            MobExtra::Rabbit { idle_timeout, .. } => {
                *idle_timeout = lcg_range(&mut rng, 40) + 180;
            }
            MobExtra::Squid { stroke_speed, .. } => {
                *stroke_speed = 1.0 / (lcg_f32(&mut rng) + 1.0) * 0.2;
            }
            _ => {}
        }
        let turning = Turning::of(key);
        // (`Shulker.recreateFromPacket`.)
        let body_rot = if turning.control == BodyControl::Shulker {
            0.0
        } else {
            head_rot
        };
        MobSim {
            turning,
            old_rot: rot,
            body_rot,
            body_rot_old: body_rot,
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
            extra,
            was_on_ground: on_ground,
            in_water: false,
            ridden: false,
            omnidirectional_walk,
            rng,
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

    /// Target entity ids needed by `WitherBoss` side heads (`[target_b, target_c]`).
    pub(crate) fn wither_targets(&self) -> Option<[i32; 2]> {
        match self.extra {
            MobExtra::Wither {
                target_b, target_c, ..
            } => Some([target_b, target_c]),
            _ => None,
        }
    }

    /// Where an ender dragon's parts are, in [`DRAGON_PARTS`]' order.
    pub(crate) fn dragon_parts(&self) -> Option<&[[f64; 3]; 8]> {
        match &self.extra {
            MobExtra::EnderDragon { parts, .. } => Some(parts),
            _ => None,
        }
    }

    /// Puts an ender dragon's parts where a test wants them.
    #[cfg(test)]
    pub(crate) fn set_dragon_parts(&mut self, placed: [[f64; 3]; 8]) {
        if let MobExtra::EnderDragon { parts, .. } = &mut self.extra {
            **parts = placed;
        }
    }

    /// Active laser target id for `Guardian` / `ElderGuardian`, if non-zero.
    pub(crate) fn guardian_target(&self) -> Option<i32> {
        match self.extra {
            MobExtra::Guardian { attack_target, .. } if attack_target != 0 => Some(attack_target),
            _ => None,
        }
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

    pub(crate) fn entity_event(&mut self, event: u8, tick_count: i32) {
        match (&mut self.extra, event) {
            // `IronGolem.handleEntityEvent(4)`: melee attack swing lasts 10 ticks.
            (MobExtra::IronGolem { attack_ticks }, 4) => *attack_ticks = 10,
            // `Warden.handleEntityEvent`: 4 attack, 61 tendril shiver, 62 sonic boom.
            (MobExtra::Warden { roar, attack, .. }, 4) => {
                roar.stop();
                attack.start(tick_count);
            }
            (MobExtra::Warden { tendril, .. }, 61) => *tendril = 10,
            (MobExtra::Warden { sonic_boom, .. }, 62) => sonic_boom.start(tick_count),
            // `Armadillo.handleEntityEvent(64)`: peek from shell.
            (MobExtra::Armadillo { peek_received, .. }, 64) => *peek_received = true,
            // `Creaking.handleEntityEvent`: 4 attack (15 ticks), 66 invulnerable shake (8 ticks).
            (MobExtra::Creaking { attack_ticks, .. }, 4) => *attack_ticks = 15,
            (MobExtra::Creaking { invuln_ticks, .. }, 66) => *invuln_ticks = 8,
            // `Rabbit.handleEntityEvent(1)`: jump animation (15 ticks).
            (
                MobExtra::Rabbit {
                    jump_ticks,
                    jump_duration,
                    ..
                },
                1,
            ) => {
                *jump_duration = 15;
                *jump_ticks = 0;
            }
            // `Squid.handleEntityEvent(19)`: a new stroke.
            (MobExtra::Squid { stroke, .. }, 19) => *stroke = 0.0,
            _ => {}
        }
    }

    /// `onSyncedDataUpdated(Entity.DATA_POSE)` for mobs whose animations track pose changes.
    pub(crate) fn set_pose(&mut self, new_pose: i32, tick_count: i32) {
        match &mut self.extra {
            MobExtra::Frog {
                jump,
                croak,
                tongue,
                ..
            } => {
                if new_pose == pose::LONG_JUMPING {
                    jump.start(tick_count);
                } else {
                    jump.stop();
                }
                if new_pose == pose::CROAKING {
                    croak.start(tick_count);
                } else {
                    croak.stop();
                }
                if new_pose == pose::USING_TONGUE {
                    tongue.start(tick_count);
                } else {
                    tongue.stop();
                }
            }
            MobExtra::Warden {
                emerge,
                digging,
                roar,
                sniff,
                ..
            } => match new_pose {
                pose::EMERGING => emerge.start(tick_count),
                pose::DIGGING => digging.start(tick_count),
                pose::ROARING => roar.start(tick_count),
                pose::SNIFFING => sniff.start(tick_count),
                _ => {}
            },
            MobExtra::Breeze {
                idle,
                shoot,
                slide,
                inhale,
                long_jump,
                ..
            } => {
                // `Breeze.resetAnimations()` stops shoot, idle, inhale, longJump (not slide/slideBack).
                shoot.stop();
                idle.stop();
                inhale.stop();
                long_jump.stop();
                match new_pose {
                    pose::SHOOTING => shoot.start_if_stopped(tick_count),
                    pose::INHALING => inhale.start_if_stopped(tick_count),
                    pose::SLIDING => slide.start_if_stopped(tick_count),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(crate) fn set_mob_flags(&mut self, b: i8) {
        self.left_handed = b & 2 != 0;
        self.aggressive = b & 4 != 0;
    }

    pub(crate) fn set_data(
        &mut self,
        f: &MobFields,
        field: u8,
        value: &DataValue,
        game_time: i64,
        tick_count: i32,
    ) {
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
                if let MobExtra::Wither { invuln, .. } = &mut self.extra {
                    *invuln = (*inv).max(0);
                }
            }
            DataValue::Int(t) if is(f.wither_target_b) => {
                if let MobExtra::Wither { target_b, .. } = &mut self.extra {
                    *target_b = *t;
                }
            }
            DataValue::Int(t) if is(f.wither_target_c) => {
                if let MobExtra::Wither { target_c, .. } = &mut self.extra {
                    *target_c = *t;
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
            DataValue::Int(a) if is(f.warden_anger) => {
                if let MobExtra::Warden { anger, .. } = &mut self.extra {
                    *anger = (*a).max(0);
                }
            }
            DataValue::Boolean(d) if is(f.camel_dash) => {
                if let MobExtra::Camel {
                    dashing,
                    dash_cooldown,
                    ..
                } = &mut self.extra
                {
                    *dashing = *d;
                    if tick_count > 0 && *dash_cooldown == 0 {
                        *dash_cooldown = 55;
                    }
                }
            }
            DataValue::Long(t) if is(f.camel_pose_tick) => {
                if let MobExtra::Camel {
                    last_pose_change_tick,
                    ..
                } = &mut self.extra
                {
                    *last_pose_change_tick = *t;
                }
            }
            DataValue::Byte(b) if is(f.bat_flags) => {
                if let MobExtra::Bat { resting, .. } = &mut self.extra {
                    *resting = (*b as u8) & 1 != 0;
                }
            }
            DataValue::Id(st) if is(f.armadillo_state) => {
                if let MobExtra::Armadillo {
                    state,
                    in_state_ticks,
                    hiding_in_shell,
                    ..
                } = &mut self.extra
                {
                    *state = (*st).clamp(0, 3) as u8;
                    *in_state_ticks = 0;
                    *hiding_in_shell = armadillo_hiding(*state, 0);
                }
            }
            DataValue::Id(st) if is(f.copper_golem_state) => {
                if let MobExtra::CopperGolem { state, .. } = &mut self.extra {
                    *state = (*st).clamp(0, 4) as u8;
                }
            }
            DataValue::Id(w) if is(f.copper_golem_weather) => {
                if let MobExtra::CopperGolem { weather, .. } = &mut self.extra {
                    *weather = (*w).clamp(0, 3) as u8;
                }
            }
            DataValue::Boolean(b) if is(f.creaking_can_move) => {
                if let MobExtra::Creaking { can_move, .. } = &mut self.extra {
                    *can_move = *b;
                }
            }
            DataValue::Boolean(b) if is(f.creaking_active) => {
                if let MobExtra::Creaking { active, .. } = &mut self.extra {
                    *active = *b;
                }
            }
            DataValue::Boolean(b) if is(f.creaking_tearing_down) => {
                if let MobExtra::Creaking { tearing_down, .. } = &mut self.extra {
                    *tearing_down = *b;
                }
            }
            DataValue::OptionalBlockPos(p) if is(f.creaking_home_pos) => {
                if let MobExtra::Creaking { heart_bound, .. } = &mut self.extra {
                    *heart_bound = p.is_some();
                }
            }
            DataValue::Id(st) if is(f.sniffer_state) => {
                if let MobExtra::Sniffer {
                    digging,
                    sniffing,
                    rising,
                    feeling_happy,
                    scenting,
                    state,
                } = &mut self.extra
                {
                    let s = (*st).clamp(0, 6) as u8;
                    *state = s;
                    digging.stop();
                    sniffing.stop();
                    rising.stop();
                    feeling_happy.stop();
                    scenting.stop();
                    match s {
                        1 => feeling_happy.start_if_stopped(tick_count),
                        2 => scenting.start_if_stopped(tick_count),
                        3 => sniffing.start_if_stopped(tick_count),
                        5 => digging.start_if_stopped(tick_count),
                        6 => rising.start_if_stopped(tick_count),
                        _ => {}
                    }
                }
            }
            DataValue::Boolean(b) if is(f.axolotl_playing_dead) => {
                if let MobExtra::Axolotl { playing_dead, .. } = &mut self.extra {
                    *playing_dead = *b;
                }
            }
            DataValue::Byte(b) if is(f.fox_flags) => {
                if let MobExtra::Fox { flags, .. } = &mut self.extra {
                    *flags = *b as u8;
                }
            }
            DataValue::Boolean(b) if is(f.allay_dancing) => {
                if let MobExtra::Allay { dancing, .. } = &mut self.extra {
                    *dancing = *b;
                }
            }
            DataValue::Boolean(b) if is(f.guardian_moving) => {
                if let MobExtra::Guardian { moving, .. } = &mut self.extra {
                    *moving = *b;
                }
            }
            DataValue::Int(t) if is(f.guardian_attack_target) => {
                if let MobExtra::Guardian {
                    attack_target,
                    attack_time,
                    ..
                } = &mut self.extra
                {
                    *attack_target = *t;
                    *attack_time = 0;
                }
            }
            DataValue::Int(p) if is(f.dragon_phase) => {
                if let MobExtra::EnderDragon { phase, .. } = &mut self.extra {
                    *phase = *p;
                }
            }
            DataValue::Boolean(b) if is(f.turtle_has_egg) => {
                if let MobExtra::Turtle { has_egg, .. } = &mut self.extra {
                    *has_egg = *b;
                }
            }
            DataValue::Boolean(b) if is(f.turtle_laying_egg) => {
                if let MobExtra::Turtle { laying_egg, .. } = &mut self.extra {
                    *laying_egg = *b;
                }
            }
            _ => {}
        }
    }

    /// `tickRidden` of what the local player steers: all of it faces the way it goes.
    pub(crate) fn steered(&mut self, y_rot: f32) {
        self.old_rot.0 = y_rot;
        self.body_rot = y_rot;
        self.head_rot = y_rot;
        self.head_steps = 0;
    }

    /// `Mob.tickHeadTurn`: `BodyRotationControl.clientTick` and what some mobs do
    /// instead. The body goes the mob's way only while it moves; else it follows the
    /// head, once that has turned far enough or a while after it has stopped.
    fn turn_body(&mut self, e: &MobTickInput) {
        let holds_still = match (&self.extra, self.turning.control) {
            (_, BodyControl::Shulker) => true,
            (_, BodyControl::Phantom) => {
                self.head_rot = self.body_rot;
                self.body_rot = e.y_rot;
                true
            }
            (_, BodyControl::HappyGhast) if e.carries => {
                self.head_rot = e.y_rot;
                self.body_rot = e.y_rot;
                false
            }
            (_, BodyControl::Crawler) => {
                self.body_rot = e.y_rot;
                false
            }
            (MobExtra::Armadillo { state, .. }, _) => *state != 0,
            // `refuseToMove`.
            (
                MobExtra::Camel {
                    last_pose_change_tick: since,
                    ..
                },
                _,
            ) => *since < 0 || e.game_time.wrapping_sub(since.unsigned_abs() as i64) < 52,
            (MobExtra::Creaking { can_move, .. }, _) => !can_move,
            _ => false,
        };
        if holds_still {
            return;
        }
        let near =
            |angle: f32, to: f32, most: f32| to - mth::wrap_degrees(to - angle).clamp(-most, most);
        let t = &mut self.turning;
        let dx = e.position[0] - e.old_position[0];
        let dz = e.position[2] - e.old_position[2];
        if dx * dx + dz * dz > f64::from(2.500_000_3e-7f32) {
            self.body_rot = e.y_rot;
            self.head_rot = near(self.head_rot, self.body_rot, t.most);
            t.stable_head = self.head_rot;
            t.stable_ticks = 0;
        } else if !e.carries_mob {
            if (self.head_rot - t.stable_head).abs() > 15.0 {
                t.stable_ticks = 0;
                t.stable_head = self.head_rot;
                self.body_rot = near(self.body_rot, self.head_rot, t.most);
            } else {
                t.stable_ticks = t.stable_ticks.saturating_add(1);
                if t.stable_ticks > 10 {
                    let front = ((t.stable_ticks - 10) as f32 / 10.0).clamp(0.0, 1.0);
                    self.body_rot = near(self.body_rot, self.head_rot, t.most * (1.0 - front));
                }
            }
        }
    }

    /// `LivingEntity.tick` + mob-specific visual ticks.
    pub(crate) fn tick(&mut self, e: &MobTickInput) {
        self.swing.tick();
        if self.hurt_time > 0 {
            self.hurt_time -= 1;
        }
        let creaking_teardown = matches!(
            self.extra,
            MobExtra::Creaking {
                heart_bound: true,
                tearing_down: true,
                ..
            }
        );
        if (e.health <= 0.0 || creaking_teardown) && e.simulated {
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
        // `WalkAnimationState`: horizontal (or 3D for flyers/swimmers) speed, with mob-specific
        // `updateWalkAnimation` overrides for Frog, Camel and Creaking.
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
            let (target_speed, blend) = match &self.extra {
                MobExtra::Frog { jump, .. } => {
                    let s = if jump.is_started() {
                        0.0
                    } else {
                        (distance * 25.0).min(1.0)
                    };
                    (s, 0.4)
                }
                MobExtra::Camel { dash, .. } => {
                    let s = if e.pose == pose::STANDING && !dash.is_started() {
                        (distance * 6.0).min(1.0)
                    } else {
                        0.0
                    };
                    (s, 0.2)
                }
                MobExtra::Creaking { .. } => ((distance * 25.0).min(3.0), 0.4),
                _ => ((distance * 4.0).min(1.0), 0.4),
            };
            self.walk_speed_old = self.walk_speed;
            self.walk_speed += (target_speed - self.walk_speed) * blend;
            self.walk_position += self.walk_speed;
        }
        self.turn_body(e);
        self.in_water = e.in_water;
        self.ridden = e.carries;
        let dx = e.position[0] - e.old_position[0];
        let dz = e.position[2] - e.old_position[2];
        unwrap(e.y_rot, &mut self.old_rot.0);
        unwrap(self.body_rot, &mut self.body_rot_old);
        unwrap(e.x_rot, &mut self.old_rot.1);
        unwrap(self.head_rot, &mut self.head_rot_old);

        self.elytra.tick(
            e.shared_flags & (1 << 7) != 0,
            e.pose == pose::CROUCHING,
            e.delta,
        );

        let walk_moving = self.walk_speed > 1.0e-5;
        let rot_changed = e.x_rot != self.old_rot.1 || e.y_rot != self.old_rot.0;
        let has_mainhand = !self.held[0].is_empty();
        let body_rot_now = self.body_rot;
        let death_time_now = self.death_time;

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
            MobExtra::Wolf { sitting, tame, .. } => {
                *sitting = e.sitting;
                *tame = e.tame;
            }
            MobExtra::Cat {
                sitting,
                tame,
                crouching,
                sprinting,
                ..
            } => {
                *sitting = e.sitting;
                *tame = e.tame;
                *crouching = e.pose == pose::CROUCHING;
                *sprinting = e.shared_flags & SPRINTING != 0;
            }
            MobExtra::Ocelot {
                crouching,
                sprinting,
            } => {
                *crouching = e.pose == pose::CROUCHING;
                *sprinting = e.shared_flags & SPRINTING != 0;
            }
            MobExtra::Bee { landed, .. } => {
                let [x, y, z] = e.delta;
                *landed = e.on_ground && x * x + y * y + z * z < 1.0e-7;
            }
            MobExtra::Chicken {
                flap,
                flap_speed,
                flapping,
            } => {
                flap.0 = flap.1;
                flap_speed.0 = flap_speed.1;
                let faster = if e.on_ground { -1.0 } else { 4.0 } * 0.3;
                flap_speed.1 = (flap_speed.1 + faster).clamp(0.0, 1.0);
                if !e.on_ground && *flapping < 1.0 {
                    *flapping = 1.0;
                }
                *flapping *= 0.9;
                flap.1 += *flapping * 2.0;
            }
            MobExtra::Squid {
                stroke,
                stroke_speed,
                tentacles,
                roll_speed,
                tilt,
                roll,
            } => {
                tilt.0 = tilt.1;
                roll.0 = roll.1;
                tentacles.0 = tentacles.1;
                // (On the client a stroke waits at its end for the server's next.)
                *stroke = (*stroke + *stroke_speed).min(2.0 * PI);
                if e.in_water {
                    if *stroke < PI {
                        let part = *stroke / PI;
                        tentacles.1 = mth::sin(f64::from(part * part * PI)) * PI * 0.25;
                        if part > 0.75 {
                            *roll_speed = 1.0;
                        } else {
                            *roll_speed *= 0.8;
                        }
                    } else {
                        tentacles.1 = 0.0;
                        *roll_speed *= 0.99;
                    }
                    let [x, y, z] = e.delta;
                    roll.1 += PI * *roll_speed * 1.5;
                    let to = -(mth::atan2((x * x + z * z).sqrt(), y) as f32) * (180.0 / PI);
                    tilt.1 += (to - tilt.1) * 0.1;
                } else {
                    tentacles.1 = mth::sin(f64::from(*stroke)).abs() * PI * 0.25;
                    tilt.1 += (-90.0 - tilt.1) * 0.02;
                }
            }
            MobExtra::Frog {
                swim_idle,
                in_water,
                ..
            } => {
                *in_water = e.in_water;
                swim_idle.animate_when(e.in_water && !walk_moving, e.tick_count);
            }
            MobExtra::Warden {
                tendril,
                tendril_old,
                heart,
                heart_old,
                anger,
                ..
            } => {
                let anger_frac = (*anger as f32 / 80.0).clamp(0.0, 1.0);
                let beat_delay = (40 - mth::floor_f32(anger_frac * 30.0)).max(1);
                if e.tick_count % beat_delay == 0 {
                    *heart = 10;
                }
                *tendril_old = *tendril;
                if *tendril > 0 {
                    *tendril -= 1;
                }
                *heart_old = *heart;
                if *heart > 0 {
                    *heart -= 1;
                }
            }
            MobExtra::Camel {
                sit,
                sit_pose,
                sit_up,
                idle,
                dash,
                dashing,
                dash_cooldown,
                last_pose_change_tick,
                idle_timeout,
            } => {
                if *dashing && *dash_cooldown < 50 && (e.on_ground || e.in_water || e.passenger) {
                    *dashing = false;
                }
                if *dash_cooldown > 0 {
                    *dash_cooldown -= 1;
                }
                if *idle_timeout <= 0 {
                    *idle_timeout = lcg_range(&mut self.rng, 40) + 80;
                    idle.start(e.tick_count);
                } else {
                    *idle_timeout -= 1;
                }
                let pose_time = e.game_time - last_pose_change_tick.unsigned_abs() as i64;
                let sitting = *last_pose_change_tick < 0;
                let visually_sitting = (pose_time < 0) != sitting;
                let transition_len = if sitting { 40 } else { 52 };
                let in_transition = pose_time < transition_len;
                let visually_sitting_down = sitting && (0..40).contains(&pose_time);
                if visually_sitting {
                    sit_up.stop();
                    dash.stop();
                    if visually_sitting_down {
                        sit.start_if_stopped(e.tick_count);
                        sit_pose.stop();
                    } else {
                        sit.stop();
                        sit_pose.start_if_stopped(e.tick_count);
                    }
                } else {
                    sit.stop();
                    sit_pose.stop();
                    dash.animate_when(*dashing, e.tick_count);
                    sit_up.animate_when(in_transition && pose_time >= 0, e.tick_count);
                }
            }
            MobExtra::Bat { fly, rest, resting } => {
                if *resting {
                    fly.stop();
                    rest.start_if_stopped(e.tick_count);
                } else {
                    rest.stop();
                    fly.start_if_stopped(e.tick_count);
                }
            }
            MobExtra::Armadillo {
                roll_out,
                roll_up,
                peek,
                state,
                in_state_ticks,
                peek_received,
                hiding_in_shell,
            } => {
                match *state {
                    0 => {
                        roll_out.stop();
                        roll_up.stop();
                        peek.stop();
                    }
                    1 => {
                        roll_out.stop();
                        peek.stop();
                        roll_up.start_if_stopped(e.tick_count);
                    }
                    2 => {
                        roll_out.stop();
                        roll_up.stop();
                        if *peek_received {
                            peek.stop();
                            *peek_received = false;
                        }
                        if *in_state_ticks == 0 {
                            peek.start(e.tick_count);
                            peek.fast_forward(50, 1.0);
                        } else {
                            peek.start_if_stopped(e.tick_count);
                        }
                    }
                    3 => {
                        roll_out.start_if_stopped(e.tick_count);
                        roll_up.stop();
                        peek.stop();
                    }
                    _ => {}
                }
                *in_state_ticks += 1;
                *hiding_in_shell = armadillo_hiding(*state, *in_state_ticks);
            }
            MobExtra::Breeze {
                idle,
                slide,
                slide_back,
                long_jump,
                ..
            } => {
                if e.pose == pose::LONG_JUMPING {
                    long_jump.start_if_stopped(e.tick_count);
                }
                idle.start_if_stopped(e.tick_count);
                if e.pose != pose::SLIDING && slide.is_started() {
                    slide_back.start(e.tick_count);
                    slide.stop();
                }
            }
            MobExtra::CopperGolem {
                idle,
                get_item,
                get_no_item,
                drop_item,
                drop_no_item,
                state,
                idle_start_tick,
                ..
            } => {
                if !e.no_ai {
                    match *state {
                        0 => {
                            get_no_item.stop();
                            get_item.stop();
                            drop_item.stop();
                            drop_no_item.stop();
                            if *idle_start_tick == e.tick_count {
                                idle.start(e.tick_count);
                            } else if *idle_start_tick == 0 {
                                *idle_start_tick =
                                    e.tick_count + 200 + lcg_range(&mut self.rng, 40);
                            }
                            if e.tick_count == *idle_start_tick + 10 {
                                *idle_start_tick = 0;
                            }
                        }
                        1 => {
                            idle.stop();
                            *idle_start_tick = 0;
                            get_no_item.stop();
                            drop_item.stop();
                            drop_no_item.stop();
                            get_item.start_if_stopped(e.tick_count);
                        }
                        2 => {
                            idle.stop();
                            *idle_start_tick = 0;
                            get_item.stop();
                            drop_item.stop();
                            drop_no_item.stop();
                            get_no_item.start_if_stopped(e.tick_count);
                        }
                        3 => {
                            idle.stop();
                            *idle_start_tick = 0;
                            get_item.stop();
                            get_no_item.stop();
                            drop_no_item.stop();
                            drop_item.start_if_stopped(e.tick_count);
                        }
                        4 => {
                            idle.stop();
                            *idle_start_tick = 0;
                            get_item.stop();
                            get_no_item.stop();
                            drop_item.stop();
                            drop_no_item.start_if_stopped(e.tick_count);
                        }
                        _ => {}
                    }
                }
            }
            MobExtra::Creaking {
                attack,
                invulnerable,
                death,
                tearing_down,
                attack_ticks,
                invuln_ticks,
                eyes_glowing,
                next_flicker_time,
                ..
            } => {
                if *invuln_ticks > 0 {
                    *invuln_ticks -= 1;
                }
                if *attack_ticks > 0 {
                    *attack_ticks -= 1;
                }
                attack.animate_when(*attack_ticks > 0, e.tick_count);
                invulnerable.animate_when(*invuln_ticks > 0, e.tick_count);
                death.animate_when(*tearing_down, e.tick_count);
                if *tearing_down && death_time_now > *next_flicker_time {
                    let (lo, hi) = if *eyes_glowing {
                        (2, 8)
                    } else {
                        (death_time_now / 4, death_time_now / 2)
                    };
                    let span = (hi - lo + 1).max(1);
                    *next_flicker_time = death_time_now + lo + lcg_range(&mut self.rng, span);
                    *eyes_glowing = !*eyes_glowing;
                }
            }
            MobExtra::Rabbit {
                hop,
                idle_head_tilt,
                jump_ticks,
                jump_duration,
                idle_timeout,
            } => {
                if *jump_ticks != *jump_duration {
                    *jump_ticks += 1;
                } else if *jump_duration != 0 {
                    *jump_ticks = 0;
                    *jump_duration = 0;
                }
                if *idle_timeout <= 0 && !e.no_ai {
                    *idle_timeout = lcg_range(&mut self.rng, 40) + 180;
                    idle_head_tilt.start(e.tick_count);
                } else if *jump_ticks > 0 {
                    hop.start_if_stopped(e.tick_count);
                    idle_head_tilt.stop();
                } else {
                    *idle_timeout -= 1;
                    hop.stop();
                }
            }
            MobExtra::Axolotl {
                playing_dead,
                playing_dead_anim,
                in_water_anim,
                on_ground_anim,
                moving_anim,
                baby_swim,
                baby_walk,
                baby_walk_underwater,
                baby_idle_ground,
                baby_idle_water_ground,
                baby_idle_water,
                baby_play_dead,
            } => {
                let is_moving = walk_moving || rot_changed;
                if e.baby {
                    moving_anim.tick(is_moving);
                    let target = if *playing_dead {
                        6
                    } else if is_moving {
                        if e.in_water && !e.on_ground {
                            0
                        } else if !e.in_water && e.on_ground {
                            1
                        } else {
                            2
                        }
                    } else if e.in_water && !e.on_ground {
                        5
                    } else if e.in_water && e.on_ground {
                        4
                    } else {
                        3
                    };
                    let states = [
                        baby_swim,
                        baby_walk,
                        baby_walk_underwater,
                        baby_idle_ground,
                        baby_idle_water_ground,
                        baby_idle_water,
                        baby_play_dead,
                    ];
                    for (idx, st) in states.into_iter().enumerate() {
                        if idx == target {
                            st.start_if_stopped(e.tick_count);
                        } else {
                            st.stop();
                        }
                    }
                } else {
                    let state = if *playing_dead {
                        0
                    } else if e.in_water {
                        1
                    } else if e.on_ground {
                        2
                    } else {
                        3
                    };
                    playing_dead_anim.tick(state == 0);
                    in_water_anim.tick(state == 1);
                    on_ground_anim.tick(state == 2);
                    moving_anim.tick(is_moving);
                }
            }
            MobExtra::Fox {
                flags,
                interested_angle,
                interested_angle_old,
                crouch_amount,
                crouch_amount_old,
            } => {
                *interested_angle_old = *interested_angle;
                let interested = *flags & 8 != 0;
                if interested {
                    *interested_angle += (1.0 - *interested_angle) * 0.4;
                } else {
                    *interested_angle += (0.0 - *interested_angle) * 0.4;
                }
                *crouch_amount_old = *crouch_amount;
                let crouching = *flags & 4 != 0;
                if crouching {
                    *crouch_amount = (*crouch_amount + 0.2).min(5.0);
                } else {
                    *crouch_amount = 0.0;
                }
            }
            MobExtra::Allay {
                dancing,
                dancing_ticks,
                holding_ticks,
                holding_ticks_old,
                spinning_ticks,
                spinning_ticks_old,
            } => {
                *holding_ticks_old = *holding_ticks;
                *holding_ticks =
                    (*holding_ticks + if has_mainhand { 1.0 } else { -1.0 }).clamp(0.0, 5.0);
                if *dancing {
                    *dancing_ticks += 1.0;
                    *spinning_ticks_old = *spinning_ticks;
                    let spinning = (*dancing_ticks % 55.0) < 15.0;
                    *spinning_ticks =
                        (*spinning_ticks + if spinning { 1.0 } else { -1.0 }).clamp(0.0, 15.0);
                } else {
                    *dancing_ticks = 0.0;
                    *spinning_ticks = 0.0;
                    *spinning_ticks_old = 0.0;
                }
            }
            MobExtra::Dolphin { moving } => {
                let h_sq = e.delta[0] * e.delta[0] + e.delta[2] * e.delta[2];
                *moving = h_sq > 1.0e-7 || (dx * dx + dz * dz) > 1.0e-7;
            }
            MobExtra::Guardian {
                elder,
                moving,
                attack_target,
                tail,
                tail_old,
                tail_speed,
                spikes,
                spikes_old,
                attack_time,
                eye_pos,
                look_dir,
                look_at,
            } => {
                if e.health > 0.0 {
                    *tail_old = *tail;
                    if !e.in_water {
                        *tail_speed = 2.0;
                    } else if *moving {
                        if *tail_speed < 0.5 {
                            *tail_speed = 4.0;
                        } else {
                            *tail_speed += (0.5 - *tail_speed) * 0.1;
                        }
                    } else {
                        *tail_speed += (0.125 - *tail_speed) * 0.2;
                    }
                    *tail += *tail_speed;

                    *spikes_old = *spikes;
                    if !e.in_water {
                        *spikes = lcg_f32(&mut self.rng);
                    } else if *moving {
                        *spikes += (0.0 - *spikes) * 0.25;
                    } else {
                        *spikes += (1.0 - *spikes) * 0.06;
                    }

                    if *attack_target != 0 {
                        let dur = if *elder { 60 } else { 80 };
                        if *attack_time < dur {
                            *attack_time += 1;
                        }
                    }
                }
                *eye_pos = [
                    e.position[0],
                    e.position[1] + f64::from(e.eye_height),
                    e.position[2],
                ];
                let xr = f64::from(e.x_rot * 0.017453292);
                let yr = f64::from(-e.y_rot * 0.017453292);
                let cy = f64::from(mth::cos(yr));
                let sy = f64::from(mth::sin(yr));
                let cx = f64::from(mth::cos(xr));
                let sx = f64::from(mth::sin(xr));
                *look_dir = [sy * cx, -sx, cy * cx];
                *look_at = if *attack_target != 0 {
                    e.guardian_target_eye
                } else {
                    Some(e.camera_eye)
                };
            }
            MobExtra::EnderDragon {
                phase,
                flap_time,
                flap_time_old,
                dragon_death_time,
                flight_history,
                parts,
            } => {
                *flap_time_old = *flap_time;
                if e.health <= 0.0 {
                    if e.simulated {
                        *dragon_death_time += 1;
                    }
                } else {
                    let h_dist = (e.delta[0] * e.delta[0] + e.delta[2] * e.delta[2]).sqrt() as f32;
                    let flap_speed = 0.2 / (h_dist * 10.0 + 1.0) * 2.0_f64.powf(e.delta[1]) as f32;
                    let sitting = matches!(*phase, 5 | 6 | 7 | 10);
                    *flap_time += if sitting { 0.1 } else { flap_speed };
                    if e.no_ai {
                        *flap_time = 0.5;
                    } else {
                        let wrapped = mth::wrap_degrees(e.y_rot);
                        flight_history.record(e.position[1], wrapped);
                        self.body_rot = wrapped;
                        place_dragon_parts(parts, e.position, wrapped, flight_history, sitting);
                    }
                }
            }
            MobExtra::Parrot {
                flap,
                flap_old,
                flap_speed,
                flap_speed_old,
                flapping,
                sitting,
                flying,
                ..
            } => {
                *sitting = e.sitting;
                *flying = !e.on_ground;
                *flap_old = *flap;
                *flap_speed_old = *flap_speed;
                let step = if !e.on_ground && !e.passenger {
                    4.0
                } else {
                    -1.0
                };
                *flap_speed = (*flap_speed + step * 0.3).clamp(0.0, 1.0);
                if !e.on_ground && *flapping < 1.0 {
                    *flapping = 1.0;
                }
                *flapping *= 0.9;
                *flap += *flapping * 2.0;
            }
            MobExtra::Turtle { on_land, .. } => {
                *on_land = !e.in_water && e.on_ground;
            }
            MobExtra::Wither {
                head_x_rot,
                head_y_rot,
                ..
            } => {
                for i in 0..2 {
                    if let Some(target) = e.wither_targets[i] {
                        let head_angle = (body_rot_now + 180.0 * i as f32) * 0.017453292;
                        let hx = e.position[0]
                            + f64::from(mth::cos(f64::from(head_angle))) * 1.3 * f64::from(e.scale);
                        let hy = e.position[1] + 2.2 * f64::from(e.scale);
                        let hz = e.position[2]
                            + f64::from(mth::sin(f64::from(head_angle))) * 1.3 * f64::from(e.scale);
                        let xd = target[0] - hx;
                        let yd = target[1] - hy;
                        let zd = target[2] - hz;
                        let sd = (xd * xd + zd * zd).sqrt();
                        let y_rot_d = (mth::atan2(zd, xd) * 57.2957763671875) as f32 - 90.0;
                        let x_rot_d = -(mth::atan2(yd, sd) * 57.2957763671875) as f32;
                        head_x_rot[i] = rotlerp_clamped(head_x_rot[i], x_rot_d, 40.0);
                        head_y_rot[i] = rotlerp_clamped(head_y_rot[i], y_rot_d, 10.0);
                    } else {
                        head_y_rot[i] = rotlerp_clamped(head_y_rot[i], body_rot_now, 10.0);
                    }
                }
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
        let creaking_teardown = matches!(
            extra,
            MobExtra::Creaking {
                tearing_down: true,
                ..
            }
        );
        MobRecord {
            body_rot: (self.body_rot_old, self.body_rot),
            head_rot: (self.head_rot_old, self.head_rot),
            rot_old: self.old_rot,
            walk_speed: (self.walk_speed_old, self.walk_speed),
            walk_position: self.walk_position,
            swing: (self.swing.old, self.swing.now),
            swing_off_hand: self.swing.current.is_some_and(|s| s.off_hand),
            hurt: !creaking_teardown && (self.hurt_time > 0 || self.death_time > 0),
            death_time: if creaking_teardown {
                0
            } else {
                self.death_time
            },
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
            in_water: self.in_water,
            ridden: self.ridden,
            extra,
        }
    }
}

/// `Armadillo.ArmadilloState.shouldHideInShell`.
fn armadillo_hiding(state: u8, in_state_ticks: i64) -> bool {
    match state {
        1 => in_state_ticks > 5,
        2 => true,
        3 => in_state_ticks < 26,
        _ => false,
    }
}

/// `WitherBoss.rotlerp(a, b, max)`.
fn rotlerp_clamped(a: f32, b: f32, max: f32) -> f32 {
    a + mth::wrap_degrees(b - a).clamp(-max, max)
}

/// Lightweight client-only PRNG for visual idle timers (`Camel`, `CopperGolem`, `Rabbit`,
/// `Creaking`, `Guardian`).
fn lcg_next(state: &mut u64) -> u32 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*state >> 32) as u32
}

fn lcg_range(state: &mut u64, bound: i32) -> i32 {
    if bound <= 1 {
        return 0;
    }
    (lcg_next(state) % (bound as u32)) as i32
}

fn lcg_f32(state: &mut u64) -> f32 {
    (lcg_next(state) >> 8) as f32 * (1.0 / (1u32 << 24) as f32)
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
            in_water: false,
            baby: false,
            no_ai: false,
            scale: 1.0,
            eye_height: 1.0,
            tick_count: 1,
            game_time: 100,
            pose: pose::STANDING,
            shared_flags: 0,
            health: 20.0,
            passenger: false,
            carries: false,
            carries_mob: false,
            simulated: true,
            suffocating: false,
            tame: false,
            sitting: false,
            camera_eye: [0.0, 1.62, 5.0],
            guardian_target_eye: None,
            wither_targets: [None, None],
        }
    }

    include!("dragon_golden.rs");

    /// `DragonPartGolden`'s flights, through the dragon's tick: its parts after every
    /// tick hashed as the game's own `EnderDragon.aiStep` placed them.
    #[test]
    fn dragon_parts_are_where_the_games_own_dragon_puts_them() {
        let mut rng: u64 = 0x447261676f6e5061;
        let mut below = |n: i32| -> i32 {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 33) as i32 % n
        };
        let mut placed = 0;
        for (c, want_hash) in DRAGON_HASHES.iter().enumerate() {
            let mut sim = MobSim::new("minecraft:ender_dragon", (0.0, 0.0), 0.0, 200.0, false, 1);
            let mut input = base_input();
            for (i, (whole, offset)) in [(2000, 1000), (200, 0), (2000, 1000)]
                .into_iter()
                .enumerate()
            {
                let w = below(whole) - offset;
                input.position[i] = f64::from(w) + f64::from(below(1000)) / 1000.0;
            }
            input.y_rot = (below(720000) - 360000) as f32 / 1000.0;
            let mut phase = below(11);
            input.no_ai = below(8) == 0;
            input.health = 200.0;
            let mut hash: u64 = 0xcbf29ce484222325;
            let mut mix = |v: f64| {
                for b in v.to_bits().to_le_bytes() {
                    hash ^= u64::from(b);
                    hash = hash.wrapping_mul(0x100000001b3);
                }
            };
            for _ in 0..DRAGON_TICKS {
                if below(10) == 0 {
                    phase = below(11);
                }
                if below(25) == 0 {
                    input.no_ai = !input.no_ai;
                }
                if below(30) == 0 {
                    input.health = if input.health > 0.0 { 0.0 } else { 200.0 };
                }
                for v in &mut input.position {
                    *v += f64::from(below(2001) - 1000) / 1000.0;
                }
                input.y_rot += (below(4001) - 2000) as f32 / 100.0;
                if below(15) == 0 {
                    input.y_rot += 360.0 * (below(5) - 2) as f32;
                }
                if let MobExtra::EnderDragon { phase: p, .. } = &mut sim.extra {
                    *p = phase;
                }
                sim.tick(&input);
                let parts = *sim.dragon_parts().unwrap();
                for (i, p) in parts.iter().enumerate() {
                    let b = dragon_part_box(i, *p);
                    for v in [p[0], p[1], p[2], b.min[0], b.max[1], b.max[2]] {
                        mix(v);
                    }
                }
                placed += usize::from(parts[0] != [0.0; 3]);
            }
            if let Some(want) = DRAGON_LAST.get(c) {
                assert_eq!(sim.dragon_parts().unwrap(), want, "case {c}");
            }
            assert_eq!(hash, *want_hash, "case {c}");
        }
        assert!(placed > DRAGON_CASES * DRAGON_TICKS / 2, "{placed}");
    }

    #[test]
    fn dragon_parts_stay_put_without_its_ai_and_while_it_dies() {
        let mut sim = MobSim::new("minecraft:ender_dragon", (0.0, 0.0), 0.0, 200.0, false, 1);
        let mut input = base_input();
        input.position = [10.0, 70.0, -4.0];
        input.health = 200.0;
        // Without its AI, the parts never leave the origin.
        input.no_ai = true;
        sim.tick(&input);
        assert_eq!(sim.dragon_parts(), Some(&[[0.0; 3]; 8]));
        // With it, they go round the dragon: facing north (hovering, so sitting: the head
        // a block lower), the body half a block ahead, the wings 4.5 aside two up, the
        // tail behind.
        input.no_ai = false;
        sim.tick(&input);
        let placed = *sim.dragon_parts().unwrap();
        assert_eq!(
            placed,
            [
                [10.0, 69.0, -10.5],
                [10.0, 69.0, -9.5],
                [10.0, 70.0, -4.5],
                [10.0, 71.5, -0.5],
                [10.0, 71.5, 1.5],
                [10.0, 71.5, 3.5],
                [14.5, 72.0, -4.0],
                [5.5, 72.0, -4.0],
            ]
        );
        // Dying, they stay where they were.
        input.position = [20.0, 80.0, 0.0];
        input.health = 0.0;
        sim.tick(&input);
        assert_eq!(sim.dragon_parts(), Some(&placed));
    }

    fn turned(key: &str, input: &MobTickInput, ticks: i32) -> (f32, f32) {
        let mut sim = MobSim::new(key, (0.0, 0.0), 0.0, 20.0, true, 1);
        for _ in 0..ticks {
            sim.tick(input);
        }
        (sim.body_rot, sim.head_rot)
    }

    /// `BodyRotationControl`: a mob that stands keeps its body when only its own turn
    /// changes (a taut leash turns it), and follows its head.
    #[test]
    fn a_standing_mobs_body_follows_its_head_alone() {
        let mut input = base_input();
        input.y_rot = 120.0;
        assert_eq!(turned("minecraft:cow", &input, 40), (0.0, 0.0));
        // Swinging doesn't turn it either.
        let mut sim = MobSim::new("minecraft:zombie", (0.0, 0.0), 0.0, 20.0, true, 1);
        sim.swing(Swing {
            off_hand: false,
            kind: 1,
            duration: 6,
        });
        sim.tick(&input);
        sim.tick(&input);
        assert_eq!(sim.body_rot, 0.0);
        // The head a little to the side: the body comes after it once it has been still
        // for ten ticks, by ever more of what the head may turn.
        let mut sim = MobSim::new("minecraft:cow", (0.0, 0.0), 0.0, 20.0, true, 1);
        sim.head_rot = 14.0;
        let mut bodies = Vec::new();
        for _ in 0..20 {
            sim.tick(&input);
            bodies.push(sim.body_rot);
        }
        assert_eq!(bodies[17], 0.0);
        assert!((bodies[18] - 6.5).abs() < 1e-4, "{bodies:?}");
        assert!((bodies[19] - 14.0).abs() < 1e-4, "{bodies:?}");
        // Far to the side: no further than the head can turn from the body, at once.
        for (key, most) in [("cow", 75.0), ("goat", 15.0), ("sniffer", 50.0)] {
            let mut sim = MobSim::new(&format!("minecraft:{key}"), (0.0, 0.0), 0.0, 20.0, true, 1);
            sim.head_rot = 90.0;
            sim.tick(&input);
            assert!((sim.body_rot - (90.0 - most)).abs() < 1e-4, "{key}");
            // Not while a mob rides it.
            input.carries_mob = true;
            sim.head_rot = -90.0;
            sim.tick(&input);
            assert!((sim.body_rot - (90.0 - most)).abs() < 1e-4, "{key}");
            input.carries_mob = false;
        }
    }

    #[test]
    fn a_moving_mob_faces_its_way() {
        let mut input = base_input();
        input.y_rot = 120.0;
        input.position = [0.0006, 5.0, 0.0];
        assert_eq!(turned("minecraft:cow", &input, 1), (120.0, 45.0));
        // Too slow to count, or straight up.
        input.position = [0.0004, 5.0, 0.0];
        assert_eq!(turned("minecraft:cow", &input, 1), (0.0, 0.0));
    }

    #[test]
    fn some_mobs_turn_their_own_way() {
        let mut input = base_input();
        input.y_rot = 120.0;
        input.position = [1.0, 0.0, 0.0];
        assert_eq!(turned("minecraft:phantom", &input, 1), (120.0, 0.0));
        assert_eq!(turned("minecraft:phantom", &input, 2), (120.0, 120.0));
        let mut shulker = MobSim::new("minecraft:shulker", (0.0, 0.0), 90.0, 30.0, true, 1);
        shulker.tick(&input);
        assert_eq!((shulker.body_rot, shulker.head_rot), (0.0, 90.0));
        // A camel getting up or sitting, a scared armadillo and a creaking watched stay.
        input.game_time = 51;
        assert_eq!(turned("minecraft:camel", &input, 1).0, 0.0);
        input.game_time = 52;
        assert_eq!(turned("minecraft:camel", &input, 1).0, 120.0);
        let mut still = |key: &str, set: fn(&mut MobExtra)| {
            let mut sim = MobSim::new(key, (0.0, 0.0), 0.0, 20.0, true, 1);
            set(&mut sim.extra);
            input.game_time = 5000;
            sim.tick(&input);
            assert_eq!(sim.body_rot, 0.0, "{key}");
        };
        still("minecraft:camel", |x| {
            let MobExtra::Camel {
                last_pose_change_tick,
                ..
            } = x
            else {
                panic!()
            };
            *last_pose_change_tick = -100;
        });
        still("minecraft:armadillo", |x| {
            let MobExtra::Armadillo { state, .. } = x else {
                panic!()
            };
            *state = 2;
        });
        still("minecraft:creaking", |x| {
            let MobExtra::Creaking { can_move, .. } = x else {
                panic!()
            };
            *can_move = false;
        });
        // Standing: a silverfish faces its way, a happy ghast with a rider too.
        input.position = [0.0; 3];
        assert_eq!(turned("minecraft:silverfish", &input, 1).0, 120.0);
        assert_eq!(turned("minecraft:happy_ghast", &input, 1), (0.0, 0.0));
        input.carries = true;
        assert_eq!(turned("minecraft:happy_ghast", &input, 1), (120.0, 120.0));
        // One the player steers faces the player's way at once, whatever the server's
        // last word on its head was.
        let mut horse = MobSim::new("minecraft:horse", (0.0, 0.0), 0.0, 20.0, true, 1);
        horse.turn_head(-60.0);
        horse.steered(120.0);
        horse.tick(&input);
        assert_eq!((horse.body_rot, horse.head_rot), (120.0, 120.0));
    }

    #[test]
    fn mob_sim_updates_walk_head_hurt_death_and_dinnerbone() {
        let mut sim = MobSim::new("minecraft:zombie", (0.0, 0.0), 0.0, 20.0, true, 1);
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
        let mut creeper = MobSim::new("minecraft:creeper", (0.0, 0.0), 0.0, 20.0, true, 1);
        let fields = MobFields {
            creeper_swell_dir: Some(16),
            creeper_powered: Some(17),
            ..MobFields::default()
        };
        creeper.set_data(&fields, 16, &DataValue::Int(1), 0, 0);
        creeper.set_data(&fields, 17, &DataValue::Boolean(true), 0, 0);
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
        let mut sheep = MobSim::new("minecraft:sheep", (0.0, 0.0), 0.0, 8.0, true, 2);
        let sf = MobFields {
            sheep_wool: Some(17),
            ..MobFields::default()
        };
        sheep.set_data(&sf, 17, &DataValue::Byte(0x10 | 14), 0, 0); // sheared red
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
        let mut shulker = MobSim::new("minecraft:shulker", (0.0, 0.0), 0.0, 30.0, true, 3);
        let shf = MobFields {
            shulker_peek: Some(17),
            ..MobFields::default()
        };
        shulker.set_data(&shf, 17, &DataValue::Byte(30), 0, 0);
        shulker.tick(&base_input());
        assert!(matches!(
            shulker.extra,
            MobExtra::Shulker { peek, .. } if (peek - 0.05).abs() < 1e-6
        ));

        // Iron golem attack event lasts 10 ticks.
        let mut golem = MobSim::new("minecraft:iron_golem", (0.0, 0.0), 0.0, 100.0, true, 4);
        golem.entity_event(4, 10);
        golem.tick(&base_input());
        assert!(matches!(
            golem.extra,
            MobExtra::IronGolem { attack_ticks: 9 }
        ));

        // Slime landing triggers negative squish.
        let mut slime = MobSim::new("minecraft:slime", (0.0, 0.0), 0.0, 16.0, false, 5);
        let mut inp = base_input();
        inp.on_ground = true;
        slime.tick(&inp);
        assert!(matches!(
            slime.extra,
            MobExtra::CubeMob { squish, .. } if squish < 0.0
        ));
        assert!(matches!(
            slime
                .record(1.0, 16.0, 0, false, false, None, None, 4)
                .extra,
            MobExtra::CubeMob { size: 4, .. }
        ));
    }

    /// `Chicken.aiStep`, `Squid.aiStep`, `Bee`'s and the cats' own states.
    #[test]
    fn small_animals_keep_the_state_they_are_posed_by() {
        let mob = |key: &str| MobSim::new(key, (0.0, 0.0), 0.0, 10.0, true, 3);
        let mut inp = base_input();

        // Its wings are still on the ground, and beat as it falls.
        let mut hen = mob("minecraft:chicken");
        let wings = |m: &MobSim| match m.extra {
            MobExtra::Chicken {
                flap, flap_speed, ..
            } => (flap, flap_speed),
            _ => unreachable!(),
        };
        hen.tick(&inp);
        assert_eq!(wings(&hen), ((0.0, 1.8), (0.0, 0.0)));
        inp.on_ground = false;
        hen.tick(&inp);
        assert_eq!(wings(&hen), ((1.8, 3.6), (0.0, 1.0)));
        inp.on_ground = true;
        hen.tick(&inp);
        let (_, speed) = wings(&hen);
        assert!(speed.0 == 1.0 && (speed.1 - 0.7).abs() < 1e-6);

        // A squid's stroke opens its tentacles, closes them and waits for the server's next.
        let mut squid = mob("minecraft:squid");
        let arms = |m: &MobSim| match m.extra {
            MobExtra::Squid {
                tentacles,
                tilt,
                roll,
                ..
            } => (tentacles.1, tilt.1, roll.1),
            _ => unreachable!(),
        };
        inp.in_water = true;
        inp.delta = [0.1, 0.0, 0.0];
        let opened: Vec<f32> = (0..70)
            .map(|_| {
                squid.tick(&inp);
                arms(&squid).0
            })
            .collect();
        let most = opened.iter().copied().fold(0.0, f32::max);
        assert!(most > 0.7 && most < 0.79, "{most}");
        assert_eq!(opened[69], 0.0);
        let (_, tilt, roll) = arms(&squid);
        assert!((tilt + 90.0).abs() < 0.2 && roll > 0.0, "{tilt} {roll}");
        squid.entity_event(19, 0);
        squid.tick(&inp);
        assert!(arms(&squid).0 > 0.0);

        // A bee has landed when it does not move either.
        let mut bee = mob("minecraft:bee");
        let landed = |m: &MobSim| matches!(m.extra, MobExtra::Bee { landed: true, .. });
        bee.tick(&inp);
        assert!(!landed(&bee));
        inp.delta = [0.0; 3];
        bee.tick(&inp);
        assert!(landed(&bee));

        // Cats sneak by their pose and run by the flag.
        for key in ["minecraft:cat", "minecraft:ocelot"] {
            let mut cat = mob(key);
            for (pose, flags) in [
                (pose::CROUCHING, 0),
                (pose::STANDING, 8),
                (pose::STANDING, 0),
            ] {
                (inp.pose, inp.shared_flags) = (pose, flags);
                cat.tick(&inp);
                let (MobExtra::Cat {
                    crouching,
                    sprinting,
                    ..
                }
                | MobExtra::Ocelot {
                    crouching,
                    sprinting,
                }) = cat.extra
                else {
                    unreachable!()
                };
                assert_eq!(
                    (crouching, sprinting),
                    (pose == pose::CROUCHING, flags == 8)
                );
            }
        }

        // What rides it and whether it is wet are told on.
        inp.carries = true;
        let mut horse = mob("minecraft:horse");
        horse.tick(&inp);
        let r = horse.record(1.0, 10.0, 0, false, false, None, None, 0);
        assert!(r.ridden && r.in_water);
    }

    #[test]
    fn keyframe_and_procedural_mob_states_transition_as_vanilla() {
        // Frog pose -> AnimationState + swim idle.
        let mut frog = MobSim::new("minecraft:frog", (0.0, 0.0), 0.0, 10.0, true, 10);
        frog.set_pose(pose::CROAKING, 12);
        let mut inp = base_input();
        inp.in_water = true;
        inp.tick_count = 13;
        frog.tick(&inp);
        assert!(matches!(
            frog.extra,
            MobExtra::Frog { croak, swim_idle, in_water: true, .. }
                if croak.start_tick == 12 && swim_idle.start_tick == 13
        ));

        // Warden pose & entity events (attack stops roar, tendril shiver = 10 -> 9, sonic boom).
        let mut warden = MobSim::new("minecraft:warden", (0.0, 0.0), 0.0, 500.0, true, 11);
        warden.set_pose(pose::ROARING, 20);
        warden.entity_event(4, 25);
        warden.entity_event(61, 25);
        warden.entity_event(62, 30);
        warden.tick(&base_input());
        assert!(matches!(
            warden.extra,
            MobExtra::Warden { roar, attack, sonic_boom, tendril: 9, .. }
                if !roar.is_started() && attack.start_tick == 25 && sonic_boom.start_tick == 30
        ));

        // Armadillo ROLLING hides in shell after tick 5.
        let mut arma = MobSim::new("minecraft:armadillo", (0.0, 0.0), 0.0, 12.0, true, 12);
        let af = MobFields {
            armadillo_state: Some(17),
            ..MobFields::default()
        };
        arma.set_data(&af, 17, &DataValue::Id(1), 0, 10);
        for t in 1..=6 {
            let mut i = base_input();
            i.tick_count = 10 + t;
            arma.tick(&i);
        }
        assert!(matches!(
            arma.extra,
            MobExtra::Armadillo { hiding_in_shell: true, roll_up, .. } if roll_up.is_started()
        ));

        // Breeze slide -> slide_back on exit from SLIDING.
        let mut breeze = MobSim::new("minecraft:breeze", (0.0, 0.0), 0.0, 30.0, true, 13);
        breeze.set_pose(pose::SLIDING, 5);
        let mut bi = base_input();
        bi.pose = pose::STANDING;
        bi.tick_count = 10;
        breeze.tick(&bi);
        assert!(matches!(
            breeze.extra,
            MobExtra::Breeze { slide, slide_back, idle, .. }
                if !slide.is_started() && slide_back.start_tick == 10 && idle.is_started()
        ));

        // Camel sitting transition -> sit then sit_pose.
        let mut camel = MobSim::new("minecraft:camel", (0.0, 0.0), 0.0, 32.0, true, 14);
        let cf = MobFields {
            camel_pose_tick: Some(19),
            ..MobFields::default()
        };
        camel.set_data(&cf, 19, &DataValue::Long(-100), 100, 1);
        let mut ci = base_input();
        ci.game_time = 110; // pose_time = 10 (< 40) -> sit
        camel.tick(&ci);
        assert!(matches!(
            camel.extra,
            MobExtra::Camel { sit, sit_pose, .. } if sit.is_started() && !sit_pose.is_started()
        ));
        ci.game_time = 150; // pose_time = 50 (>= 40) -> sit_pose
        camel.tick(&ci);
        assert!(matches!(
            camel.extra,
            MobExtra::Camel { sit, sit_pose, .. } if !sit.is_started() && sit_pose.is_started()
        ));
    }
    #[test]
    fn animation_state_binary_animator_and_rotlerp_follow_vanilla() {
        // AnimationState.startIfStopped keeps the first start; fastForward moves the start back.
        let mut s = AnimationState::STOPPED;
        s.fast_forward(50, 1.0);
        assert!(!s.is_started());
        s.start_if_stopped(10);
        s.start_if_stopped(20);
        assert_eq!(s.start_tick, 10);
        s.fast_forward(50, 1.0);
        assert_eq!(s.start_tick, -40);
        s.animate_when(false, 30);
        assert!(!s.is_started());

        // BinaryAnimator stops at its length and counts back down to 0.
        let mut b = BinaryAnimator::new(3);
        for _ in 0..5 {
            b.tick(true);
        }
        assert_eq!((b.ticks_old, b.ticks), (3, 3));
        assert_eq!(b.factor_in_out_sine(1.0), 1.0);
        b.tick(false);
        assert_eq!((b.ticks_old, b.ticks), (3, 2));

        // WitherBoss.rotlerp takes the short way round before clamping.
        assert_eq!(rotlerp_clamped(170.0, -170.0, 10.0), 180.0);
        assert_eq!(rotlerp_clamped(-170.0, 170.0, 40.0), -190.0);
        assert_eq!(rotlerp_clamped(0.0, 5.0, 10.0), 5.0);
    }
}
