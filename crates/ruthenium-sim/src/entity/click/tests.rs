//! Clicks on mounts, as vanilla's client takes them.

use std::collections::HashMap;

use ruthenium_data::v26_3::registries::Item;
use ruthenium_prepare::exporters::{EntityTypeData, ItemClassData};
use ruthenium_protocol::packets::play::{self, DataValue};

use super::*;
use crate::entity::{Entities, EntityTypes, PlayerInfos};

const PLAYER: i32 = 1;

/// The types by their registry ids, as items' `allowed_entities` name them.
fn id(name: &str) -> i32 {
    ruthenium_data::v26_3::registries::EntityType::from_name(name)
        .unwrap()
        .id() as i32
}

const HORSE: &str = "minecraft:horse";
const DONKEY: &str = "minecraft:donkey";
const LLAMA: &str = "minecraft:llama";
const PIG: &str = "minecraft:pig";
const BOAT: &str = "minecraft:oak_boat";
const RIDER: &str = "minecraft:zombie";

fn types() -> EntityTypes {
    let ty = |key: &str, classes: &[&str], fields: &[(&str, u8)]| EntityTypeData {
        id: id(key) as u32,
        key: key.into(),
        width: 1.0,
        height: 1.5,
        eye_height: 1.3,
        fixed: false,
        update_interval: 3,
        classes: classes.iter().map(|c| (*c).to_owned()).collect(),
        fields: fields
            .iter()
            .map(|(n, i)| ((*n).to_owned(), *i, 0))
            .collect(),
        baby: None,
        passenger_points: vec![[0.0, 1.5, 0.0]],
        vehicle_points: vec![[0.0; 3]],
        attributes: vec![("minecraft:max_health".into(), 20.0)],
    };
    let horse = [
        "AbstractHorse",
        "Animal",
        "AgeableMob",
        "Mob",
        "LivingEntity",
        "Entity",
    ];
    let with = |first: &[&'static str]| -> Vec<&'static str> {
        first.iter().copied().chain(horse).collect()
    };
    let fields = [
        ("LivingEntity.DATA_HEALTH_ID", 9),
        ("AgeableMob.AGE_LOCKED", 16),
        ("AbstractHorse.DATA_ID_FLAGS", 17),
        ("AbstractChestedHorse.DATA_ID_CHEST", 19),
    ];
    EntityTypes::new(&[
        ty(HORSE, &with(&["Horse"]), &fields),
        ty(DONKEY, &with(&["Donkey", "AbstractChestedHorse"]), &fields),
        ty(LLAMA, &with(&["Llama", "AbstractChestedHorse"]), &fields),
        ty(
            PIG,
            &[
                "Pig",
                "Animal",
                "AgeableMob",
                "Mob",
                "LivingEntity",
                "Entity",
            ],
            &[("LivingEntity.DATA_HEALTH_ID", 9)],
        ),
        ty(BOAT, &["Boat", "AbstractBoat", "Entity"], &[]),
        ty(RIDER, &["Zombie", "Mob", "LivingEntity", "Entity"], &[]),
    ])
}

fn items() -> Items {
    let names = [
        "minecraft:air",
        "minecraft:wheat",
        "minecraft:hay_block",
        "minecraft:chest",
        "minecraft:stick",
        "minecraft:carrot",
        "minecraft:iron_horse_armor",
        "minecraft:saddle",
        "minecraft:lead",
        "minecraft:shears",
        "minecraft:name_tag",
    ];
    let classes: Vec<ItemClassData> = names
        .iter()
        .map(|name| ItemClassData {
            id: Item::from_name(name).unwrap().id(),
            key: (*name).to_owned(),
            classes: vec!["Item".to_owned()],
            flags: 0,
            block: None,
            fields: Vec::new(),
        })
        .collect();
    let mut reports = HashMap::new();
    for name in names {
        reports.insert(
            name.to_owned(),
            serde_json::json!({"components": {"minecraft:max_stack_size": 64}}),
        );
    }
    reports.insert(
        "minecraft:iron_horse_armor".to_owned(),
        serde_json::json!({"components": {
            "minecraft:max_stack_size": 1,
            "minecraft:equippable": {
                "slot": "body",
                "allowed_entities": "minecraft:horse",
                "can_be_sheared": true
            }
        }}),
    );
    reports.insert(
        "minecraft:saddle".to_owned(),
        serde_json::json!({"components": {
            "minecraft:max_stack_size": 1,
            "minecraft:equippable": {
                "slot": "saddle",
                "allowed_entities": ["minecraft:horse", "minecraft:donkey", "minecraft:pig"],
                "equip_on_interact": true,
                "can_be_sheared": true
            }
        }}),
    );
    Items::new(&classes, &reports)
}

fn item_tags() -> ItemTags {
    let mut t = ItemTags::new();
    t.set(
        "minecraft:horse_food",
        ["minecraft:wheat", "minecraft:hay_block", "minecraft:carrot"],
    );
    t.set(
        "minecraft:llama_food",
        ["minecraft:wheat", "minecraft:hay_block"],
    );
    t.set("minecraft:pig_food", ["minecraft:carrot"]);
    t
}

/// The world of one test: the mounts, the player and what it holds.
struct Setup {
    entities: Entities,
    items: Items,
    tags: ItemTags,
    p: LocalPlayer,
}

impl Setup {
    fn new() -> Setup {
        let mut p = LocalPlayer::new();
        p.entity_id = PLAYER;
        Setup {
            entities: Entities::new(PLAYER, false),
            items: items(),
            tags: item_tags(),
            p,
        }
    }

    /// A mount at full health (20).
    fn add(&mut self, entity: i32, kind: &str) {
        let add = play::AddEntity {
            entity_id: entity,
            uuid: 1000 + entity as u128,
            entity_type: id(kind),
            position: [0.5, 0.0, 0.5],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        };
        self.entities.add(&add, &types(), &PlayerInfos::default());
        self.data(entity, 9, DataValue::Float(20.0));
    }

    fn data(&mut self, id: i32, field: u8, value: DataValue) {
        self.entities.set_data(id, &[(field, value)], &types());
    }

    fn tame(&mut self, id: i32) {
        self.data(id, 17, DataValue::Byte(HORSE_TAMED as i8));
    }

    fn hold(&mut self, name: &str, count: i32) {
        let id = Item::from_name(name).unwrap().id() as i32;
        let stack = self.items.new_stack(id, count);
        self.p.inventory.set_hand(Hand::Main, stack);
    }

    fn held(&self) -> (&'static str, i32) {
        let s = self.p.hand(Hand::Main);
        (
            if s.is_empty() {
                "minecraft:air"
            } else {
                s.c.name
            },
            s.count,
        )
    }

    /// One click with the main hand; what it changed is put back on the mount.
    fn click(&mut self, id: i32) -> Outcome {
        let e = self.entities.get(id).unwrap();
        let mut state = ClickState::of(e);
        let outcome = Click {
            e,
            kind: e.info.click,
            s: &mut state,
            p: &mut self.p,
            hand: Hand::Main,
            look: Lookup {
                items: Some(&self.items),
                item_tags: Some(&self.tags),
                blocks: None,
                entities: &self.entities,
                uuid: 0,
                thundering: false,
            },
            sounds: &mut Vec::new(),
        }
        .run();
        self.entities.get_mut(id).unwrap().set_click_state(state);
        outcome
    }

    fn health(&self, id: i32) -> f32 {
        self.entities.get(id).unwrap().health
    }
}

#[test]
fn food_heals_a_hurt_horse_and_is_eaten_only_then() {
    let mut s = Setup::new();
    s.add(7, HORSE);
    s.hold("minecraft:wheat", 5);
    // At full health nothing is eaten, yet the click is taken (`SUCCESS_SERVER`).
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:wheat", 5));
    // Hurt, it heals by the food's amount, and one is used up.
    s.data(7, 9, DataValue::Float(10.0));
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:wheat", 4));
    assert_eq!(s.health(7), 12.0);
    // Hay heals up to the maximum.
    s.hold("minecraft:hay_block", 1);
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.health(7), 20.0);
    assert_eq!(s.held().1, 0);
    // A creative player keeps it.
    s.data(7, 9, DataValue::Float(10.0));
    s.p.abilities.instabuild = true;
    s.hold("minecraft:wheat", 5);
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:wheat", 5));
    assert_eq!(s.health(7), 12.0);
}

