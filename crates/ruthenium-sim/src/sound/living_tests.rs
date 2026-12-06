//! Against vanilla 26.3's own classes, run headless (`living_golden`): falls onto
//! every kind of block, eating and drinking, and items breaking.

use super::*;
use crate::sound::living_golden::{BREAKS, CONSUME, FALLS, SHOULD_EMIT};

/// The golden's block by name, as [`FallBlock`] has it.
fn fall_block(name: &str) -> FallBlock {
    match name {
        "red_bed" | "shelf_mushroom" => FallBlock::Plain { reduction: 0.5 },
        "hay_block" => FallBlock::Hay,
        "slime_block" => FallBlock::Slime,
        "honey_block" => FallBlock::Honey,
        "powder_snow" => FallBlock::PowderSnow,
        "dripstone_tip_up" => FallBlock::StalagmiteTip,
        "stone" | "dripstone_tip_down" | "dripstone_frustum_up" | "farmland" | "turtle_egg" => {
            FallBlock::Plain { reduction: 0.0 }
        }
        other => panic!("{other}"),
    }
}

/// What the golden heard, as the harness wrote it.
fn heard(sounds: &[FallSound]) -> String {
    let bits = |v: f32| format!("{:#x}", v.to_bits());
    sounds
        .iter()
        .map(|s| match s {
            FallSound::Event(e) => format!("{e}|{}|{}", bits(1.0), bits(1.0)),
            FallSound::BlockBelow => "block_fall".to_owned(),
            // The honey block's type: volume and pitch 1.
            FallSound::FallenOn => format!(
                "minecraft:block.honey_block.fall|{}|{}",
                bits(0.5),
                bits(0.75)
            ),
        })
        .collect::<Vec<_>>()
        .join(";")
}

