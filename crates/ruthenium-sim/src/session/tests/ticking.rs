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
/// frozen throughout, and stepping while a step's ticks are still to run.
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
    assert!(r.frame(0).hud.tps.stepping);
    let stepped: Vec<_> = (0..5)
        .map(|_| {
            let f = r.frame(50);
            (f.game_time, f.frozen, f.hud.tps.frozen, f.hud.tps.stepping)
        })
        .collect();
    // (The last step's tick leaves none to run: no longer stepping as it runs.)
    assert_eq!(
        stepped,
        [
            (1_001, false, true, true),
            (1_002, false, true, true),
            (1_003, false, true, false),
            (1_003, true, true, false),
            (1_003, true, true, false)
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

/// A piston told to extend hands the frame its head and the block before it on their
/// way, half a block a tick, until the server says what stands there.
#[test]
fn a_pistons_head_and_what_it_pushes_are_in_the_frame() {
    use crate::block::state;
    use crate::direction::Direction;
    let Some(physics) = physics() else {
        return;
    };
    let mut r = start(Some(physics));
    let pos = [10, 4, 10];
    let piston = state::set_dir(
        state::default_of("minecraft:piston"),
        "facing",
        Direction::Up,
    );
    let stone = state::default_of("minecraft:stone");
    r.packet(play::Clientbound::BlockUpdate { pos, state: piston });
    r.packet(play::Clientbound::BlockUpdate {
        pos: [10, 5, 10],
        state: stone,
    });
    assert!(r.frame(50).pistons.is_empty());
    r.packet(play::Clientbound::BlockEvent {
        pos,
        b0: 0,
        b1: 1,
        block: 0,
    });
    let first = r.frame(0);
    let [head, pushed] = first.pistons[..] else {
        panic!("two blocks move: {:?}", first.pistons);
    };
    assert!(state::is(head.moved, "minecraft:piston_head") && head.source && head.extending);
    assert_eq!((head.pos, head.from()), ([10, 5, 10], pos));
    assert_eq!((pushed.pos, pushed.moved), ([10, 6, 10], stone));
    assert_eq!(pushed.offset(pushed.progress(1.0)), [0.0, -1.0, 0.0]);
    let progress: Vec<_> = (0..3)
        .map(|_| {
            let f = r.frame(50);
            (f.pistons[0].old, f.pistons[0].now)
        })
        .collect();
    assert_eq!(progress, [(0.0, 0.5), (0.5, 1.0), (1.0, 1.0)]);
    for (pos, state) in [(head.pos, head.moved), (pushed.pos, stone)] {
        r.packet(play::Clientbound::BlockUpdate { pos, state });
    }
    assert!(r.frame(0).pistons.is_empty());
}

/// A time packet with `game_time` handled in a frame `ms` after the last; the frame.
fn time_after(r: &mut Rig, game_time: i64, ms: i64) -> Arc<Frame> {
    r.packet(play::Clientbound::SetTime {
        game_time,
        clocks: Vec::new(),
    });
    r.frame(ms)
}

/// `/tick sprint` as a client sees it: the server says its state again (unfrozen) as the
/// sprint begins and again (as it was) as it ends (`requestGameToSprint`,
/// `finishTickSprint`, ServerTickRateManager.java:70-95), and in between its time
/// packets come as fast as it runs. The client ticks on at its own rate; its game time
/// follows the packets, and the TPS module measures the sprint as it is and starts
/// again at each end of it.
#[test]
fn a_sprint_is_its_time_packets_and_nothing_else() {
    let mut r = start(None);
    at_time(&mut r, 1_000);
    for i in 1..=3 {
        time_after(&mut r, 1_000 + 20 * i, 1_000);
    }
    assert_eq!(r.frame(0).hud.tps.measured, Some(20.0));
    let ticks_before = r.frame(0).ticks;
    // `/tick sprint 2000`: the state again, unchanged; the measure starts anew.
    ticking(&r, 20.0, false);
    let f = r.frame(0);
    assert_eq!((f.hud.tps.measured, f.frozen), (None, false));
    // A packet every 10 ms with 20 ticks more: 2000 a second. The client's own tick
    // stays 50 ms long and the game time is the server's as each packet comes.
    let mut game_time = 1_060;
    let mut seen = Vec::new();
    for _ in 0..10 {
        game_time += 20;
        let f = time_after(&mut r, game_time, 10);
        assert_eq!(f.ms_per_tick, 50.0);
        assert!(!f.frozen && !f.hud.tps.frozen);
        // (A tick that ran in the frame came after the packet.)
        assert!(
            f.game_time == game_time || f.game_time == game_time + 1,
            "{} {game_time}",
            f.game_time
        );
        seen.push(f.hud.tps.measured);
    }
    assert_eq!(seen[0], None);
    assert!(seen[1..].iter().all(|m| *m == Some(2_000.0)), "{seen:?}");
    // 100 ms: two ticks of the client's own.
    assert_eq!(r.frame(0).ticks - ticks_before, 2);
    // The sprint ends: the state again; the measure starts anew at the server's rate.
    ticking(&r, 20.0, false);
    assert_eq!(r.frame(0).hud.tps.measured, None);
    time_after(&mut r, game_time + 20, 1_000);
    assert_eq!(
        time_after(&mut r, game_time + 40, 1_000).hud.tps.measured,
        Some(20.0)
    );
}

/// A sprint of a frozen game thaws it for its length (`requestGameToSprint` keeps the
/// state it had and unfreezes) and freezes it again after.
#[test]
fn a_sprint_of_a_frozen_game_thaws_it_for_its_length() {
    let mut r = start(None);
    at_time(&mut r, 500);
    ticking(&r, 20.0, true);
    assert_eq!(ticks(&mut r, 2), [(500, true), (500, true)]);
    ticking(&r, 20.0, false);
    let f = time_after(&mut r, 900, 50);
    assert_eq!((f.game_time, f.frozen), (901, false));
    let f = time_after(&mut r, 1_300, 50);
    assert_eq!((f.game_time, f.frozen), (1_301, false));
    ticking(&r, 20.0, true);
    let f = r.frame(0);
    assert!(f.hud.tps.frozen && !f.hud.tps.stepping);
    assert_eq!(ticks(&mut r, 2), [(1_301, true), (1_301, true)]);
}

fn add(r: &Rig, entity_id: i32, kind: EntityType, x: f64) {
    if kind == EntityType::Player {
        r.packet(play::Clientbound::PlayerInfoUpdate {
            actions: play::PLAYER_INFO_ADD,
            entries: vec![play::PlayerInfoEntry {
                uuid: entity_id as u128,
                name: Some("Other".into()),
                ..Default::default()
            }],
        });
    }
    r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
        entity_id,
        uuid: entity_id as u128,
        entity_type: kind.id() as i32,
        position: [x, 1.0, 10.5],
        movement: [0.0; 3],
        x_rot: 0,
        y_rot: 0,
        y_head_rot: 0,
        data: 0,
    })));
}

