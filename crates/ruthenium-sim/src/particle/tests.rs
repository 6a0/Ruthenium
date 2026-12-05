//! The particles against vanilla's own (`golden`: the game's particle classes run headless
//! with known seeds), and the engine's rules.

use ruthenium_data::v26_3::registries::{Block, Item, ParticleType};
use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::packets::ParticleStatus;
use ruthenium_protocol::packets::play::{ExplosionEffects, SoundEventRef};
use ruthenium_protocol::particle::{
    ExplosionParticle, LevelParticles, Particle as Options, ParticleData, Randomization,
};

use super::engine::{EntitySpot, MAX_PARTICLES, NoRender, ParticleEngine, overrides_limiter};
use super::golden;
use super::piece::{NearPlayer, Particle, World};
use super::record::{FULL_BRIGHT, FULL_SKY, Pick, Sprite};
use crate::blocks::{BlockTags, Blocks};
use crate::direction::Direction;
use crate::player::Env;
use crate::world::testing::light;
use crate::world::{ChunkPacket, Level};

const STONE: u32 = 1;

fn slab() -> u32 {
    Block::StoneSlab.default_state().id()
}

fn barrier() -> u32 {
    Block::Barrier.default_state().id()
}

/// Air, stone, a stone slab's lower half and a barrier, by their real state ids.
fn blocks() -> Blocks {
    let state = |shape: u32, emission: u8| StatePhysics {
        shape,
        flags: 0,
        friction: 0.6,
        speed_factor: 1.0,
        jump_factor: 1.0,
        bounce: 0.0,
        fluid: 0,
        sturdy: 0,
        offset: None,
        outline: shape,
        interaction_shape: 0,
        interaction: 0,
        destroy_time: 0.0,
        light_dampening: 0,
        light_emission: emission,
        light_shape: false,
        occlusion: [0; 6],
    };
    let cube = |top: f64, full: bool| ShapeData {
        coords: [vec![0.0, 1.0], vec![0.0, top], vec![0.0, 1.0]],
        full: vec![full],
    };
    let mut states = vec![state(0, 0); slab().max(barrier()) as usize + 1];
    states[STONE as usize] = state(1, 0);
    states[slab() as usize] = state(2, 0);
    states[barrier() as usize] = state(1, 0);
    Blocks::new(&BlockPhysics {
        shapes: vec![cube(1.0, false), cube(1.0, true), cube(0.5, true)],
        states,
    })
}

/// The golden tool's level, block by block: a stone in the corner of every section (so
/// that each keeps its light); with a floor, stone up to y 63, four slabs on it in the
/// middle and a wall from x 11 up to y 69.
fn block_at(floor: bool, x: i32, y: i32, z: i32) -> u32 {
    if x == 0 && z == 0 && y & 15 == 0 {
        STONE
    } else if !floor {
        0
    } else if y <= 63 {
        STONE
    } else if y == 64 && (7..9).contains(&x) && (7..9).contains(&z) {
        slab()
    } else if x >= 11 && y < 70 {
        STONE
    } else {
        0
    }
}

/// The level's one chunk as a chunk packet carries it: each section's blocks four bits
/// apiece out of a palette of air, stone and the slab.
fn chunk(floor: bool) -> Vec<u8> {
    let palette = [0, STONE, slab()];
    let mut data = Vec::new();
    for section in 0..24 {
        let mut longs = [0u64; 256];
        let mut solid = 0i16;
        for i in 0..4096 {
            let (x, z, y) = (i & 15, i >> 4 & 15, i >> 8);
            let state = block_at(floor, x, section * 16 - 64 + y, z);
            let index = palette.iter().position(|&p| p == state).unwrap() as u64;
            solid += i16::from(state != 0);
            longs[i as usize / 16] |= index << (i % 16 * 4);
        }
        data.extend(solid.to_be_bytes());
        data.extend([0, 0, 4]);
        ruthenium_protocol::wire::write_varint(&mut data, palette.len() as i32);
        for state in palette {
            ruthenium_protocol::wire::write_varint(&mut data, state as i32);
        }
        for long in longs {
            data.extend(long.to_be_bytes());
        }
        // One biome.
        data.extend([0, 0]);
    }
    data
}

/// The golden tool's level: one chunk at the origin, lit by height.
fn level(floor: bool) -> Level {
    let mut level = Level::new(-64, 384);
    // Light sections: one below the level, then the level's 24, then one above. Sky 11
    // from y 48, 13 and block light 7 from 64, 15 and 3 from 80 to 95; else the open
    // sky's.
    let lit = |special: [(usize, u8); 3], default: u8| -> Vec<(usize, Option<u8>)> {
        (0..26)
            .map(|i| {
                let v = special.iter().find(|s| s.0 == i).map_or(default, |s| s.1);
                (i, Some(v))
            })
            .collect()
    };
    let l = light(
        &lit([(8, 11), (9, 13), (10, 15)], 15),
        &lit([(8, 0), (9, 7), (10, 3)], 0),
    );
    level
        .load_chunk_packet(
            0,
            0,
            ChunkPacket {
                heightmaps: &[],
                sections: chunk(floor).into(),
                block_entities: &[],
                light: &l,
            },
            6,
        )
        .unwrap();
    level.run_light_updates();
    level
}

fn nobody(_: [f64; 3]) -> Option<NearPlayer> {
    None
}

fn world<'a>(level: &'a Level, blocks: &'a Blocks, tags: &'a BlockTags) -> World<'a> {
    World {
        level,
        env: Some(Env {
            level,
            blocks,
            tags,
            colliders: &[],
            others: None,
        }),
        camera: [8.0, 66.0, 8.0],
        scoping_eye: None,
        nearest_player: &nobody,
        entity_position: &|_| None,
    }
}

/// The generator the golden tool draws its cases from.
struct Cases(u64);

