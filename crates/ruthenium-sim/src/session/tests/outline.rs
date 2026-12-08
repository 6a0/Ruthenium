//! The block outline the frame draws (`extractBlockOutline`: `getShape` of the block
//! the crosshair is on, each frame).

use super::*;

/// A shulker box's outline follows its lid as the ticks move it, though its state
/// stays the same.
#[test]
fn a_shulker_boxs_outline_follows_its_lid() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = start(Some(physics));
    r.packet(play::Clientbound::GameEvent {
        event: GAME_EVENT_CHANGE_GAME_MODE,
        param: 0.0,
    });
    // Looking east, level, at a box two blocks off whose lid opens west, at the eyes.
    let pos = [10, 1, 8];
    let state = crate::block::state::parse("minecraft:shulker_box[facing=west]").unwrap();
    r.packet(play::Clientbound::BlockUpdate { pos, state });
    r.packet(play::Clientbound::PlayerPosition(play::PlayerPosition {
        id: 2,
        position: [8.5, 0.0, 8.5],
        delta: [0.0; 3],
        y_rot: -90.0,
        x_rot: 0.0,
        relatives: 0,
    }));
    let target = |f: &Frame| {
        let t = f.player.target.as_ref().expect("the box is targeted");
        assert_eq!((t.pos, t.state), (pos, state));
        t.boxes.to_vec()
    };
    for _ in 0..3 {
        r.frame(50);
    }
    assert_eq!(target(&r.frame(50)), [[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]]);
    r.packet(play::Clientbound::BlockEvent {
        pos,
        b0: 1,
        b1: 1,
        block: ruthenium_data::v26_3::Block::from_name("minecraft:shulker_box")
            .unwrap()
            .id(),
    });
    let mut seen = Vec::new();
    for _ in 0..12 {
        let f = r.frame(50);
        let lid = r
            .game
            .world
            .as_ref()
            .unwrap()
            .level
            .block_entities
            .shulker(pos);
        let reach = -(0.5 * lid.unwrap().progress_at(1.0));
        assert_eq!(target(&f), [[reach, 0.0, 0.0, 1.0, 1.0, 1.0]]);
        seen.push(reach);
    }
    // It moved each of the ten ticks until it was open.
    seen.dedup();
    assert_eq!(seen.len(), 10, "{seen:?}");
    assert_eq!((seen[0], seen[9]), (-0.05, -0.5));
}