fn moved_to(r: &Rig, entity_id: i32, x: f64) {
    r.packet(play::Clientbound::TeleportEntity {
        entity_id,
        change: play::PositionChange {
            position: [x, 1.0, 10.5],
            delta: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            relatives: 0,
        },
        on_ground: true,
    });
}

/// Frozen, what carries a player goes on as players do (`isEntityFrozen`: no player
/// passengers, however far down, `countPlayerPassengers`): it ticks, and the frame says
/// it is drawn between its ticks. Off it, the player leaves it frozen.
#[test]
fn what_carries_a_player_goes_on_while_frozen() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = start(Some(physics));
    let own = r.game.world.as_ref().unwrap().player.entity_id;
    add(&r, 900, EntityType::Pig, 10.5);
    add(&r, 901, EntityType::Player, 10.5);
    add(&r, 902, EntityType::Zombie, 12.5);
    add(&r, 903, EntityType::Horse, 14.5);
    add(&r, 904, EntityType::Pig, 14.5);
    // A horse that carries a pig that carries a player; a pig and a zombie alone.
    r.packet(play::Clientbound::SetPassengers {
        vehicle: 904,
        passengers: vec![901],
    });
    r.packet(play::Clientbound::SetPassengers {
        vehicle: 903,
        passengers: vec![904],
    });
    let x = |f: &Frame, id: i32| f.entities.iter().find(|e| e.id == id).unwrap().position[0];
    let f = r.frame(50);
    assert!(f.tick_unfrozen.is_empty() && !f.tick_entity_frozen(902));
    ticking(&r, 20.0, true);
    let f = r.frame(50);
    assert!(f.frozen);
    let mut unfrozen = f.tick_unfrozen.clone();
    unfrozen.sort_unstable();
    assert_eq!(unfrozen, [own, 901, 903, 904]);
    assert!(f.tick_entity_frozen(900) && f.tick_entity_frozen(902));
    assert!(!f.tick_entity_frozen(own) && !f.tick_entity_frozen(903));
    let (horse, zombie) = (x(&f, 903), x(&f, 902));
    moved_to(&r, 903, horse + 3.0);
    moved_to(&r, 902, zombie + 3.0);
    r.frame(50);
    let f = r.frame(50);
    assert!(x(&f, 903) > horse, "{} {horse}", x(&f, 903));
    assert_eq!(x(&f, 902), zombie);
    // The player gets off: the horse and its pig stand still with the rest.
    r.packet(play::Clientbound::SetPassengers {
        vehicle: 904,
        passengers: vec![],
    });
    let f = r.frame(50);
    let horse = x(&f, 903);
    assert!(f.tick_entity_frozen(903) && f.tick_entity_frozen(904));
    moved_to(&r, 903, horse + 3.0);
    r.frame(50);
    assert_eq!(x(&r.frame(50), 903), horse);
    // Thawed: nothing is listed.
    ticking(&r, 20.0, false);
    assert!(r.frame(50).tick_unfrozen.is_empty());
}