impl Cases {
    fn next(&mut self) -> i32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as i32
    }

    fn below(&mut self, n: i32) -> i32 {
        self.next() % n
    }
}

struct Hash(u64);

impl Hash {
    fn word(&mut self, word: u32) {
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }

    fn double(&mut self, d: f64) {
        let bits = d.to_bits();
        self.word(bits as u32);
        self.word((bits >> 32) as u32);
    }

    fn float(&mut self, f: f32) {
        self.word(f.to_bits());
    }
}

/// How many pictures the golden tool gave each kind's set.
fn pictures(kind: usize) -> usize {
    match kind {
        0..=2 => 1,
        4 => 16,
        12 => 4,
        _ => 8,
    }
}

fn simple(kind: ParticleType) -> Options {
    Options::simple(kind)
}

/// Every kind's particles go, tick for tick and bit for bit, as vanilla's own classes
/// take them: made by their providers from a known seed, thrown some way or none, in
/// the open or over a floor with slabs and a wall.
#[test]
fn seeded_particles_go_as_vanillas() {
    let blocks = blocks();
    let tags = BlockTags::new();
    let levels = [level(false), level(true)];
    let mut cases = Cases(0x5061_7274_6963_6C65);
    let mut wrong = Vec::new();
    let mut landed = 0;
    for (c, &(lived, hash)) in golden::CASES.iter().enumerate() {
        let kind = c % golden::KINDS;
        let seed = (i64::from(cases.next()) << 32) ^ i64::from(cases.next());
        let engine_seed = cases.next();
        let spell_seed = cases.next();
        let floor = cases.below(3) != 0;
        let x = 6.0 + f64::from(cases.below(4000)) / 1000.0;
        let y = if floor { 64.02 } else { 80.0 } + f64::from(cases.below(2000)) / 1000.0;
        let z = 6.0 + f64::from(cases.below(4000)) / 1000.0;
        let mut vel = [0.0; 3];
        if cases.below(4) != 0 {
            for v in &mut vel {
                *v = f64::from(cases.below(2001) - 1000) / 1000.0 * 0.6;
            }
        }
        let colour = cases.next() ^ (cases.next() << 16);
        let amount = 0.25 + cases.below(4000) as f32 / 1000.0;
        let pos = [x, y, z];
        let level = &levels[usize::from(floor)];
        let world = world(level, &blocks, &tags);
        let mut engine = ParticleEngine::new(0);
        engine.seed_generators(i64::from(engine_seed), i64::from(spell_seed), 0);
        engine.force_seeds(&[seed]);
        let options = match kind {
            0 => Some(simple(ParticleType::Crit)),
            1 => Some(simple(ParticleType::EnchantedHit)),
            2 => Some(simple(ParticleType::DamageIndicator)),
            3 => Some(simple(ParticleType::SweepAttack)),
            4 => Some(simple(ParticleType::Explosion)),
            5 => Some(simple(ParticleType::Poof)),
            6 => Some(simple(ParticleType::Smoke)),
            7 => Some(simple(ParticleType::LargeSmoke)),
            8 => Some(simple(ParticleType::Cloud)),
            9 => Some(simple(ParticleType::TotemOfUndying)),
            10 => Some(Options {
                kind: ParticleType::Effect,
                data: ParticleData::Spell {
                    colour,
                    power: amount,
                },
            }),
            11 => Some(Options {
                kind: ParticleType::EntityEffect,
                data: ParticleData::Colour(colour),
            }),
            12 => Some(simple(ParticleType::Splash)),
            13 => Some(Options {
                kind: ParticleType::Dust,
                data: ParticleData::Dust {
                    colour: colour & 0xFF_FFFF,
                    scale: amount,
                },
            }),
            17 => Some(simple(ParticleType::ExplosionEmitter)),
            18 => Some(Options {
                kind: ParticleType::BlockCrumble,
                data: ParticleData::Block(STONE as i32),
            }),
            _ => None,
        };
        let mut h = Hash(0xcbf2_9ce4_8422_2325);
        let mut alive = 0;
        if kind == 17 {
            engine.create(&world, &options.unwrap(), pos, vel);
            let Some(NoRender::Explosion(mut emitter)) = engine.take_made().1.pop() else {
                panic!("an explosion emitter");
            };
            for tick in 0..=golden::TICKS {
                let mut made = 0;
                if tick > 0 {
                    for (at, size) in emitter.tick() {
                        for v in at.into_iter().chain([size, 0.0, 0.0]) {
                            h.double(v);
                        }
                        made += 1;
                    }
                }
                h.word(made);
                h.word(u32::from(emitter.is_removed()));
                if emitter.is_removed() {
                    break;
                }
                alive = tick;
            }
        } else {
            let at = pos.map(ruthenium_javamath::mth::floor);
            let mut p: Particle = match (kind, options) {
                (_, Some(options)) => {
                    engine.create(&world, &options, pos, vel);
                    engine.take_made().0.pop().unwrap()
                }
                (14, _) => Particle::terrain(seed, pos, vel, STONE, at),
                (15, _) => Particle::item(seed, pos, Some(vel), Item::Apple as i32),
                _ => {
                    let mut p = Particle::terrain(seed, pos, [0.0; 3], STONE, at);
                    p.set_power(0.2);
                    p.scale(0.6);
                    p
                }
            };
            for tick in 0..=golden::TICKS {
                if tick > 0 {
                    p.tick(&world, &mut Vec::new());
                }
                for v in p.pos.into_iter().chain(p.old).chain(p.vel) {
                    h.double(v);
                }
                h.word(p.age as u32);
                h.word(p.lifetime as u32);
                let record = p.record(&world);
                h.float(record.size);
                h.float(record.size_at(0.5));
                for v in record.colour {
                    h.float(v);
                }
                match record.sprite {
                    Sprite::Sheet { pick, .. } => h.word(pick.index(pictures(kind)) as u32),
                    Sprite::Block { piece, .. } | Sprite::Item { piece, .. } => {
                        // Of a picture that is the whole sheet: its left, right, top
                        // and bottom.
                        let [uo, vo] = piece;
                        h.float((uo + 1.0) / 4.0);
                        h.float(uo / 4.0);
                        h.float(vo / 4.0);
                        h.float((vo + 1.0) / 4.0);
                    }
                    _ => unreachable!("not a kind of these cases"),
                }
                h.word(record.light);
                h.word(u32::from(p.removed));
                if p.removed {
                    break;
                }
                alive = tick;
            }
            // Something of the floor was met.
            if floor && p.pos[1] < 65.0 && p.vel[1] == 0.0 || p.pos[1] == p.old[1] && alive > 3 {
                landed += 1;
            }
        }
        if (alive, h.0) != (lived, hash) {
            wrong.push((c, kind, alive, lived));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ; the first (case, kind, lived, vanilla's): {:?}",
        wrong.len(),
        golden::CASES.len(),
        &wrong[..wrong.len().min(12)]
    );
    assert!(landed > 50, "only {landed} particles met the floor");
}

/// A test of what makes particles hears every particle asked for, made or not.
#[test]
fn a_listening_engine_hears_what_is_asked() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    e.listen();
    e.add(
        &world,
        &simple(ParticleType::Crit),
        [8.0, 66.0, 8.0],
        [0.0, 0.5, 0.0],
    );
    e.add(
        &world,
        &simple(ParticleType::Crit),
        [800.0, 66.0, 8.0],
        [0.0; 3],
    );
    let heard = e.heard();
    assert_eq!(heard.len(), 2, "made or not");
    assert_eq!(
        heard[0],
        (
            simple(ParticleType::Crit),
            [8.0, 66.0, 8.0],
            [0.0, 0.5, 0.0]
        )
    );
    assert!(e.heard().is_empty(), "taken");
}

/// `TerrainParticle.DustPillarProvider`: a block's piece thrown up by the speed asked
/// for and a bell curve's half, hardly sideways, for one to two seconds. (Not among the
/// golden cases: a bell curve's last bit is the JVM's own.)
#[test]
fn a_dust_pillar_is_thrown_up_by_bell_curves() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(0);
    e.seed_generators(11, 0, 0);
    let pillar = Options {
        kind: ParticleType::DustPillar,
        data: ParticleData::Block(STONE as i32),
    };
    e.add(&world, &pillar, [8.5, 66.0, 5.5], [0.3, 0.25, -0.3]);
    let p = e.take_made().0.pop().unwrap();
    let mut r = ruthenium_javamath::random::LegacyRandom::new(11);
    let bells = [r.next_gaussian(), r.next_gaussian(), r.next_gaussian()];
    assert_eq!(
        p.vel,
        [bells[0] / 30.0, 0.25 + bells[1] / 2.0, bells[2] / 30.0]
    );
    assert_eq!(p.lifetime, r.next_int(20) + 20);
    assert!(matches!(
        p.sprite,
        Sprite::Block {
            state: STONE,
            tint_at: [8, 66, 5],
            ..
        }
    ));
}

