//! The level's `TickRateManager` as the session keeps it: `/tick freeze` from the
//! ticking state, `/tick step` from the ticking step, decided at the start of each client
//! tick (`Minecraft.tick`, Minecraft.java:1763-1766) and read by the game time, the tick
//! clock, the entities and the published frame.

use super::*;
use ruthenium_data::v26_3::registries::EntityType;

fn ticking(r: &Rig, tick_rate: f32, frozen: bool) {
    r.packet(play::Clientbound::TickingState { tick_rate, frozen });
}

fn step(r: &Rig, tick_steps: i32) {
    r.packet(play::Clientbound::TickingStep { tick_steps });
}

/// The game time and whether the level stood still, `n` frames of a tick each.
fn ticks(r: &mut Rig, n: usize) -> Vec<(i64, bool)> {
    (0..n)
        .map(|_| {
            let f = r.frame(50);
            (f.game_time, f.frozen)
        })
        .collect()
}

fn at_time(r: &mut Rig, game_time: i64) {
    r.packet(play::Clientbound::SetTime {
        game_time,
        clocks: Vec::new(),
    });
    assert_eq!(r.frame(0).game_time, game_time);
}

/// `/tick freeze`, then `/tick step 3`: three ticks of game time run, then the level
/// stands still again. A packet waits for the next tick to begin; the TPS module says
/// frozen throughout.
#[test]
fn a_step_runs_exactly_its_ticks_while_frozen() {
    let mut r = start(None);
    at_time(&mut r, 1_000);
    ticking(&r, 20.0, true);
    // No tick in this frame: the level still runs normally.
    let f = r.frame(0);
    assert!(!f.frozen);
    assert!(f.hud.tps.frozen);
    assert_eq!(ticks(&mut r, 2), [(1_000, true), (1_000, true)]);
    step(&r, 3);
    assert!(r.frame(0).frozen);
    let stepped: Vec<_> = (0..5)
        .map(|_| {
            let f = r.frame(50);
            (f.game_time, f.frozen, f.hud.tps.frozen)
        })
        .collect();
    assert_eq!(
        stepped,
        [
            (1_001, false, true),
            (1_002, false, true),
            (1_003, false, true),
            (1_003, true, true),
            (1_003, true, true)
        ]
    );
    // `/tick step stop` before the steps ran: none run.
    step(&r, 5);
    step(&r, 0);
    assert_eq!(ticks(&mut r, 2), [(1_003, true), (1_003, true)]);
    // Thawed: on again from the next tick.
    ticking(&r, 20.0, false);
    assert_eq!(ticks(&mut r, 2), [(1_004, false), (1_005, false)]);
}

/// While stepping the clock ticks at the server's rate (`getTickTargetMillis`, read
/// before the frame's ticks run), and at 20 a second once frozen again.
#[test]
fn a_step_runs_at_the_servers_rate() {
    let mut r = start(None);
    at_time(&mut r, 0);
    ticking(&r, 10.0, true);
    assert_eq!(ticks(&mut r, 1), [(0, true)]);
    let f = r.frame(0);
    assert_eq!(f.ms_per_tick, 50.0);
    let ticks_before = f.ticks;
    step(&r, 2);
    // A frame of 50 ms each: the first step's tick comes at the frozen 50 ms, the
    // second 100 ms later, then 50 ms ticks again.
    let seen: Vec<_> = (0..6)
        .map(|_| {
            let f = r.frame(50);
            (f.ticks - ticks_before, f.game_time, f.ms_per_tick)
        })
        .collect();
    assert_eq!(
        seen,
        [
            (1, 1, 100.0),
            (1, 1, 100.0),
            (2, 2, 100.0),
            (2, 2, 100.0),
            (3, 2, 50.0),
            (4, 2, 50.0)
        ]
    );
}

/// A step while not frozen is used up all the same (`TickRateManager.tick` counts it
/// down whatever the state): frozen before it is through, its rest still runs.
#[test]
fn a_step_while_not_frozen_runs_out_unseen() {
    let mut r = start(None);
    at_time(&mut r, 50);
    step(&r, 5);
    assert_eq!(ticks(&mut r, 2), [(51, false), (52, false)]);
    ticking(&r, 20.0, true);
    assert_eq!(
        ticks(&mut r, 5),
        [
            (53, false),
            (54, false),
            (55, false),
            (55, true),
            (55, true)
        ]
    );
}

/// A step that a thaw interrupts goes on counting down while the game runs, and what is
/// left of it runs after the next freeze; a respawn into another dimension is a new
/// level, which runs normally until the server says otherwise.
#[test]
fn a_thaw_does_not_cancel_a_step() {
    let mut r = start(None);
    at_time(&mut r, 0);
    ticking(&r, 20.0, true);
    step(&r, 10);
    assert_eq!(ticks(&mut r, 3), [(1, false), (2, false), (3, false)]);
    ticking(&r, 20.0, false);
    assert_eq!(ticks(&mut r, 3), [(4, false), (5, false), (6, false)]);
    ticking(&r, 20.0, true);
    let t = ticks(&mut r, 6);
    assert_eq!(
        t,
        [
            (7, false),
            (8, false),
            (9, false),
            (10, false),
            (10, true),
            (10, true)
        ]
    );
    r.packet(play::Clientbound::Respawn {
        spawn: Box::new(spawn(1, "minecraft:the_nether")),
        data_to_keep: 0,
    });
    assert_eq!(ticks(&mut r, 2), [(11, false), (12, false)]);
    // The same dimension again keeps the level and its state.
    ticking(&r, 20.0, true);
    r.packet(play::Clientbound::Respawn {
        spawn: Box::new(spawn(1, "minecraft:the_nether")),
        data_to_keep: 0,
    });
    assert_eq!(ticks(&mut r, 2), [(12, true), (12, true)]);
}