/// The particles of entities' own ticks: frozen, an enderman's portal particles stop
/// (`aiStep` is not run), while one that carries a player goes on making them; so do
/// effects' particles (`tickEffects`), a player's but not a mob's. A step's tick makes
/// them again.
#[test]
fn a_frozen_entity_throws_off_no_particles() {
    use ruthenium_protocol::particle::Particle;
    let Some(physics) = physics() else {
        return;
    };
    let mut r = start(Some(physics));
    let pending = |r: &Rig| r.game.particles.engine.counts().1;
    add(&r, 900, EntityType::Enderman, 12.5);
    r.frame(50);
    r.frame(50);
    ticking(&r, 20.0, true);
    r.frame(50);
    // (The engine takes in nothing new while frozen: what was made waits.)
    let before = pending(&r);
    for _ in 0..5 {
        r.frame(50);
    }
    assert_eq!(pending(&r), before);
    step(&r, 1);
    r.frame(50);
    assert!(!r.frame(0).particles.records.is_empty());
    let before = pending(&r);
    assert_eq!(before, 0);
    for _ in 0..3 {
        r.frame(50);
    }
    assert_eq!(pending(&r), 0);
    // A player on it: its portal particles go on.
    add(&r, 901, EntityType::Player, 12.5);
    r.packet(play::Clientbound::SetPassengers {
        vehicle: 900,
        passengers: vec![901],
    });
    r.frame(50);
    assert!(pending(&r) > 0);
    r.packet(play::Clientbound::SetPassengers {
        vehicle: 900,
        passengers: vec![],
    });
    // Effects: a zombie's stop, a player's go on.
    let effects = |entity_id: i32| play::Clientbound::SetEntityData {
        entity_id,
        values: vec![(
            10,
            play::DataValue::Particles(vec![Particle {
                kind: ruthenium_data::v26_3::registries::ParticleType::EntityEffect,
                data: ruthenium_protocol::particle::ParticleData::Colour(-1),
            }]),
        )],
        complete: false,
    };
    add(&r, 902, EntityType::Zombie, 6.5);
    r.packet(effects(902));
    step(&r, 1);
    r.frame(50);
    r.frame(50);
    let before = pending(&r);
    assert_eq!(before, 0);
    for _ in 0..40 {
        r.frame(50);
    }
    assert_eq!(pending(&r), 0);
    r.packet(effects(901));
    for _ in 0..40 {
        r.frame(50);
    }
    assert!(pending(&r) > 0);
}