fn engine() -> ParticleEngine {
    let mut e = ParticleEngine::new(7);
    e.seed_generators(1, 2, 3);
    e
}

fn no_entities(_: i32) -> Option<EntitySpot> {
    None
}

#[test]
fn particles_wait_for_the_tick_and_die_at_their_lifetime() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    e.add(
        &world,
        &simple(ParticleType::SweepAttack),
        [8.0, 67.0, 8.0],
        [0.0; 3],
    );
    // Made, but not there until the engine ticks; and that tick does not age it.
    assert_eq!(e.counts(), (0, 1, 0));
    assert!(e.snapshot().records.is_empty());
    e.tick(&world, &no_entities);
    assert_eq!(e.counts(), (1, 0, 0));
    assert_eq!(e.quads()[0].age, 0);
    let first = e.snapshot().clone();
    assert_eq!(first.records.len(), 1);
    assert_eq!(first.records[0].light, FULL_BRIGHT);
    // A sweep lives four ticks: ages 1 to 4, gone on the fifth.
    for age in 1..=4 {
        e.tick(&world, &no_entities);
        assert_eq!(e.quads()[0].age, age);
    }
    assert!(e.snapshot().sequence > first.sequence);
    e.tick(&world, &no_entities);
    assert_eq!(e.counts(), (0, 0, 0));
    assert!(e.snapshot().records.is_empty());
    // With nothing there, ticks publish nothing new.
    let last = e.snapshot().sequence;
    e.tick(&world, &no_entities);
    assert_eq!(e.snapshot().sequence, last);
}

