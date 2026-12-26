//! Clicks on every kind of entity with the real game's types, items and tags, against
//! what vanilla's client answers (read from each class's `interact` and `mobInteract`).

use std::path::PathBuf;

use ruthenium_prepare::exporters::{self, EntityTypeData};
use ruthenium_protocol::packets::play::{self, DataValue};

use super::*;
use crate::block::testing::Fixture;
use crate::entity::{EntityTypes, PlayerInfos};
use crate::pick::HitResult;

const ID: i32 = 50;
const PLAYER_UUID: u128 = 77;

struct Setup {
    f: Fixture,
    types: EntityTypes,
    data: Vec<EntityTypeData>,
}

impl Setup {
    fn new() -> Option<Setup> {
        let f = Fixture::new()?;
        let dir = PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
        let file = dir
            .join("versions/26.3/exports")
            .join(exporters::ENTITY_DIMENSIONS);
        let data = exporters::read_entity_types(&std::fs::read(file).unwrap()).unwrap();
        let types = EntityTypes::new(&data);
        Some(Setup { f, types, data })
    }

    fn add(&mut self, id: i32, name: &str) {
        let add = play::AddEntity {
            entity_id: id,
            uuid: id as u128,
            entity_type: self.data_of(name).id as i32,
            position: [0.5, -60.0, 2.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        };
        (self.f.entities).add(&add, &self.types, &PlayerInfos::default());
    }

    fn data_of(&self, name: &str) -> &EntityTypeData {
        let key = format!("minecraft:{name}");
        self.data.iter().find(|d| d.key == key).expect(name)
    }

    /// A lone `name` before the player, with these synched values.
    fn stand(&mut self, name: &str, values: &[(&str, DataValue)]) {
        self.f.entities.remove(ID);
        self.f.player.position = [0.5, -60.0, 0.5];
        self.add(ID, name);
        for (field, value) in values {
            let at = self.data_of(name).field(field).expect(field);
            let values = [(at, value.clone())];
            self.f.entities.set_data(ID, &values, &self.types);
            let items = self.f.items();
            self.f.entities.set_look_data(ID, &values, items);
        }
    }

    fn hold(&mut self, item: &str, count: i32) {
        if count == 0 {
            (self.f.player.inventory).set_hand(Hand::Main, Stack::empty());
        } else {
            (self.f).hold(Hand::Main, &format!("minecraft:{item}"), count);
        }
    }

    fn held(&self) -> String {
        let s = self.f.player.hand(Hand::Main);
        if s.is_empty() {
            return "nothing".into();
        }
        let name = s.c.name.strip_prefix("minecraft:").unwrap();
        format!("{} {name}", s.count)
    }

    /// A press of use with the crosshair on it: how many packets went out (the click's
    /// alone when it was taken, for the item's own use sends another), and the sounds.
    fn press(&mut self) -> (usize, Vec<String>) {
        let mut p = std::mem::take(&mut self.f.player);
        let mut mode = std::mem::take(&mut self.f.game_mode);
        let mut w = self.f.world().with_uuid(PLAYER_UUID);
        let mut out = Vec::new();
        let hit = HitResult::Entity {
            id: ID,
            location: [0.5, -59.5, 2.4],
        };
        mode.start_use_item(&mut p, &mut w, &hit, &mut out);
        let sounds = (w.use_sounds.iter())
            .map(|s| s.event.strip_prefix("minecraft:").unwrap().to_owned())
            .collect();
        let changes = w.take_click_changes();
        drop(w);
        changes.apply(&mut self.f.entities);
        self.f.player = p;
        self.f.game_mode = mode;
        (out.len(), sounds)
    }

    /// The click's answer alone, with nothing changed by it.
    fn answer(&mut self) -> Outcome {
        let mut p = std::mem::take(&mut self.f.player);
        let hand = p.hand(Hand::Main).copy();
        let w = self.f.world();
        let e = w.entities.get(ID).unwrap();
        let outcome = Click {
            e,
            kind: e.info.click,
            s: &mut ClickState::of(e),
            p: &mut p,
            hand: Hand::Main,
            look: Lookup {
                items: w.items,
                item_tags: w.item_tags,
                blocks: Some(w.blocks),
                entities: w.entities,
                uuid: PLAYER_UUID,
                thundering: false,
            },
            sounds: &mut Vec::new(),
        }
        .run();
        p.inventory.set_hand(Hand::Main, hand);
        self.f.player = p;
        outcome
    }
}

#[test]
fn every_kind_answers_as_vanillas_client() {
    use DataValue::{Boolean, Byte, Float, Id, Int, OptionalEntity, Pose};
    use Outcome::{Consume, Pass, Success};
    let Some(mut s) = Setup::new() else {
        return;
    };
    let baby = || ("AgeableMob.DATA_BABY_ID", Boolean(true));
    let tame = || ("TamableAnimal.DATA_FLAGS_ID", Byte(4));
    let mine = || {
        (
            "TamableAnimal.DATA_OWNERUUID_ID",
            OptionalEntity(Some(PLAYER_UUID)),
        )
    };
    let health = |h| ("LivingEntity.DATA_HEALTH_ID", Float(h));
    type Row<'a> = (
        &'a str,
        Vec<(&'a str, DataValue)>,
        (&'a str, i32),
        Outcome,
        &'a str,
        &'a [&'a str],
    );
    let none = Vec::new;
    let rows: Vec<Row<'_>> = vec![
        (
            "cow",
            none(),
            ("bucket", 1),
            Success,
            "1 milk_bucket",
            &["entity.cow.milk"],
        ),
        ("cow", vec![baby()], ("bucket", 1), Pass, "1 bucket", &[]),
        ("cow", none(), ("wheat", 2), Consume, "2 wheat", &[]),
        ("cow", vec![baby()], ("wheat", 2), Success, "1 wheat", &[]),
        (
            "goat",
            none(),
            ("bucket", 1),
            Success,
            "1 milk_bucket",
            &["entity.goat.milk"],
        ),
        (
            "goat",
            vec![("Goat.DATA_IS_SCREAMING_GOAT", Boolean(true))],
            ("bucket", 1),
            Success,
            "1 milk_bucket",
            &["entity.goat.screaming.milk"],
        ),
        (
            "mooshroom",
            none(),
            ("bowl", 1),
            Success,
            "1 mushroom_stew",
            &[],
        ),
        ("mooshroom", none(), ("shears", 1), Success, "1 shears", &[]),
        ("mooshroom", none(), ("poppy", 2), Pass, "2 poppy", &[]),
        (
            "mooshroom",
            vec![("MushroomCow.DATA_TYPE", Int(1))],
            ("poppy", 2),
            Success,
            "1 poppy",
            &[],
        ),
        ("sheep", none(), ("shears", 1), Consume, "1 shears", &[]),
        (
            "sheep",
            none(),
            ("red_dye", 2),
            Success,
            "2 red_dye",
            &["item.dye.use"],
        ),
        ("sheep", none(), ("white_dye", 2), Pass, "2 white_dye", &[]),
        (
            "sheep",
            vec![("Sheep.DATA_WOOL_ID", Byte(16))],
            ("red_dye", 2),
            Pass,
            "2 red_dye",
            &[],
        ),
        (
            "wolf",
            vec![tame(), mine()],
            ("stick", 2),
            Success,
            "2 stick",
            &[],
        ),
        ("wolf", vec![tame()], ("stick", 2), Pass, "2 stick", &[]),
        ("wolf", none(), ("bone", 2), Pass, "2 bone", &[]),
        (
            "wolf",
            vec![tame(), mine()],
            ("wolf_armor", 1),
            Success,
            "nothing",
            &[],
        ),
        (
            "wolf",
            vec![tame(), mine()],
            ("blue_dye", 2),
            Success,
            "1 blue_dye",
            &[],
        ),
        (
            "wolf",
            vec![tame(), mine()],
            ("red_dye", 2),
            Pass,
            "2 red_dye",
            &[],
        ),
        ("cat", none(), ("cod", 2), Success, "2 cod", &[]),
        ("cat", none(), ("stick", 2), Pass, "2 stick", &[]),
        (
            "cat",
            vec![tame(), mine()],
            ("stick", 2),
            Success,
            "2 stick",
            &[],
        ),
        ("ocelot", none(), ("cod", 2), Success, "1 cod", &[]),
        (
            "ocelot",
            vec![("Ocelot.DATA_TRUSTING", Boolean(true))],
            ("cod", 2),
            Consume,
            "2 cod",
            &[],
        ),
        (
            "parrot",
            none(),
            ("wheat_seeds", 2),
            Success,
            "1 wheat_seeds",
            &[],
        ),
        ("parrot", none(), ("cookie", 2), Success, "1 cookie", &[]),
        ("parrot", none(), ("stick", 2), Pass, "2 stick", &[]),
        ("panda", none(), ("bamboo", 2), Pass, "2 bamboo", &[]),
        (
            "panda",
            vec![baby()],
            ("bamboo", 2),
            Consume,
            "1 bamboo",
            &[],
        ),
        (
            "panda",
            vec![("Panda.DATA_ID_FLAGS", Byte(16))],
            ("stick", 2),
            Success,
            "2 stick",
            &[],
        ),
        (
            "bee",
            none(),
            ("wither_rose", 2),
            Success,
            "1 wither_rose",
            &[],
        ),
        ("bee", none(), ("poppy", 2), Consume, "2 poppy", &[]),
        ("armadillo", none(), ("brush", 1), Success, "1 brush", &[]),
        (
            "armadillo",
            vec![("Armadillo.ARMADILLO_STATE", Id(2))],
            ("spider_eye", 2),
            Pass,
            "2 spider_eye",
            &[],
        ),
        (
            "axolotl",
            none(),
            ("water_bucket", 1),
            Success,
            "1 axolotl_bucket",
            &[],
        ),
        (
            "axolotl",
            vec![baby()],
            ("tropical_fish_bucket", 1),
            Success,
            "1 water_bucket",
            &[],
        ),
        (
            "cod",
            none(),
            ("water_bucket", 1),
            Success,
            "1 cod_bucket",
            &[],
        ),
        ("cod", none(), ("bucket", 1), Pass, "1 bucket", &[]),
        (
            "tadpole",
            none(),
            ("slime_ball", 2),
            Success,
            "1 slime_ball",
            &[],
        ),
        (
            "tadpole",
            none(),
            ("golden_dandelion", 2),
            Success,
            "1 golden_dandelion",
            &[],
        ),
        (
            "chicken",
            none(),
            ("wheat_seeds", 2),
            Consume,
            "2 wheat_seeds",
            &[],
        ),
        ("polar_bear", none(), ("salmon", 2), Pass, "2 salmon", &[]),
        ("villager", none(), ("stick", 2), Success, "2 stick", &[]),
        (
            "villager",
            vec![("Entity.DATA_POSE", Pose(pose::SLEEPING))],
            ("stick", 2),
            Pass,
            "2 stick",
            &[],
        ),
        (
            "wandering_trader",
            none(),
            ("stick", 2),
            Consume,
            "2 stick",
            &[],
        ),
        ("dolphin", none(), ("cod", 2), Success, "1 cod", &[]),
        (
            "allay",
            none(),
            ("stick", 2),
            Success,
            "1 stick",
            &["entity.allay.item_given"],
        ),
        (
            "iron_golem",
            vec![health(50.0)],
            ("iron_ingot", 2),
            Success,
            "1 iron_ingot",
            &[],
        ),
        (
            "iron_golem",
            none(),
            ("iron_ingot", 2),
            Pass,
            "2 iron_ingot",
            &[],
        ),
        (
            "snow_golem",
            none(),
            ("shears", 1),
            Success,
            "1 shears",
            &[],
        ),
        ("copper_golem", none(), ("shears", 1), Pass, "1 shears", &[]),
        (
            "creeper",
            none(),
            ("flint_and_steel", 1),
            Success,
            "1 flint_and_steel",
            &["item.flintandsteel.use"],
        ),
        (
            "creeper",
            none(),
            ("fire_charge", 2),
            Success,
            "2 fire_charge",
            &["item.firecharge.use"],
        ),
        ("creeper", none(), ("stick", 2), Pass, "2 stick", &[]),
        (
            "sulfur_cube",
            none(),
            ("bucket", 1),
            Success,
            "1 sulfur_cube_bucket",
            &[],
        ),
        ("sulfur_cube", none(), ("tnt", 2), Consume, "1 tnt", &[]),
        (
            "sulfur_cube",
            vec![("SulfurCube.MAX_FUSE", Int(40))],
            ("tnt", 2),
            Pass,
            "2 tnt",
            &[],
        ),
        (
            "piglin",
            none(),
            ("gold_ingot", 2),
            Success,
            "2 gold_ingot",
            &[],
        ),
        (
            "piglin",
            vec![("Piglin.DATA_BABY_ID", Boolean(true))],
            ("gold_ingot", 2),
            Pass,
            "2 gold_ingot",
            &[],
        ),
        (
            "piglin_brute",
            none(),
            ("gold_ingot", 2),
            Pass,
            "2 gold_ingot",
            &[],
        ),
        ("bogged", none(), ("shears", 1), Success, "1 shears", &[]),
        (
            "bogged",
            vec![("Bogged.DATA_SHEARED", Boolean(true))],
            ("shears", 1),
            Pass,
            "1 shears",
            &[],
        ),
        (
            "zombie_villager",
            none(),
            ("golden_apple", 2),
            Consume,
            "2 golden_apple",
            &[],
        ),
        ("zombie", none(), ("stick", 2), Pass, "2 stick", &[]),
        ("zombie", none(), ("lead", 2), Consume, "2 lead", &[]),
        (
            "zombie",
            none(),
            ("zombie_spawn_egg", 2),
            Consume,
            "2 zombie_spawn_egg",
            &[],
        ),
        ("zombie", none(), ("name_tag", 2), Pass, "2 name_tag", &[]),
        ("armor_stand", none(), ("stick", 2), Consume, "2 stick", &[]),
        ("mannequin", none(), ("stick", 2), Pass, "2 stick", &[]),
        ("cushion", none(), ("stick", 2), Consume, "2 stick", &[]),
        ("item_frame", none(), ("stick", 2), Success, "2 stick", &[]),
        ("item_frame", none(), ("", 0), Pass, "nothing", &[]),
        ("leash_knot", none(), ("stick", 2), Success, "2 stick", &[]),
        ("interaction", none(), ("stick", 2), Consume, "2 stick", &[]),
        (
            "interaction",
            vec![("Interaction.DATA_RESPONSE_ID", Boolean(true))],
            ("stick", 2),
            Success,
            "2 stick",
            &[],
        ),
        ("minecart", none(), ("stick", 2), Consume, "2 stick", &[]),
        (
            "chest_minecart",
            none(),
            ("stick", 2),
            Success,
            "2 stick",
            &[],
        ),
        (
            "furnace_minecart",
            none(),
            ("coal", 2),
            Success,
            "1 coal",
            &[],
        ),
        (
            "command_block_minecart",
            none(),
            ("stick", 2),
            Pass,
            "2 stick",
            &[],
        ),
        ("tnt_minecart", none(), ("stick", 2), Pass, "2 stick", &[]),
        ("end_crystal", none(), ("stick", 2), Pass, "2 stick", &[]),
        ("oak_boat", none(), ("stick", 2), Success, "2 stick", &[]),
        (
            "oak_chest_boat",
            none(),
            ("stick", 2),
            Success,
            "2 stick",
            &[],
        ),
    ];
    let mut wrong = Vec::new();
    for (name, values, (item, count), outcome, left, sounds) in rows {
        s.stand(name, &values);
        s.hold(item, count);
        let answer = s.answer();
        let (packets, heard) = s.press();
        let got = (answer, packets == 1, s.held(), heard);
        // With an empty hand the click goes on to the other hand.
        let want = (
            outcome,
            outcome != Pass,
            left.to_owned(),
            sounds.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        );
        // What a passed item does by itself isn't asked here.
        let same = got.0 == want.0
            && got.1 == want.1
            && (outcome == Pass || (got.2 == want.2 && got.3 == want.3));
        if !same {
            wrong.push(format!("{name} with {item}: {got:?}, not {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_leash_is_undone_by_its_holder_and_cut_by_shears() {
    let Some(mut s) = Setup::new() else {
        return;
    };
    // (0 is no one.)
    let player = 1;
    s.f.player.entity_id = player;
    s.add(60, "pig");
    s.stand("cow", &[]);
    s.hold("stick", 1);
    assert_eq!(s.answer(), Outcome::Pass);
    s.f.entities.set_leash(ID, player);
    assert_eq!(s.answer(), Outcome::Success);
    // Another's: a lead ties it anew, a stick does nothing.
    s.f.entities.set_leash(ID, 60);
    assert_eq!(s.answer(), Outcome::Pass);
    s.hold("lead", 1);
    assert_eq!(s.answer(), Outcome::Consume);
    s.hold("shears", 1);
    assert_eq!(s.answer(), Outcome::Success);
    // The one that holds it is cut free too.
    s.stand("cow", &[]);
    assert_eq!(s.answer(), Outcome::Pass);
    s.f.entities.set_leash(60, ID);
    assert_eq!(s.answer(), Outcome::Success);
    s.press();
    assert_eq!(s.answer(), Outcome::Pass);
    // A holder the level doesn't have holds nothing.
    s.f.entities.set_leash(60, 0);
    s.f.entities.set_leash(ID, 999);
    assert_eq!(s.answer(), Outcome::Pass);
}

#[test]
fn a_chest_boat_opens_for_one_who_sneaks() {
    let Some(mut s) = Setup::new() else {
        return;
    };
    s.hold("stick", 1);
    s.f.player.set_shift(true);
    s.stand("oak_boat", &[]);
    assert_eq!(s.answer(), Outcome::Pass);
    s.stand("oak_chest_boat", &[]);
    assert_eq!(s.answer(), Outcome::Success);
}

#[test]
fn a_scooped_fish_leaves_the_level_and_an_allay_gives_back() {
    let Some(mut s) = Setup::new() else {
        return;
    };
    s.stand("salmon", &[]);
    s.hold("water_bucket", 1);
    s.press();
    assert!(s.f.entities.get(ID).is_none());
    s.stand("allay", &[]);
    s.hold("stick", 1);
    s.press();
    assert_eq!(s.held(), "nothing");
    let (_, heard) = s.press();
    assert_eq!(heard, ["entity.allay.item_taken"]);
    assert_eq!(s.held(), "1 stick");
    // A mooshroom fed a flower gives its stew.
    s.stand("mooshroom", &[("MushroomCow.DATA_TYPE", DataValue::Int(1))]);
    s.hold("poppy", 1);
    s.press();
    s.hold("bowl", 1);
    s.press();
    assert_eq!(s.held(), "1 suspicious_stew");
}

#[test]
fn what_burns_is_each_kinds_own_say() {
    let Some(mut s) = Setup::new() else {
        return;
    };
    let flags = |on: bool| ("Entity.DATA_SHARED_FLAGS_ID", DataValue::Byte(2 | on as i8));
    let mut shown = |name: &str, values: &[(&str, DataValue)]| {
        s.stand(name, values);
        s.f.entities.get(ID).unwrap().shown_flags()
    };
    assert_eq!(shown("zombie", &[flags(true)]), 3);
    assert_eq!(shown("zombie", &[flags(false)]), 2);
    // Fire does nothing to these.
    for name in [
        "strider",
        "wither_skeleton",
        "zombified_piglin",
        "shulker_bullet",
    ] {
        assert_eq!(shown(name, &[flags(true)]), 2, "{name}");
    }
    // A blaze burns while it is about to shoot.
    let charged = |on: i8| ("Blaze.DATA_FLAGS_ID", DataValue::Byte(on));
    assert_eq!(shown("blaze", &[flags(true), charged(0)]), 2);
    assert_eq!(shown("blaze", &[flags(false), charged(1)]), 3);
}

#[test]
fn in_creative_a_second_stew_comes_but_no_second_milk() {
    let Some(mut s) = Setup::new() else {
        return;
    };
    s.f.player.set_game_type(play::CREATIVE);
    let count = |s: &Setup, name: &str| {
        let all = (0..crate::inventory::SIZE).map(|i| s.f.player.inventory.get(i));
        all.filter(|i| i.c.name == name).count()
    };
    for (animal, item, made, times) in [
        ("cow", "bucket", "minecraft:milk_bucket", 1),
        ("mooshroom", "bowl", "minecraft:mushroom_stew", 2),
    ] {
        s.stand(animal, &[]);
        s.hold(item, 1);
        s.press();
        s.press();
        assert_eq!(s.held(), format!("1 {item}"));
        assert_eq!(count(&s, made), times, "{made}");
    }
}
