//! Shulker boxes' outlines as the crosshair meets them (`ShulkerBoxBlock.getShape`:
//! the block entity's box, with its lid where the last tick left it), against 26.3's
//! own `getBoundingBox`, `Shapes.create` and `VoxelShape.clip`, in a level of the
//! prepared game's blocks (skipped without `RUTHENIUM_GAME_DIR`).
//!
//! `shulker_golden.txt` holds a line for each box (facing up, west, down and north at
//! 3, -58, 4) and tick, opening from shut and then shutting: the facing, the phase,
//! the tick, the lid's status and progress, `getProgress(1.0F)`, the outline's box
//! from the block's corner, the hit of a ray along the facing at the lid (location
//! and face), and for the upward box the hit of a ray down across its west side, which
//! meets the shut box's top and an open lid's side above the block (the pick finds it
//! from the box's own cell, further along).

use super::*;
use crate::block::testing::Fixture;
use crate::entity::{Entities, PlayerInfos};
use crate::interact::World;
use crate::player::Env;

const GOLDEN: &str = include_str!("shulker_golden.txt");
const POS: [i32; 3] = [3, -58, 4];

/// The server's block event at `pos`.
fn event(f: &mut Fixture, b0: u8, b1: u8) {
    let (blocks, tags) = (f.blocks(), f.tags());
    World::new(
        &mut f.level,
        &mut f.predictions,
        blocks,
        tags,
        &f.entities,
        &f.fluid_shapes,
    )
    .block_event(POS, b0, b1, 0);
}

/// A game tick of the block entities.
fn tick(f: &mut Fixture, game_time: i64) {
    let (blocks, tags) = (f.blocks(), f.tags());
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
        game_time,
    );
}

fn env(f: &Fixture) -> Env<'_> {
    Env {
        level: &f.level,
        blocks: f.blocks(),
        tags: f.tags(),
        colliders: &[],
        others: None,
    }
}

/// The outline at `POS` as the crosshair sees it, from the block's corner.
fn outline_box(f: &Fixture) -> [f64; 6] {
    let state = f.level.block(POS[0], POS[1], POS[2]);
    let placed = f
        .level
        .outline(f.blocks(), state, POS, "minecraft:air")
        .expect("a shulker box has an outline");
    let b = placed.shape.bounds().unwrap();
    [b.min[0], b.min[1], b.min[2], b.max[0], b.max[1], b.max[2]]
}

/// The picked hit of the segment, as the golden file prints it.
fn hit(f: &Fixture, from: [f64; 3], to: [f64; 3]) -> String {
    let h = clip(
        &env(f),
        from,
        to,
        FluidMode::None,
        "minecraft:air",
        &f.fluid_shapes,
    );
    if h.miss {
        return "miss".into();
    }
    assert_eq!(h.pos, POS);
    let [x, y, z] = h.location.map(java_double);
    format!("{x} {y} {z} {}", h.direction.name())
}