#[test]
fn the_particles_option_and_the_distance_decide_what_is_made() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let near = [8.0, 67.0, 8.0];
    // 32 blocks from the camera is near enough, a little more is not.
    let edge = [8.0 + 32.0, 66.0, 8.0];
    let far = [8.0 + 32.001, 66.0, 8.0];
    let crit = simple(ParticleType::Crit);
    let made = |status: ParticleStatus, limiter: bool, show: bool, pos: [f64; 3], n: usize| {
        let mut e = engine();
        e.set_status(status);
        for _ in 0..n {
            e.add_with(&world, &crit, limiter, show, pos, [0.0; 3]);
        }
        e.counts().1
    };
    assert_eq!(made(ParticleStatus::All, false, false, near, 100), 100);
    assert_eq!(made(ParticleStatus::All, false, false, edge, 100), 100);
    assert_eq!(made(ParticleStatus::All, false, false, far, 100), 0);
    // The packet's flag, or the kind's own, makes it at any distance and any setting.
    assert_eq!(made(ParticleStatus::All, true, false, far, 100), 100);
    assert_eq!(made(ParticleStatus::Minimal, true, false, far, 100), 100);
    let mut e = engine();
    e.set_status(ParticleStatus::Minimal);
    e.add(&world, &simple(ParticleType::Explosion), far, [0.0; 3]);
    assert_eq!(e.counts().1, 1);
    assert!(overrides_limiter(ParticleType::Poof) && !overrides_limiter(ParticleType::Crit));
    // Minimal makes none; of those to show always, one in ten, less a third of them.
    assert_eq!(made(ParticleStatus::Minimal, false, false, near, 3000), 0);
    let shown = made(ParticleStatus::Minimal, false, true, near, 3000);
    assert!((150..=250).contains(&shown), "{shown} of 3000");
    // Decreased drops one in three.
    let fewer = made(ParticleStatus::Decreased, false, false, near, 3000);
    assert!((1900..=2100).contains(&fewer), "{fewer} of 3000");
    assert_eq!(made(ParticleStatus::Decreased, false, false, far, 100), 0);
}

#[test]
fn kinds_without_their_data_and_blocks_without_pieces_make_nothing() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let at = [8.0, 67.0, 8.0];
    let mut e = engine();
    // Every kind has a provider now; one without the data its provider reads has none.
    for kind in [ParticleType::Vibration, ParticleType::Trail] {
        e.add_with(&world, &simple(kind), true, true, at, [0.0; 3]);
    }
    let block = |state: u32| Options {
        kind: ParticleType::Block,
        data: ParticleData::Block(state as i32),
    };
    e.add(&world, &block(0), at, [0.0; 3]);
    e.add(&world, &block(barrier()), at, [0.0; 3]);
    e.add(&world, &block(u32::MAX >> 1), at, [0.0; 3]);
    assert_eq!(e.counts(), (0, 0, 0));
    e.add(&world, &block(STONE), at, [0.0; 3]);
    assert_eq!(e.counts().1, 1);
    // A kind whose data is another kind's is not made either.
    let odd = Options {
        kind: ParticleType::Dust,
        data: ParticleData::None,
    };
    e.add(&world, &odd, at, [0.0; 3]);
    assert_eq!(e.counts().1, 1);
}

#[test]
fn the_engine_holds_no_more_than_its_limit() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(false));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    let glitter = simple(ParticleType::TotemOfUndying);
    let at = [8.0, 82.0, 8.0];
    // Up to where chance begins, every one gets in.
    for _ in 0..12288 {
        e.create(&world, &glitter, at, [0.0; 3]);
    }
    e.tick(&world, &no_entities);
    assert_eq!(e.counts(), (12288, 0, 0));
    // In the last quarter fewer and fewer do, by the square of the room left: of as
    // many again as the engine holds, some 3300 (a fifth of the quarter stays free).
    for _ in 0..MAX_PARTICLES {
        e.create(&world, &glitter, at, [0.0; 3]);
    }
    e.tick(&world, &no_entities);
    let after_one = e.counts().0;
    assert!((15400..=15700).contains(&after_one), "{after_one}");
    // And none past the most.
    for round in 0..4 {
        for _ in 0..MAX_PARTICLES + 100 {
            e.create(&world, &glitter, at, [0.0; 3]);
        }
        // The queue itself takes no more than the engine could.
        assert_eq!(e.counts().1, MAX_PARTICLES, "round {round}");
        e.tick(&world, &no_entities);
    }
    let (held, waiting, dropped) = e.counts();
    assert!(held > 14000 && held <= MAX_PARTICLES, "{held}");
    assert_eq!(waiting, 0);
    assert!(dropped > 4 * 12000, "{dropped}");
    assert_eq!(e.snapshot().records.len(), held);
}

#[test]
fn the_switch_makes_nothing_and_clears_what_there_is() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    let at = [8.0, 67.0, 8.0];
    e.add(&world, &simple(ParticleType::Cloud), at, [0.0; 3]);
    e.tick(&world, &no_entities);
    assert_eq!(e.snapshot().records.len(), 1);
    e.set_enabled(false);
    assert!(e.snapshot().records.is_empty());
    e.add(&world, &simple(ParticleType::Cloud), at, [0.0; 3]);
    e.destroy_block(&world, [8, 63, 8], STONE);
    e.level_event(&world, 2001, [8, 63, 8], STONE as i32);
    let spot = EntitySpot {
        position: at,
        width: 0.6,
        height: 1.8,
        delta: [0.0; 3],
    };
    e.track(&world, 5, spot, ParticleType::Crit, 3);
    e.tick(&world, &no_entities);
    assert_eq!((e.counts(), e.emitter_count()), ((0, 0, 0), 0));
    e.set_enabled(true);
    e.add(&world, &simple(ParticleType::Cloud), at, [0.0; 3]);
    assert_eq!(e.counts().1, 1);
}

fn packet(particle: Options, count: i32, randomization: Randomization) -> LevelParticles {
    LevelParticles {
        particle,
        override_limiter: false,
        always_show: false,
        position: [8.0, 67.0, 8.0],
        dist: [0.5, 0.25, 2.0],
        max_speed: [0.1, 0.2, 0.3],
        count,
        randomization,
    }
}

#[test]
fn a_packet_of_none_is_one_particle_moving_as_told() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    // A totem's glitter keeps the speed it is given: the packet's speed times its
    // spread, as floats.
    let p = packet(
        simple(ParticleType::TotemOfUndying),
        0,
        Randomization::Default,
    );
    e.level_particles(&world, &p);
    let (made, _) = e.take_made();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].pos, [8.0, 67.0, 8.0]);
    let expected = [0.1f32 * 0.5, 0.2f32 * 0.25, 0.3f32 * 2.0].map(f64::from);
    assert_eq!(made[0].vel, expected);
}

