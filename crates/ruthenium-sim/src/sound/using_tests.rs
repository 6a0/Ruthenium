//! The sounds of the player's own clicks, against the ones vanilla's client plays
//! (`level.playSound(player, ...)`), and the clicks whose sound is the server's.

use ruthenium_audio::SoundSource;

use super::{Pitch, PlayerSound, SoundAt, UseSound};
use crate::block::testing::Fixture;
use crate::direction::Direction;
use crate::inventory::Hand;

const AT: [i32; 3] = [0, -60, 0];

/// A player standing south of [`AT`] on a floor, looking at it.
fn before(block: &str) -> Option<Fixture> {
    let mut f = Fixture::new()?;
    f.floor();
    f.set(AT, block);
    f.player.position = [0.5, -60.0, 2.5];
    f.player.y_rot = 180.0;
    f.player.x_rot = 35.0;
    Some(f)
}

/// What was heard of the last click, as short names.
fn heard(f: &Fixture) -> Vec<&str> {
    f.heard
        .iter()
        .map(|s| s.event.strip_prefix("minecraft:").unwrap())
        .collect()
}

/// Clicks [`AT`] and gives what is heard.
fn click(f: &mut Fixture) -> Vec<&str> {
    f.click_face(AT, Direction::South);
    heard(f)
}

#[test]
fn doors_gates_and_buttons_sound_by_their_set() {
    let Some(mut f) = before("minecraft:oak_door[half=lower]") else {
        return;
    };
    f.set([0, -59, 0], "minecraft:oak_door[half=upper]");
    assert_eq!(click(&mut f), ["block.wooden_door.open"]);
    let s = &f.heard[0];
    assert_eq!((s.source, s.volume), (SoundSource::Blocks, 1.0));
    assert_eq!(s.pitch, Pitch::Range(0.9, 0.1));
    assert_eq!(s.at, SoundAt::Block(AT));
    assert_eq!(click(&mut f), ["block.wooden_door.close"]);
    f.set([0, -59, 0], "minecraft:air");
    for (block, sounds) in [
        ("minecraft:iron_door", &[][..]),
        ("minecraft:iron_trapdoor", &[]),
        ("minecraft:copper_door", &["block.copper_door.open"]),
        (
            "minecraft:waxed_oxidized_copper_trapdoor",
            &["block.copper_trapdoor.open"],
        ),
        (
            "minecraft:cherry_trapdoor[open=true]",
            &["block.cherry_wood_trapdoor.close"],
        ),
        ("minecraft:spruce_fence_gate", &["block.fence_gate.open"]),
        (
            "minecraft:bamboo_fence_gate",
            &["block.bamboo_wood_fence_gate.open"],
        ),
        (
            "minecraft:warped_fence_gate[open=true]",
            &["block.nether_wood_fence_gate.close"],
        ),
        ("minecraft:stone_button", &["block.stone_button.click_on"]),
        (
            "minecraft:crimson_button",
            &["block.nether_wood_button.click_on"],
        ),
        // One already down is only answered.
        ("minecraft:oak_button[powered=true]", &[]),
        // The server sends its click to everyone.
        ("minecraft:lever", &[]),
    ] {
        f.set(AT, block);
        assert_eq!(click(&mut f), sounds, "{block}");
    }
    f.set(AT, "minecraft:comparator[mode=compare]");
    assert_eq!(click(&mut f), ["block.comparator.click"]);
    assert_eq!(
        (f.heard[0].volume, f.heard[0].pitch),
        (0.3, Pitch::Fixed(0.55))
    );
    click(&mut f);
    assert_eq!(f.heard[0].pitch, Pitch::Fixed(0.5));
}

