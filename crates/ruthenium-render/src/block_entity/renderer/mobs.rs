//! Living mobs (`MobRenderer` and every mob subclass in Minecraft 26.3): a data table for
//! all 90 mobs, family-based part animations for common PvP/lobby mobs with a head-look
//! fallback for the rest, and reusable overlay layers (emissive eyes, translucent gel,
//! charged energy swirls, sheep wool, collars, horse markings, crackiness, humanoid armour,
//! custom head items, elytra wings, held items, saddles, and body armour).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6, PI};

use ruthenium_data::v26_3::registries::{EntityType, VillagerProfession, VillagerType};
use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::Animations;
use ruthenium_sim::entity::mob::{MobExtra, MobRecord};
use ruthenium_sim::item::EquipmentSlot;
use ruthenium_sim::scene::{EntityRecord, Frame};

use super::entities::{DEGREES, FLASH, UNSHADED, hand_at};
use super::mob_anims::{self, AdultAxolotlPose, DragonPose};
use super::*;
use crate::block_entity::model::Moved;

/// Animation family driving a mob's per-part `Moved` transforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnimFamily {
    Humanoid {
        zombie_arms: bool,
        skeleton_bow: bool,
        piglin_ears: bool,
        enderman: bool,
        armor_prefix: Option<&'static str>,
    },
    Villager,
    Witch,
    Illager(Illager),
    Quadruped,
    Creeper,
    Goat,
    Hoglin,
    Ravager,
    Equine,
    Wolf,
    Feline,
    Fox,
    Spider,
    CubeMob,
    IronGolem,
    SnowGolem,
    Blaze,
    Ghast,
    Silverfish,
    Endermite,
    Phantom,
    Shulker,
    Bee,
    Strider,
    Squid,
    Chicken,
    Vex,
    Fish,
    Salmon,
    Tadpole,
    Pufferfish,
    Frog,
    Warden,
    Camel,
    Bat,
    Armadillo,
    Breeze,
    CopperGolem,
    Creaking,
    Nautilus,
    Rabbit,
    Sniffer,
    Axolotl,
    Allay,
    Dolphin,
    Guardian,
    EnderDragon,
    Parrot,
    Turtle,
    Wither,
}

/// Whose arms an illager holds how (`AbstractIllager.getArmPose`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Illager {
    Pillager,
    Vindicator,
    Evoker,
    Illusioner,
}

/// Dynamic render-time scale override (`LivingEntityRenderer.scale`). Static scales are
/// already baked into `model_layers.bin` in 26.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DynamicScale {
    None,
    CubeMob { downscale: bool },
    Creeper,
    Phantom,
    Wither,
}

/// Static render specification for one mob type (`minecraft:<name>`).
#[derive(Debug, Clone, Copy)]
pub(super) struct MobSpec {
    pub key: &'static str,
    pub adult_layer: &'static str,
    pub baby_layer: Option<&'static str>,
    pub adult_texture: &'static str,
    pub baby_texture: Option<&'static str>,
    pub shadow_radius: f32,
    /// `LivingEntity.getAgeScale` of a young one.
    pub baby_age_scale: f32,
    /// What its shadow is made smaller by besides (`getShadowRadius`).
    pub baby_shadow: f32,
    pub flip_degrees: f32,
    pub fullbright: bool,
    /// Uses `RenderTypes::entityCutoutCull` (back-face culling enabled) for the adult model.
    pub cull_back: bool,
    /// Uses `RenderTypes::entityCutoutCull` (back-face culling enabled) for the baby model.
    pub baby_cull_back: bool,
    pub family: AnimFamily,
    pub dynamic_scale: DynamicScale,
}

const fn mob(
    key: &'static str,
    adult_layer: &'static str,
    baby_layer: Option<&'static str>,
    adult_texture: &'static str,
    baby_texture: Option<&'static str>,
    shadow_radius: f32,
    family: AnimFamily,
) -> MobSpec {
    MobSpec {
        key,
        adult_layer,
        baby_layer,
        adult_texture,
        baby_texture,
        shadow_radius,
        baby_age_scale: 0.5,
        baby_shadow: 1.0,
        flip_degrees: 90.0,
        fullbright: false,
        cull_back: false,
        baby_cull_back: false,
        family,
        dynamic_scale: DynamicScale::None,
    }
}

#[allow(clippy::too_many_arguments)]
const fn humanoid(
    key: &'static str,
    adult_layer: &'static str,
    baby_layer: Option<&'static str>,
    adult_texture: &'static str,
    baby_texture: Option<&'static str>,
    shadow_radius: f32,
    zombie_arms: bool,
    skeleton_bow: bool,
    piglin_ears: bool,
    armor_prefix: Option<&'static str>,
) -> MobSpec {
    mob(
        key,
        adult_layer,
        baby_layer,
        adult_texture,
        baby_texture,
        shadow_radius,
        AnimFamily::Humanoid {
            zombie_arms,
            skeleton_bow,
            piglin_ears,
            enderman: false,
            armor_prefix,
        },
    )
}

/// Every living mob in Minecraft 26.3 (90 mob types).
pub(super) const MOB_SPECS: &[MobSpec] = &[
    // --- Humanoid / undead / piglin ---
    humanoid(
        "minecraft:zombie",
        "minecraft:zombie#main",
        Some("minecraft:zombie_baby#main"),
        "zombie/zombie",
        Some("zombie/zombie_baby"),
        0.5,
        true,
        false,
        false,
        Some("zombie"),
    ),
    humanoid(
        "minecraft:husk",
        "minecraft:husk#main",
        Some("minecraft:husk_baby#main"),
        "zombie/husk",
        Some("zombie/husk_baby"),
        0.5,
        true,
        false,
        false,
        Some("husk"),
    ),
    humanoid(
        "minecraft:drowned",
        "minecraft:drowned#main",
        Some("minecraft:drowned_baby#main"),
        "zombie/drowned",
        Some("zombie/drowned_baby"),
        0.5,
        true,
        false,
        false,
        Some("drowned"),
    ),
    humanoid(
        "minecraft:zombie_villager",
        "minecraft:zombie_villager#main",
        Some("minecraft:zombie_villager_baby#main"),
        "zombie_villager/zombie_villager",
        Some("zombie_villager/zombie_villager_baby"),
        0.5,
        true,
        false,
        false,
        Some("zombie_villager"),
    ),
    humanoid(
        "minecraft:giant",
        "minecraft:giant#main",
        None,
        "zombie/zombie",
        None,
        3.0,
        true,
        false,
        false,
        Some("giant"),
    ),
    humanoid(
        "minecraft:skeleton",
        "minecraft:skeleton#main",
        None,
        "skeleton/skeleton",
        None,
        0.5,
        false,
        true,
        false,
        Some("skeleton"),
    ),
    humanoid(
        "minecraft:wither_skeleton",
        "minecraft:wither_skeleton#main",
        None,
        "skeleton/wither_skeleton",
        None,
        0.5,
        false,
        true,
        false,
        Some("wither_skeleton"),
    ),
    humanoid(
        "minecraft:stray",
        "minecraft:stray#main",
        None,
        "skeleton/stray",
        None,
        0.5,
        false,
        true,
        false,
        Some("stray"),
    ),
    humanoid(
        "minecraft:bogged",
        "minecraft:bogged#main",
        None,
        "skeleton/bogged",
        None,
        0.5,
        false,
        true,
        false,
        Some("bogged"),
    ),
    humanoid(
        "minecraft:parched",
        "minecraft:parched#main",
        None,
        "skeleton/parched",
        None,
        0.5,
        false,
        true,
        false,
        Some("parched"),
    ),
    humanoid(
        "minecraft:piglin",
        "minecraft:piglin#main",
        Some("minecraft:piglin_baby#main"),
        "piglin/piglin",
        Some("piglin/piglin_baby"),
        0.5,
        false,
        false,
        true,
        Some("piglin"),
    ),
    humanoid(
        "minecraft:piglin_brute",
        "minecraft:piglin_brute#main",
        None,
        "piglin/piglin_brute",
        None,
        0.5,
        false,
        false,
        true,
        Some("piglin_brute"),
    ),
    humanoid(
        "minecraft:zombified_piglin",
        "minecraft:zombified_piglin#main",
        Some("minecraft:zombified_piglin_baby#main"),
        "piglin/zombified_piglin",
        Some("piglin/zombified_piglin_baby"),
        0.5,
        true,
        false,
        true,
        Some("zombified_piglin"),
    ),
    mob(
        "minecraft:enderman",
        "minecraft:enderman#main",
        None,
        "enderman/enderman",
        None,
        0.5,
        AnimFamily::Humanoid {
            zombie_arms: false,
            skeleton_bow: false,
            piglin_ears: false,
            enderman: true,
            armor_prefix: None,
        },
    ),
    // --- Villager / illager / witch ---
    MobSpec {
        baby_shadow: 0.5,
        ..mob(
            "minecraft:villager",
            "minecraft:villager#main",
            Some("minecraft:villager_baby#main"),
            "villager/villager",
            Some("villager/villager_baby"),
            0.5,
            AnimFamily::Villager,
        )
    },
    mob(
        "minecraft:wandering_trader",
        "minecraft:wandering_trader#main",
        None,
        "wandering_trader/wandering_trader",
        None,
        0.5,
        AnimFamily::Villager,
    ),
    mob(
        "minecraft:witch",
        "minecraft:witch#main",
        None,
        "witch/witch",
        None,
        0.5,
        AnimFamily::Witch,
    ),
    mob(
        "minecraft:pillager",
        "minecraft:pillager#main",
        None,
        "illager/pillager",
        None,
        0.5,
        AnimFamily::Illager(Illager::Pillager),
    ),
    mob(
        "minecraft:vindicator",
        "minecraft:vindicator#main",
        None,
        "illager/vindicator",
        None,
        0.5,
        AnimFamily::Illager(Illager::Vindicator),
    ),
    mob(
        "minecraft:evoker",
        "minecraft:evoker#main",
        None,
        "illager/evoker",
        None,
        0.5,
        AnimFamily::Illager(Illager::Evoker),
    ),
    mob(
        "minecraft:illusioner",
        "minecraft:illusioner#main",
        None,
        "illager/illusioner",
        None,
        0.5,
        AnimFamily::Illager(Illager::Illusioner),
    ),
    mob(
        "minecraft:vex",
        "minecraft:vex#main",
        None,
        "illager/vex",
        None,
        0.3,
        AnimFamily::Vex,
    ),
    // --- Quadrupeds ---
    MobSpec {
        dynamic_scale: DynamicScale::Creeper,
        ..mob(
            "minecraft:creeper",
            "minecraft:creeper#main",
            None,
            "creeper/creeper",
            None,
            0.5,
            AnimFamily::Creeper,
        )
    },
    mob(
        "minecraft:cow",
        "minecraft:cow#main",
        Some("minecraft:cow_baby#main"),
        "cow/cow_temperate",
        Some("cow/cow_temperate_baby"),
        0.7,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:mooshroom",
        "minecraft:mooshroom#main",
        Some("minecraft:mooshroom_baby#main"),
        "cow/mooshroom_red",
        Some("cow/mooshroom_red_baby"),
        0.7,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:pig",
        "minecraft:pig#main",
        Some("minecraft:pig_baby#main"),
        "pig/pig_temperate",
        Some("pig/pig_temperate_baby"),
        0.7,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:sheep",
        "minecraft:sheep#main",
        Some("minecraft:sheep_baby#main"),
        "sheep/sheep",
        Some("sheep/sheep_baby"),
        0.7,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:llama",
        "minecraft:llama#main",
        Some("minecraft:llama_baby#main"),
        "llama/llama_creamy",
        Some("llama/llama_creamy_baby"),
        0.7,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:trader_llama",
        "minecraft:trader_llama#main",
        Some("minecraft:trader_llama_baby#main"),
        "llama/llama_creamy",
        Some("llama/llama_creamy_baby"),
        0.7,
        AnimFamily::Quadruped,
    ),
    MobSpec {
        baby_age_scale: 0.55,
        ..mob(
            "minecraft:goat",
            "minecraft:goat#main",
            Some("minecraft:goat_baby#main"),
            "goat/goat",
            Some("goat/goat_baby"),
            0.7,
            AnimFamily::Goat,
        )
    },
    mob(
        "minecraft:polar_bear",
        "minecraft:polar_bear#main",
        Some("minecraft:polar_bear_baby#main"),
        "bear/polarbear",
        Some("bear/polarbear_baby"),
        0.9,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:hoglin",
        "minecraft:hoglin#main",
        Some("minecraft:hoglin_baby#main"),
        "hoglin/hoglin",
        Some("hoglin/hoglin_baby"),
        0.7,
        AnimFamily::Hoglin,
    ),
    mob(
        "minecraft:zoglin",
        "minecraft:zoglin#main",
        Some("minecraft:zoglin_baby#main"),
        "hoglin/zoglin",
        Some("hoglin/zoglin_baby"),
        0.7,
        AnimFamily::Hoglin,
    ),
    mob(
        "minecraft:ravager",
        "minecraft:ravager#main",
        None,
        "illager/ravager",
        None,
        1.1,
        AnimFamily::Ravager,
    ),
    // --- Companions, birds, mounts ---
    mob(
        "minecraft:wolf",
        "minecraft:wolf#main",
        Some("minecraft:wolf_baby#main"),
        "wolf/wolf",
        Some("wolf/wolf_baby"),
        0.5,
        AnimFamily::Wolf,
    ),
    mob(
        "minecraft:cat",
        "minecraft:cat#main",
        Some("minecraft:cat_baby#main"),
        "cat/cat_tabby",
        Some("cat/cat_tabby_baby"),
        0.4,
        AnimFamily::Feline,
    ),
    mob(
        "minecraft:ocelot",
        "minecraft:ocelot#main",
        Some("minecraft:ocelot_baby#main"),
        "cat/ocelot",
        Some("cat/ocelot_baby"),
        0.4,
        AnimFamily::Feline,
    ),
    mob(
        "minecraft:fox",
        "minecraft:fox#main",
        Some("minecraft:fox_baby#main"),
        "fox/fox",
        Some("fox/fox_baby"),
        0.4,
        AnimFamily::Fox,
    ),
    mob(
        "minecraft:chicken",
        "minecraft:chicken#main",
        Some("minecraft:chicken_baby#main"),
        "chicken/chicken_temperate",
        Some("chicken/chicken_temperate_baby"),
        0.3,
        AnimFamily::Chicken,
    ),
    mob(
        "minecraft:horse",
        "minecraft:horse#main",
        Some("minecraft:horse_baby#main"),
        "horse/horse_white",
        Some("horse/horse_white_baby"),
        0.75,
        AnimFamily::Equine,
    ),
    mob(
        "minecraft:donkey",
        "minecraft:donkey#main",
        Some("minecraft:donkey_baby#main"),
        "horse/donkey",
        Some("horse/donkey_baby"),
        0.75,
        AnimFamily::Equine,
    ),
    mob(
        "minecraft:mule",
        "minecraft:mule#main",
        Some("minecraft:mule_baby#main"),
        "horse/mule",
        Some("horse/mule_baby"),
        0.75,
        AnimFamily::Equine,
    ),
    mob(
        "minecraft:skeleton_horse",
        "minecraft:skeleton_horse#main",
        Some("minecraft:skeleton_horse_baby#main"),
        "horse/horse_skeleton",
        Some("horse/horse_skeleton_baby"),
        0.75,
        AnimFamily::Equine,
    ),
    mob(
        "minecraft:zombie_horse",
        "minecraft:zombie_horse#main",
        Some("minecraft:zombie_horse_baby#main"),
        "horse/horse_zombie",
        Some("horse/horse_zombie_baby"),
        0.75,
        AnimFamily::Equine,
    ),
    MobSpec {
        baby_age_scale: 0.6,
        ..mob(
            "minecraft:camel",
            "minecraft:camel#main",
            Some("minecraft:camel_baby#main"),
            "camel/camel",
            Some("camel/camel_baby"),
            0.7,
            AnimFamily::Camel,
        )
    },
    mob(
        "minecraft:camel_husk",
        "minecraft:camel#main",
        None,
        "camel/camel_husk",
        None,
        0.7,
        AnimFamily::Camel,
    ),
    // --- Spiders, cubes, iconic hostiles & golems ---
    MobSpec {
        flip_degrees: 180.0,
        ..mob(
            "minecraft:spider",
            "minecraft:spider#main",
            None,
            "spider/spider",
            None,
            0.8,
            AnimFamily::Spider,
        )
    },
    MobSpec {
        flip_degrees: 180.0,
        ..mob(
            "minecraft:cave_spider",
            "minecraft:cave_spider#main",
            None,
            "spider/cave_spider",
            None,
            0.56,
            AnimFamily::Spider,
        )
    },
    MobSpec {
        dynamic_scale: DynamicScale::CubeMob { downscale: true },
        ..mob(
            "minecraft:slime",
            "minecraft:slime#main",
            None,
            "slime/slime",
            None,
            0.25,
            AnimFamily::CubeMob,
        )
    },
    MobSpec {
        fullbright: true,
        dynamic_scale: DynamicScale::CubeMob { downscale: false },
        ..mob(
            "minecraft:magma_cube",
            "minecraft:magma_cube#main",
            None,
            "slime/magmacube",
            None,
            0.25,
            AnimFamily::CubeMob,
        )
    },
    MobSpec {
        dynamic_scale: DynamicScale::CubeMob { downscale: true },
        ..mob(
            "minecraft:sulfur_cube",
            "minecraft:sulfur_cube#main",
            None,
            "sulfur_cube/sulfur_cube_outer",
            None,
            0.25,
            AnimFamily::CubeMob,
        )
    },
    MobSpec {
        fullbright: true,
        ..mob(
            "minecraft:blaze",
            "minecraft:blaze#main",
            None,
            "blaze/blaze",
            None,
            0.5,
            AnimFamily::Blaze,
        )
    },
    mob(
        "minecraft:ghast",
        "minecraft:ghast#main",
        None,
        "ghast/ghast",
        None,
        1.5,
        AnimFamily::Ghast,
    ),
    MobSpec {
        baby_age_scale: 0.2375,
        ..mob(
            "minecraft:happy_ghast",
            "minecraft:happy_ghast#main",
            Some("minecraft:happy_ghast_baby#main"),
            "ghast/happy_ghast",
            Some("ghast/happy_ghast_baby"),
            2.0,
            AnimFamily::Ghast,
        )
    },
    mob(
        "minecraft:iron_golem",
        "minecraft:iron_golem#main",
        None,
        "iron_golem/iron_golem",
        None,
        0.7,
        AnimFamily::IronGolem,
    ),
    mob(
        "minecraft:snow_golem",
        "minecraft:snow_golem#main",
        None,
        "snow_golem/snow_golem",
        None,
        0.5,
        AnimFamily::SnowGolem,
    ),
    MobSpec {
        flip_degrees: 180.0,
        ..mob(
            "minecraft:silverfish",
            "minecraft:silverfish#main",
            None,
            "silverfish/silverfish",
            None,
            0.3,
            AnimFamily::Silverfish,
        )
    },
    MobSpec {
        flip_degrees: 180.0,
        ..mob(
            "minecraft:endermite",
            "minecraft:endermite#main",
            None,
            "endermite/endermite",
            None,
            0.3,
            AnimFamily::Endermite,
        )
    },
    MobSpec {
        dynamic_scale: DynamicScale::Phantom,
        ..mob(
            "minecraft:phantom",
            "minecraft:phantom#main",
            None,
            "phantom/phantom",
            None,
            0.75,
            AnimFamily::Phantom,
        )
    },
    mob(
        "minecraft:shulker",
        "minecraft:shulker#main",
        None,
        "shulker/shulker",
        None,
        0.0,
        AnimFamily::Shulker,
    ),
    mob(
        "minecraft:bee",
        "minecraft:bee#main",
        Some("minecraft:bee_baby#main"),
        "bee/bee",
        Some("bee/bee_baby"),
        0.4,
        AnimFamily::Bee,
    ),
    MobSpec {
        baby_shadow: 0.5,
        ..mob(
            "minecraft:strider",
            "minecraft:strider#main",
            Some("minecraft:strider_baby#main"),
            "strider/strider",
            Some("strider/strider_baby"),
            0.5,
            AnimFamily::Strider,
        )
    },
    mob(
        "minecraft:squid",
        "minecraft:squid#main",
        Some("minecraft:squid_baby#main"),
        "squid/squid",
        Some("squid/squid_baby"),
        0.7,
        AnimFamily::Squid,
    ),
    mob(
        "minecraft:glow_squid",
        "minecraft:glow_squid#main",
        Some("minecraft:glow_squid_baby#main"),
        "squid/glow_squid",
        Some("squid/glow_squid_baby"),
        0.7,
        AnimFamily::Squid,
    ),
    // --- Keyframe & special procedural mobs ---
    MobSpec {
        fullbright: true,
        ..mob(
            "minecraft:allay",
            "minecraft:allay#main",
            None,
            "allay/allay",
            None,
            0.4,
            AnimFamily::Allay,
        )
    },
    MobSpec {
        baby_age_scale: 0.6,
        ..mob(
            "minecraft:armadillo",
            "minecraft:armadillo#main",
            Some("minecraft:armadillo_baby#main"),
            "armadillo/armadillo",
            Some("armadillo/armadillo_baby"),
            0.4,
            AnimFamily::Armadillo,
        )
    },
    mob(
        "minecraft:axolotl",
        "minecraft:axolotl#main",
        Some("minecraft:axolotl_baby#main"),
        "axolotl/axolotl_lucy",
        Some("axolotl/axolotl_lucy_baby"),
        0.5,
        AnimFamily::Axolotl,
    ),
    // `BatModel`: `RenderTypes::entityCutoutCull` (zero-thickness ears/wings/feet).
    MobSpec {
        cull_back: true,
        baby_cull_back: true,
        ..mob(
            "minecraft:bat",
            "minecraft:bat#main",
            None,
            "bat/bat",
            None,
            0.25,
            AnimFamily::Bat,
        )
    },
    mob(
        "minecraft:breeze",
        "minecraft:breeze#main",
        None,
        "breeze/breeze",
        None,
        0.5,
        AnimFamily::Breeze,
    ),
    mob(
        "minecraft:cod",
        "minecraft:cod#main",
        None,
        "fish/cod",
        None,
        0.3,
        AnimFamily::Fish,
    ),
    mob(
        "minecraft:copper_golem",
        "minecraft:copper_golem#main",
        None,
        "copper_golem/copper_golem",
        None,
        0.5,
        AnimFamily::CopperGolem,
    ),
    mob(
        "minecraft:creaking",
        "minecraft:creaking#main",
        None,
        "creaking/creaking",
        None,
        0.6,
        AnimFamily::Creaking,
    ),
    MobSpec {
        baby_age_scale: 0.65,
        ..mob(
            "minecraft:dolphin",
            "minecraft:dolphin#main",
            Some("minecraft:dolphin_baby#main"),
            "dolphin/dolphin",
            Some("dolphin/dolphin_baby"),
            0.7,
            AnimFamily::Dolphin,
        )
    },
    mob(
        "minecraft:elder_guardian",
        "minecraft:elder_guardian#main",
        None,
        "guardian/guardian_elder",
        None,
        1.2,
        AnimFamily::Guardian,
    ),
    mob(
        "minecraft:ender_dragon",
        "minecraft:ender_dragon#main",
        None,
        "enderdragon/dragon",
        None,
        0.5,
        AnimFamily::EnderDragon,
    ),
    mob(
        "minecraft:frog",
        "minecraft:frog#main",
        None,
        "frog/frog_temperate",
        None,
        0.3,
        AnimFamily::Frog,
    ),
    mob(
        "minecraft:guardian",
        "minecraft:guardian#main",
        None,
        "guardian/guardian",
        None,
        0.5,
        AnimFamily::Guardian,
    ),
    mob(
        "minecraft:nautilus",
        "minecraft:nautilus#main",
        Some("minecraft:nautilus_baby#main"),
        "nautilus/nautilus",
        Some("nautilus/nautilus_baby"),
        0.7,
        AnimFamily::Nautilus,
    ),
    mob(
        "minecraft:panda",
        "minecraft:panda#main",
        Some("minecraft:panda_baby#main"),
        "panda/panda",
        Some("panda/panda_baby"),
        0.9,
        AnimFamily::Quadruped,
    ),
    mob(
        "minecraft:parrot",
        "minecraft:parrot#main",
        None,
        "parrot/parrot_red_blue",
        None,
        0.3,
        AnimFamily::Parrot,
    ),
    mob(
        "minecraft:pufferfish",
        "minecraft:pufferfish_big#main",
        None,
        "fish/pufferfish",
        None,
        0.1,
        AnimFamily::Pufferfish,
    ),
    mob(
        "minecraft:rabbit",
        "minecraft:rabbit#main",
        Some("minecraft:rabbit_baby#main"),
        "rabbit/rabbit_brown",
        Some("rabbit/rabbit_brown_baby"),
        0.3,
        AnimFamily::Rabbit,
    ),
    mob(
        "minecraft:salmon",
        "minecraft:salmon#main",
        None,
        "fish/salmon",
        None,
        0.4,
        AnimFamily::Salmon,
    ),
    mob(
        "minecraft:sniffer",
        "minecraft:sniffer#main",
        Some("minecraft:sniffer_baby#main"),
        "sniffer/sniffer",
        Some("sniffer/snifflet"),
        1.1,
        AnimFamily::Sniffer,
    ),
    mob(
        "minecraft:tadpole",
        "minecraft:tadpole#main",
        None,
        "tadpole/tadpole",
        None,
        0.14,
        AnimFamily::Tadpole,
    ),
    mob(
        "minecraft:tropical_fish",
        "minecraft:tropical_fish_small#main",
        None,
        "fish/tropical_a",
        None,
        0.15,
        AnimFamily::Fish,
    ),
    // `BabyTurtleModel`: `RenderTypes::entityCutoutCull` (zero-thickness baby legs).
    MobSpec {
        baby_age_scale: 0.3,
        baby_shadow: 0.83,
        baby_cull_back: true,
        ..mob(
            "minecraft:turtle",
            "minecraft:turtle#main",
            Some("minecraft:turtle_baby#main"),
            "turtle/turtle",
            Some("turtle/turtle_baby"),
            0.7,
            AnimFamily::Turtle,
        )
    },
    mob(
        "minecraft:warden",
        "minecraft:warden#main",
        None,
        "warden/warden",
        None,
        0.9,
        AnimFamily::Warden,
    ),
    MobSpec {
        dynamic_scale: DynamicScale::Wither,
        ..mob(
            "minecraft:wither",
            "minecraft:wither#main",
            None,
            "wither/wither",
            None,
            1.0,
            AnimFamily::Wither,
        )
    },
    mob(
        "minecraft:zombie_nautilus",
        "minecraft:zombie_nautilus#main",
        None,
        "nautilus/zombie_nautilus",
        None,
        0.7,
        AnimFamily::Nautilus,
    ),
];