#[test]
fn a_packets_particles_are_spread_as_its_kind_of_spread_says() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let glitter = || simple(ParticleType::TotemOfUndying);
    let made = |randomization| {
        let mut e = engine();
        e.level_particles(&world, &packet(glitter(), 400, randomization));
        e.take_made().0
    };
    // Bell curves: on both sides of the place, most within twice the spread, and
    // speeds around none.
    let bells = made(Randomization::Default);
    assert_eq!(bells.len(), 400);
    let left = bells.iter().filter(|p| p.pos[0] < 8.0).count();
    assert!((150..=250).contains(&left), "{left}");
    let within = bells
        .iter()
        .filter(|p| (p.pos[2] - 8.0).abs() < 4.0)
        .count();
    assert!((370..=395).contains(&within), "{within}");
    assert!(bells.iter().any(|p| p.vel[1] < 0.0) && bells.iter().any(|p| p.vel[1] > 0.0));
    // The first is what vanilla's generator gives from the same seed: the place's
    // three bells, then the speed's.
    let mut r = ruthenium_javamath::random::LegacyRandom::new(3);
    let bell: Vec<f64> = (0..6).map(|_| r.next_gaussian()).collect();
    assert_eq!(bells[0].pos[0], 8.0 + bell[0] * 0.5);
    assert_eq!(bells[0].pos[2], 8.0 + bell[2] * 2.0);
    assert_eq!(bells[0].vel[1], bell[4] * f64::from(0.2f32));
    // The other kind: evenly within the box from the place, at the speed as sent.
    let boxed = made(Randomization::Alternative);
    assert!(boxed.iter().all(|p| {
        (8.0..8.5).contains(&p.pos[0])
            && (67.0..67.25).contains(&p.pos[1])
            && (8.0..10.0).contains(&p.pos[2])
            && p.vel == [0.1f32, 0.2, 0.3].map(f64::from)
    }));
    // And with an even share of the speed.
    let slowed = made(Randomization::AlternativeWithSpeed);
    assert!(
        slowed
            .iter()
            .all(|p| (0.0..f64::from(0.2f32)).contains(&p.vel[1]))
    );
    assert!(slowed.iter().any(|p| p.vel[1] < 0.05) && slowed.iter().any(|p| p.vel[1] > 0.15));
}

#[test]
fn a_broken_block_falls_to_pieces_a_quarter_of_a_block_apart() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    // Made whatever the option says: the engine is handed them directly.
    e.set_status(ParticleStatus::Minimal);
    e.destroy_block(&world, [3, 70, 5], STONE);
    let (cube, _) = e.take_made();
    assert_eq!(cube.len(), 4 * 4 * 4);
    assert_eq!(cube[0].pos, [3.125, 70.125, 5.125]);
    assert_eq!(cube[63].pos, [3.875, 70.875, 5.875]);
    assert!(cube.iter().all(|p| matches!(
        p.sprite,
        Sprite::Block { state: STONE, tint_at: [3, 70, 5], piece } if piece.iter().all(|c| (0.0..3.0).contains(c))
    )));
    assert!(
        cube.iter()
            .all(|p| p.colour == [0.6; 3] && p.quad_size <= 0.1)
    );
    // They fly out from the block's middle: the western half west, the eastern east,
    // the lower half less up than the upper.
    let drift = |axis: usize, low: bool| -> f64 {
        let middle = [3.5, 70.5, 5.5][axis];
        let side = cube.iter().filter(|p| (p.pos[axis] < middle) == low);
        side.map(|p| p.vel[axis]).sum()
    };
    assert!(drift(0, true) < -0.3 && drift(0, false) > 0.3);
    assert!(drift(2, true) < -0.3 && drift(2, false) > 0.3);
    assert!(drift(1, true) < drift(1, false) - 0.6);
    // Half a block: two layers, each piece a quarter of the half up.
    e.destroy_block(&world, [3, 70, 5], slab());
    let (half, _) = e.take_made();
    assert_eq!(half.len(), 4 * 2 * 4);
    assert_eq!(half[0].pos[1], 70.125);
    assert_eq!(half[1].pos[2], 5.375);
    // Level event 2001 is the same, by the state it names; air and blocks without
    // pieces leave nothing.
    e.level_event(&world, 2001, [3, 70, 5], slab() as i32);
    assert_eq!(e.take_made().0.len(), 32);
    for state in [0, barrier() as i32, -1] {
        e.level_event(&world, 2001, [3, 70, 5], state);
    }
    assert_eq!(e.counts().1, 0);
}

#[test]
fn a_hit_block_sheds_a_piece_off_the_face_hit() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    let whole = Particle::terrain(1, [0.0; 3], [0.0; 3], STONE, [0; 3]);
    for (face, axis, at) in [
        (Direction::Up, 1, 64.0 + f64::from(0.1f32)),
        (Direction::Down, 1, 63.0 - f64::from(0.1f32)),
        (Direction::East, 0, 6.0 + f64::from(0.1f32)),
        (Direction::North, 2, 5.0 - f64::from(0.1f32)),
    ] {
        e.crack(&world, [5, 63, 5], face);
        let (made, _) = e.take_made();
        assert_eq!(made.len(), 1, "{face:?}");
        let p = &made[0];
        assert_eq!(p.pos[axis], at, "{face:?}");
        // The other two within the block, a tenth in from its sides.
        for other in (0..3).filter(|&i| i != axis) {
            let from = [5.0, 63.0, 5.0][other];
            assert!((from + 0.1..from + 0.9).contains(&p.pos[other]), "{face:?}");
        }
        // Smaller than a broken block's pieces, and slow.
        assert!(p.quad_size < 0.06 + 1e-6 && p.quad_size < whole.quad_size.max(0.061));
        assert!(p.vel.iter().all(|v| v.abs() < 0.15));
    }
    // The slab's top face is half a block up.
    e.crack(&world, [7, 64, 7], Direction::Up);
    assert_eq!(e.take_made().0[0].pos[1], 64.5 + f64::from(0.1f32));
    // Air sheds nothing; nor does a block that is not drawn.
    e.crack(&world, [5, 90, 5], Direction::Up);
    assert_eq!(e.counts().1, 0);
    // Level events 2019 and 2020 name the face by its number.
    e.level_event(&world, 2019, [5, 63, 5], 1);
    assert_eq!(e.take_made().0[0].pos[1], 64.0 + f64::from(0.1f32));
}