#[test]
fn falls_sound_as_vanillas() {
    let mut wrong = Vec::new();
    for &(block, fd, suppress, may_fly, safe, mult, want) in FALLS {
        let who = Faller {
            may_fly,
            suppress_bounce: suppress,
            safe_fall_distance: f64::from_bits(safe),
            fall_damage_multiplier: f64::from_bits(mult),
        };
        let fd = f64::from_bits(fd);
        let got = heard(&fall_on(fall_block(block), fd, &who));
        if got != want {
            wrong.push(format!("{block} {fd} {who:?}: {got:?}, vanilla {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Each kind of outcome is in the golden.
    for part in [
        SMALL_FALL,
        BIG_FALL,
        "block_fall",
        "honey_block.fall",
        "honey_block.slide",
    ] {
        assert!(FALLS.iter().any(|f| f.6.contains(part)), "{part}");
    }
}

/// The blocks as the prepared game has them: each golden block is the kind it was
/// tested as (and a straw bed, no bed's reduction, falls as any block).
#[test]
fn blocks_fall_as_their_classes() {
    let Some(_f) = crate::block::testing::Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let blocks = crate::block::testing::Fixture::blocks(&_f);
    let state = crate::block::testing::Fixture::state;
    for (name, text) in [
        ("stone", "minecraft:stone"),
        ("red_bed", "minecraft:red_bed"),
        ("shelf_mushroom", "minecraft:shelf_mushroom"),
        ("hay_block", "minecraft:hay_block"),
        ("slime_block", "minecraft:slime_block"),
        ("honey_block", "minecraft:honey_block"),
        ("powder_snow", "minecraft:powder_snow"),
        (
            "dripstone_tip_up",
            "minecraft:pointed_dripstone[vertical_direction=up,thickness=tip]",
        ),
        (
            "dripstone_tip_down",
            "minecraft:pointed_dripstone[vertical_direction=down,thickness=tip]",
        ),
        (
            "dripstone_frustum_up",
            "minecraft:pointed_dripstone[vertical_direction=up,thickness=frustum]",
        ),
        ("farmland", "minecraft:farmland"),
        ("turtle_egg", "minecraft:turtle_egg"),
    ] {
        assert_eq!(
            FallBlock::of(blocks, state(text)),
            fall_block(name),
            "{name}"
        );
    }
    assert_eq!(
        FallBlock::of(blocks, state("minecraft:straw_bed")),
        FallBlock::Plain { reduction: 0.0 }
    );
}

#[test]
fn eating_and_drinking_sound_as_vanillas() {
    for &(seed, drink, volume, pitch) in CONSUME {
        let got = consume_volume_pitch(&mut JavaRandom::new(seed), drink);
        assert_eq!(
            (got.0.to_bits(), got.1.to_bits()),
            (volume, pitch),
            "{seed} {drink}"
        );
    }
    for &(seconds, emits) in SHOULD_EMIT {
        let ticks = (f32::from_bits(seconds) * 20.0) as i32;
        let got: String = (0..=ticks + 2)
            .map(|r| if should_emit(ticks, r) { '1' } else { '0' })
            .collect();
        assert_eq!(got, emits, "{}", f32::from_bits(seconds));
    }
}

#[test]
fn items_break_as_vanillas() {
    for &(item, seed, silent, want) in BREAKS {
        let sound = match item {
            "empty" => None,
            "minecraft:shield" => Some(ItemSound::named("minecraft:item.shield.break")),
            "minecraft:wolf_armor" => Some(ItemSound::named("minecraft:item.wolf_armor.break")),
            _ => Some(ItemSound::named("minecraft:entity.item.break")),
        };
        let got = match sound {
            // An empty stack plays nothing (`breakItem` looks no further).
            None => None,
            Some(s) => item_break(Some(&s), silent, &mut JavaRandom::new(seed)),
        };
        let got = got.map_or(String::new(), |(event, volume, pitch)| {
            // At the entity, by its category, never delayed: the harness's.
            format!(
                "{event}|hostile|0x4029000000000000|0xc00a000000000000|0x416312d004000000|{:#x}|{:#x}|false",
                volume.to_bits(),
                pitch.to_bits()
            )
        });
        assert_eq!(got, want, "{item} {seed} {silent}");
    }
}

/// The items' break sounds as the prepared game's reports give them.
#[test]
fn items_have_their_break_sounds() {
    let Some(f) = crate::block::testing::Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    for (item, sound) in [
        ("minecraft:diamond_sword", "minecraft:entity.item.break"),
        ("minecraft:shield", "minecraft:item.shield.break"),
        ("minecraft:wolf_armor", "minecraft:item.wolf_armor.break"),
        ("minecraft:elytra", "minecraft:entity.item.break"),
    ] {
        let s = f.stack(item, 1);
        assert_eq!(
            s.c.break_sound
                .as_ref()
                .and_then(ItemSound::event)
                .as_deref(),
            Some(sound),
            "{item}"
        );
    }
    // Consumables' sounds: eaten by default, a potion drunk.
    let apple = f.stack("minecraft:apple", 1);
    let potion = f.stack("minecraft:potion", 1);
    let sound = |s: &crate::item::Stack| s.c.consumable.as_ref().and_then(|c| c.sound.event());
    assert_eq!(
        sound(&apple).as_deref(),
        Some("minecraft:entity.generic.eat")
    );
    assert_eq!(
        sound(&potion).as_deref(),
        Some("minecraft:entity.generic.drink")
    );
}

#[test]
fn item_sounds_name_the_registry_or_themselves() {
    let eat = ItemSound::eat();
    assert!(matches!(eat, ItemSound::Registry(_)));
    assert_eq!(eat.event().as_deref(), Some("minecraft:entity.generic.eat"));
    assert_eq!(ItemSound::named("entity.generic.eat"), eat);
    let own = ItemSound::named("pack:crunch");
    assert_eq!(own, ItemSound::Named("pack:crunch".into()));
    assert_eq!(own.event().as_deref(), Some("pack:crunch"));
    assert_eq!(
        ItemSound::from_json(
            &serde_json::json!({"sound_id": "minecraft:entity.generic.drink", "range": 4.0})
        )
        .and_then(|s| s.event()),
        Some("minecraft:entity.generic.drink".into())
    );
    assert_eq!(ItemSound::from_wire(&SoundEventRef::Registry(-1)), None);
    assert_eq!(ItemSound::Registry(1 << 20).event(), None);
}

#[test]
fn sound_sources_follow_the_classes() {
    let of = |classes: &[&str]| type_sound_source(|c| classes.contains(&c));
    assert_eq!(
        of(&["Player", "Avatar", "LivingEntity"]),
        SoundSource::Players
    );
    assert_eq!(
        of(&["Mannequin", "Avatar", "LivingEntity"]),
        SoundSource::Neutral
    );
    assert_eq!(of(&["Zombie", "Monster", "Mob"]), SoundSource::Hostile);
    assert_eq!(
        of(&["Slime", "AbstractCubeMob", "Mob"]),
        SoundSource::Hostile
    );
    assert_eq!(
        of(&["SulfurCube", "AbstractCubeMob", "Mob"]),
        SoundSource::Neutral
    );
    assert_eq!(of(&["Ghast", "Mob"]), SoundSource::Hostile);
    assert_eq!(of(&["HappyGhast", "Animal"]), SoundSource::Neutral);
    assert_eq!(of(&["Cow", "Animal"]), SoundSource::Neutral);
}