/// Extra variant & overlay textures loaded lazily for mobs (below `textures/entity/`).
const EXTRA_MOB_TEXTURES: &[&str] = &[
    // (Not mobs: llama spit and shulker bullets, [`super::spit_bullet`].)
    super::spit_bullet::SPIT_TEXTURE,
    super::spit_bullet::BULLET_TEXTURE,
    "zombie/drowned_outer_layer",
    "zombie/drowned_outer_layer_baby",
    "skeleton/stray_overlay",
    "skeleton/bogged_overlay",
    "creeper/creeper_armor",
    "spider/spider_eyes",
    "enderman/enderman_eyes",
    "phantom/phantom_eyes",
    "sheep/sheep_wool",
    "sheep/sheep_wool_baby",
    "sheep/sheep_wool_undercoat",
    "wolf/wolf_tame",
    "wolf/wolf_tame_baby",
    "wolf/wolf_angry",
    "wolf/wolf_angry_baby",
    "wolf/wolf_collar",
    "wolf/wolf_collar_baby",
    "cat/cat_collar",
    "cat/cat_collar_baby",
    "ghast/ghast_shooting",
    "ghast/happy_ghast_ropes",
    "illager/vex_charging",
    "iron_golem/iron_golem_crackiness_low",
    "iron_golem/iron_golem_crackiness_medium",
    "iron_golem/iron_golem_crackiness_high",
    "strider/strider_cold",
    "strider/strider_cold_baby",
    "bee/bee_angry",
    "bee/bee_angry_baby",
    "bee/bee_nectar",
    "bee/bee_nectar_baby",
    "bee/bee_angry_nectar",
    "bee/bee_angry_nectar_baby",
    "cow/mooshroom_brown",
    "cow/mooshroom_brown_baby",
    "horse/horse_creamy",
    "horse/horse_creamy_baby",
    "horse/horse_chestnut",
    "horse/horse_chestnut_baby",
    "horse/horse_brown",
    "horse/horse_brown_baby",
    "horse/horse_black",
    "horse/horse_black_baby",
    "horse/horse_gray",
    "horse/horse_gray_baby",
    "horse/horse_darkbrown",
    "horse/horse_darkbrown_baby",
    "horse/horse_markings_white",
    "horse/horse_markings_white_baby",
    "horse/horse_markings_whitefield",
    "horse/horse_markings_whitefield_baby",
    "horse/horse_markings_whitedots",
    "horse/horse_markings_whitedots_baby",
    "horse/horse_markings_blackdots",
    "horse/horse_markings_blackdots_baby",
    "llama/llama_white",
    "llama/llama_white_baby",
    "llama/llama_brown",
    "llama/llama_brown_baby",
    "llama/llama_gray",
    "llama/llama_gray_baby",
    "sulfur_cube/sulfur_cube_inner",
    "breeze/breeze_eyes",
    "breeze/breeze_wind",
    "copper_golem/copper_golem_exposed",
    "copper_golem/copper_golem_weathered",
    "copper_golem/copper_golem_oxidized",
    "copper_golem/copper_golem_eyes",
    "copper_golem/copper_golem_eyes_exposed",
    "copper_golem/copper_golem_eyes_weathered",
    "copper_golem/copper_golem_eyes_oxidized",
    "creaking/creaking_eyes",
    "warden/warden_bioluminescent_layer",
    "warden/warden_pulsating_spots_1",
    "warden/warden_pulsating_spots_2",
    "warden/warden_heart",
    "wither/wither_invulnerable",
    "wither/wither_armor",
];

/// Equipment directories loaded lazily alongside mob textures (saddles & mob body armour).
pub const MOB_EQUIPMENT_DIRS: &[&str] = &[
    "equipment/pig_saddle",
    "equipment/horse_saddle",
    "equipment/donkey_saddle",
    "equipment/mule_saddle",
    "equipment/skeleton_horse_saddle",
    "equipment/zombie_horse_saddle",
    "equipment/strider_saddle",
    "equipment/camel_saddle",
    "equipment/camel_husk_saddle",
    "equipment/nautilus_saddle",
    "equipment/horse_body",
    "equipment/wolf_body",
    "equipment/llama_body",
    "equipment/happy_ghast_body",
    "equipment/nautilus_body",
];

/// Whether a villager picture's hat covers the others' (`VillagerMetadataSection.Hat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VillagerHat {
    None,
    Partial,
    Full,
}

impl VillagerHat {
    /// From the `villager` section's `hat` of a picture's metadata.
    pub fn parse(name: &str) -> VillagerHat {
        match name {
            "partial" => VillagerHat::Partial,
            "full" => VillagerHat::Full,
            _ => VillagerHat::None,
        }
    }
}

/// `VillagerProfessionLayer.LEVEL_LOCATIONS`, levels 1 to 5.
const VILLAGER_LEVELS: [&str; 5] = ["stone", "iron", "gold", "emerald", "diamond"];

/// The villagers' and zombie villagers' clothes, by their path below `textures/entity`.
fn villager_texture_paths() -> Vec<String> {
    let short = |name: &'static str| name.strip_prefix("minecraft:").unwrap_or(name);
    let mut out = Vec::new();
    for dir in ["villager", "zombie_villager"] {
        for kind in VillagerType::NAMES {
            out.push(format!("{dir}/type/{}", short(kind)));
            out.push(format!("{dir}/baby/{}", short(kind)));
        }
        // (No profession has no picture: nothing is drawn for it.)
        for profession in &VillagerProfession::NAMES[1..] {
            out.push(format!("{dir}/profession/{}", short(profession)));
        }
        for level in VILLAGER_LEVELS {
            out.push(format!("{dir}/profession_level/{level}"));
        }
    }
    out
}

/// The pictures whose metadata says how villagers' hats cover each other.
pub fn villager_hat_paths() -> Vec<String> {
    villager_texture_paths()
        .into_iter()
        .filter(|p| p.contains("/type/") || p.contains("/profession/"))
        .collect()
}

/// Every mob texture path (below `textures/entity/`, without `.png`) that may be uploaded
/// lazily when a mob of that kind appears in the world.
pub fn mob_texture_paths() -> Vec<String> {
    let mut out = Vec::with_capacity(MOB_SPECS.len() * 2 + EXTRA_MOB_TEXTURES.len());
    let mut push = |p: &str| {
        if !out.iter().any(|s| s == p) {
            out.push(p.to_owned());
        }
    };
    for s in MOB_SPECS {
        push(s.adult_texture);
        if let Some(b) = s.baby_texture {
            push(b);
        }
    }
    for &p in EXTRA_MOB_TEXTURES {
        push(p);
    }
    for p in villager_texture_paths() {
        push(&p);
    }
    out
}

/// Pre-resolved `ModelSet` layer indices and lazily cached default `TextureId`s for every
/// [`MOB_SPECS`] entry, eliminating per-mob `FastMap<String>` hash lookups on every frame.
pub(super) struct MobLayerCache {
    layers: Vec<(Option<usize>, Option<usize>)>,
    textures: Vec<(Option<TextureId>, Option<TextureId>)>,
    sheep_undercoat_layer: Option<usize>,
    sheep_wool_layer: Option<usize>,
    sheep_wool_baby_layer: Option<usize>,
    sheep_undercoat_tex: Option<TextureId>,
    sheep_wool_tex: Option<TextureId>,
    sheep_wool_baby_tex: Option<TextureId>,
}

impl MobLayerCache {
    pub(super) fn new(models: &ModelSet) -> Self {
        let layers = MOB_SPECS
            .iter()
            .map(|s| {
                (
                    models.layer_index(s.adult_layer),
                    s.baby_layer.and_then(|b| models.layer_index(b)),
                )
            })
            .collect();
        let textures = vec![(None, None); MOB_SPECS.len()];
        Self {
            layers,
            textures,
            sheep_undercoat_layer: models.layer_index("minecraft:sheep#wool_undercoat"),
            sheep_wool_layer: models.layer_index("minecraft:sheep#wool"),
            sheep_wool_baby_layer: models.layer_index("minecraft:sheep_baby#wool"),
            sheep_undercoat_tex: None,
            sheep_wool_tex: None,
            sheep_wool_baby_tex: None,
        }
    }

    pub(super) fn clear_textures(&mut self) {
        self.textures.fill((None, None));
        self.sheep_undercoat_tex = None;
        self.sheep_wool_tex = None;
        self.sheep_wool_baby_tex = None;
    }
}

/// Finds the dense [`MOB_SPECS`] index for an entity type registry id, if it is a mob.
pub(super) fn spec_index_of(entity_type: i32) -> Option<usize> {
    static BY_ID: std::sync::OnceLock<[Option<u16>; 256]> = std::sync::OnceLock::new();
    let table = BY_ID.get_or_init(|| {
        let mut arr = [None; 256];
        for (id, slot) in arr.iter_mut().enumerate() {
            if let Some(et) = EntityType::from_id(id as u32) {
                let name = et.name();
                *slot = MOB_SPECS
                    .iter()
                    .position(|s| s.key == name)
                    .map(|i| i as u16);
            }
        }
        arr
    });
    let id = u32::try_from(entity_type).ok()? as usize;
    if let Some(&idx) = table.get(id) {
        return idx.map(usize::from);
    }
    EntityType::from_id(id as u32).and_then(|et| {
        let name = et.name();
        MOB_SPECS.iter().position(|s| s.key == name)
    })
}

/// Horse coat texture by `Variant` ordinal (`0..7`).
fn horse_coat_texture(coat: u8, baby: bool) -> &'static str {
    match (coat % 7, baby) {
        (0, false) => "horse/horse_white",
        (0, true) => "horse/horse_white_baby",
        (1, false) => "horse/horse_creamy",
        (1, true) => "horse/horse_creamy_baby",
        (2, false) => "horse/horse_chestnut",
        (2, true) => "horse/horse_chestnut_baby",
        (3, false) => "horse/horse_brown",
        (3, true) => "horse/horse_brown_baby",
        (4, false) => "horse/horse_black",
        (4, true) => "horse/horse_black_baby",
        (5, false) => "horse/horse_gray",
        (5, true) => "horse/horse_gray_baby",
        (_, false) => "horse/horse_darkbrown",
        (_, true) => "horse/horse_darkbrown_baby",
    }
}

/// Horse markings overlay texture by `Markings` ordinal (`1..=4`).
fn horse_marking_texture(markings: u8, baby: bool) -> Option<&'static str> {
    Some(match (markings, baby) {
        (1, false) => "horse/horse_markings_white",
        (1, true) => "horse/horse_markings_white_baby",
        (2, false) => "horse/horse_markings_whitefield",
        (2, true) => "horse/horse_markings_whitefield_baby",
        (3, false) => "horse/horse_markings_whitedots",
        (3, true) => "horse/horse_markings_whitedots_baby",
        (4, false) => "horse/horse_markings_blackdots",
        (4, true) => "horse/horse_markings_blackdots_baby",
        _ => return None,
    })
}

/// Llama coat texture by variant (`0..4`).
fn llama_texture(variant: u8, baby: bool) -> &'static str {
    match (variant % 4, baby) {
        (0, false) => "llama/llama_creamy",
        (0, true) => "llama/llama_creamy_baby",
        (1, false) => "llama/llama_white",
        (1, true) => "llama/llama_white_baby",
        (2, false) => "llama/llama_brown",
        (2, true) => "llama/llama_brown_baby",
        (_, false) => "llama/llama_gray",
        (_, true) => "llama/llama_gray_baby",
    }
}

/// `IronGolemModel.triangleWave`.
fn tri_wave(t: f32, period: f32) -> f32 {
    ((t % period - period * 0.5).abs() - period * 0.25) / (period * 0.25)
}

/// `LivingEntityRenderer.solveBodyRot`: body yaw, clamped to within 85° of head yaw while
/// riding another living entity.
fn solve_body_rot(mob: &MobRecord, head_rot: f32, partial: f32) -> f32 {
    if let Some((vo, vn)) = mob.vehicle_body {
        let mut body = mth::rot_lerp(partial, vo, vn);
        let diff = mth::wrap_degrees(head_rot - body).clamp(-85.0, 85.0);
        body = head_rot - diff;
        if diff.abs() > 50.0 {
            body += diff * 0.2;
        }
        body
    } else {
        mth::rot_lerp(partial, mob.body_rot.0, mob.body_rot.1)
    }
}