#[test]
fn an_emitter_follows_its_entity_for_its_ticks() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    let spot = |x: f64| EntitySpot {
        position: [x, 66.0, 8.0],
        width: 0.6,
        height: 1.8,
        delta: [0.0; 3],
    };
    // A critical hit: three ticks, the first at once.
    e.track(&world, 9, spot(8.0), ParticleType::Crit, 3);
    assert_eq!(e.emitter_count(), 1);
    let (first, _) = e.take_made();
    // Sixteen tries, about half of them inside the ball.
    assert!((3..=14).contains(&first.len()), "{}", first.len());
    // A quarter of the entity's size around its middle.
    for p in &first {
        assert!((p.old[0] - 8.0).abs() <= 0.15 + 1e-9);
        assert!((p.old[1] - (66.0 + 0.9)).abs() <= 0.45 + 1e-9);
    }
    // The entity moves on: the next tick's come from where it is then, and are taken
    // in by the same tick. (A crit is a tick old when it is made.)
    let new = |e: &ParticleEngine| -> Vec<Particle> {
        e.quads().iter().filter(|p| p.age == 1).cloned().collect()
    };
    e.tick(&world, &|id| (id == 9).then(|| spot(2.0)));
    let second = new(&e);
    assert!(!second.is_empty());
    assert!(second.iter().all(|p| (p.old[0] - 2.0).abs() <= 0.151));
    assert_eq!(e.emitter_count(), 1);
    // The third tick is its last; gone, its entity is where it was last seen.
    e.tick(&world, &no_entities);
    let third = new(&e);
    assert!(!third.is_empty());
    assert!(third.iter().all(|p| (p.old[0] - 2.0).abs() <= 0.151));
    assert_eq!(e.emitter_count(), 0);
    let held = e.counts().0;
    e.tick(&world, &no_entities);
    assert!(new(&e).is_empty() && e.counts().0 <= held);
    // A totem's lasts thirty.
    e.track(&world, 9, spot(8.0), ParticleType::TotemOfUndying, 30);
    for _ in 0..28 {
        e.tick(&world, &no_entities);
    }
    assert_eq!(e.emitter_count(), 1);
    e.tick(&world, &no_entities);
    assert_eq!(e.emitter_count(), 0);
}

#[test]
fn an_explosion_emitter_makes_six_explosions_a_tick_for_eight_ticks() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = engine();
    e.level_event(&world, 3000, [8, 70, 8], 0);
    assert_eq!(e.counts(), (0, 1, 0));
    // Taken in by the first tick, it makes its explosions from the second on, each
    // tick's taken in by that tick.
    e.tick(&world, &no_entities);
    assert_eq!(e.counts(), (0, 0, 0));
    let mut sizes = Vec::new();
    for _ in 0..8 {
        e.tick(&world, &no_entities);
        let made: Vec<&Particle> = e.quads().iter().filter(|p| p.age == 0).collect();
        assert_eq!(made.len(), 6);
        assert!(made.iter().all(|p| (p.pos[0] - 8.5).abs() <= 4.0));
        sizes.push(made[0].quad_size);
    }
    // Each tick's are smaller: two blocks at first, then less by a sixteenth a tick.
    assert_eq!(sizes[0], 2.0);
    assert_eq!(sizes[4], 2.0 * (1.0 - 0.5 * 0.5));
    e.tick(&world, &no_entities);
    assert!(e.quads().iter().all(|p| p.age > 0));
}

fn explosion(block_count: i32, particles: Vec<ExplosionParticle>) -> ExplosionEffects {
    ExplosionEffects {
        center: [8.5, 75.0, 8.5],
        radius: 4.0,
        block_count,
        particle: simple(ParticleType::Explosion),
        sound: SoundEventRef::Registry(0),
        block_particles: particles,
        play_sound: true,
    }
}

#[test]
fn an_explosions_blocks_throw_particles_out_in_the_next_tick() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let kinds = || {
        vec![
            ExplosionParticle {
                particle: simple(ParticleType::Poof),
                scaling: 0.5,
                speed: 1.0,
                weight: 1,
            },
            ExplosionParticle {
                particle: simple(ParticleType::Smoke),
                scaling: 1.0,
                speed: 1.0,
                weight: 3,
            },
        ]
    };
    let mut e = engine();
    e.explosion(&world, &explosion(40, kinds()));
    // The explosion's own at once, at its centre.
    let (own, _) = e.take_made();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].pos, [8.5, 75.0, 8.5]);
    // Its blocks' with the tick: one for each block broken (all of it is in air here).
    e.tick_explosions(&world);
    let (thrown, _) = e.take_made();
    assert_eq!(thrown.len(), 40);
    // Three in four are the heavier kind; within the radius, flying outwards.
    let smoke = thrown
        .iter()
        .filter(|p| {
            matches!(
                p.sprite,
                Sprite::Sheet {
                    set: ParticleType::Smoke,
                    ..
                }
            )
        })
        .count();
    assert!((22..=38).contains(&smoke), "{smoke}");
    for p in &thrown {
        let d = [p.pos[0] - 8.5, p.pos[1] - 75.0, p.pos[2] - 8.5];
        assert!(d.iter().map(|c| c * c).sum::<f64>().sqrt() <= 4.0 + 1e-6);
    }
    // Tracked for one tick only.
    e.tick_explosions(&world);
    assert_eq!(e.counts().1, 0);
    // No more than 512 a tick, however many blocks.
    e.explosion(&world, &explosion(5000, kinds()));
    e.take_made();
    e.tick_explosions(&world);
    assert_eq!(e.take_made().0.len(), 512);
    // None from inside the ground.
    let mut buried = explosion(200, kinds());
    buried.center = [5.5, 40.0, 5.5];
    e.explosion(&world, &buried);
    e.take_made();
    e.tick_explosions(&world);
    assert_eq!(e.counts().1, 0);
    // And only with all particles on.
    e.set_status(ParticleStatus::Decreased);
    e.explosion(&world, &explosion(40, kinds()));
    e.take_made();
    e.tick_explosions(&world);
    assert_eq!(e.counts().1, 0);
    // An explosion without block particles is not tracked.
    e.set_status(ParticleStatus::All);
    e.explosion(&world, &explosion(40, Vec::new()));
    e.take_made();
    e.tick_explosions(&world);
    assert_eq!(e.counts().1, 0);
}