/// Frozen, a mob doesn't tick (`isEntityFrozen`): it ages and moves only through a
/// step's ticks, while the player ticks throughout.
#[test]
fn a_step_moves_the_entities_its_ticks() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = start(Some(physics));
    r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
        entity_id: 900,
        uuid: 900,
        entity_type: EntityType::Zombie.id() as i32,
        position: [10.5, 1.0, 10.5],
        movement: [0.0; 3],
        x_rot: 0,
        y_rot: 0,
        y_head_rot: 0,
        data: 0,
    })));
    let zombie = |f: &Frame| {
        let e = f.entities.iter().find(|e| e.id == 900).expect("the zombie");
        (e.age, e.position[0])
    };
    let f = r.frame(50);
    let (age, x) = zombie(&f);
    let player_age = f.player.tick_count;
    ticking(&r, 20.0, true);
    // Sent 3 blocks on while frozen: it stays where it is.
    r.packet(play::Clientbound::TeleportEntity {
        entity_id: 900,
        change: play::PositionChange {
            position: [x + 3.0, 1.0, 10.5],
            delta: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            relatives: 0,
        },
        on_ground: true,
    });
    for _ in 0..4 {
        assert_eq!(zombie(&r.frame(50)), (age, x));
    }
    let f = r.frame(0);
    assert_eq!(f.player.tick_count, player_age + 4);
    step(&r, 2);
    let first = zombie(&r.frame(50));
    let second = zombie(&r.frame(50));
    assert_eq!((first.0, second.0), (age + 1, age + 2));
    assert!(
        x < first.1 && first.1 < second.1,
        "{x} {first:?} {second:?}"
    );
    for _ in 0..4 {
        assert_eq!(zombie(&r.frame(50)), second);
    }
    // Thawed, it goes the rest of the way.
    ticking(&r, 20.0, false);
    for _ in 0..4 {
        r.frame(50);
    }
    assert_eq!(zombie(&r.frame(0)), (age + 6, x + 3.0));
}

/// Frozen, the particle engine stands still and takes nothing new in; a step's ticks run
/// it, then it stands still again (`Minecraft.tick`'s `particleEngine.tick`, only while
/// the level runs normally).
#[test]
fn a_step_runs_the_particles_its_ticks() {
    use ruthenium_data::v26_3::registries::ParticleType;
    use ruthenium_protocol::particle::{LevelParticles, Particle, Randomization};
    let mut r = start(None);
    r.frame(50);
    ticking(&r, 20.0, true);
    r.frame(50);
    r.packet(play::Clientbound::LevelParticles(Box::new(
        LevelParticles {
            particle: Particle::simple(ParticleType::TotemOfUndying),
            override_limiter: false,
            always_show: false,
            position: [8.5, 3.0, 8.5],
            dist: [0.0; 3],
            max_speed: [0.0; 3],
            count: 4,
            randomization: Randomization::Default,
        },
    )));
    let held = r.frame(50);
    assert!(held.particles.records.is_empty());
    assert!(Arc::ptr_eq(&held.particles, &r.frame(50).particles));
    step(&r, 2);
    // The first tick takes them in where they were made, the second moves them.
    let first = r.frame(50);
    assert_eq!(first.particles.records.len(), 4);
    assert_eq!(first.particles.records[0].position, [8.5, 3.0, 8.5]);
    let second = r.frame(50);
    assert!(second.particles.records[0].position[1] < 3.0);
    let after = r.frame(50);
    assert!(Arc::ptr_eq(&second.particles, &after.particles));
    assert!(Arc::ptr_eq(&after.particles, &r.frame(50).particles));
}

/// Frozen, a chest's lid doesn't move (`tickBlockEntities`, only while the level runs
/// normally); a step's ticks open it that far.
#[test]
fn a_step_moves_the_block_entities_its_ticks() {
    let Some(physics) = physics() else {
        return;
    };
    let chest = (0..physics.blocks.len() as u32)
        .find(|&id| physics.blocks.name(id) == "minecraft:chest")
        .expect("a chest");
    let mut r = start(Some(physics));
    let pos = [10, 0, 10];
    r.packet(play::Clientbound::BlockUpdate { pos, state: chest });
    r.frame(50);
    ticking(&r, 20.0, true);
    r.frame(50);
    r.packet(play::Clientbound::BlockEvent {
        pos,
        b0: 1,
        b1: 1,
        block: 0,
    });
    let lid = |f: &Frame| f.lids.iter().find(|l| l.pos == pos).map(|l| l.now);
    for _ in 0..3 {
        assert_eq!(lid(&r.frame(50)), Some(0.0));
    }
    step(&r, 2);
    let opened: Vec<_> = (0..4).map(|_| lid(&r.frame(50)).unwrap()).collect();
    assert_eq!(opened, [0.1, 0.2, 0.2, 0.2]);
}