/// `ShulkerRenderer.setupRotations` orientation for `attach_face` (`Direction` ordinal).
fn shulker_attach_transform(at: Affine, attach_face: u8) -> Affine {
    // Rotate about the shulker's centre `(0, 0.5, 0)` to point from Down to `attach_face.opposite()`.
    let c = at.translate([0.0, 0.5, 0.0]);
    let rotated = match attach_face {
        1 => c.rotate_x(PI),         // Up -> opposite Down (flip)
        2 => c.rotate_x(FRAC_PI_2),  // North -> opposite South
        3 => c.rotate_x(-FRAC_PI_2), // South -> opposite North
        4 => c.rotate_z(-FRAC_PI_2), // West -> opposite East
        5 => c.rotate_z(FRAC_PI_2),  // East -> opposite West
        _ => c,                      // Down -> standing upright
    };
    rotated.translate([0.0, -0.5, 0.0])
}

/// Precomputed per-mob humanoid limb angles (hoisted out of `pose_part` so trig runs once
/// per humanoid mob instead of ~14× across every model part).
#[derive(Clone, Copy)]
pub(super) struct HumanoidPose {
    r_arm: [f32; 3],
    l_arm: [f32; 3],
    r_leg: [f32; 3],
    l_leg: [f32; 3],
    body_y: f32,
    /// The right ear's and the left's.
    ear_swing: [f32; 2],
}

/// How the right leg and the left are turned on a mount (`isPassenger`).
const RIDING_LEGS: ([f32; 3], [f32; 3]) = (
    [-1.413_716_7, PI / 10.0, 0.078_539_82],
    [-1.413_716_7, -PI / 10.0, -0.078_539_82],
);