#[test]
fn level_events_make_their_particles() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let count = |event: i32, data: i32| {
        let mut e = engine();
        e.level_event(&world, event, [8, 70, 8], data);
        let (made, seeds) = e.take_made();
        (made, seeds.len())
    };
    let sheet = |p: &Particle| match p.sprite {
        Sprite::Sheet { set, .. } => Some(set),
        _ => None,
    };
    // A splash potion: eight pieces of its bottle and a hundred of its colour.
    let (potion, _) = count(2002, 0x00FF_8000);
    assert_eq!(potion.len(), 108);
    assert!(potion[..8].iter().all(|p| p.sprite
        == Sprite::Item {
            item: Item::SplashPotion as i32,
            piece: match p.sprite {
                Sprite::Item { piece, .. } => piece,
                _ => [0.0; 2],
            }
        }));
    assert!(
        potion[8..]
            .iter()
            .all(|p| sheet(p) == Some(ParticleType::Effect))
    );
    // The colour, at three quarters of its brightness or more: red full, blue none.
    for p in &potion[8..] {
        assert!((0.74..=1.0).contains(&p.colour[0]), "{:?}", p.colour);
        assert!((p.colour[1] - p.colour[0] * 128.0 / 255.0).abs() < 0.01);
        assert_eq!(p.colour[2], 0.0);
    }
    let (instant, _) = count(2007, 0xFF_FFFF);
    assert!(
        instant[8..]
            .iter()
            .all(|p| sheet(p) == Some(ParticleType::InstantEffect))
    );
    // Smoke out of a dispenser's face, and over what burnt out.
    let (smoke, _) = count(2000, Direction::East.id().into());
    assert_eq!(smoke.len(), 10);
    assert!(
        smoke
            .iter()
            .all(|p| p.old[0] > 9.0 && sheet(p) == Some(ParticleType::Smoke))
    );
    assert_eq!(count(1501, 0).0.len(), 8);
    assert_eq!(count(1502, 0).0.len(), 5);
    assert_eq!(count(2009, 0).0.len(), 8);
    // Asked for, whether made or not.
    let heard = |event: i32| {
        let mut e = engine();
        e.listen_only();
        e.level_event(&world, event, [8, 70, 8], 0);
        e.heard().len()
    };
    assert_eq!(heard(2004), 40, "smoke and a flame, twenty times");
    assert_eq!(count(2008, 0).0.len(), 1);
    assert_eq!(
        heard(2003),
        8 + 80,
        "the eye's pieces and two rings of portals"
    );
    assert_eq!(count(3000, 0), (Vec::new(), 1));
    // Events that are only heard make none.
    assert_eq!(count(1000, 0).0.len(), 0);
    // A mace's smash on stone: a third of the count in a heap, two thirds in a ring.
    let mut e = engine();
    e.level_event(&world, 2013, [8, 63, 8], 30);
    assert_eq!(e.take_made().0.len(), 10 + 20);
}