#[test]
fn buckets_and_bottles_are_heard() {
    let Some(mut f) = before("minecraft:air") else {
        return;
    };
    let floor = [0, -61, 0];
    let pour = |f: &mut Fixture, item: &str| {
        f.set(AT, "minecraft:air");
        f.player.position = [0.5, -60.0, 0.5];
        f.player.x_rot = 90.0;
        f.hold(Hand::Main, item, 1);
        f.click_face(floor, Direction::Up);
        assert_eq!(f.heard.len(), 1, "{item}");
        (f.heard[0].event.to_string(), f.heard[0].source, f.get(AT))
    };
    let water = "minecraft:water[level=0]";
    for (item, event, source, left) in [
        ("water_bucket", "empty", SoundSource::Blocks, water),
        (
            "lava_bucket",
            "empty_lava",
            SoundSource::Blocks,
            "minecraft:lava[level=0]",
        ),
        ("cod_bucket", "empty_fish", SoundSource::Neutral, water),
        (
            "axolotl_bucket",
            "empty_axolotl",
            SoundSource::Neutral,
            water,
        ),
        // It holds a mob and no water.
        (
            "sulfur_cube_bucket",
            "empty_sulfur_cube",
            SoundSource::Neutral,
            "minecraft:air",
        ),
        (
            "powder_snow_bucket",
            "empty_powder_snow",
            SoundSource::Blocks,
            "minecraft:powder_snow",
        ),
    ] {
        assert_eq!(
            pour(&mut f, &format!("minecraft:{item}")),
            (
                format!("minecraft:item.bucket.{event}"),
                source,
                left.to_owned()
            ),
            "{item}"
        );
        assert_eq!(f.player.hand(Hand::Main).c.name, "minecraft:bucket");
    }
    for (block, event) in [
        (water, "item.bucket.fill"),
        ("minecraft:lava[level=0]", "item.bucket.fill_lava"),
        ("minecraft:powder_snow", "item.bucket.fill_powder_snow"),
    ] {
        f.set(AT, block);
        f.hold(Hand::Main, "minecraft:bucket", 1);
        f.click_face(floor, Direction::Up);
        assert_eq!(heard(&f), [event]);
        assert_eq!(f.heard[0].source, SoundSource::Players);
        assert_eq!(f.heard[0].at, SoundAt::Point(f.player.position));
    }
    // A bottle filled is a water bottle at once.
    f.set(AT, water);
    f.hold(Hand::Main, "minecraft:glass_bottle", 2);
    f.click_face(floor, Direction::Up);
    assert_eq!(heard(&f), ["item.bottle.fill"]);
    assert_eq!(f.heard[0].source, SoundSource::Neutral);
    assert_eq!(f.player.hand(Hand::Main).count, 1);
    let bottle = f.items().water_bottle();
    assert!((0..36).any(|i| {
        let s = f.player.inventory.get(i);
        s.count == 1 && s.same_item_same_components(&bottle)
    }));
}

#[test]
fn tools_are_heard_where_they_do_something() {
    let Some(mut f) = before("minecraft:campfire[lit=false]") else {
        return;
    };
    f.hold(Hand::Main, "minecraft:flint_and_steel", 1);
    assert_eq!(click(&mut f), ["item.flintandsteel.use"]);
    assert_eq!(f.heard[0].at, SoundAt::Block(AT));
    f.set(AT, "minecraft:stone");
    assert_eq!(click(&mut f), ["item.flintandsteel.use"]);
    assert_eq!(f.heard[0].at, SoundAt::Block([0, -60, 1]));
    assert_eq!(f.heard[0].pitch, Pitch::Range(0.8, 0.4));
    f.set([0, -60, 1], "minecraft:air");
    // A fire charge's is sent to everyone.
    f.hold(Hand::Main, "minecraft:fire_charge", 1);
    assert!(click(&mut f).is_empty());
    f.set([0, -60, 1], "minecraft:air");
    // Wax, on one block and on both halves of a chest.
    f.hold(Hand::Main, "minecraft:honeycomb", 3);
    f.set(AT, "minecraft:copper_block");
    assert_eq!(click(&mut f), ["item.honeycomb.wax_on"]);
    assert_eq!(f.level_events, [(3003, AT)]);
    assert!(click(&mut f).is_empty() && f.level_events.is_empty());
    f.set(AT, "minecraft:weeping_vines[age=3]");
    f.hold(Hand::Main, "minecraft:shears", 1);
    assert_eq!(click(&mut f), ["block.growing_plant.crop"]);
}