impl HumanoidPose {
    fn compute(
        s: &AnimState<'_>,
        zombie_arms: bool,
        skeleton_bow: bool,
        piglin_ears: bool,
        enderman: bool,
    ) -> Self {
        let (mut r_arm_x, mut l_arm_x, mut r_leg_x, mut l_leg_x) = if s.walk_speed != 0.0 {
            let c0 = s.walk_cos0;
            let c1 = s.walk_cos1;
            (
                c1 * 2.0 * s.walk_speed * 0.5,
                c0 * 2.0 * s.walk_speed * 0.5,
                c0 * 1.4 * s.walk_speed,
                c1 * 1.4 * s.walk_speed,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
        let mut r_arm_z = 0.0;
        let mut l_arm_z = 0.0;
        let mut r_arm_y = 0.0;
        let mut l_arm_y = 0.0;
        let mut body_y = 0.0;
        if s.riding {
            r_arm_x -= PI / 5.0;
            l_arm_x -= PI / 5.0;
        }

        if zombie_arms {
            // (A young one that holds something lets its arms hang.)
            let raised = !s.baby || !s.holding_item;
            let sign = if raised { 1.0 } else { -1.0 };
            let f = mth::sin(f64::from(s.swing * PI)) * sign;
            let g = mth::sin(f64::from((1.0 - (1.0 - s.swing).powi(2)) * PI));
            let base = match (raised, s.aggressive) {
                (false, _) => 0.0,
                (true, true) => -PI / 1.5,
                (true, false) => -PI / 2.25,
            };
            r_arm_z = 0.0;
            l_arm_z = 0.0;
            r_arm_y = -(0.1 - f * 0.6) * sign;
            l_arm_y = (0.1 - f * 0.6) * sign;
            r_arm_x = base + f * 1.2 - g * 0.4;
            l_arm_x = base + f * 1.2 - g * 0.4;
            let bob_z = mth::cos(f64::from(s.age * 0.09)) * 0.05 + 0.05;
            let bob_x = mth::sin(f64::from(s.age * 0.067)) * 0.05;
            r_arm_z += bob_z;
            l_arm_z -= bob_z;
            r_arm_x += bob_x;
            l_arm_x -= bob_x;
        } else if skeleton_bow && s.aggressive {
            if s.holding_bow {
                if s.left_handed {
                    l_arm_y = 0.1 + s.head_yaw;
                    r_arm_y = -0.5 + s.head_yaw;
                } else {
                    r_arm_y = -0.1 + s.head_yaw;
                    l_arm_y = 0.5 + s.head_yaw;
                }
                r_arm_x = -FRAC_PI_2 + s.head_pitch;
                l_arm_x = -FRAC_PI_2 + s.head_pitch;
            } else {
                let f = mth::sin(f64::from(s.swing * PI));
                let g = mth::sin(f64::from((1.0 - (1.0 - s.swing).powi(2)) * PI));
                r_arm_y = -(0.1 - f * 0.6);
                l_arm_y = 0.1 - f * 0.6;
                r_arm_x = -FRAC_PI_2 - (f * 1.2 - g * 0.4);
                l_arm_x = -FRAC_PI_2 - (f * 1.2 - g * 0.4);
            }
        } else if s.holding_crossbow {
            r_arm_y = -0.3 + s.head_yaw;
            l_arm_y = 0.6 + s.head_yaw;
            r_arm_x = -FRAC_PI_2 + s.head_pitch + 0.1;
            l_arm_x = -1.5 + s.head_pitch;
        } else if s.swing > 0.0 {
            body_y = mth::sin(f64::from(s.swing.sqrt() * PI * 2.0)) * 0.2;
            let left = s.swing_off_hand ^ s.left_handed;
            if left {
                body_y = -body_y;
            }
            let f = 1.0 - s.swing;
            let f = 1.0 - f * f * f;
            let g = mth::sin(f64::from(f * PI));
            let s_sin = mth::sin(f64::from(s.swing * PI));
            let h = s_sin * -(s.head_pitch - 0.7) * 0.75;
            if left {
                l_arm_x -= g * 1.2 + h;
                l_arm_y += body_y * 2.0;
                l_arm_z += s_sin * -0.4;
            } else {
                r_arm_x -= g * 1.2 + h;
                r_arm_y += body_y * 2.0;
                r_arm_z += s_sin * -0.4;
            }
        }

        if !zombie_arms {
            let bob_z = mth::cos(f64::from(s.age * 0.09)) * 0.05 + 0.05;
            let bob_x = mth::sin(f64::from(s.age * 0.067)) * 0.05;
            r_arm_z += bob_z;
            l_arm_z -= bob_z;
            r_arm_x += bob_x;
            l_arm_x -= bob_x;
        }
        if enderman {
            r_arm_x = (r_arm_x * 0.5).clamp(-0.4, 0.4);
            l_arm_x = (l_arm_x * 0.5).clamp(-0.4, 0.4);
            r_leg_x = (r_leg_x * 0.5).clamp(-0.4, 0.4);
            l_leg_x = (l_leg_x * 0.5).clamp(-0.4, 0.4);
            if matches!(s.extra, MobExtra::Enderman { carry, .. } if *carry != 0) {
                r_arm_x = -0.5;
                l_arm_x = -0.5;
                r_arm_z = 0.05;
                l_arm_z = -0.05;
            }
        }
        let ear_swing = if piglin_ears {
            let often = s.age * 0.1 + s.walk_pos * 0.5;
            let far = 0.08 + s.walk_speed * 0.4;
            [often, often * 1.2].map(|t| mth::cos(f64::from(t)) * far)
        } else {
            [0.0; 2]
        };
        let (r_leg, l_leg) = if s.riding {
            RIDING_LEGS
        } else {
            ([r_leg_x, 0.005, 0.005], [l_leg_x, -0.005, -0.005])
        };
        Self {
            r_arm: [r_arm_x, r_arm_y, r_arm_z],
            l_arm: [l_arm_x, l_arm_y, l_arm_z],
            r_leg,
            l_leg,
            body_y,
            ear_swing,
        }
    }
}

/// Per-frame animation parameters passed to the family pose evaluator.
#[derive(Clone, Copy)]
pub(super) struct AnimState<'a> {
    pub(super) head_yaw: f32,   // radians, relative to body
    pub(super) head_pitch: f32, // radians
    pub(super) body_rot: f32,   // degrees
    pub(super) walk_pos: f32,
    pub(super) walk_speed: f32,
    /// Precomputed `mth::cos(walk_pos * 0.6662)` and `mth::cos(walk_pos * 0.6662 + PI)`
    /// (zero when `walk_speed == 0.0`), hoisted once per mob instead of per model part.
    pub(super) walk_cos0: f32,
    pub(super) walk_cos1: f32,
    pub(super) age: f32,
    pub(super) swing: f32,
    pub(super) swing_off_hand: bool,
    pub(super) left_handed: bool,
    pub(super) aggressive: bool,
    pub(super) holding_bow: bool,
    pub(super) holding_crossbow: bool,
    pub(super) holding_item: bool,
    pub(super) holding_off: bool,
    pub(super) holding_either: bool,
    pub(super) baby: bool,
    pub(super) age_scale: f32,
    /// The entity's id: witches' noses twitch by it.
    pub(super) id: i32,
    pub(super) riding: bool,
    pub(super) ridden: bool,
    pub(super) in_water: bool,
    pub(super) health_ratio: f32,
    pub(super) partial: f32,
    pub(super) extra: &'a MobExtra,
    pub(super) axolotl_pose: Option<AdultAxolotlPose>,
    pub(super) dragon_pose: Option<DragonPose>,
    pub(super) humanoid_pose: Option<HumanoidPose>,
}

fn has_chest(extra: &MobExtra) -> bool {
    matches!(
        extra,
        MobExtra::Chested {
            has_chest: true,
            ..
        }
    )
}

/// A head that looks where the mob looks.
fn pose_head(s: &AnimState<'_>, name: &str, m: &mut Moved) {
    if name == "head" {
        m.rotation[0] = s.head_pitch;
        m.rotation[1] = s.head_yaw;
    }
}

/// `QuadrupedModel`'s legs, swinging `far`.
fn pose_quadruped_legs(s: &AnimState<'_>, far: f32, name: &str, m: &mut Moved) {
    match name {
        "right_hind_leg" | "left_front_leg" => m.rotation[0] = s.walk_cos0 * far * s.walk_speed,
        "left_hind_leg" | "right_front_leg" => m.rotation[0] = s.walk_cos1 * far * s.walk_speed,
        _ => {}
    }
}

/// `IllagerModel.setupAnim`.
fn pose_illager(who: Illager, s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    enum Arms {
        Crossed,
        Neutral,
        Attacking,
        Casting,
        Bow,
        Crossbow,
    }
    let casting = matches!(s.extra, MobExtra::Illager { spellcasting: true });
    let arms = match who {
        Illager::Pillager if s.holding_crossbow => Arms::Crossbow,
        Illager::Pillager if s.aggressive => Arms::Attacking,
        Illager::Pillager => Arms::Neutral,
        Illager::Vindicator if s.aggressive => Arms::Attacking,
        Illager::Evoker | Illager::Illusioner if casting => Arms::Casting,
        Illager::Illusioner if s.aggressive => Arms::Bow,
        _ => Arms::Crossed,
    };
    let crossed = matches!(arms, Arms::Crossed);
    let right = match name {
        "hat" => return who == Illager::Illusioner,
        "arms" => return crossed,
        "right_arm" | "left_arm" if crossed => return false,
        "right_leg" | "left_leg" => {
            let right = name == "right_leg";
            let (r, l) = if s.riding {
                RIDING_LEGS
            } else {
                let far = 1.4 * s.walk_speed * 0.5;
                ([s.walk_cos0 * far, 0.0, 0.0], [s.walk_cos1 * far, 0.0, 0.0])
            };
            m.rotation = if right { r } else { l };
            return true;
        }
        "right_arm" => true,
        "left_arm" => false,
        _ => {
            pose_head(s, name, m);
            return true;
        }
    };
    let side = if right { 1.0 } else { -1.0 };
    let walk = if right { s.walk_cos1 } else { s.walk_cos0 };
    let hanging = if s.riding {
        -PI / 5.0
    } else {
        walk * 2.0 * s.walk_speed * 0.5
    };
    let bob_x = mth::sin(f64::from(s.age * 0.067)) * 0.05 * side;
    let bob_z = (mth::cos(f64::from(s.age * 0.09)) * 0.05 + 0.05) * side;
    let f = mth::sin(f64::from(s.swing * PI));
    let g = mth::sin(f64::from((1.0 - (1.0 - s.swing).powi(2)) * PI));
    m.rotation = match arms {
        Arms::Crossed | Arms::Neutral => [hanging, 0.0, 0.0],
        // `animateZombieArms`.
        Arms::Attacking if !s.holding_item => [
            -PI / 1.5 + f * 1.2 - g * 0.4 + bob_x,
            -side * (0.1 - f * 0.6),
            bob_z,
        ],
        // `swingWeaponDown`.
        Arms::Attacking => {
            let x = if right != s.left_handed {
                -1.884_955_8 + mth::cos(f64::from(s.age * 0.09)) * 0.15 + f * 2.2 - g * 0.4
            } else {
                mth::cos(f64::from(s.age * 0.19)) * 0.5 + f * 1.2 - g * 0.4
            };
            [x + bob_x, side * PI / 20.0, bob_z]
        }
        Arms::Casting => [
            mth::cos(f64::from(s.age * 0.6662)) * 0.25,
            0.0,
            side * 2.356_194_5,
        ],
        Arms::Bow if right => [-FRAC_PI_2 + s.head_pitch, -0.1 + s.head_yaw, 0.0],
        Arms::Bow => [-0.942_477_9 + s.head_pitch, s.head_yaw - 0.4, FRAC_PI_2],
        Arms::Crossbow if right => [-FRAC_PI_2 + s.head_pitch + 0.1, -0.3 + s.head_yaw, 0.0],
        Arms::Crossbow => [-1.5 + s.head_pitch, 0.6 + s.head_yaw, 0.0],
    };
    true
}

/// `AdultFelineModel.setupAnim` and `BabyFelineModel.setupAnim`, but for a cat lying down.
fn pose_feline(s: &AnimState<'_>, name: &str, m: &mut Moved) {
    let (sitting, crouching, sprinting) = match *s.extra {
        MobExtra::Cat {
            sitting,
            crouching,
            sprinting,
            ..
        } => (sitting, crouching, sprinting),
        MobExtra::Ocelot {
            crouching,
            sprinting,
        } => (false, crouching, sprinting),
        _ => (false, false, false),
    };
    let sprinting = sprinting && !crouching;
    let a = s.age_scale;
    pose_head(s, name, m);
    if name == "body" && !s.baby {
        m.rotation[0] = FRAC_PI_2;
    }
    if crouching {
        m.position[1] += a * match name {
            "body" | "tail1" => 1.0,
            "head" => 2.0,
            "tail2" => -4.0,
            _ => 0.0,
        };
    }
    if crouching || sprinting {
        match name {
            "tail1" => m.rotation[0] = FRAC_PI_2,
            "tail2" => {
                if sprinting {
                    // As high as the first half of a grown one's (a young one has no second).
                    m.position[1] = 15.0;
                }
                m.position[2] += 2.0 * a;
            }
            _ => {}
        }
    }
    if !sitting {
        let step = |phase: f32| mth::cos(f64::from(s.walk_pos * 0.6662 + phase)) * s.walk_speed;
        // Its legs go in pairs as it runs, a little after each other.
        let after = if sprinting { 0.3 } else { PI };
        match name {
            "left_hind_leg" => m.rotation[0] = step(0.0),
            "right_hind_leg" => m.rotation[0] = step(after),
            "left_front_leg" if sprinting => m.rotation[0] = step(PI + 0.3),
            "right_front_leg" if sprinting => m.rotation[0] = step(PI),
            "left_front_leg" => m.rotation[0] = step(PI),
            "right_front_leg" => m.rotation[0] = step(0.0),
            "tail2" => {
                let far = match (crouching, sprinting) {
                    (true, _) => 0.471_238_94,
                    (_, true) => PI / 10.0,
                    _ => FRAC_PI_4,
                };
                m.rotation[0] = 1.727_876_1 + far * mth::cos(f64::from(s.walk_pos)) * s.walk_speed;
            }
            _ => {}
        }
        return;
    }
    let (up, back, turned) = match (s.baby, name) {
        (false, "body") => (-4.0 * a, 5.0 * a, FRAC_PI_4),
        (false, "head") => (-3.3 * a, a, m.rotation[0]),
        (false, "tail1") => (8.0 * a, -2.0 * a, 1.727_876_1),
        (false, "tail2") => (2.0 * a, -0.8 * a, 2.670_354),
        (false, "left_front_leg" | "right_front_leg") => (2.0 * a, -2.0 * a, -PI / 20.0),
        (false, "left_hind_leg" | "right_hind_leg") => (3.0 * a, -4.0 * a, -FRAC_PI_2),
        (true, "body") => (1.25, 0.0, m.rotation[0] - 25.0 * DEGREES),
        (true, "head") => (0.0, 0.75, m.rotation[0]),
        (true, "tail1") => (4.0, -0.9, m.rotation[0] + 0.545_415_4),
        (true, "left_hind_leg" | "right_hind_leg") => (0.0, -0.9, m.rotation[0]),
        _ => return,
    };
    m.position[1] += up;
    m.position[2] += back;
    m.rotation[0] = turned;
}

/// `AdultStriderModel` and `BabyStriderModel`.
fn pose_strider(s: &AnimState<'_>, name: &str, m: &mut Moved) {
    let speed = s.walk_speed.min(0.25);
    let pos = s.walk_pos * 1.5;
    let sin = |t: f32| mth::sin(f64::from(t));
    let cos = |t: f32| mth::cos(f64::from(t));
    let (body, legs, high) = if s.baby {
        (17.25, 20.0, 1.0)
    } else {
        (2.0, 8.0, 2.0)
    };
    let flow = cos(pos + PI) * speed;
    // The first bristle, the second and the third, from the front or the top.
    let bristle = |n: usize| match n {
        0 => flow * 0.6 + 0.1 * sin(s.age * 0.4),
        1 => flow * 1.2 + 0.1 * sin(s.age * 0.2),
        _ => flow * 1.3 + 0.05 * sin(s.age * -0.4),
    };
    match name {
        "body" => {
            let (x, y) = if s.ridden {
                (0.0, 0.0)
            } else {
                (s.head_pitch, s.head_yaw)
            };
            m.rotation = [x, y, 0.1 * sin(pos) * 4.0 * speed];
            m.position[1] = body - high * cos(pos) * 2.0 * speed;
        }
        "left_leg" | "right_leg" => {
            let (at, other) = if name == "left_leg" {
                (0.0, PI)
            } else {
                (PI, 0.0)
            };
            m.rotation[0] = sin(pos * 0.5 + at) * 2.0 * speed;
            m.rotation[2] = 10.0 * DEGREES * cos(pos * 0.5 + at) * speed;
            m.position[1] = legs + 2.0 * sin(pos * 0.5 + other) * 2.0 * speed;
        }
        "right_top_bristle" => m.rotation[2] = -50.0 * DEGREES + bristle(0),
        "right_middle_bristle" => m.rotation[2] = -65.0 * DEGREES + bristle(1),
        "right_bottom_bristle" => m.rotation[2] = -70.0 * DEGREES + bristle(2),
        "left_top_bristle" => m.rotation[2] = 50.0 * DEGREES + bristle(0),
        "left_middle_bristle" => m.rotation[2] = 65.0 * DEGREES + bristle(1),
        "left_bottom_bristle" => m.rotation[2] = 70.0 * DEGREES + bristle(2),
        "bristle2" => m.rotation[0] += bristle(0),
        "bristle1" => m.rotation[0] += bristle(1),
        "bristle0" => m.rotation[0] += bristle(2),
        _ => {}
    }
}

/// Poses one part of a mob model for its animation family; returns `false` to hide the part.
pub(super) fn pose_part(
    anims: &Animations,
    family: AnimFamily,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    match family {
        AnimFamily::Humanoid {
            zombie_arms,
            skeleton_bow,
            piglin_ears,
            enderman,
            ..
        } => {
            let hp = s.humanoid_pose.unwrap_or_else(|| {
                HumanoidPose::compute(s, zombie_arms, skeleton_bow, piglin_ears, enderman)
            });
            let creepy = matches!(s.extra, MobExtra::Enderman { creepy: true, .. });
            match name {
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                    if creepy {
                        m.position[1] -= 5.0;
                    }
                }
                "hat" if creepy => {
                    m.position[1] += 5.0;
                }
                "body" => m.rotation[1] = hp.body_y,
                "right_arm" => m.rotation = hp.r_arm,
                "left_arm" => m.rotation = hp.l_arm,
                "right_leg" => m.rotation = hp.r_leg,
                "left_leg" => m.rotation = hp.l_leg,
                "right_ear" | "left_ear" if piglin_ears => {
                    let rest = if s.baby { 5.0 * DEGREES } else { FRAC_PI_6 };
                    m.rotation[2] = if name == "right_ear" {
                        rest + hp.ear_swing[0]
                    } else {
                        -rest - hp.ear_swing[1]
                    };
                }
                _ => {}
            }
            true
        }
        AnimFamily::Villager => {
            match name {
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                }
                "right_leg" => {
                    m.rotation[0] = s.walk_cos0 * 1.4 * s.walk_speed * 0.5;
                }
                "left_leg" => {
                    m.rotation[0] = s.walk_cos1 * 1.4 * s.walk_speed * 0.5;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Witch => {
            match name {
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                }
                "nose" => {
                    let t = s.age * (0.01 * (s.id % 10) as f32);
                    m.rotation[0] = mth::sin(f64::from(t)) * 4.5 * DEGREES;
                    m.rotation[2] = mth::cos(f64::from(t)) * 2.5 * DEGREES;
                    if s.holding_item {
                        m.position = [0.0, 1.0, -1.5];
                        m.rotation[0] = -0.9;
                    }
                }
                "right_leg" => {
                    m.rotation[0] = s.walk_cos0 * 1.4 * s.walk_speed * 0.5;
                }
                "left_leg" => {
                    m.rotation[0] = s.walk_cos1 * 1.4 * s.walk_speed * 0.5;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Illager(who) => pose_illager(who, s, name, m),
        AnimFamily::Quadruped => {
            if matches!(name, "left_chest" | "right_chest") {
                return has_chest(s.extra);
            }
            pose_head(s, name, m);
            pose_quadruped_legs(s, 1.4, name, m);
            true
        }
        // (`CreeperModel` has its legs' names crossed.)
        AnimFamily::Creeper => {
            pose_head(s, name, m);
            let legs = AnimState {
                walk_cos0: s.walk_cos1,
                walk_cos1: s.walk_cos0,
                ..*s
            };
            pose_quadruped_legs(&legs, 1.4, name, m);
            true
        }
        AnimFamily::Goat => {
            pose_head(s, name, m);
            if s.baby && name == "head" {
                m.rotation[0] = PI / 8.0;
            }
            pose_quadruped_legs(s, 1.4, name, m);
            true
        }
        AnimFamily::Ravager => {
            pose_head(s, name, m);
            if name == "mouth" {
                m.rotation[0] = PI * 0.01;
            }
            pose_quadruped_legs(s, 0.4, name, m);
            true
        }
        AnimFamily::Hoglin => {
            let ears = s.walk_speed * mth::sin(f64::from(s.walk_pos));
            let leg = |phase: f32| mth::cos(f64::from(s.walk_pos + phase)) * 1.2 * s.walk_speed;
            match name {
                "head" => {
                    m.rotation[0] = 0.872_664_63;
                    m.rotation[1] = s.head_yaw;
                }
                "right_ear" => m.rotation[2] = -40.0 * DEGREES - ears,
                "left_ear" => m.rotation[2] = 40.0 * DEGREES + ears,
                "right_front_leg" | "left_hind_leg" => m.rotation[0] = leg(0.0),
                "left_front_leg" | "right_hind_leg" => m.rotation[0] = leg(PI),
                _ => {}
            }
            true
        }
        AnimFamily::Equine => {
            if matches!(name, "left_chest" | "right_chest") {
                return has_chest(s.extra);
            }
            let young_donkey = s.baby && matches!(s.extra, MobExtra::Chested { .. });
            let slower = if s.in_water { 0.2 } else { 1.0 };
            let step = mth::cos(f64::from(slower * s.walk_pos * 0.6662 + PI)) * s.walk_speed;
            match name {
                // (`BabyDonkeyModel` holds its head still.)
                "head_parts" => {
                    m.rotation[0] = if young_donkey {
                        0.0
                    } else {
                        let nod = if s.walk_speed > 0.2 {
                            mth::cos(f64::from(s.walk_pos * 0.8)) * 0.15 * s.walk_speed
                        } else {
                            0.0
                        };
                        FRAC_PI_6 + s.head_pitch + nod
                    };
                    m.rotation[1] = s.head_yaw.clamp(-20.0 * DEGREES, 20.0 * DEGREES);
                }
                "left_front_leg" => m.rotation[0] = step * 0.8,
                "right_front_leg" => {
                    m.rotation[0] = -step * 0.8;
                    // Put where the left one is, which a young donkey's is not quite.
                    if young_donkey {
                        m.position[2] = -5.3;
                    }
                }
                "left_hind_leg" => m.rotation[0] = -step * 0.5,
                "right_hind_leg" => m.rotation[0] = step * 0.5,
                "tail" => {
                    let rest = match (s.baby, young_donkey) {
                        (false, _) => 0.0,
                        (true, false) => -FRAC_PI_2,
                        (true, true) => -FRAC_PI_4,
                    };
                    m.rotation[0] = rest + FRAC_PI_6 + s.walk_speed * 0.75;
                    m.rotation[1] = 0.0;
                    m.position[1] += s.walk_speed * s.age_scale;
                    m.position[2] += s.walk_speed * 2.0 * s.age_scale;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Wolf => {
            let (sitting, tame, angry) = match s.extra {
                MobExtra::Wolf {
                    sitting,
                    tame,
                    angry,
                    ..
                } => (*sitting, *tame, *angry),
                _ => (false, false, false),
            };
            match name {
                "tail" => {
                    m.rotation[0] = if angry {
                        1.539_380_4
                    } else if tame {
                        (0.55 - (1.0 - s.health_ratio) * 0.4) * PI
                    } else {
                        0.628_318_55
                    };
                    m.rotation[1] = if angry {
                        0.0
                    } else {
                        s.walk_cos0 * 1.4 * s.walk_speed
                    };
                }
                _ => pose_head(s, name, m),
            }
            if !sitting {
                pose_quadruped_legs(s, 1.4, name, m);
                return true;
            }
            // `setSittingPose`.
            let a = s.age_scale;
            match name {
                "body" => {
                    m.position[1] += 4.0 * a;
                    m.position[2] -= 2.0 * a;
                    m.rotation[0] = if s.baby { -FRAC_PI_4 } else { FRAC_PI_4 };
                }
                "upper_body" => {
                    m.position[1] += 2.0;
                    m.rotation[0] = 1.256_637_1;
                    m.rotation[1] = 0.0;
                }
                "tail" => {
                    m.position[1] += 9.0 * a;
                    m.position[2] -= 2.0 * a;
                }
                "right_hind_leg" | "left_hind_leg" => {
                    m.position[1] += 6.7 * a;
                    m.position[2] -= 5.0 * a;
                    m.rotation[0] = 3.0 * FRAC_PI_2;
                }
                "right_front_leg" | "left_front_leg" => {
                    let out = if name == "right_front_leg" {
                        0.01
                    } else {
                        -0.01
                    };
                    m.position[0] += out * a;
                    m.position[1] += a;
                    m.rotation[0] = 5.811_947;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Feline => {
            pose_feline(s, name, m);
            true
        }
        AnimFamily::Spider => {
            if name == "head" {
                m.rotation[0] = s.head_pitch;
                m.rotation[1] = s.head_yaw;
                return true;
            }
            let (phase, right) = match name {
                "right_hind_leg" => (0.0, true),
                "left_hind_leg" => (0.0, false),
                "right_middle_hind_leg" => (PI, true),
                "left_middle_hind_leg" => (PI, false),
                "right_middle_front_leg" => (FRAC_PI_2, true),
                "left_middle_front_leg" => (FRAC_PI_2, false),
                "right_front_leg" => (3.0 * FRAC_PI_2, true),
                "left_front_leg" => (3.0 * FRAC_PI_2, false),
                _ => return true,
            };
            let dy = -(mth::cos(f64::from(s.walk_pos * 0.6662 * 2.0 + phase)) * 0.4) * s.walk_speed;
            let dz = (mth::sin(f64::from(s.walk_pos * 0.6662 + phase)) * 0.4).abs() * s.walk_speed;
            if right {
                m.rotation[1] += dy;
                m.rotation[2] += dz;
            } else {
                m.rotation[1] -= dy;
                m.rotation[2] -= dz;
            }
            true
        }
        AnimFamily::CubeMob => {
            // `MagmaCubeModel`: 8 accordion slices (`cube0..cube7`) split upward on squish.
            if let Some(rest) = name.strip_prefix("cube")
                && let Ok(i) = rest.parse::<i32>()
                && let MobExtra::CubeMob {
                    squish, squish_old, ..
                } = s.extra
            {
                let sq = mth::lerp(s.partial, *squish_old, *squish).max(0.0);
                m.position[1] = -(4 - i) as f32 * sq * 1.7;
            }
            true
        }
        AnimFamily::IronGolem => {
            let attack = match s.extra {
                MobExtra::IronGolem { attack_ticks } if *attack_ticks > 0 => {
                    Some(*attack_ticks as f32 - s.partial)
                }
                _ => None,
            };
            match name {
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                }
                "right_leg" => {
                    m.rotation[0] = -1.5 * tri_wave(s.walk_pos, 13.0) * s.walk_speed;
                }
                "left_leg" => {
                    m.rotation[0] = 1.5 * tri_wave(s.walk_pos, 13.0) * s.walk_speed;
                }
                "right_arm" => {
                    m.rotation[0] = match attack {
                        Some(t) => -2.0 + 1.5 * tri_wave(t, 10.0),
                        None => (-0.2 + 1.5 * tri_wave(s.walk_pos, 13.0)) * s.walk_speed,
                    };
                }
                "left_arm" => {
                    m.rotation[0] = match attack {
                        Some(t) => -2.0 + 1.5 * tri_wave(t, 10.0),
                        None => (-0.2 - 1.5 * tri_wave(s.walk_pos, 13.0)) * s.walk_speed,
                    };
                }
                _ => {}
            }
            true
        }
        AnimFamily::SnowGolem => {
            let body_yaw = s.head_yaw * 0.25;
            let (sin, cos) = (mth::sin(f64::from(body_yaw)), mth::cos(f64::from(body_yaw)));
            match name {
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                }
                "upper_body" => m.rotation[1] = body_yaw,
                "left_arm" => {
                    m.rotation[2] = 1.0;
                    m.rotation[1] = body_yaw;
                    m.position[0] = cos * 5.0;
                    m.position[2] = -sin * 5.0;
                }
                "right_arm" => {
                    m.rotation[2] = -1.0;
                    m.rotation[1] = body_yaw + PI;
                    m.position[0] = -cos * 5.0;
                    m.position[2] = sin * 5.0;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Blaze => {
            if name == "head" {
                m.rotation[0] = s.head_pitch;
                m.rotation[1] = s.head_yaw;
                return true;
            }
            if let Some(rest) = name.strip_prefix("part")
                && let Ok(i) = rest.parse::<usize>()
                && i < 12
            {
                let (angle, r, y) = if i < 4 {
                    let a = s.age * PI * -0.1 + i as f32 * FRAC_PI_2;
                    let y = -2.0 + mth::cos(f64::from((i as f32 * 2.0 + s.age) * 0.25));
                    (a, 9.0, y)
                } else if i < 8 {
                    let k = (i - 4) as f32;
                    let a = FRAC_PI_4 + s.age * PI * 0.03 + k * FRAC_PI_2;
                    let y = 2.0 + mth::cos(f64::from((i as f32 * 2.0 + s.age) * 0.25));
                    (a, 7.0, y)
                } else {
                    let k = (i - 8) as f32;
                    let a = 0.471_238_94 + s.age * PI * -0.05 + k * FRAC_PI_2;
                    let y = 11.0 + mth::cos(f64::from((i as f32 * 1.5 + s.age) * 0.5));
                    (a, 5.0, y)
                };
                m.position = [
                    mth::cos(f64::from(angle)) * r,
                    y,
                    mth::sin(f64::from(angle)) * r,
                ];
            }
            true
        }
        AnimFamily::Ghast => {
            if let Some(rest) = name.strip_prefix("tentacle")
                && let Ok(i) = rest.parse::<usize>()
            {
                m.rotation[0] = 0.2 * mth::sin(f64::from(s.age * 0.3 + i as f32)) + 0.4;
            }
            true
        }
        AnimFamily::Silverfish | AnimFamily::Endermite => {
            // An endermite's wriggles are smaller.
            let (turn, slide) = if family == AnimFamily::Endermite {
                (0.01, 0.1)
            } else {
                (0.05, 0.2)
            };
            let idx = if let Some(r) = name.strip_prefix("segment") {
                r.parse::<usize>().ok()
            } else {
                match name {
                    "layer0" => Some(2),
                    "layer1" => Some(4),
                    "layer2" => Some(1),
                    _ => None,
                }
            };
            if let Some(i) = idx {
                let d = (i as f32 - 2.0).abs();
                let phase = s.age * 0.9 + i as f32 * 0.15 * PI;
                m.rotation[1] = mth::cos(f64::from(phase)) * PI * turn * (1.0 + d);
                m.position[0] += mth::sin(f64::from(phase)) * PI * slide * d;
            }
            true
        }
        AnimFamily::Phantom => {
            let anim = s.age * 7.448_451 * DEGREES;
            match name {
                "left_wing_base" => m.rotation[2] = mth::cos(f64::from(anim)) * 16.0 * DEGREES,
                "left_wing_tip" => m.rotation[2] = mth::cos(f64::from(anim)) * 16.0 * DEGREES,
                "right_wing_base" => m.rotation[2] = -mth::cos(f64::from(anim)) * 16.0 * DEGREES,
                "right_wing_tip" => m.rotation[2] = -mth::cos(f64::from(anim)) * 16.0 * DEGREES,
                "tail_base" | "tail_tip" => {
                    m.rotation[0] = -(5.0 + mth::cos(f64::from(anim * 2.0)) * 5.0) * DEGREES;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Shulker => {
            let peek = match s.extra {
                MobExtra::Shulker { peek, peek_old, .. } => mth::lerp(s.partial, *peek_old, *peek),
                _ => 0.0,
            };
            let bs = (0.5 + peek) * PI;
            match name {
                "lid" => {
                    let extra = if bs > PI {
                        mth::sin(f64::from(s.age * 0.1)) * 0.7
                    } else {
                        0.0
                    };
                    m.position[1] = 16.0 + mth::sin(f64::from(bs)) * 8.0 + extra;
                    if peek > 0.3 {
                        let t = -1.0 + mth::sin(f64::from(bs));
                        m.rotation[1] = t * t * t * t * PI * 0.125;
                    }
                }
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                }
                _ => {}
            }
            true
        }
        AnimFamily::Bee => {
            let (stinger, angry, landed) = match s.extra {
                MobExtra::Bee {
                    has_stinger,
                    angry,
                    landed,
                    ..
                } => (*has_stinger, *angry, *landed),
                _ => (true, false, false),
            };
            if name == "stinger" {
                return stinger;
            }
            if landed {
                return true;
            }
            let buzz = mth::cos(f64::from(s.age * 120.321_13 * DEGREES)) * PI * 0.15;
            match name {
                "right_wing" => (m.rotation[1], m.rotation[2]) = (0.0, buzz),
                "left_wing" => (m.rotation[1], m.rotation[2]) = (0.0, -buzz),
                "front_legs" | "middle_legs" | "back_legs" => m.rotation[0] = FRAC_PI_4,
                _ => {}
            }
            if angry {
                return true;
            }
            // `bobUpAndDown`.
            let bob = mth::cos(f64::from(s.age * 0.18));
            match name {
                "bone" => {
                    m.rotation[0] = 0.1 + bob * PI * 0.025;
                    m.position[1] -= bob * 0.9;
                }
                "front_legs" => m.rotation[0] = -bob * PI * 0.1 + PI / 8.0,
                "back_legs" => m.rotation[0] = -bob * PI * 0.05 + FRAC_PI_4,
                "left_antenna" | "right_antenna" => m.rotation[0] = bob * PI * 0.03,
                _ => {}
            }
            true
        }
        AnimFamily::Strider => {
            pose_strider(s, name, m);
            true
        }
        AnimFamily::Squid => {
            if name.starts_with("tentacle")
                && let MobExtra::Squid { tentacles, .. } = s.extra
            {
                m.rotation[0] = mth::lerp(s.partial, tentacles.0, tentacles.1);
            }
            true
        }
        AnimFamily::Chicken => {
            let beat = match s.extra {
                MobExtra::Chicken {
                    flap, flap_speed, ..
                } => {
                    let at = mth::lerp(s.partial, flap.0, flap.1);
                    (mth::sin(f64::from(at)) + 1.0)
                        * mth::lerp(s.partial, flap_speed.0, flap_speed.1)
                }
                _ => 0.0,
            };
            match name {
                "head" if !s.baby => pose_head(s, name, m),
                "right_leg" => {
                    m.rotation[0] = s.walk_cos0 * 1.4 * s.walk_speed;
                }
                "left_leg" => {
                    m.rotation[0] = s.walk_cos1 * 1.4 * s.walk_speed;
                }
                "right_wing" => m.rotation[2] = beat,
                "left_wing" => m.rotation[2] = -beat,
                _ => {}
            }
            true
        }
        AnimFamily::Vex => {
            let charging = matches!(s.extra, MobExtra::Vex { charging: true });
            let wing_y =
                1.099_557_4 + mth::cos(f64::from(s.age * 45.836_624 * DEGREES)) * 16.2 * DEGREES;
            match name {
                "head" => {
                    m.rotation[0] = s.head_pitch;
                    m.rotation[1] = s.head_yaw;
                }
                "body" => m.rotation[0] = if charging { 0.0 } else { 0.157_079_64 },
                "left_wing" => {
                    m.rotation[0] = 0.471_238_88;
                    m.rotation[1] = wing_y;
                    m.rotation[2] = -0.471_238_88;
                }
                "right_wing" => {
                    m.rotation[0] = 0.471_238_88;
                    m.rotation[1] = -wing_y;
                    m.rotation[2] = 0.471_238_88;
                }
                "right_arm" | "left_arm" => {
                    let side = if name == "right_arm" { 1.0 } else { -1.0 };
                    let bob = mth::cos(f64::from(s.age * 5.5 * DEGREES)) * 0.1;
                    m.rotation[2] = side * (PI / 5.0 + bob);
                    let holds = if s.left_handed == (name == "left_arm") {
                        s.holding_item
                    } else {
                        s.holding_off
                    };
                    let empty = !s.holding_item && !s.holding_off;
                    if charging && (empty || holds) {
                        m.rotation = [
                            if empty {
                                -70.0 * DEGREES
                            } else {
                                210.0 * DEGREES
                            },
                            side * 15.0 * DEGREES,
                            side * (-0.471_238_88 - bob),
                        ];
                    }
                }
                _ => {}
            }
            true
        }
        AnimFamily::Fish => {
            if matches!(name, "tail_fin" | "tail") {
                let far = if s.in_water { 0.45 } else { 1.5 * 0.45 };
                m.rotation[1] = -far * mth::sin(f64::from(0.6 * s.age));
            }
            true
        }
        AnimFamily::Salmon => {
            if name == "body_back" {
                let (far, often) = if s.in_water { (1.0, 1.0) } else { (1.3, 1.7) };
                m.rotation[1] = -far * 0.25 * mth::sin(f64::from(often * 0.6 * s.age));
            }
            true
        }
        AnimFamily::Tadpole => {
            if name == "tail" {
                let far = if s.in_water { 0.25 } else { 1.5 * 0.25 };
                m.rotation[1] = -far * mth::sin(f64::from(0.3 * s.age));
            }
            true
        }
        AnimFamily::Pufferfish => {
            let beat = -0.2 + 0.4 * mth::sin(f64::from(s.age * 0.2));
            match name {
                "right_blue_fin" | "right_fin" => m.rotation[2] = beat,
                "left_blue_fin" | "left_fin" => m.rotation[2] = -beat,
                _ => {}
            }
            true
        }
        AnimFamily::Frog => mob_anims::pose_frog(anims, s, name, m),
        AnimFamily::Warden => mob_anims::pose_warden(anims, s, name, m),
        AnimFamily::Camel => mob_anims::pose_camel(anims, s, name, m),
        AnimFamily::Bat => mob_anims::pose_bat(anims, s, name, m),
        AnimFamily::Armadillo => mob_anims::pose_armadillo(anims, s, name, m),
        AnimFamily::Breeze => mob_anims::pose_breeze(anims, s, name, m),
        AnimFamily::CopperGolem => mob_anims::pose_copper_golem(anims, s, name, m),
        AnimFamily::Creaking => mob_anims::pose_creaking(anims, s, name, m),
        AnimFamily::Nautilus => mob_anims::pose_nautilus(anims, s, name, m),
        AnimFamily::Rabbit => mob_anims::pose_rabbit(anims, s, name, m),
        AnimFamily::Sniffer => mob_anims::pose_sniffer(anims, s, name, m),
        AnimFamily::Axolotl => mob_anims::pose_axolotl(anims, s, name, m),
        AnimFamily::Fox => mob_anims::pose_fox(anims, s, name, m),
        AnimFamily::Allay => mob_anims::pose_allay(s, name, m),
        AnimFamily::Dolphin => mob_anims::pose_dolphin(s, name, m),
        AnimFamily::Guardian => mob_anims::pose_guardian(s, name, m),
        AnimFamily::EnderDragon => mob_anims::pose_dragon(s, name, m),
        AnimFamily::Parrot => mob_anims::pose_parrot(s, name, m),
        AnimFamily::Turtle => mob_anims::pose_turtle(s, name, m),
        AnimFamily::Wither => mob_anims::pose_wither(s, name, m),
    }
}

/// Computes `jeb_` rainbow sheep wool tint (`SheepWoolLayer`).
fn jeb_colour(age_ticks: i32, partial: f32) -> u32 {
    let n = DYE_COLOURS.len();
    let idx = (age_ticks / 25).rem_euclid(n as i32) as usize;
    let next = (idx + 1) % n;
    let f = ((age_ticks % 25) as f32 + partial) / 25.0;
    let a = DYE_COLOURS[idx];
    let b = DYE_COLOURS[next];
    let ch = |shift: u32| -> u32 {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (mth::lerp(f, ca, cb).round() as u32).min(255)
    };
    let rgb = ch(16) << 16 | ch(8) << 8 | ch(0);
    record_colour(rgb)
}

/// `CopperGolemOxidationLevels`: body texture by weathering state (`0..=3`).
fn copper_golem_body_texture(weather: u8) -> &'static str {
    match weather {
        1 => "copper_golem/copper_golem_exposed",
        2 => "copper_golem/copper_golem_weathered",
        3 => "copper_golem/copper_golem_oxidized",
        _ => "copper_golem/copper_golem",
    }
}

/// `CopperGolemOxidationLevels`: emissive eye texture by weathering state (`0..=3`).
fn copper_golem_eye_texture(weather: u8) -> &'static str {
    match weather {
        1 => "copper_golem/copper_golem_eyes_exposed",
        2 => "copper_golem/copper_golem_eyes_weathered",
        3 => "copper_golem/copper_golem_eyes_oxidized",
        _ => "copper_golem/copper_golem_eyes",
    }
}

/// Base render layer and tint for a mob's body (`LivingEntityRenderer.getRenderType`):
/// `entityCutoutCull` (`CUTOUT`) for models with back-face culling (`BatModel`,
/// `BabyTurtleModel`), `entityCutout` (`CUTOUT_FACES`) for the rest, `SKIN_INVISIBLE` when
/// invisible but seen through, and none when the viewer does not see it (`hidden`).
fn mob_base_layer(spec: &MobSpec, baby: bool, invisible: bool, hidden: bool) -> Option<(u8, u32)> {
    if hidden {
        None
    } else if invisible {
        Some((SKIN_INVISIBLE, INVISIBLE))
    } else if if baby {
        spec.baby_cull_back
    } else {
        spec.cull_back
    } {
        Some((CUTOUT, WHITE))
    } else {
        Some((CUTOUT_FACES, WHITE))
    }
}

/// The shadow a mob casts, `(radius, strength)` (`MobRenderer.getShadowRadius` and its
/// overrides). None for an invisible mob, even one the viewer sees through
/// (`EntityRenderer.extractShadow` asks `state.isInvisible`).
fn mob_shadow(spec: &MobSpec, mob: &MobRecord, baby: bool) -> Option<(f32, f32)> {
    if mob.invisible {
        return None;
    }
    let radius = match &mob.extra {
        MobExtra::CubeMob { size, .. } => (*size).max(1) as f32 * 0.25 * mob.scale,
        MobExtra::Pufferfish { puff } => (0.1 + 0.1 * *puff as f32) * mob.scale,
        _ => {
            let age_scale = if baby {
                spec.baby_age_scale * spec.baby_shadow
            } else {
                1.0
            };
            spec.shadow_radius * mob.scale * age_scale
        }
    };
    (radius > 0.0).then_some((radius, SHADOW_STRENGTH))
}

impl BlockEntityRenderer {
    /// Queues a lazy entity/equipment/pattern texture for GPU upload if it has not yet
    /// been loaded and is not known missing.
    /// Returns whether it is on its way (one known missing never comes).
    pub(super) fn queue_lazy_texture(&self, path: &str) -> bool {
        if self.textures.contains_key(path) {
            return true;
        }
        if self.mob_textures_waiting.contains_key(path)
            || (self.resources.is_some() && !self.mob_textures_missing.contains(path))
        {
            let mut wanted = self.mob_textures_wanted.borrow_mut();
            if !wanted.iter().any(|p| p == path) {
                wanted.push(path.to_owned());
            }
            return true;
        }
        false
    }

    /// Looks up a lazy entity/mob/equipment/pattern texture, queueing a GPU upload on
    /// first sight so unused textures consume zero `TextureTable` slots and VRAM.
    pub(super) fn mob_texture(&self, path: &str, textures: &TextureTable) -> Option<TextureId> {
        if let Some(id) = self.picture(path) {
            let ready = textures.is_ready(id);
            if !ready {
                self.note_unsettled();
            }
            return ready.then_some(id);
        }
        if self.queue_lazy_texture(path) {
            self.note_unsettled();
        }
        None
    }

    /// Notes that something was left out of what is gathered, or drawn as its default,
    /// because it has not arrived yet: whoever keeps what was gathered for later frames
    /// compares [`Self::unsettled`] from before and after, and keeps only what is whole.
    pub(super) fn note_unsettled(&self) {
        self.unsettled.set(self.unsettled.get().wrapping_add(1));
    }

    /// Emits all parts of a named `model_layers.bin` layer with per-part pose callback.
    #[allow(clippy::too_many_arguments)]
    fn add_layer(
        &mut self,
        layer_name: &str,
        at: Affine,
        style: (u8, TextureId, u32, Glint),
        light: u32,
        hurt: bool,
        away: f32,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool,
    ) {
        let Some(idx) = self.models.layer_index(layer_name) else {
            return;
        };
        self.add_layer_idx(idx, at, style, light, hurt, away, moves);
    }

    /// Emits all parts of a pre-resolved `model_layers.bin` layer index.
    #[allow(clippy::too_many_arguments)]
    fn add_layer_idx(
        &mut self,
        layer_idx: usize,
        at: Affine,
        style: (u8, TextureId, u32, Glint),
        light: u32,
        hurt: bool,
        away: f32,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool,
    ) {
        self.parts.clear();
        self.models
            .draw_layer_index_animated(layer_idx, &mut self.parts, moves);
        self.emit_mob_parts(at, style, 0, light, hurt, away);
    }

    /// [`Self::add_layer`] of a picture over the mob's own on the same faces: drawn after
    /// it, whichever of their textures has the lower number (vanilla's `order(1)`).
    #[allow(clippy::too_many_arguments)]
    fn add_overlay(
        &mut self,
        place: u32,
        layer_name: &str,
        at: Affine,
        style: (u8, TextureId, u32, Glint),
        light: u32,
        hurt: bool,
        away: f32,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool,
    ) {
        let Some(idx) = self.models.layer_index(layer_name) else {
            return;
        };
        self.parts.clear();
        self.models
            .draw_layer_index_animated(idx, &mut self.parts, moves);
        self.emit_mob_parts(at, style, place, light, hurt, away);
    }

    /// Emits the already-posed `self.parts` transformed by `at`.
    #[allow(clippy::too_many_arguments)]
    fn emit_mob_parts(
        &mut self,
        at: Affine,
        (render_layer, texture, colour, glint): (u8, TextureId, u32, Glint),
        place: u32,
        light: u32,
        hurt: bool,
        away: f32,
    ) {
        let first = self.instances.len();
        for p in &self.parts {
            self.instances.push(Instance {
                batch: (render_layer, place, p.first_quad),
                quads: p.quads,
                transform: at.then_inner(p.transform),
                light,
                colour,
                texture,
                hurt,
                glint,
                source: 0,
            });
        }
        if matches!(
            render_layer,
            SKIN_SORTED | SKIN_INVISIBLE | ITEM_SORTED | REPEAT_TRANSLUCENT
        ) && self.instances.len() > first
        {
            self.sorted.push((away, first..self.instances.len()));
        }
    }

    /// Gathers one living mob into `instances`, overlays, equipment, and shadow; returns
    /// `(shadow_radius, shadow_strength)` if the mob casts a shadow. `blocks`: the block
    /// table and the block atlas's size, for the blocks some mobs carry (an enderman's, a
    /// snow golem's pumpkin), which are left out without them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_mob(
        &mut self,
        e: &EntityRecord,
        mob: &MobRecord,
        _frame: &Frame,
        (partial, motion): (f32, f32),
        from: [f32; 3],
        away: f64,
        base_light: u32,
        atlases: Atlases,
        textures: &TextureTable,
        blocks: Option<(&BlockTable, [f32; 2])>,
    ) -> Option<(f32, f32)> {
        let spec_idx = spec_index_of(e.entity_type)?;
        let spec = &MOB_SPECS[spec_idx];
        let age = e.age as f32 + partial;
        let away_f = away as f32;

        // Model layer (pufferfish selects by puff state; ageable mobs swap to baby layer).
        let (layer_name, layer_idx) = match &mob.extra {
            MobExtra::Pufferfish { puff } => {
                let name = match puff {
                    0 => "minecraft:pufferfish_small#main",
                    1 => "minecraft:pufferfish_medium#main",
                    _ => "minecraft:pufferfish_big#main",
                };
                (name, self.models.layer_index(name)?)
            }
            _ if e.baby => {
                let (adult_i, baby_i) = self.mob_cache.layers[spec_idx];
                (
                    spec.baby_layer.unwrap_or(spec.adult_layer),
                    baby_i.or(adult_i)?,
                )
            }
            _ => (spec.adult_layer, self.mob_cache.layers[spec_idx].0?),
        };

        // Base texture (fast-path cached TextureId for default adult/baby textures).
        let base_tex = {
            let mut custom_path: Option<std::borrow::Cow<'static, str>> = None;
            match (spec.key, &mob.extra) {
                ("minecraft:horse", MobExtra::Horse { coat, .. }) => {
                    custom_path = Some(std::borrow::Cow::Borrowed(horse_coat_texture(
                        *coat, e.baby,
                    )));
                }
                (
                    "minecraft:llama" | "minecraft:trader_llama",
                    MobExtra::Chested { variant, .. },
                ) => {
                    custom_path = Some(std::borrow::Cow::Borrowed(llama_texture(*variant, e.baby)));
                }
                ("minecraft:ghast", MobExtra::Ghast { charging: true }) => {
                    custom_path = Some(std::borrow::Cow::Borrowed("ghast/ghast_shooting"));
                }
                ("minecraft:vex", MobExtra::Vex { charging: true }) => {
                    custom_path = Some(std::borrow::Cow::Borrowed("illager/vex_charging"));
                }
                ("minecraft:strider", MobExtra::Strider { cold: true }) => {
                    custom_path = Some(std::borrow::Cow::Borrowed(if e.baby {
                        "strider/strider_cold_baby"
                    } else {
                        "strider/strider_cold"
                    }));
                }
                ("minecraft:wither", MobExtra::Wither { invuln, .. })
                    if *invuln > 0 && (*invuln > 80 || (*invuln / 5) % 2 != 1) =>
                {
                    custom_path = Some(std::borrow::Cow::Borrowed("wither/wither_invulnerable"));
                }
                ("minecraft:mooshroom", MobExtra::Mooshroom { brown: true }) => {
                    custom_path = Some(std::borrow::Cow::Borrowed(if e.baby {
                        "cow/mooshroom_brown_baby"
                    } else {
                        "cow/mooshroom_brown"
                    }));
                }
                ("minecraft:wolf", MobExtra::Wolf { angry, tame, .. }) => {
                    if *angry || *tame {
                        custom_path =
                            Some(std::borrow::Cow::Borrowed(match (*angry, *tame, e.baby) {
                                (true, _, false) => "wolf/wolf_angry",
                                (true, _, true) => "wolf/wolf_angry_baby",
                                (false, true, false) => "wolf/wolf_tame",
                                (false, true, true) => "wolf/wolf_tame_baby",
                                _ => unreachable!(),
                            }));
                    }
                }
                (
                    "minecraft:bee",
                    MobExtra::Bee {
                        angry, has_nectar, ..
                    },
                ) if *angry || *has_nectar => {
                    custom_path = Some(std::borrow::Cow::Borrowed(
                        match (*angry, *has_nectar, e.baby) {
                            (true, true, false) => "bee/bee_angry_nectar",
                            (true, true, true) => "bee/bee_angry_nectar_baby",
                            (true, false, false) => "bee/bee_angry",
                            (true, false, true) => "bee/bee_angry_baby",
                            (false, true, false) => "bee/bee_nectar",
                            (false, true, true) => "bee/bee_nectar_baby",
                            _ => unreachable!(),
                        },
                    ));
                }
                (
                    "minecraft:shulker",
                    MobExtra::Shulker {
                        colour: Some(c), ..
                    },
                ) => {
                    custom_path = Some(std::borrow::Cow::Owned(format!(
                        "shulker/shulker_{}",
                        DYES[usize::from(*c).min(15)]
                    )));
                }
                ("minecraft:copper_golem", MobExtra::CopperGolem { weather, .. }) => {
                    custom_path = Some(std::borrow::Cow::Borrowed(copper_golem_body_texture(
                        *weather,
                    )));
                }
                _ => {}
            }
            if let Some(path) = custom_path {
                self.mob_texture(&path, textures)?
            } else {
                let use_baby = e.baby && spec.baby_texture.is_some();
                let cached = if use_baby {
                    self.mob_cache.textures[spec_idx].1
                } else {
                    self.mob_cache.textures[spec_idx].0
                };
                if let Some(id) = cached {
                    id
                } else {
                    let path = if use_baby {
                        spec.baby_texture.expect("checked")
                    } else {
                        spec.adult_texture
                    };
                    let id = self.mob_texture(path, textures)?;
                    if use_baby {
                        self.mob_cache.textures[spec_idx].1 = Some(id);
                    } else {
                        self.mob_cache.textures[spec_idx].0 = Some(id);
                    }
                    id
                }
            }
        };

        // Head & body yaw (`LivingEntityRenderer.extractRenderState`).
        let head_rot = mth::rot_lerp(motion, mob.head_rot.0, mob.head_rot.1);
        let mut body_rot = solve_body_rot(mob, head_rot, motion);
        if mob.shaking {
            body_rot += mth::cos(f64::from(age.floor() * 3.25)) * PI * 0.4;
        }
        let mut rel_head_yaw = mth::wrap_degrees(head_rot - body_rot);
        let mut head_pitch = mth::lerp(motion, mob.rot_old.1, e.x_rot);
        if mob.upside_down {
            head_pitch = -head_pitch;
            rel_head_yaw = -rel_head_yaw;
        }

        // Enderman screaming jitter (`EndermanRenderer.getRenderOffset`).
        let mut origin = from;
        if matches!(mob.extra, MobExtra::Enderman { creepy: true, .. }) {
            let jx = mth::sin(f64::from(age * 47.0 + e.id as f32)) * 0.02 * mob.scale;
            let jz = mth::cos(f64::from(age * 53.0 + e.id as f32)) * 0.02 * mob.scale;
            origin[0] += jx;
            origin[2] += jz;
        }

        // Walk animation (`WalkAnimationState`).
        let pos_scale = if e.baby { 3.0 } else { 1.0 };
        let (walk_pos, walk_speed) = if e.vehicle.is_some() || mob.death_time > 0 {
            (0.0, 0.0)
        } else {
            (
                (mob.walk_position - mob.walk_speed.1 * (1.0 - motion)) * pos_scale,
                mth::lerp(motion, mob.walk_speed.0, mob.walk_speed.1).clamp(0.0, 1.0),
            )
        };

        // `LivingEntityRenderer.submit` + `setupRotations` (or `EnderDragonRenderer.submit`).
        let mut at = Affine::IDENTITY.translate(origin);
        if mob.scale != 1.0 {
            at = at.scale([mob.scale; 3]);
        }
        let mut flash = false;
        if let MobExtra::EnderDragon {
            flight_history,
            dragon_death_time,
            ..
        } = &mob.extra
        {
            let d_partial = if *dragon_death_time > 0 { 0.0 } else { partial };
            let yr = flight_history.get_lerped(7, d_partial).1;
            let rot2 = (flight_history.get_lerped(5, d_partial).0
                - flight_history.get_lerped(10, d_partial).0) as f32;
            at = at
                .rotate_y(-yr * DEGREES)
                .rotate_x(rot2 * 10.0 * DEGREES)
                .translate([0.0, 0.0, 1.0])
                .scale([-1.0, -1.0, 1.0])
                .translate([0.0, -1.501, 0.0]);
        } else {
            if let MobExtra::Squid { tilt, roll, .. } = mob.extra {
                // `SquidRenderer.setupRotations`, instead of what follows for others.
                let (up, down) = if e.baby { (0.25, -0.6) } else { (0.5, -1.2) };
                at = at
                    .translate([0.0, up, 0.0])
                    .rotate_y((180.0 - body_rot) * DEGREES)
                    .rotate_x(mth::lerp(partial, tilt.0, tilt.1) * DEGREES)
                    .rotate_y(mth::lerp(partial, roll.0, roll.1) * DEGREES)
                    .translate([0.0, down, 0.0]);
            } else if let MobExtra::Shulker { attach_face, .. } = mob.extra {
                at = shulker_attach_transform(at, attach_face);
                at = at.rotate_y((180.0 - (body_rot + 180.0)) * DEGREES);
            } else {
                at = at.rotate_y((180.0 - body_rot) * DEGREES);
            }
            if mob.death_time > 0 && spec.family != AnimFamily::Squid {
                let dt = mob.death_time as f32 + partial;
                let fall = (((dt - 1.0) / 20.0 * 1.6).max(0.0).sqrt()).min(1.0);
                at = at.rotate_z(fall * spec.flip_degrees * DEGREES);
            }
            if spec.family == AnimFamily::IronGolem && walk_speed >= 0.01 {
                at = at.rotate_z(6.5 * DEGREES * tri_wave(walk_pos + 6.0, 13.0));
            }
            if spec.family == AnimFamily::Phantom {
                at = at.rotate_x(head_pitch * DEGREES);
            }
            if let MobExtra::Fox { flags, .. } = mob.extra
                && flags & (16 | 64) != 0
            {
                // `FoxRenderer.setupRotations`: pitch tilt while pouncing or faceplanted.
                at = at.rotate_x(-head_pitch * DEGREES);
            }
            if mob.upside_down {
                at = at
                    .translate([0.0, (e.size[1] + 0.1) / mob.scale.max(0.0625), 0.0])
                    .rotate_z(PI);
            }
            at = at.scale([-1.0, -1.0, 1.0]);

            // Dynamic render-time scale overrides (26.3 only has these 4).
            match spec.dynamic_scale {
                DynamicScale::None => {}
                DynamicScale::CubeMob { downscale } => {
                    if let MobExtra::CubeMob {
                        size,
                        squish,
                        squish_old,
                    } = mob.extra
                    {
                        if downscale {
                            at = at.scale([0.999; 3]).translate([0.0, 0.001, 0.0]);
                        }
                        let sz = size.max(1) as f32;
                        let sq = mth::lerp(partial, squish_old, squish);
                        let ss = sq / (sz * 0.5 + 1.0);
                        let w = 1.0 / (ss + 1.0);
                        at = at.scale([w * sz, (1.0 / w) * sz, w * sz]);
                    }
                }
                DynamicScale::Creeper => {
                    if let MobExtra::Creeper {
                        swell, swell_old, ..
                    } = mob.extra
                    {
                        let g = mth::lerp(partial, swell_old as f32, swell as f32) / 28.0;
                        let wobble = 1.0 + mth::sin(f64::from(g * 100.0)) * g * 0.01;
                        let gc = g.clamp(0.0, 1.0);
                        let g4 = gc * gc * gc * gc;
                        let xz = (1.0 + g4 * 0.4) * wobble;
                        let y = (1.0 + g4 * 0.1) / wobble;
                        at = at.scale([xz, y, xz]);
                        flash = (g * 10.0) as i32 % 2 != 0 && g > 0.0;
                    }
                }
                DynamicScale::Phantom => {
                    if let MobExtra::Phantom { size } = mob.extra {
                        let s = 1.0 + 0.15 * size as f32;
                        at = at.scale([s; 3]).translate([0.0, 1.3125, 0.1875]);
                    }
                }
                DynamicScale::Wither => {
                    if let MobExtra::Wither { invuln, .. } = mob.extra {
                        let s = if invuln > 0 {
                            2.0 - (invuln as f32 - partial).max(0.0) / 220.0 * 0.5
                        } else {
                            2.0
                        };
                        at = at.scale([s; 3]);
                    }
                }
            }
            at = at.translate([0.0, -1.501, 0.0]);
        }

        let light = if spec.fullbright {
            record_light(15, 15)
        } else {
            base_light
        } | if flash { FLASH } else { 0 };

        let swing = mth::lerp(partial, mob.swing.0, mob.swing.1);
        let main = &mob.held[0];
        let holding_bow = !main.is_empty() && main.c.name == "minecraft:bow";
        let holding_crossbow = !main.is_empty() && main.c.name == "minecraft:crossbow";
        let holding_either = !mob.held[0].is_empty() || !mob.held[1].is_empty();
        let age_scale = if e.baby { spec.baby_age_scale } else { 1.0 };
        let axolotl_pose = if !e.baby
            && let MobExtra::Axolotl {
                playing_dead_anim,
                in_water_anim,
                on_ground_anim,
                moving_anim,
                ..
            } = mob.extra
        {
            Some(AdultAxolotlPose::compute(
                playing_dead_anim.factor_in_out_sine(partial),
                in_water_anim.factor_in_out_sine(partial),
                on_ground_anim.factor_in_out_sine(partial),
                moving_anim.factor_in_out_sine(partial),
                age,
                rel_head_yaw * DEGREES,
                head_pitch * DEGREES,
            ))
        } else {
            None
        };
        let dragon_pose = if let MobExtra::EnderDragon {
            phase,
            flap_time,
            flap_time_old,
            dragon_death_time,
            flight_history,
            ..
        } = &mob.extra
        {
            let d_partial = if *dragon_death_time > 0 { 0.0 } else { partial };
            let neck0 = self
                .models
                .part_rest_position(layer_name, "neck0")
                .unwrap_or([0.0, 20.0, -12.0]);
            let tail0 = self
                .models
                .part_rest_position(layer_name, "tail0")
                .unwrap_or([0.0, 10.0, 60.0]);
            Some(DragonPose::compute(
                flight_history,
                mth::lerp(partial, *flap_time_old, *flap_time),
                d_partial,
                matches!(*phase, 5 | 6 | 7 | 10),
                neck0,
                tail0,
            ))
        } else {
            None
        };
        let (walk_cos0, walk_cos1) = if walk_speed != 0.0 {
            (
                mth::cos(f64::from(walk_pos * 0.6662)),
                mth::cos(f64::from(walk_pos * 0.6662 + PI)),
            )
        } else {
            (0.0, 0.0)
        };
        let mut anim = AnimState {
            head_yaw: rel_head_yaw * DEGREES,
            head_pitch: head_pitch * DEGREES,
            body_rot,
            walk_pos,
            walk_speed,
            walk_cos0,
            walk_cos1,
            age,
            swing,
            swing_off_hand: mob.swing_off_hand,
            left_handed: mob.left_handed,
            aggressive: mob.aggressive,
            holding_bow,
            holding_crossbow,
            holding_item: !main.is_empty(),
            holding_off: !mob.held[1].is_empty(),
            holding_either,
            baby: e.baby,
            age_scale,
            id: e.id,
            riding: e.vehicle.is_some(),
            ridden: mob.ridden,
            in_water: mob.in_water,
            health_ratio: mob.health_ratio,
            partial,
            extra: &mob.extra,
            axolotl_pose,
            dragon_pose,
            humanoid_pose: None,
        };
        if let AnimFamily::Humanoid {
            zombie_arms,
            skeleton_bow,
            piglin_ears,
            enderman,
            ..
        } = spec.family
        {
            anim.humanoid_pose = Some(HumanoidPose::compute(
                &anim,
                zombie_arms,
                skeleton_bow,
                piglin_ears,
                enderman,
            ));
        }

        // Base mob body. One the viewer does not see is not drawn, but its layers are: what it
        // wears and holds, its eyes, and so on (`LivingEntityRenderer.submit`). Those that
        // copy the body's look are not drawn on any invisible mob (`!state.isInvisible` in
        // `RenderLayer.coloredCutoutModelCopyLayerRender` and the layers below).
        let mut base_posed = false;
        if let Some((base_render_layer, base_colour)) =
            mob_base_layer(spec, e.baby, mob.invisible, mob.hidden)
        {
            self.add_layer_idx(
                layer_idx,
                at,
                (base_render_layer, base_tex, base_colour, Glint::None),
                light,
                mob.hurt,
                away_f,
                |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
            );
            base_posed = true;
        }

        // --- Overlays & Equipment ---
        let fullbright_light = record_light(15, 15);
        match spec.key {
            "minecraft:spider" | "minecraft:cave_spider" => {
                if let Some(t) = self.mob_texture("spider/spider_eyes", textures) {
                    if base_posed {
                        self.emit_mob_parts(
                            at,
                            (EYES, t, WHITE, Glint::None),
                            0,
                            fullbright_light | UNSHADED,
                            false,
                            away_f,
                        );
                    } else {
                        self.add_layer_idx(
                            layer_idx,
                            at,
                            (EYES, t, WHITE, Glint::None),
                            fullbright_light | UNSHADED,
                            false,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                }
            }
            "minecraft:enderman" => {
                if let Some(t) = self.mob_texture("enderman/enderman_eyes", textures) {
                    if base_posed {
                        self.emit_mob_parts(
                            at,
                            (EYES, t, WHITE, Glint::None),
                            0,
                            fullbright_light | UNSHADED,
                            false,
                            away_f,
                        );
                    } else {
                        self.add_layer_idx(
                            layer_idx,
                            at,
                            (EYES, t, WHITE, Glint::None),
                            fullbright_light | UNSHADED,
                            false,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                }
                // `CarriedBlockLayer`.
                if let MobExtra::Enderman { carry, .. } = mob.extra
                    && carry != 0
                    && let Some((table, atlas_size)) = blocks
                {
                    let carry_at = at
                        .translate([0.0, 0.6875, -0.75])
                        .rotate_x(20.0 * DEGREES)
                        .rotate_y(45.0 * DEGREES)
                        .translate([0.25, 0.1875, 0.25])
                        .scale([-0.5, -0.5, 0.5])
                        .rotate_y(90.0 * DEGREES);
                    self.add_block_at(carry, carry_at, light, table, atlases, atlas_size, textures);
                }
            }
            "minecraft:phantom" => {
                if let Some(t) = self.mob_texture("phantom/phantom_eyes", textures) {
                    self.add_layer(
                        layer_name,
                        at,
                        (EYES, t, WHITE, Glint::None),
                        fullbright_light | UNSHADED,
                        false,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:slime" => {
                if !mob.invisible {
                    self.add_layer(
                        "minecraft:slime#outer",
                        at,
                        (SKIN_SORTED, base_tex, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |_, _, _| true,
                    );
                }
            }
            "minecraft:sulfur_cube" if !mob.invisible => {
                if let Some(t) = self.mob_texture("sulfur_cube/sulfur_cube_inner", textures) {
                    self.add_layer(
                        "minecraft:sulfur_cube#inner",
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |_, _, _| true,
                    );
                }
            }
            "minecraft:creeper" => {
                if let MobExtra::Creeper { powered: true, .. } = mob.extra
                    && let Some(t) = self.mob_texture("creeper/creeper_armor", textures)
                {
                    let uv = (age * 0.01).rem_euclid(1.0);
                    self.add_layer(
                        "minecraft:creeper#armor",
                        at,
                        (REPEAT_TRANSLUCENT, t, WHITE, Glint::scroll(uv, uv)),
                        fullbright_light | UNSHADED,
                        false,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:wither" => {
                if mob.health_ratio <= 0.5
                    && let Some(t) = self.mob_texture("wither/wither_armor", textures)
                {
                    let u = (mth::cos(f64::from(age * 0.02)) * 3.0).rem_euclid(1.0);
                    let v = (age * 0.01).rem_euclid(1.0);
                    self.add_layer(
                        "minecraft:wither#armor",
                        at,
                        (REPEAT_TRANSLUCENT, t, WHITE, Glint::scroll(u, v)),
                        fullbright_light | UNSHADED,
                        false,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:villager" | "minecraft:zombie_villager" => {
                if let MobExtra::Villager { data } = mob.extra
                    && !mob.invisible
                {
                    self.add_villager_clothes(
                        spec.key,
                        data,
                        e.baby,
                        layer_idx,
                        base_posed,
                        at,
                        light,
                        mob.hurt,
                        away_f,
                        textures,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:sheep" if !mob.invisible => {
                if let MobExtra::Sheep {
                    colour,
                    sheared,
                    jeb,
                } = mob.extra
                {
                    let tint = if jeb {
                        jeb_colour(e.age, partial)
                    } else {
                        record_colour(DYE_COLOURS[usize::from(colour).min(15)])
                    };
                    if !e.baby
                        && (colour != 0 || jeb)
                        && let Some(li) = self.mob_cache.sheep_undercoat_layer
                    {
                        let tex = match self.mob_cache.sheep_undercoat_tex {
                            Some(t) => Some(t),
                            None => {
                                let t = self.mob_texture("sheep/sheep_wool_undercoat", textures);
                                if t.is_some() {
                                    self.mob_cache.sheep_undercoat_tex = t;
                                }
                                t
                            }
                        };
                        if let Some(t) = tex {
                            self.add_layer_idx(
                                li,
                                at,
                                (CUTOUT_FACES, t, tint, Glint::None),
                                light,
                                mob.hurt,
                                away_f,
                                |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                            );
                        }
                    }
                    if !sheared {
                        let li = if e.baby {
                            self.mob_cache.sheep_wool_baby_layer
                        } else {
                            self.mob_cache.sheep_wool_layer
                        };
                        if let Some(li) = li {
                            let tex = if e.baby {
                                match self.mob_cache.sheep_wool_baby_tex {
                                    Some(t) => Some(t),
                                    None => {
                                        let t = self.mob_texture("sheep/sheep_wool_baby", textures);
                                        if t.is_some() {
                                            self.mob_cache.sheep_wool_baby_tex = t;
                                        }
                                        t
                                    }
                                }
                            } else {
                                match self.mob_cache.sheep_wool_tex {
                                    Some(t) => Some(t),
                                    None => {
                                        let t = self.mob_texture("sheep/sheep_wool", textures);
                                        if t.is_some() {
                                            self.mob_cache.sheep_wool_tex = t;
                                        }
                                        t
                                    }
                                }
                            };
                            if let Some(t) = tex {
                                self.add_layer_idx(
                                    li,
                                    at,
                                    (CUTOUT_FACES, t, tint, Glint::None),
                                    light,
                                    mob.hurt,
                                    away_f,
                                    |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                                );
                            }
                        }
                    }
                }
            }
            "minecraft:drowned" if !mob.invisible => {
                let (ol, ot) = if e.baby {
                    (
                        "minecraft:drowned_baby#outer",
                        "zombie/drowned_outer_layer_baby",
                    )
                } else {
                    ("minecraft:drowned#outer", "zombie/drowned_outer_layer")
                };
                if let Some(t) = self.mob_texture(ot, textures) {
                    self.add_layer(
                        ol,
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:stray" if !mob.invisible => {
                if let Some(t) = self.mob_texture("skeleton/stray_overlay", textures) {
                    self.add_layer(
                        "minecraft:stray#outer",
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:bogged" if !mob.invisible => {
                if let Some(t) = self.mob_texture("skeleton/bogged_overlay", textures) {
                    self.add_layer(
                        "minecraft:bogged#outer",
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:iron_golem" if !mob.invisible => {
                let crack = if mob.health_ratio < 0.25 {
                    Some("iron_golem/iron_golem_crackiness_high")
                } else if mob.health_ratio < 0.5 {
                    Some("iron_golem/iron_golem_crackiness_medium")
                } else if mob.health_ratio < 0.75 {
                    Some("iron_golem/iron_golem_crackiness_low")
                } else {
                    None
                };
                if let Some(path) = crack
                    && let Some(t) = self.mob_texture(path, textures)
                {
                    self.add_overlay(
                        1,
                        layer_name,
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:snow_golem" if !mob.invisible => {
                if let MobExtra::SnowGolem { pumpkin: true } = mob.extra
                    && let Some(head_t) = self.models.layer_part_transform_animated(
                        layer_name,
                        "head",
                        |anims, p, m| {
                            let _ = pose_part(anims, spec.family, &anim, p, m);
                        },
                    )
                {
                    let pumpkin_at = at
                        .then_inner(head_t)
                        .translate([0.0, -0.34375, 0.0])
                        .rotate_y(PI)
                        .scale([0.625, -0.625, -0.625])
                        .translate([-0.5, -0.5, -0.5]);
                    // Carved pumpkin default block state id via block name lookup in `table`
                    // (fallback: use `minecraft:carved_pumpkin` item stack in head context).
                    if let Some(state) = carved_pumpkin_state()
                        && let Some((table, atlas_size)) = blocks
                    {
                        self.add_block_at(
                            state, pumpkin_at, light, table, atlases, atlas_size, textures,
                        );
                    }
                }
            }
            "minecraft:wolf" => {
                if let MobExtra::Wolf {
                    collar, tame: true, ..
                } = mob.extra
                    && !mob.invisible
                {
                    let ct = if e.baby {
                        "wolf/wolf_collar_baby"
                    } else {
                        "wolf/wolf_collar"
                    };
                    if let Some(t) = self.mob_texture(ct, textures) {
                        let tint = record_colour(DYE_COLOURS[usize::from(collar).min(15)]);
                        self.add_overlay(
                            1,
                            layer_name,
                            at,
                            (CUTOUT_FACES, t, tint, Glint::None),
                            light,
                            mob.hurt,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                }
                if !mob.body_item.is_empty() && !e.baby {
                    self.add_mob_equipment_layer(
                        "minecraft:wolf_armor#main",
                        "wolf_body",
                        &mob.body_item,
                        at,
                        light,
                        away_f,
                        textures,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:cat" if !mob.invisible => {
                if let MobExtra::Cat {
                    collar, tame: true, ..
                } = mob.extra
                {
                    let (cl, ct) = if e.baby {
                        ("minecraft:cat_baby#collar", "cat/cat_collar_baby")
                    } else {
                        ("minecraft:cat#collar", "cat/cat_collar")
                    };
                    if let Some(t) = self.mob_texture(ct, textures) {
                        let tint = record_colour(DYE_COLOURS[usize::from(collar).min(15)]);
                        self.add_overlay(
                            1,
                            cl,
                            at,
                            (CUTOUT_FACES, t, tint, Glint::None),
                            light,
                            mob.hurt,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                }
            }
            "minecraft:horse" => {
                if let MobExtra::Horse { markings, .. } = mob.extra
                    && !mob.invisible
                    && let Some(mt) = horse_marking_texture(markings, e.baby)
                    && let Some(t) = self.mob_texture(mt, textures)
                {
                    self.add_overlay(
                        1,
                        layer_name,
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        mob.hurt,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
                if !mob.body_item.is_empty() && !e.baby {
                    self.add_mob_equipment_layer(
                        "minecraft:horse_armor#main",
                        "horse_body",
                        &mob.body_item,
                        at,
                        light,
                        away_f,
                        textures,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            // `UndeadHorseRenderer`'s armour (`SimpleEquipmentLayer`, `HORSE_BODY`).
            "minecraft:skeleton_horse" | "minecraft:zombie_horse" => {
                if !mob.body_item.is_empty() && !e.baby {
                    self.add_mob_equipment_layer(
                        "minecraft:undead_horse_armor#main",
                        "horse_body",
                        &mob.body_item,
                        at,
                        light,
                        away_f,
                        textures,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            // `LlamaDecorLayer`: a grown llama's carpet, else a trader llama's own decor.
            "minecraft:llama" | "minecraft:trader_llama" => {
                let decor = if e.baby {
                    "minecraft:llama_baby#decor"
                } else {
                    "minecraft:llama#decor"
                };
                let worn = (mob.body_item.c.equipment_asset.as_deref())
                    .filter(|_| !mob.body_item.is_empty() && !e.baby)
                    .map(|asset| (asset, mob.body_item.c.dyed_color));
                let trader = (spec.key == "minecraft:trader_llama").then(|| {
                    let asset = if e.baby {
                        "minecraft:trader_llama_baby"
                    } else {
                        "minecraft:trader_llama"
                    };
                    (asset, None)
                });
                if let Some(asset) = worn.or(trader) {
                    self.add_mob_equipment_asset(
                        decor,
                        "llama_body",
                        asset,
                        at,
                        light,
                        away_f,
                        textures,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            // `NautilusRenderer`'s and `ZombieNautilusRenderer`'s armour.
            "minecraft:nautilus" | "minecraft:zombie_nautilus" => {
                if !mob.body_item.is_empty() {
                    self.add_mob_equipment_layer(
                        "minecraft:nautilus_armor#main",
                        "nautilus_body",
                        &mob.body_item,
                        at,
                        light,
                        away_f,
                        textures,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:breeze" => {
                // `BreezeEyesLayer`: `RenderTypes.breezeEyes` -> `ENTITY_TRANSLUCENT_EMISSIVE`,
                // which is fullbright but keeps two-light directional shading (no `UNSHADED`).
                if let Some(t) = self.mob_texture("breeze/breeze_eyes", textures) {
                    self.add_layer(
                        "minecraft:breeze#eyes",
                        at,
                        (EMISSIVE, t, WHITE, Glint::None),
                        fullbright_light,
                        false,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
                if let Some(t) = self.mob_texture("breeze/breeze_wind", textures) {
                    let u = (age * 0.02).rem_euclid(1.0);
                    self.add_layer(
                        "minecraft:breeze#wind",
                        at,
                        (REPEAT_TRANSLUCENT, t, WHITE, Glint::scroll(u, 0.0)),
                        light | UNSHADED,
                        false,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:copper_golem" => {
                // `CopperGolemRenderer`: `LivingEntityEmissiveLayer` with `RenderTypes::eyes`
                // and `alwaysVisible = false`.
                if !mob.invisible {
                    let weather = match mob.extra {
                        MobExtra::CopperGolem { weather, .. } => weather,
                        _ => 0,
                    };
                    if let Some(t) = self.mob_texture(copper_golem_eye_texture(weather), textures) {
                        if base_posed {
                            self.emit_mob_parts(
                                at,
                                (EYES, t, WHITE, Glint::None),
                                0,
                                fullbright_light | UNSHADED,
                                false,
                                away_f,
                            );
                        } else {
                            self.add_layer_idx(
                                layer_idx,
                                at,
                                (EYES, t, WHITE, Glint::None),
                                fullbright_light | UNSHADED,
                                false,
                                away_f,
                                |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                            );
                        }
                    }
                }
            }
            "minecraft:creaking" => {
                let glowing = match mob.extra {
                    MobExtra::Creaking {
                        tearing_down,
                        eyes_glowing,
                        active,
                        ..
                    } => {
                        if tearing_down {
                            eyes_glowing
                        } else {
                            active
                        }
                    }
                    _ => false,
                };
                if glowing && let Some(t) = self.mob_texture("creaking/creaking_eyes", textures) {
                    self.add_layer(
                        "minecraft:creaking#eyes",
                        at,
                        (EYES, t, WHITE, Glint::None),
                        fullbright_light | UNSHADED,
                        false,
                        away_f,
                        |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    );
                }
            }
            "minecraft:warden" => {
                // `WardenRenderer`: five `LivingEntityEmissiveLayer`s with
                // `RenderTypes::entityTranslucentEmissive` and `alwaysVisible = false`.
                if !mob.invisible {
                    let white_alpha = |a: f32| -> u32 {
                        ((a.clamp(0.0, 1.0) * 255.0).round() as u32) << 24 | 0x00FF_FFFF
                    };
                    if let Some(t) =
                        self.mob_texture("warden/warden_bioluminescent_layer", textures)
                    {
                        self.add_layer(
                            "minecraft:warden#bioluminescent",
                            at,
                            (EMISSIVE, t, WHITE, Glint::None),
                            fullbright_light,
                            mob.hurt,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                    let spot1 = (mth::cos(f64::from(age * 0.045)) * 0.25).max(0.0);
                    if spot1 > 1.0e-5
                        && let Some(t) =
                            self.mob_texture("warden/warden_pulsating_spots_1", textures)
                    {
                        self.add_layer(
                            "minecraft:warden#pulsating_spots",
                            at,
                            (EMISSIVE, t, white_alpha(spot1), Glint::None),
                            fullbright_light,
                            mob.hurt,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                    let spot2 = (mth::cos(f64::from(age * 0.045 + PI)) * 0.25).max(0.0);
                    if spot2 > 1.0e-5
                        && let Some(t) =
                            self.mob_texture("warden/warden_pulsating_spots_2", textures)
                    {
                        self.add_layer(
                            "minecraft:warden#pulsating_spots",
                            at,
                            (EMISSIVE, t, white_alpha(spot2), Glint::None),
                            fullbright_light,
                            mob.hurt,
                            away_f,
                            |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                        );
                    }
                    if let MobExtra::Warden {
                        tendril,
                        tendril_old,
                        heart,
                        heart_old,
                        ..
                    } = mob.extra
                    {
                        let ta = mth::lerp(partial, tendril_old as f32, tendril as f32) / 10.0;
                        if ta > 1.0e-5 {
                            self.add_layer(
                                "minecraft:warden#tendrils",
                                at,
                                (EMISSIVE, base_tex, white_alpha(ta), Glint::None),
                                fullbright_light,
                                mob.hurt,
                                away_f,
                                |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                            );
                        }
                        let ha = mth::lerp(partial, heart_old as f32, heart as f32) / 10.0;
                        if ha > 1.0e-5
                            && let Some(t) = self.mob_texture("warden/warden_heart", textures)
                        {
                            self.add_layer(
                                "minecraft:warden#heart",
                                at,
                                (EMISSIVE, t, white_alpha(ha), Glint::None),
                                fullbright_light,
                                mob.hurt,
                                away_f,
                                |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                            );
                        }
                    }
                }
            }
            _ => {}
        }

        // Saddles for saddled adult mounts.
        if mob.saddled && !e.baby {
            let saddle = match spec.key {
                "minecraft:pig" => Some(("minecraft:pig#saddle", "equipment/pig_saddle/saddle")),
                "minecraft:horse" => {
                    Some(("minecraft:horse#saddle", "equipment/horse_saddle/saddle"))
                }
                "minecraft:donkey" => {
                    Some(("minecraft:donkey#saddle", "equipment/donkey_saddle/saddle"))
                }
                "minecraft:mule" => Some(("minecraft:mule#saddle", "equipment/mule_saddle/saddle")),
                "minecraft:skeleton_horse" => Some((
                    "minecraft:skeleton_horse#saddle",
                    "equipment/skeleton_horse_saddle/saddle",
                )),
                "minecraft:zombie_horse" => Some((
                    "minecraft:zombie_horse#saddle",
                    "equipment/zombie_horse_saddle/saddle",
                )),
                "minecraft:strider" => Some((
                    "minecraft:strider#saddle",
                    "equipment/strider_saddle/saddle",
                )),
                "minecraft:camel" => {
                    Some(("minecraft:camel#saddle", "equipment/camel_saddle/saddle"))
                }
                "minecraft:camel_husk" => Some((
                    "minecraft:camel_husk#saddle",
                    "equipment/camel_husk_saddle/saddle",
                )),
                "minecraft:nautilus" | "minecraft:zombie_nautilus" => Some((
                    "minecraft:nautilus#saddle",
                    "equipment/nautilus_saddle/saddle",
                )),
                _ => None,
            };
            if let Some((sl, st)) = saddle
                && let Some(t) = self.mob_texture(st, textures)
            {
                self.add_layer(
                    sl,
                    at,
                    (CUTOUT_FACES, t, WHITE, Glint::None),
                    light,
                    false,
                    away_f,
                    |anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                );
            }
        }

        // Humanoid armour, custom head item, elytra wings, and held items.
        if let AnimFamily::Humanoid {
            armor_prefix: Some(prefix),
            ..
        } = spec.family
        {
            const SLOTS: [&str; 4] = ["helmet", "chestplate", "leggings", "boots"];
            for (place, slot_name) in SLOTS.iter().enumerate() {
                let stack = &mob.worn[place];
                if stack.is_empty() {
                    continue;
                }
                let armor_layer = if e.baby {
                    format!("minecraft:{prefix}_baby#{slot_name}")
                } else {
                    format!("minecraft:{prefix}#{slot_name}")
                };
                let armor_layer = if self.models.has_layer(&armor_layer) {
                    armor_layer
                } else {
                    format!("minecraft:{prefix}#{slot_name}")
                };
                let armour_hurt = mob.hurt && self.hurt_armour;
                self.add_worn_layer(
                    at,
                    &armor_layer,
                    &|anims, part, m| pose_part(anims, spec.family, &anim, part, m),
                    place,
                    stack,
                    light,
                    armour_hurt,
                    textures,
                );
            }
            if !mob.worn[0].is_empty()
                && let Some(head_t) =
                    self.models
                        .layer_part_transform_animated(layer_name, "head", |anims, p, m| {
                            let _ = pose_part(anims, spec.family, &anim, p, m);
                        })
            {
                self.add_head_item(
                    at.then_inner(head_t),
                    &mob.worn[0],
                    walk_pos,
                    light,
                    atlases,
                    textures,
                );
            }
            if !mob.worn[1].is_empty() {
                self.add_wings(
                    at,
                    &mob.worn[1],
                    e.baby,
                    false,
                    mob.elytra.at(partial),
                    None,
                    light,
                    textures,
                );
            }
            self.add_mob_held_items(
                layer_name,
                spec.family,
                &anim,
                at,
                mob,
                light,
                atlases,
                textures,
            );
        } else if matches!(spec.family, AnimFamily::Illager(_) | AnimFamily::Vex) {
            if !mob.worn[0].is_empty()
                && let Some(head_t) =
                    self.models
                        .layer_part_transform_animated(layer_name, "head", |anims, p, m| {
                            let _ = pose_part(anims, spec.family, &anim, p, m);
                        })
            {
                self.add_head_item(
                    at.then_inner(head_t),
                    &mob.worn[0],
                    walk_pos,
                    light,
                    atlases,
                    textures,
                );
            }
            if !mob.held[0].is_empty() || !mob.held[1].is_empty() {
                self.add_mob_held_items(
                    layer_name,
                    spec.family,
                    &anim,
                    at,
                    mob,
                    light,
                    atlases,
                    textures,
                );
            }
        }

        mob_shadow(spec, mob, e.baby)
    }

    /// Draws an equipment-asset layer on a mob (horse armour, wolf armour, etc.).
    #[allow(clippy::too_many_arguments)]
    fn add_mob_equipment_layer(
        &mut self,
        layer_name: &str,
        equipment_kind: &str,
        stack: &Stack,
        at: Affine,
        light: u32,
        away: f32,
        textures: &TextureTable,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool + Copy,
    ) {
        let Some(asset) = stack.c.equipment_asset.as_deref() else {
            return;
        };
        self.add_mob_equipment_asset(
            layer_name,
            equipment_kind,
            (asset, stack.c.dyed_color),
            at,
            light,
            away,
            textures,
            moves,
        );
    }

    /// The same for an equipment asset and the colour it is dyed, if it is: what no
    /// stack carries (a trader llama's decor, `EquipmentAssets.TRADER_LLAMA`).
    #[allow(clippy::too_many_arguments)]
    fn add_mob_equipment_asset(
        &mut self,
        layer_name: &str,
        equipment_kind: &str,
        (asset, dyed): (&str, Option<u32>),
        at: Affine,
        light: u32,
        away: f32,
        textures: &TextureTable,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool + Copy,
    ) {
        let layers: Vec<(String, Option<u32>)> = {
            let Some(eq) = self.equipment.get(asset) else {
                return;
            };
            eq.extra_layers(equipment_kind)
                .iter()
                .map(|l| {
                    (
                        equipment::under(&format!("equipment/{equipment_kind}"), &l.texture),
                        l.colour(dyed),
                    )
                })
                .collect()
        };
        for (n, (path, colour)) in layers.into_iter().enumerate() {
            let Some(rgb) = colour else { continue };
            let Some(tex) = self.mob_texture(&path, textures) else {
                continue;
            };
            self.add_overlay(
                n as u32,
                layer_name,
                at,
                (CUTOUT_FACES, tex, record_colour(rgb), Glint::None),
                light,
                false,
                away,
                moves,
            );
        }
    }

    /// `VillagerProfessionLayer`: the biome's clothes (without the hat where the
    /// profession's covers it), then the profession's and its level's badge.
    #[allow(clippy::too_many_arguments)]
    fn add_villager_clothes(
        &mut self,
        key: &str,
        [kind, profession, level]: [i32; 3],
        baby: bool,
        layer_idx: usize,
        base_posed: bool,
        at: Affine,
        light: u32,
        hurt: bool,
        away: f32,
        textures: &TextureTable,
        moves: impl FnMut(&Animations, &str, &mut Moved) -> bool + Copy,
    ) {
        let is_zombie = key == "minecraft:zombie_villager";
        let clamped_level = level.clamp(1, 5) as u8;
        let cache_key = (is_zombie, baby, kind, profession, clamped_level);
        let entry = if let Some(&cached) = self.villager_clothes_cache.get(&cache_key) {
            cached
        } else {
            let dir = key.strip_prefix("minecraft:").unwrap_or(key);
            let short = |name: &'static str| name.strip_prefix("minecraft:").unwrap_or(name);
            let Some(kind_val) = u32::try_from(kind).ok().and_then(VillagerType::from_id) else {
                return;
            };
            let prof_val = u32::try_from(profession)
                .ok()
                .and_then(VillagerProfession::from_id);
            let kind_name = short(kind_val.name());
            let hat = |hats: &HashMap<String, VillagerHat>, path: String| {
                hats.get(&path).copied().unwrap_or(VillagerHat::None)
            };
            let type_hat = hat(&self.villager_hats, format!("{dir}/type/{kind_name}"));
            let profession_hat = prof_val.map_or(VillagerHat::None, |p| {
                hat(
                    &self.villager_hats,
                    format!("{dir}/profession/{}", short(p.name())),
                )
            });
            let type_hat_visible = profession_hat == VillagerHat::None
                || (profession_hat == VillagerHat::Partial && type_hat != VillagerHat::Full);
            let type_layer_idx = if type_hat_visible {
                Some(layer_idx)
            } else {
                let no_hat = format!(
                    "minecraft:{dir}{}_no_hat#main",
                    if baby { "_baby" } else { "" }
                );
                self.models.layer_index(&no_hat)
            };
            let tex_settled = |r: &Self, p: &str, t: Option<TextureId>| {
                t.is_some()
                    || (!r.textures.contains_key(p)
                        && !r.mob_textures_waiting.contains_key(p)
                        && (r.resources.is_none() || r.mob_textures_missing.contains(p)))
            };
            let type_path = format!("{dir}/{}/{kind_name}", if baby { "baby" } else { "type" });
            let type_tex = self.mob_texture(&type_path, textures);
            let mut all_settled = tex_settled(self, &type_path, type_tex);
            let (prof_tex, level_tex) = match prof_val.filter(|p| *p != VillagerProfession::None) {
                Some(p) if !baby => {
                    let prof_path = format!("{dir}/profession/{}", short(p.name()));
                    let pt = self.mob_texture(&prof_path, textures);
                    all_settled &= tex_settled(self, &prof_path, pt);
                    let lt = if p != VillagerProfession::Nitwit {
                        let badge = VILLAGER_LEVELS[(clamped_level - 1) as usize];
                        let lp = format!("{dir}/profession_level/{badge}");
                        let t = self.mob_texture(&lp, textures);
                        all_settled &= tex_settled(self, &lp, t);
                        t
                    } else {
                        None
                    };
                    (pt, lt)
                }
                _ => (None, None),
            };
            let built = CachedVillagerClothes {
                type_layer_idx,
                type_tex,
                prof_tex,
                level_tex,
            };
            if all_settled {
                if self.villager_clothes_cache.len() >= 256 {
                    self.villager_clothes_cache.clear();
                }
                self.villager_clothes_cache.insert(cache_key, built);
            }
            built
        };

        let mut parts_have_layer = base_posed;
        // Overlays (`profession` and `level`) use `layer_idx` with `place = 1` so they sort
        // after `type_layer_idx` (`place = 0`). Emit them first when `self.parts` already
        // holds `layer_idx` from the base body pose to avoid re-posing `layer_idx`!
        let need_overlays = entry.prof_tex.is_some() || entry.level_tex.is_some();
        if let Some(t) = entry.type_tex.filter(|t| textures.is_ready(*t))
            && let Some(t_idx) = entry.type_layer_idx
        {
            if t_idx == layer_idx {
                if !parts_have_layer {
                    self.parts.clear();
                    self.models
                        .draw_layer_index_animated(layer_idx, &mut self.parts, moves);
                    parts_have_layer = true;
                }
                self.emit_mob_parts(
                    at,
                    (CUTOUT_FACES, t, WHITE, Glint::None),
                    0,
                    light,
                    hurt,
                    away,
                );
            } else {
                // If we already have `layer_idx` posed in `self.parts` and need overlays,
                // emit overlays first while `self.parts` is still valid (`place = 1` sorts
                // after `place = 0` in `draw_order` regardless of emission order!).
                if parts_have_layer && need_overlays {
                    for (place, ov) in [(1, entry.prof_tex), (2, entry.level_tex)] {
                        let Some(ov) = ov else { continue };
                        if textures.is_ready(ov) {
                            self.emit_mob_parts(
                                at,
                                (CUTOUT_FACES, ov, WHITE, Glint::None),
                                place,
                                light,
                                hurt,
                                away,
                            );
                        }
                    }
                    self.add_layer_idx(
                        t_idx,
                        at,
                        (CUTOUT_FACES, t, WHITE, Glint::None),
                        light,
                        hurt,
                        away,
                        moves,
                    );
                    return;
                }
                self.add_layer_idx(
                    t_idx,
                    at,
                    (CUTOUT_FACES, t, WHITE, Glint::None),
                    light,
                    hurt,
                    away,
                    moves,
                );
                parts_have_layer = false;
            }
        }
        if need_overlays {
            if !parts_have_layer {
                self.parts.clear();
                self.models
                    .draw_layer_index_animated(layer_idx, &mut self.parts, moves);
            }
            for (place, ov) in [(1, entry.prof_tex), (2, entry.level_tex)] {
                let Some(ov) = ov else { continue };
                if textures.is_ready(ov) {
                    self.emit_mob_parts(
                        at,
                        (CUTOUT_FACES, ov, WHITE, Glint::None),
                        place,
                        light,
                        hurt,
                        away,
                    );
                }
            }
        }
    }

    /// Draws a humanoid/illager/vex mob's held main-hand and off-hand items.
    #[allow(clippy::too_many_arguments)]
    fn add_mob_held_items(
        &mut self,
        layer_name: &str,
        family: AnimFamily,
        anim: &AnimState<'_>,
        at: Affine,
        mob: &MobRecord,
        light: u32,
        atlases: Atlases,
        textures: &TextureTable,
    ) {
        let hands = if mob.left_handed {
            [(&mob.held[0], true), (&mob.held[1], false)]
        } else {
            [(&mob.held[0], false), (&mob.held[1], true)]
        };
        let skeleton_arm = matches!(
            family,
            AnimFamily::Humanoid {
                skeleton_bow: true,
                ..
            }
        );
        for (stack, left) in hands {
            if stack.is_empty() {
                continue;
            }
            let part = if left { "left_arm" } else { "right_arm" };
            let Some(arm_t) =
                self.models
                    .layer_part_transform_animated(layer_name, part, |anims, p, m| {
                        let _ = pose_part(anims, family, anim, p, m);
                        // `SkeletonModel.translateToHand`: shifts the thin 2-texel arm pivot 1 texel
                        // inward before applying the arm's rotation.
                        if skeleton_arm && p == part {
                            m.position[0] += if left { -1.0 } else { 1.0 };
                        }
                    })
            else {
                continue;
            };
            let how = HeldHow {
                left,
                first_person: false,
                gui: false,
                left_handed: mob.left_handed,
                using: false,
                use_ticks: 0,
                use_remaining: 0,
            };
            // `ItemInHandLayer`: the hand's offset and turn below the arm (babies use the
            // smaller baby offset).
            let hand_t = if anim.baby {
                at.then_inner(arm_t)
                    .rotate_x(-FRAC_PI_2)
                    .rotate_y(PI)
                    .translate([0.0, 1.0 / 16.0, -4.5 / 16.0])
            } else {
                hand_at(at, arm_t, left)
            };
            self.add_held_at(stack, hand_t, how, light, atlases, textures);
        }
    }

    /// Armour layer for any named `model_layers.bin` armour layer (`minecraft:zombie#helmet`).
    #[allow(clippy::too_many_arguments)]
    fn add_worn_layer(
        &mut self,
        transform: Affine,
        layer_name: &str,
        moves: &dyn Fn(&Animations, &str, &mut Moved) -> bool,
        place: usize,
        stack: &Stack,
        light: u32,
        hurt: bool,
        textures: &TextureTable,
    ) {
        const SLOTS: [EquipmentSlot; 4] = [
            EquipmentSlot::Head,
            EquipmentSlot::Chest,
            EquipmentSlot::Legs,
            EquipmentSlot::Feet,
        ];
        let c = &stack.c;
        if stack.is_empty() || c.equippable.is_none_or(|e| e.slot != SLOTS[place]) {
            return;
        }
        let Some(asset) = c.equipment_asset.as_deref() else {
            return;
        };
        let Some(worn) = self.equipment.get(asset) else {
            return;
        };
        let leggings = SLOTS[place] == EquipmentSlot::Legs;
        let (layers, dir) = if leggings {
            (&worn.leggings, equipment::LEGGINGS_DIR)
        } else {
            (&worn.humanoid, equipment::HUMANOID_DIR)
        };
        if layers.is_empty() {
            return;
        }
        if !self.worn_pictures[usize::from(leggings)].contains_key(asset) {
            let found = layers
                .iter()
                .map(|l| {
                    let path = equipment::under(dir, &l.texture);
                    let id = self.picture(&path);
                    if id.is_none() {
                        self.queue_lazy_texture(&path);
                    }
                    id
                })
                .collect();
            self.worn_pictures[usize::from(leggings)].insert(asset.to_owned(), found);
        }
        let pictures = &self.worn_pictures[usize::from(leggings)][asset];
        let mut drawn = std::mem::take(&mut self.worn);
        drawn.clear();
        for (layer, picture) in layers.iter().zip(pictures) {
            let Some(colour) = layer.colour(c.dyed_color) else {
                continue;
            };
            if let Some(texture) = picture.filter(|t| textures.is_ready(*t)) {
                drawn.push((texture, record_colour(colour)));
            }
        }
        let glints = c.glints()
            && self.gui_glint_options.strength > 0.0
            && self.glint_pictures[0].is_some_and(|t| textures.is_ready(t));
        self.parts.clear();
        if self
            .models
            .draw_layer_animated(layer_name, &mut self.parts, moves)
        {
            for (n, (texture, colour)) in drawn.iter().copied().enumerate() {
                let glint = if glints && n == 0 {
                    Glint::Armour
                } else {
                    Glint::None
                };
                for p in &self.parts {
                    self.instances.push(Instance {
                        batch: (CUTOUT_FACES, n as u32, p.first_quad),
                        quads: p.quads,
                        transform: transform.then_inner(p.transform),
                        light: light | LIGHT_NEARER,
                        colour,
                        texture,
                        hurt,
                        glint,
                        source: 0,
                    });
                }
            }
        }
        self.worn = drawn;
    }
}

/// Default block state id of `minecraft:carved_pumpkin` (for snow golems).
fn carved_pumpkin_state() -> Option<u32> {
    use std::sync::OnceLock;
    static STATE: OnceLock<Option<u32>> = OnceLock::new();
    *STATE.get_or_init(|| {
        ruthenium_data::v26_3::registries::Block::from_name("minecraft:carved_pumpkin")
            .map(|b| b.default_state().id())
    })
}

/// `ModelLayers.ELDER_GUARDIAN`, which `ElderGuardianParticle` draws at rest.
const ELDER_GUARDIAN: &str = "minecraft:elder_guardian#main";

impl BlockEntityRenderer {
    /// `ElderGuardianParticleGroup`: each elder guardian's face among the frame's
    /// particles, before the camera (`facing`: the camera's turn), turned by its age,
    /// see-through by it, full bright and unmoving.
    pub(super) fn add_elder_guardian_faces(
        &mut self,
        frame: &Frame,
        partial: f32,
        facing: Affine,
        textures: &TextureTable,
    ) {
        let faces = &frame.particles.guardians;
        if faces.is_empty() || !self.models.has_layer(ELDER_GUARDIAN) {
            return;
        }
        let Some(texture) = self.mob_texture("guardian/guardian_elder", textures) else {
            return;
        };
        let s = ruthenium_sim::particle::GUARDIAN_SCALE;
        for face in faces {
            let (alpha, angle) = face.at(partial);
            // `ARGB.colorFromFloat(alpha, 1, 1, 1)`.
            let colour = ((alpha * 255.0).floor() as u32 & 0xFF) << 24 | 0x00FF_FFFF;
            let at = facing
                .rotate_x(angle * DEGREES)
                .scale([s, -s, -s])
                .translate(ruthenium_sim::particle::GUARDIAN_OFFSET);
            self.add_layer(
                ELDER_GUARDIAN,
                at,
                (SKIN_SORTED, texture, colour, Glint::None),
                record_light(15, 15),
                false,
                0.0,
                |_, _, _| true,
            );
        }
    }
}

/// A file exported from the imported game in `RUTHENIUM_GAME_DIR` (`<data>/game`), for tests;
/// said and skipped without it.
#[cfg(test)]
pub(super) fn exported(name: &str) -> Option<Vec<u8>> {
    let Some(dir) = std::env::var_os("RUTHENIUM_GAME_DIR") else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return None;
    };
    let path = std::path::PathBuf::from(dir)
        .join("versions/26.3/exports")
        .join(name);
    Some(std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn mob_specs_cover_all_90_mobs_with_unique_valid_entries() {
        assert_eq!(MOB_SPECS.len(), 90);
        let mut keys = HashSet::new();
        for s in MOB_SPECS {
            assert!(keys.insert(s.key), "duplicate mob spec {}", s.key);
            assert!(
                EntityType::from_name(s.key).is_some(),
                "unknown entity type {}",
                s.key
            );
            assert!(s.adult_layer.starts_with("minecraft:"));
            assert!(s.adult_layer.contains('#'));
            if let Some(b) = s.baby_layer {
                assert!(b.starts_with("minecraft:") && b.contains('#'));
            }
            assert!(!s.adult_texture.is_empty() && !s.adult_texture.ends_with(".png"));
            if let Some(bt) = s.baby_texture {
                assert!(!bt.is_empty() && !bt.ends_with(".png"));
            }
            assert!(s.shadow_radius >= 0.0 && s.baby_age_scale > 0.0);
        }
        assert!(carved_pumpkin_state().is_some());
    }

    #[test]
    fn mob_family_animations_produce_finite_poses() {
        let anims = Animations::default();
        let extra = MobExtra::None;
        let state = AnimState {
            head_yaw: 0.3,
            head_pitch: -0.2,
            body_rot: 15.0,
            walk_pos: 5.0,
            walk_speed: 0.8,
            walk_cos0: mth::cos(5.0 * 0.6662),
            walk_cos1: mth::cos(f64::from(5.0 * 0.6662 + PI)),
            age: 42.5,
            swing: 0.4,
            swing_off_hand: false,
            left_handed: false,
            aggressive: true,
            holding_bow: true,
            holding_crossbow: false,
            holding_item: true,
            holding_off: false,
            holding_either: true,
            baby: false,
            age_scale: 1.0,
            id: 0,
            riding: false,
            ridden: false,
            in_water: false,
            health_ratio: 0.5,
            partial: 0.5,
            extra: &extra,
            axolotl_pose: None,
            dragon_pose: None,
            humanoid_pose: None,
        };
        let parts = [
            "",
            "root",
            "head",
            "body",
            "right_arm",
            "left_arm",
            "right_leg",
            "left_leg",
            "right_hind_leg",
            "left_front_leg",
            "right_front_leg",
            "left_middle_front_leg",
            "part0",
            "part5",
            "part10",
            "tentacle3",
            "segment2",
            "lid",
            "left_wing_base",
            "right_wing",
            "tail_fin",
            "nose",
        ];
        for s in MOB_SPECS {
            for part in parts {
                let mut m = Moved {
                    position: [0.0; 3],
                    rotation: [0.0; 3],
                    scale: [1.0; 3],
                    skip_draw: false,
                    then: Affine::IDENTITY,
                };
                let _ = pose_part(&anims, s.family, &state, part, &mut m);
                assert!(m.position.iter().all(|c| c.is_finite()), "{} {part}", s.key);
                assert!(m.rotation.iter().all(|c| c.is_finite()), "{} {part}", s.key);
                assert!(m.scale.iter().all(|c| c.is_finite()), "{} {part}", s.key);
            }
        }
        // `jeb_` rainbow tint is always opaque.
        assert_eq!(jeb_colour(10, 0.5) >> 24, 0xFF);
        assert!((tri_wave(0.0, 10.0) - 1.0).abs() < 1e-5);
    }

    /// Where there is an imported game (`RUTHENIUM_GAME_DIR`) or the reference resource
    /// tree, verify every single mob layer name and PNG path.
    #[test]
    fn mob_layers_and_textures_match_prepared_26_3_assets_when_present() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if let Some(bytes) = exported("model_layers.bin") {
            let layers = ruthenium_prepare::exporters::read_model_layers(&bytes).unwrap();
            let set = ModelSet::new(&layers).unwrap();
            for s in MOB_SPECS {
                assert!(
                    set.has_layer(s.adult_layer),
                    "missing adult layer {} for {}",
                    s.adult_layer,
                    s.key
                );
                if let Some(b) = s.baby_layer {
                    assert!(set.has_layer(b), "missing baby layer {b} for {}", s.key);
                }
            }
            for extra_layer in [
                "minecraft:slime#outer",
                "minecraft:sulfur_cube#inner",
                "minecraft:creeper#armor",
                "minecraft:wither#armor",
                "minecraft:sheep#wool",
                "minecraft:sheep_baby#wool",
                "minecraft:sheep#wool_undercoat",
                "minecraft:drowned#outer",
                "minecraft:drowned_baby#outer",
                "minecraft:stray#outer",
                "minecraft:bogged#outer",
                "minecraft:wolf_armor#main",
                "minecraft:cat#collar",
                "minecraft:cat_baby#collar",
                "minecraft:horse_armor#main",
                "minecraft:breeze#eyes",
                "minecraft:breeze#wind",
                "minecraft:creaking#eyes",
                "minecraft:warden#bioluminescent",
                "minecraft:warden#pulsating_spots",
                "minecraft:warden#tendrils",
                "minecraft:warden#heart",
                "minecraft:pufferfish_small#main",
                "minecraft:pufferfish_medium#main",
                "minecraft:pufferfish_big#main",
                "minecraft:elytra#main",
                "minecraft:elytra_baby#main",
                "minecraft:villager_no_hat#main",
                "minecraft:villager_baby_no_hat#main",
                "minecraft:zombie_villager_no_hat#main",
                "minecraft:zombie_villager_baby_no_hat#main",
            ] {
                assert!(
                    set.has_layer(extra_layer),
                    "missing overlay layer {extra_layer}"
                );
            }
        }
        let tex_root = root.join("reference/26.3/resources/assets/minecraft/textures/entity");
        if tex_root.exists() {
            for path in mob_texture_paths() {
                let file = tex_root.join(format!("{path}.png"));
                assert!(file.exists(), "missing 26.3 mob texture: {path}.png");
            }
        }
    }

    #[test]
    fn bat_and_baby_turtle_use_backface_culled_cutout() {
        let bat = MOB_SPECS.iter().find(|s| s.key == "minecraft:bat").unwrap();
        let turtle = MOB_SPECS
            .iter()
            .find(|s| s.key == "minecraft:turtle")
            .unwrap();
        let zombie = MOB_SPECS
            .iter()
            .find(|s| s.key == "minecraft:zombie")
            .unwrap();

        assert_eq!(
            mob_base_layer(bat, false, false, false),
            Some((CUTOUT, WHITE))
        );
        assert_eq!(
            mob_base_layer(turtle, false, false, false),
            Some((CUTOUT_FACES, WHITE))
        );
        assert_eq!(
            mob_base_layer(turtle, true, false, false),
            Some((CUTOUT, WHITE))
        );
        assert_eq!(
            mob_base_layer(zombie, false, false, false),
            Some((CUTOUT_FACES, WHITE))
        );
        assert_eq!(
            mob_base_layer(bat, false, true, false),
            Some((SKIN_INVISIBLE, INVISIBLE))
        );
    }

    /// A zombie's record, standing still, invisible or not and seen or not.
    fn zombie(invisible: bool, hidden: bool) -> MobRecord {
        MobRecord {
            body_rot: (0.0, 0.0),
            head_rot: (0.0, 0.0),
            rot_old: (0.0, 0.0),
            walk_speed: (0.0, 0.0),
            walk_position: 0.0,
            swing: (0.0, 0.0),
            swing_off_hand: false,
            hurt: false,
            death_time: 0,
            scale: 1.0,
            health_ratio: 1.0,
            upside_down: false,
            shaking: false,
            hidden,
            invisible,
            left_handed: false,
            aggressive: false,
            saddled: false,
            held: Default::default(),
            worn: Default::default(),
            body_item: Default::default(),
            elytra: Default::default(),
            vehicle_body: None,
            in_water: false,
            ridden: false,
            extra: MobExtra::None,
        }
    }

    #[test]
    fn a_mob_the_viewer_does_not_see_has_no_body_but_one_seen_through_has() {
        let spec = MOB_SPECS
            .iter()
            .find(|s| s.key == "minecraft:zombie")
            .unwrap();
        // (What it wears and holds is drawn either way: `add_mob` goes on to its layers.)
        assert_eq!(mob_base_layer(spec, false, true, true), None);
        assert_eq!(
            mob_base_layer(spec, false, true, false),
            Some((SKIN_INVISIBLE, INVISIBLE))
        );
    }

    #[test]
    fn an_invisible_mob_casts_no_shadow_even_where_it_is_seen() {
        let spec = MOB_SPECS
            .iter()
            .find(|s| s.key == "minecraft:zombie")
            .unwrap();
        assert_eq!(
            mob_shadow(spec, &zombie(false, false), false),
            Some((0.5, SHADOW_STRENGTH))
        );
        assert_eq!(mob_shadow(spec, &zombie(true, false), false), None);
        assert_eq!(mob_shadow(spec, &zombie(true, true), false), None);
    }

    #[test]
    fn copper_golem_weathering_selects_body_and_eye_textures() {
        let paths = mob_texture_paths();
        let expected = [
            (
                0,
                "copper_golem/copper_golem",
                "copper_golem/copper_golem_eyes",
            ),
            (
                1,
                "copper_golem/copper_golem_exposed",
                "copper_golem/copper_golem_eyes_exposed",
            ),
            (
                2,
                "copper_golem/copper_golem_weathered",
                "copper_golem/copper_golem_eyes_weathered",
            ),
            (
                3,
                "copper_golem/copper_golem_oxidized",
                "copper_golem/copper_golem_eyes_oxidized",
            ),
        ];
        for (weather, body, eyes) in expected {
            assert_eq!(copper_golem_body_texture(weather), body);
            assert_eq!(copper_golem_eye_texture(weather), eyes);
            assert!(paths.iter().any(|p| p == body), "missing {body}");
            assert!(paths.iter().any(|p| p == eyes), "missing {eyes}");
        }
    }

    #[test]
    fn skeleton_bow_transform_matches_vanilla_26_3() {
        // Golden 3x4 matrix from vanilla 26.3 `SkeletonModel` (ageInTicks = 100, bodyRot = 0,
        // idle) + `SkeletonModel.translateToHand(RIGHT)` + `ItemInHandLayer` + `bow.json`
        // `thirdperson_righthand` `ItemTransform.apply(false)`.
        let want: [[f32; 4]; 3] = [
            [0.122_723, 0.097_818, 0.886_211, -0.805_459],
            [0.675_442, -0.594_135, -0.027_957, 0.880_676],
            [0.581_994, 0.668_906, -0.154_427, -0.557_723],
        ];
        let at = Affine::IDENTITY
            .rotate_y(180.0 * DEGREES)
            .scale([-1.0, -1.0, 1.0])
            .translate([0.0, -1.501, 0.0]);
        let anims = Animations::default();
        let state = AnimState {
            age: 100.0,
            walk_pos: 0.0,
            walk_speed: 0.0,
            walk_cos0: 0.0,
            walk_cos1: 0.0,
            body_rot: 0.0,
            head_yaw: 0.0,
            head_pitch: 0.0,
            swing: 0.0,
            swing_off_hand: false,
            left_handed: false,
            aggressive: false,
            holding_bow: true,
            holding_crossbow: false,
            holding_item: true,
            holding_off: false,
            holding_either: true,
            baby: false,
            age_scale: 1.0,
            id: 0,
            riding: false,
            ridden: false,
            in_water: false,
            health_ratio: 1.0,
            partial: 0.0,
            extra: &MobExtra::None,
            axolotl_pose: None,
            dragon_pose: None,
            humanoid_pose: None,
        };
        let family = MOB_SPECS
            .iter()
            .find(|s| s.key == "minecraft:skeleton")
            .unwrap()
            .family;
        let mut arm = Moved {
            position: [-5.0, 2.0, 0.0],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            skip_draw: false,
            then: Affine::IDENTITY,
        };
        let _ = pose_part(&anims, family, &state, "right_arm", &mut arm);
        // `SkeletonModel.translateToHand`: 1-texel inward shift before arm rotation.
        arm.position[0] += 1.0;
        let arm_t = Affine::IDENTITY
            .translate(arm.position.map(|c| c / 16.0))
            .rotate_z(arm.rotation[2])
            .rotate_y(arm.rotation[1])
            .rotate_x(arm.rotation[0]);
        let hand_t = hand_at(at, arm_t, false);
        let bow = ItemTransform {
            rotation: [-80.0, 260.0, -40.0],
            translation: [-1.0 / 16.0, -2.0 / 16.0, 2.5 / 16.0],
            scale: [0.9; 3],
        };
        let placed = place_item(hand_t, Some(bow), false);
        for r in 0..3 {
            for c in 0..4 {
                assert!(
                    (placed.0[r][c] - want[r][c]).abs() < 1e-4,
                    "row={r} col={c}: got {} want {}",
                    placed.0[r][c],
                    want[r][c]
                );
            }
        }
    }
}