#[test]
fn a_wild_horse_rears_at_anything_but_food() {
    let mut s = Setup::new();
    s.add(7, HORSE);
    s.hold("minecraft:stick", 1);
    // `makeMad` (the server's): taken, with a swing.
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:stick", 1));
    // Armour isn't put on a wild one either.
    s.hold("minecraft:iron_horse_armor", 1);
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:iron_horse_armor", 1));
    assert!(
        s.entities
            .get(7)
            .unwrap()
            .mob
            .as_ref()
            .unwrap()
            .body_item
            .is_empty()
    );
}

#[test]
fn a_donkey_takes_one_chest_on_the_client() {
    let mut s = Setup::new();
    s.add(7, DONKEY);
    s.tame(7);
    s.hold("minecraft:chest", 3);
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:chest", 2));
    assert!(s.entities.get(7).unwrap().chested);
    // With its chest on, the next click rides it: nothing more is used.
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:chest", 2));
    // The server's data takes it off again.
    s.data(7, 19, DataValue::Boolean(false));
    assert!(!s.entities.get(7).unwrap().chested);
    // A wild one gets mad instead.
    s.add(8, DONKEY);
    assert_eq!(s.click(8), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:chest", 2));
    assert!(!s.entities.get(8).unwrap().chested);
}

#[test]
fn armour_goes_on_by_the_client_and_only_where_it_fits() {
    let mut s = Setup::new();
    s.add(8, DONKEY);
    s.tame(8);
    s.hold("minecraft:iron_horse_armor", 1);
    // A donkey can't wear it: the click rides it.
    assert_eq!(s.click(8), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:iron_horse_armor", 1));
    // Horse armour doesn't go on by `equipOnTarget`: `equipBodyArmor` puts it on
    // the client's horse and uses it up.
    s.add(7, HORSE);
    s.tame(7);
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held().1, 0);
    let body = &s.entities.get(7).unwrap().mob.as_ref().unwrap().body_item;
    assert_eq!(body.c.name, "minecraft:iron_horse_armor");
    // Wearing it, the next click rides it.
    s.hold("minecraft:iron_horse_armor", 1);
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:iron_horse_armor", 1));
}

#[test]
fn a_saddle_goes_on_by_the_server() {
    let mut s = Setup::new();
    s.add(7, HORSE);
    s.tame(7);
    s.hold("minecraft:saddle", 1);
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:saddle", 1));
    assert!(
        s.entities
            .get(7)
            .unwrap()
            .mob
            .as_ref()
            .unwrap()
            .saddle_item
            .is_empty()
    );
}

#[test]
fn shears_take_the_armour_off_on_the_client() {
    let mut s = Setup::new();
    s.add(7, HORSE);
    s.tame(7);
    let armour = s.items.new_stack(
        Item::from_name("minecraft:iron_horse_armor").unwrap().id() as i32,
        1,
    );
    s.entities
        .get_mut(7)
        .unwrap()
        .mob
        .as_mut()
        .unwrap()
        .body_item = armour;
    s.hold("minecraft:shears", 1);
    assert_eq!(s.click(7), Outcome::Success);
    assert!(
        s.entities
            .get(7)
            .unwrap()
            .mob
            .as_ref()
            .unwrap()
            .body_item
            .is_empty()
    );
    // Sneaking, shears do nothing of the sort: the tame horse's inventory opens.
    s.p.set_shift(true);
    assert_eq!(s.click(7), Outcome::Success);
}

#[test]
fn a_ridden_horse_only_takes_food() {
    let mut s = Setup::new();
    s.add(7, HORSE);
    s.add(9, RIDER);
    s.entities.set_passengers(7, &[9]);
    // Nothing in hand: the click passes, for the other hand to try.
    assert_eq!(s.click(7), Outcome::Pass);
    // Food: `Animal.mobInteract` takes it on the client without eating it.
    s.hold("minecraft:wheat", 2);
    s.data(7, 9, DataValue::Float(10.0));
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:wheat", 2));
    assert_eq!(s.health(7), 10.0);
}

#[test]
fn a_llama_eats_only_what_heals_it() {
    let mut s = Setup::new();
    s.add(7, LLAMA);
    s.tame(7);
    s.hold("minecraft:hay_block", 2);
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:hay_block", 2));
    s.data(7, 9, DataValue::Float(5.0));
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:hay_block", 1));
    assert_eq!(s.health(7), 15.0);
    // Carrots aren't llama food: a tame llama is ridden.
    s.hold("minecraft:carrot", 1);
    assert_eq!(s.click(7), Outcome::Success);
    assert_eq!(s.held(), ("minecraft:carrot", 1));
}

#[test]
fn a_lead_or_a_name_tag_comes_first() {
    let mut s = Setup::new();
    s.add(7, HORSE);
    // A lead is tied by the server: taken without a swing.
    s.hold("minecraft:lead", 1);
    assert_eq!(s.click(7), Outcome::Consume);
    // A name tag without a name is nothing special: the wild horse rears.
    s.hold("minecraft:name_tag", 1);
    assert_eq!(s.click(7), Outcome::Success);
    // A boat too takes a lead, and is boarded with anything else.
    s.add(8, BOAT);
    s.hold("minecraft:lead", 1);
    assert_eq!(s.click(8), Outcome::Consume);
    s.hold("minecraft:stick", 1);
    assert_eq!(s.click(8), Outcome::Success);
    s.p.set_shift(true);
    assert_eq!(s.click(8), Outcome::Pass);
}

#[test]
fn a_saddled_pig_is_fed_rather_than_ridden() {
    let mut s = Setup::new();
    s.add(7, PIG);
    // Unsaddled: a saddle goes on (by the server).
    s.hold("minecraft:saddle", 1);
    assert_eq!(s.click(7), Outcome::Success);
    let saddle = s
        .items
        .new_stack(Item::from_name("minecraft:saddle").unwrap().id() as i32, 1);
    let state = ClickState {
        saddle,
        ..ClickState::of(s.entities.get(7).unwrap())
    };
    s.entities.get_mut(7).unwrap().set_click_state(state);
    // Saddled, with nothing in hand: ridden.
    s.p.inventory.set_hand(Hand::Main, Stack::empty());
    assert_eq!(s.click(7), Outcome::Success);
    // With its food: a grown pig takes it on the client, eating nothing.
    s.hold("minecraft:carrot", 3);
    assert_eq!(s.click(7), Outcome::Consume);
    assert_eq!(s.held(), ("minecraft:carrot", 3));
    // With anything else: ridden.
    s.hold("minecraft:stick", 1);
    assert_eq!(s.click(7), Outcome::Success);
}