/// The player's own `playSound`: a spyglass raised and put down, a spear held ready and
/// its jab.
#[test]
fn items_in_the_hand_are_heard() {
    let Some(mut f) = before("minecraft:stone") else {
        return;
    };
    let feet = f.player.position;
    f.hold(Hand::Main, "minecraft:spyglass", 1);
    assert_eq!(click(&mut f), ["item.spyglass.use"]);
    f.player.sounds.clear();
    let mut p = std::mem::take(&mut f.player);
    p.release_using_item(&f.world().env());
    f.player = p;
    let own = |event: &'static str| PlayerSound::Use(UseSound::player(feet, event));
    assert_eq!(f.player.sounds, [own("minecraft:item.spyglass.stop_using")]);
    f.player.sounds.clear();
    f.hold(Hand::Main, "minecraft:iron_spear", 1);
    assert!(click(&mut f).is_empty());
    assert_eq!(f.player.sounds, [own("minecraft:item.spear.use")]);
    let c = &f.player.hand(Hand::Main).c;
    let event = |s: &Option<super::ItemSound>| s.as_ref().unwrap().event().unwrap();
    assert_eq!(event(&c.jab_sound), "minecraft:item.spear.attack");
    assert_eq!(event(&c.spear_hit_sound), "minecraft:item.spear.hit");
}

/// A brush is heard every tenth tick on the block looked at, and looking away ends it.
#[test]
fn a_brush_strokes_until_the_player_looks_away() {
    let Some(mut f) = before("minecraft:suspicious_gravel") else {
        return;
    };
    f.hold(Hand::Main, "minecraft:brush", 1);
    assert_eq!(f.player.hand(Hand::Main).c.use_duration, 200);
    click(&mut f);
    assert!(f.player.is_using_item());
    let mut p = std::mem::take(&mut f.player);
    let mut strokes = Vec::new();
    for tick in 0..40 {
        p.sounds.clear();
        p.tick(&f.world().env(), Default::default());
        for s in &p.sounds {
            if let PlayerSound::Use(s) = s {
                assert_eq!(s.event, "minecraft:item.brush.brushing.gravel");
                assert_eq!(s.at, SoundAt::Block(AT));
                strokes.push(tick);
            }
        }
    }
    assert_eq!(strokes, [4, 14, 24, 34]);
    p.x_rot = -90.0;
    p.tick(&f.world().env(), Default::default());
    assert!(!p.is_using_item());
}

/// Goat horns: by vanilla's name, or as the server's own data has them.
#[test]
fn instruments_are_known_by_name_or_by_the_servers_data() {
    use crate::item::{Instrument, InstrumentRef};
    let Some(f) = Fixture::new() else {
        return;
    };
    let mut items = f.items().clone();
    items.instruments = vec![
        Instrument {
            name: "minecraft:sing_goat_horn".into(),
            seconds: None,
            sound: None,
        },
        Instrument {
            name: "siege:war_horn".into(),
            seconds: Some(2.5),
            sound: Some((super::ItemSound::named("siege:horn"), 64.0)),
        },
    ];
    let of = |i| {
        let r = InstrumentRef::Id(i);
        (
            items.instrument_seconds(&r),
            items.instrument_sound(&r).map(|(e, v)| (e.into_owned(), v)),
        )
    };
    let horn = "minecraft:item.goat_horn.sound.1".to_owned();
    assert_eq!(of(0), (Some(7.0), Some((horn, 16.0))));
    assert_eq!(of(1), (Some(2.5), Some(("siege:horn".to_owned(), 4.0))));
    assert_eq!(of(2), (None, None));
}