#[test]
fn entities_shed_poofs_pieces_and_effects() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let spot = EntitySpot {
        position: [8.0, 66.0, 5.0],
        width: 0.6,
        height: 1.8,
        delta: [0.2, 0.0, -0.1],
    };
    let mut e = engine();
    e.death_poof(&world, spot);
    let (poofs, _) = e.take_made();
    assert_eq!(poofs.len(), 20);
    assert!(poofs.iter().all(|p| (p.pos[1] - 66.9).abs() < 1.6));
    // Eating: pieces of the item from before the mouth, of one looking south.
    let apple = ItemStack {
        item: Item::Apple as i32,
        count: 3,
        ..ItemStack::default()
    };
    e.item_pieces(&world, [8.0, 67.62, 5.0], (0.0, 0.0), &apple, 5);
    let (pieces, _) = e.take_made();
    assert_eq!(pieces.len(), 5);
    for p in &pieces {
        assert!(matches!(p.sprite, Sprite::Item { item, .. } if item == Item::Apple as i32));
        assert!((p.pos[2] - 5.6).abs() < 1e-6 && (67.62 - 0.9..=67.62 - 0.3).contains(&p.pos[1]));
    }
    // Looking east, they are to the east.
    e.item_pieces(&world, [8.0, 67.62, 5.0], (-90.0, 0.0), &apple, 1);
    let east = e.take_made().0;
    assert!((east[0].pos[0] - 8.6).abs() < 1e-3, "{:?}", east[0].pos);
    e.item_pieces(&world, [8.0, 67.62, 5.0], (0.0, 0.0), &ItemStack::EMPTY, 5);
    assert_eq!(e.counts().1, 0);
    // Running: a piece of the block run on, at the feet, thrown back and up.
    e.sprint(&world, spot, [8, 63, 5]);
    let (dust, _) = e.take_made();
    assert_eq!(dust.len(), 1);
    assert!(matches!(dust[0].sprite, Sprite::Block { state: STONE, .. }));
    assert_eq!(dust[0].pos[1], 66.1);
    assert!((dust[0].pos[0] - 8.0).abs() <= 0.3);
    // On air (a jump), none.
    e.sprint(&world, spot, [8, 90, 5]);
    assert_eq!(e.counts().1, 0);
    // Effects: one tick in four makes one, of any of the entity's colours; one in
    // fifteen for the invisible, a fifth of either for ambient ones.
    let colours = [0x80FF_0000u32 as i32, 0x8000_00FFu32 as i32].map(|c| Options {
        kind: ParticleType::EntityEffect,
        data: ParticleData::Colour(c),
    });
    let ticks = |ambient: bool, invisible: bool| {
        let mut e = engine();
        let mut made = Vec::new();
        for _ in 0..3000 {
            e.effect_tick(&world, spot, &colours, ambient, invisible);
            made.append(&mut e.take_made().0);
        }
        made
    };
    let plain = ticks(false, false);
    assert!((650..=850).contains(&plain.len()), "{}", plain.len());
    let red = plain.iter().filter(|p| p.colour[0] == 1.0).count();
    assert!(red > plain.len() / 3 && red < plain.len() * 2 / 3);
    assert!(plain.iter().all(|p| (65.9..67.9).contains(&p.old[1])));
    let unseen = ticks(false, true).len();
    assert!((140..=260).contains(&unseen), "{unseen}");
    let ambient = ticks(true, false).len();
    assert!((100..=200).contains(&ambient), "{ambient}");
    let mut e = engine();
    e.effect_tick(&world, spot, &[], false, false);
    assert_eq!(e.counts().1, 0);
}

#[test]
fn effect_particles_fade_in_and_hide_from_a_spyglass() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let mut world = world(&level, &blocks, &tags);
    let effect = Options {
        kind: ParticleType::EntityEffect,
        data: ParticleData::Colour(0x80FF_FFFFu32 as i32),
    };
    let at = [8.0, 67.0, 8.0];
    let mut e = engine();
    e.add(&world, &effect, at, [0.0; 3]);
    let mut seen = e.take_made().0.pop().unwrap();
    // Its alpha is the colour's from the start.
    assert_eq!(seen.alpha, 128.0 / 255.0);
    assert!(seen.record(&world).translucent);
    // Within three blocks of eyes behind a spyglass it is hidden from its first tick
    // on, and fades in again once they are away.
    world.scoping_eye = Some([8.0, 66.0, 8.0]);
    seen.tick(&world, &mut Vec::new());
    assert_eq!(seen.alpha, 0.0);
    world.scoping_eye = Some([8.0, 60.0, 8.0]);
    seen.tick(&world, &mut Vec::new());
    assert_eq!(seen.alpha, 0.05 * (128.0 / 255.0));
    // A potion's own particles made that near stay hidden: they have nothing to fade
    // in to (as vanilla's).
    world.scoping_eye = Some([8.0, 66.0, 8.0]);
    let potion = Options {
        kind: ParticleType::Effect,
        data: ParticleData::Spell {
            colour: -1,
            power: 1.0,
        },
    };
    e.add(&world, &potion, at, [0.0; 3]);
    let mut hidden = e.take_made().0.pop().unwrap();
    assert_eq!(hidden.alpha, 0.0);
    world.scoping_eye = None;
    hidden.tick(&world, &mut Vec::new());
    assert_eq!(hidden.alpha, 0.0);
}

#[test]
fn a_cloud_sinks_to_a_player_below_it() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let mut world = world(&level, &blocks, &tags);
    let mut free = Particle::cloud(5, [8.0, 68.0, 8.0], [0.0; 3], ParticleType::Cloud);
    let mut drawn = free.clone();
    free.tick(&world, &mut Vec::new());
    let player = |at: [f64; 3]| {
        (at[1] > 60.0).then_some(NearPlayer {
            y: 66.0,
            y_speed: -0.5,
        })
    };
    world.nearest_player = &player;
    drawn.tick(&world, &mut Vec::new());
    // A fifth of the way down to the player's feet, and its fall towards the player's.
    assert_eq!(drawn.pos[1], free.pos[1] + (66.0 - free.pos[1]) * 0.2);
    assert_eq!(drawn.vel[1], free.vel[1] + (-0.5 - free.vel[1]) * 0.2);
    assert_eq!(drawn.pos[0], free.pos[0]);
}

#[test]
fn particles_are_lit_by_the_block_they_are_in() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let at = |pos: [f64; 3]| {
        Particle::terrain(1, pos, [0.0; 3], STONE, [0; 3])
            .record(&world)
            .light
    };
    assert_eq!(at([5.5, 70.0, 5.5]), 7 << 4 | 13 << 20);
    assert_eq!(at([5.5, 85.0, 5.5]), 3 << 4 | 15 << 20);
    assert_eq!(at([5.5, 50.0, 5.5]), 11 << 20);
    // Where no chunk is: the open sky's.
    assert_eq!(at([-5.5, 70.0, 5.5]), FULL_SKY);
    // The kinds lit by nothing.
    let sweep = Particle::sweep(1, [5.5, 70.0, 5.5], 0.0, ParticleType::SweepAttack);
    assert_eq!(sweep.record(&world).light, FULL_BRIGHT);
    let record = sweep.record(&world);
    assert_eq!((record.grow, record.translucent), (None, false));
    assert_eq!(
        record.sprite,
        Sprite::Sheet {
            set: ParticleType::SweepAttack,
            pick: Pick::Aged {
                age: 0,
                lifetime: 4
            }
        }
    );
}