/// `Double.toString` for the values here (a whole number keeps its `.0`).
fn java_double(v: f64) -> String {
    if v == v.trunc() {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// An opening lid moves the box's outline, and with it what the crosshair hits,
/// tick by tick as vanilla's does; shut, it is the full block.
#[test]
fn an_opening_lid_moves_the_outline_and_the_hit() {
    let lines: Vec<&str> = GOLDEN.lines().collect();
    assert_eq!(lines.len(), 4 * 2 * 12);
    for chunk in lines.chunks(24) {
        let Some(mut f) = Fixture::new() else {
            return;
        };
        let facing_name = chunk[0].split(' ').next().unwrap();
        let facing = Direction::from_name(facing_name).unwrap();
        f.set(POS, &format!("minecraft:shulker_box[facing={facing_name}]"));
        let centre = POS.map(|c| f64::from(c) + 0.5);
        let n = facing.normal().map(f64::from);
        let off = [0.1, 0.05, -0.2];
        let from: [f64; 3] = std::array::from_fn(|i| centre[i] + n[i] * 3.0 + off[i]);
        let to: [f64; 3] = std::array::from_fn(|i| centre[i] - n[i] * 3.0 + off[i]);
        let [x, y, z] = POS.map(f64::from);
        let (graze_from, graze_to) = ([x - 0.5, y + 1.4, z + 0.5], [x + 1.5, y + 0.4, z + 0.5]);
        let mut game_time = 0;
        for (i, line) in chunk.iter().enumerate() {
            let (t, open) = (i % 12, i < 12);
            if t == 0 {
                event(&mut f, 1, u8::from(open));
            } else {
                game_time += 1;
                tick(&mut f, game_time);
            }
            let s = f.level.block_entities.shulker(POS).unwrap();
            let fields: Vec<&str> = line.split(" | ").collect();
            let head: Vec<&str> = fields[0].split(' ').collect();
            assert_eq!(s.progress, head[4].parse::<f32>().unwrap(), "{line}");
            assert_eq!(
                s.progress_at(1.0),
                head[5].parse::<f32>().unwrap(),
                "{line}"
            );
            let expected: Vec<f64> = fields[1].split(' ').map(|v| v.parse().unwrap()).collect();
            assert_eq!(outline_box(&f).to_vec(), expected, "{line}");
            assert_eq!(hit(&f, from, to), fields[2], "{line}");
            if facing == Direction::Up {
                assert_eq!(hit(&f, graze_from, graze_to), fields[3], "{line}");
            }
        }
    }
}

/// An open box's lid is part of the block for the pieces mining and breaking it
/// sheds (`addBreakingBlockEffects`, `addDestroyBlockEffect`: `getShape(level, pos)`).
#[test]
fn an_open_boxs_pieces_come_off_its_lid() {
    use crate::particle::{ParticleEngine, ParticleWorld};
    let Some(mut f) = Fixture::new() else {
        return;
    };
    for (facing, x) in [("up", 3), ("west", 5)] {
        let pos = [x, POS[1], POS[2]];
        f.set(pos, &format!("minecraft:shulker_box[facing={facing}]"));
        let (blocks, tags) = (f.blocks(), f.tags());
        World::new(
            &mut f.level,
            &mut f.predictions,
            blocks,
            tags,
            &f.entities,
            &f.fluid_shapes,
        )
        .block_event(pos, 1, 1, 0);
    }
    for t in 1..=10 {
        tick(&mut f, t);
    }
    let world = ParticleWorld {
        level: &f.level,
        env: Some(env(&f)),
        camera: [4.0, -57.0, 4.0],
        scoping_eye: None,
        nearest_player: &|_| None,
        entity_position: &|_| None,
    };
    let mut e = ParticleEngine::new(7);
    // A tenth of a block over the open lid's top, half a block over the box.
    e.crack(&world, POS, Direction::Up);
    let (made, _) = e.take_made();
    assert_eq!(made[0].pos[1], -58.0 + 1.5 + f64::from(0.1f32));
    // Broken open, the pieces fill a block's width from the lid's end.
    e.destroy_block(
        &world,
        [5, POS[1], POS[2]],
        f.level.block(5, POS[1], POS[2]),
    );
    let (pieces, _) = e.take_made();
    assert_eq!(pieces.len(), 4 * 4 * 4);
    assert_eq!(pieces[0].pos, [4.625, -57.875, 4.125]);
}

/// Without its block entity a shulker box's outline is the full block
/// (`Shapes.block()`), as is the exported one.
#[test]
fn a_shulker_box_without_its_block_entity_is_a_full_block() {
    let Some(mut f) = Fixture::new() else {
        return;
    };
    f.set(POS, "minecraft:shulker_box[facing=up]");
    event(&mut f, 1, 1);
    for t in 1..=4 {
        tick(&mut f, t);
    }
    assert!(outline_box(&f)[4] > 1.0);
    f.level.block_entities.remove(POS);
    assert_eq!(outline_box(&f), [0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    let state = f.level.block(POS[0], POS[1], POS[2]);
    assert!(f.blocks().outline_shape(state).is_block());
}