/// `animateTick` around the player, while the level runs normally only
/// (Minecraft.java:1840-1843): frozen, the torches around make no flames; a step's tick
/// makes them.
#[test]
fn a_frozen_level_animates_nothing() {
    let Some(physics) = physics() else {
        return;
    };
    let torch = (0..physics.blocks.len() as u32)
        .find(|&id| physics.blocks.name(id) == "minecraft:torch")
        .expect("a torch");
    let mut r = start(Some(physics));
    for x in 3..14 {
        for y in 0..4 {
            for z in 3..14 {
                if (x, z) != (8, 8) {
                    r.packet(play::Clientbound::BlockUpdate {
                        pos: [x, y, z],
                        state: torch,
                    });
                }
            }
        }
    }
    r.frame(50);
    assert!(r.game.particles.engine.counts().0 > 0);
    ticking(&r, 20.0, true);
    r.frame(50);
    let (drawn, pending, _) = r.game.particles.engine.counts();
    for _ in 0..10 {
        r.frame(50);
    }
    assert_eq!(r.game.particles.engine.counts(), (drawn, 0, 0));
    assert_eq!(pending, 0);
    // A step's tick: the flames there were go on and new ones come.
    step(&r, 1);
    let before = r.frame(0).particles.sequence;
    let f = r.frame(50);
    assert!(f.particles.sequence > before);
    assert!(!f.particles.records.is_empty());
}

/// The fps charts' subscription to the server's tick times goes out as the connection
/// ticks, right behind the ping request and before the tick's end; once when the charts
/// come up and once when they go.
#[test]
fn the_tick_times_are_asked_for_before_the_ticks_end() {
    use crate::debug_screen::DebugWants;
    use ruthenium_data::v26_3::packets::play as pl;
    let mut r = start(None);
    r.frame(50);
    let mut tick = |charts| {
        r.game.debug_screen.shared.set_wants(DebugWants {
            ticks: charts,
            ping: charts,
            ..DebugWants::default()
        });
        r.remote.sent();
        r.frame(50);
        let sent: Vec<Vec<u8>> = (r.remote.sent().into_iter())
            .filter_map(|s| match s {
                Sent::Packet(p) => Some(p),
                _ => None,
            })
            .collect();
        let at = |id: pl::Serverbound| sent.iter().position(|p| p[0] == id.id() as u8);
        let asked = at(pl::Serverbound::DebugSubscriptionRequest);
        if let Some(i) = asked {
            assert!(Some(i) < at(pl::Serverbound::ClientTickEnd));
            if charts {
                assert_eq!(at(pl::Serverbound::PingRequest), Some(i - 1));
            }
        }
        asked.map(|i| sent[i].clone())
    };
    assert_eq!(tick(false), None);
    assert_eq!(tick(true), Some(play::debug_subscription_request(&[0])));
    assert_eq!(tick(true), None);
    assert_eq!(tick(false), Some(play::debug_subscription_request(&[])));
    assert_eq!(tick(false), None);
}
