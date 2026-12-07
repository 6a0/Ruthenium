//! Pistons and shulker boxes' lids pushing the level's other entities, in a level of
//! the prepared game's blocks with its entity types (skipped without
//! `RUTHENIUM_GAME_DIR`).

use std::path::PathBuf;
use std::sync::OnceLock;

use ruthenium_data::v26_3::registries::EntityType;
use ruthenium_protocol::packets::play;

use super::*;
use crate::block::testing::Fixture;
use crate::entity::EntityTypes;

fn types() -> Option<&'static EntityTypes> {
    static TYPES: OnceLock<Option<EntityTypes>> = OnceLock::new();
    TYPES
        .get_or_init(|| {
            let dir = PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
            Some(EntityTypes::load(&dir.join("versions/26.3/exports")).expect("entity exports"))
        })
        .as_ref()
}

/// A stone floor, and the player out of the way.
fn fixture() -> Option<Fixture> {
    types()?;
    let mut f = Fixture::new()?;
    f.floor();
    f.player.position = [-7.5, -60.0, -7.5];
    Some(f)
}

fn add(f: &mut Fixture, id: i32, name: &str, at: [f64; 3]) {
    let p = play::AddEntity {
        entity_id: id,
        uuid: 1000 + id as u128,
        entity_type: EntityType::from_name(name).unwrap().id() as i32,
        position: at,
        movement: [0.0; 3],
        x_rot: 0,
        y_rot: 0,
        y_head_rot: 0,
        data: 0,
    };
    f.entities
        .add(&p, types().unwrap(), &PlayerInfos::default());
}

fn at(f: &Fixture, id: i32) -> [f64; 3] {
    f.entities.get(id).unwrap().position
}

/// The server's block event at `pos`.
fn event(f: &mut Fixture, pos: Pos, b0: u8, b1: u8) {
    let (blocks, tags) = (f.blocks(), f.tags());
    World::new(
        &mut f.level,
        &mut f.predictions,
        blocks,
        tags,
        &f.entities,
        &f.fluid_shapes,
    )
    .block_event(pos, b0, b1);
}

/// `ticks` game ticks of the block entities, from game time 1.
fn tick(f: &mut Fixture, ticks: i64) {
    let (blocks, tags) = (f.blocks(), f.tags());
    for t in 1..=ticks {
        let unread = Entities::default();
        World::new(
            &mut f.level,
            &mut f.predictions,
            blocks,
            tags,
            &unread,
            &f.fluid_shapes,
        )
        .tick_block_entities_with(
            &mut f.player,
            &mut f.entities,
            &PlayerInfos::default(),
            t,
        );
    }
}

#[test]
fn a_piston_head_pushes_a_mob_ahead_of_it() {
    let Some(mut f) = fixture() else {
        return;
    };
    f.set([0, -60, 0], "minecraft:piston[facing=east]");
    add(&mut f, 10, "minecraft:zombie", [1.5, -60.0, 0.5]);
    event(&mut f, [0, -60, 0], 0, 5);
    tick(&mut f, 4);
    // The head's face goes 1.0 -> 1.5 -> 2.0: the zombie (0.6 wide) is pushed 0.31,
    // then 0.5, each time to 0.01 ahead of it.
    let x = at(&f, 10)[0];
    assert!((x - 2.31).abs() < 1e-6, "{x}");
    // Its section follows it.
    let found = f
        .entities
        .in_box(&Aabb::new([2.0, -60.0, 0.0], [3.0, -59.0, 1.0]));
    assert_eq!(found.iter().map(|e| e.id).collect::<Vec<_>>(), [10]);
}

#[test]
fn a_mob_pushed_into_the_next_chunk_moves_there() {
    let Some(mut f) = fixture() else {
        return;
    };
    // Only the chunk it is pushed into ticks its entities.
    f.entities.chunk_loaded(1, 0);
    f.set([14, -60, 0], "minecraft:piston[facing=east]");
    add(&mut f, 10, "minecraft:zombie", [15.5, -60.0, 0.5]);
    assert!(!f.entities.tick_order().contains(&10));
    event(&mut f, [14, -60, 0], 0, 5);
    tick(&mut f, 4);
    assert!(at(&f, 10)[0] > 16.0);
    assert!(f.entities.tick_order().contains(&10));
}

#[test]
fn slime_launches_only_what_the_client_moves() {
    let Some(mut f) = fixture() else {
        return;
    };
    for z in [0, 2] {
        f.set([0, -60, z], "minecraft:piston[facing=east]");
        f.set([1, -60, z], "minecraft:slime_block");
    }
    add(&mut f, 10, "minecraft:item", [2.5, -60.0, 0.5]);
    add(&mut f, 11, "minecraft:zombie", [2.5, -60.0, 2.5]);
    event(&mut f, [0, -60, 0], 0, 5);
    event(&mut f, [0, -60, 2], 0, 5);
    tick(&mut f, 1);
    let item = f.entities.get(10).unwrap();
    let zombie = f.entities.get(11).unwrap();
    // Both pushed ahead of the slime's face (2.5 after the first tick)...
    assert!(item.position[0] > 2.6 && zombie.position[0] > 2.75);
    // ...but only the item, which both sides move, is launched along the push.
    assert_eq!(item.delta[0], 1.0);
    assert_eq!(zombie.delta[0], 0.0);
}

#[test]
fn honey_carries_a_mob_standing_on_it() {
    let Some(mut f) = fixture() else {
        return;
    };
    f.set([0, -60, 4], "minecraft:piston[facing=east]");
    f.set([1, -60, 4], "minecraft:honey_block");
    // On the honey block's top (15/16).
    add(&mut f, 10, "minecraft:zombie", [1.5, -59.0625, 4.5]);
    f.entities.get_mut(10).unwrap().on_ground = true;
    event(&mut f, [0, -60, 4], 0, 5);
    tick(&mut f, 4);
    let x = at(&f, 10)[0];
    assert!((x - 2.5).abs() < 1e-9, "{x}");
}

#[test]
fn what_ignores_pistons_stays() {
    let Some(mut f) = fixture() else {
        return;
    };
    for z in [0, 2] {
        f.set([0, -60, z], "minecraft:piston[facing=east]");
    }
    add(&mut f, 10, "minecraft:interaction", [1.5, -60.0, 0.5]);
    add(&mut f, 11, "minecraft:armor_stand", [1.5, -60.0, 2.5]);
    f.entities.get_mut(11).unwrap().marker = true;
    event(&mut f, [0, -60, 0], 0, 5);
    event(&mut f, [0, -60, 2], 0, 5);
    tick(&mut f, 4);
    assert_eq!(at(&f, 10)[0], 1.5);
    assert_eq!(at(&f, 11)[0], 1.5);
}

#[test]
fn a_lid_lifts_a_mob_but_not_a_shulker() {
    let Some(mut f) = fixture() else {
        return;
    };
    for x in [4, 6] {
        f.set([x, -60, 4], "minecraft:shulker_box[facing=up]");
    }
    add(&mut f, 10, "minecraft:zombie", [4.5, -59.0, 4.5]);
    add(&mut f, 11, "minecraft:shulker", [6.5, -59.0, 4.5]);
    event(&mut f, [4, -60, 4], 1, 1);
    event(&mut f, [6, -60, 4], 1, 1);
    tick(&mut f, 3);
    assert!(at(&f, 10)[1] > -59.0);
    assert_eq!(at(&f, 11)[1], -59.0);
}
