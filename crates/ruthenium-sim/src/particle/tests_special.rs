//! This group's kinds against vanilla's own classes (the golden cases), and what the
//! golden cases cannot show.

use std::collections::HashMap;

use ruthenium_data::v26_3::registries::{Block, ParticleType};
use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};
use ruthenium_protocol::particle::{Particle as Options, ParticleData, PositionSource};

use super::super::super::engine::{FireworkBurst, NoRender, ParticleEngine};
use super::super::super::record::{Facing, ParticleRecord, Sprite, pack_colour};
use super::super::{NearPlayer, Particle, Spawned, World};
use super::{Special, SpecialSeed, Starter, golden};
use crate::blocks::{BlockTags, Blocks};
use crate::player::Env;
use crate::world::testing::light;
use crate::world::{ChunkPacket, Level};

const STONE: u32 = 1;

fn slab() -> u32 {
    Block::StoneSlab.default_state().id()
}

fn water() -> u32 {
    Block::Water.default_state().id()
}

/// Air, stone, a stone slab's lower half and still water, by their real state ids.
fn blocks() -> Blocks {
    let state = |shape: u32, fluid: u8| StatePhysics {
        shape,
        flags: 0,
        friction: 0.6,
        speed_factor: 1.0,
        jump_factor: 1.0,
        bounce: 0.0,
        fluid,
        sturdy: 0,
        offset: None,
        outline: shape,
        interaction_shape: 0,
        interaction: 0,
        destroy_time: 0.0,
        light_dampening: 0,
        light_emission: 0,
        light_shape: false,
        occlusion: [0; 6],
    };
    let cube = |top: f64, full: bool| ShapeData {
        coords: [vec![0.0, 1.0], vec![0.0, top], vec![0.0, 1.0]],
        full: vec![full],
    };
    let mut states = vec![state(0, 0); slab().max(water()) as usize + 1];
    states[STONE as usize] = state(1, 0);
    states[slab() as usize] = state(2, 0);
    states[water() as usize] = state(0, StatePhysics::FLUID_WATER | 8 << 4);
    Blocks::new(&BlockPhysics {
        shapes: vec![cube(1.0, false), cube(1.0, true), cube(0.5, true)],
        states,
    })
}

/// The golden tool's level, block by block: a stone in the corner of every section;
/// with a floor, stone up to y 63, four slabs on it in the middle, a wall from x 11 up
/// to y 69 and a pool of still water four deep at z below 7.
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
    } else if z < 7 && (64..68).contains(&y) {
        water()
    } else {
        0
    }
}

/// The level's one chunk as a chunk packet carries it.
fn chunk(floor: bool) -> Vec<u8> {
    let palette = [0, STONE, slab(), water()];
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
        data.extend([0, 0]);
    }
    data
}

/// One chunk at the origin, lit by height as the golden tool's level is.
fn level(floor: bool) -> Level {
    let mut level = Level::new(-64, 384);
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

fn world<'a>(
    level: &'a Level,
    blocks: &'a Blocks,
    tags: &'a BlockTags,
    entity_position: &'a dyn Fn(i32) -> Option<[f64; 3]>,
) -> World<'a> {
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
        entity_position,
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

struct Hash(u64, Vec<u32>);

impl Hash {
    fn word(&mut self, word: u32) {
        self.1.push(word);
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }

    /// A NaN is hashed as one value (Java's `doubleToLongBits`, as the golden tool
    /// hashes): its sign and payload are the processor's (x86 makes 0/0 negative, ARM
    /// positive), and a trail or vibration's last tick lerps by 1/0.
    fn double(&mut self, d: f64) {
        let bits = if d.is_nan() {
            f64::NAN.to_bits()
        } else {
            d.to_bits()
        };
        self.word(bits as u32);
        self.word((bits >> 32) as u32);
    }

    fn float(&mut self, f: f32) {
        self.word(if f.is_nan() {
            f32::NAN.to_bits()
        } else {
            f.to_bits()
        });
    }
}

/// The picture's place in its set of `pictures` (the golden tool's sets are of 8 or
/// 16), or -1 for a block's picture.
fn picture(sprite: Sprite, pictures: usize) -> u32 {
    match sprite {
        Sprite::Sheet { pick, .. } => pick.index(pictures) as u32,
        Sprite::SheetPiece { .. } => 0,
        _ => u32::MAX,
    }
}

/// Left, right, top and bottom of the picture drawn, the golden tool's pictures each
/// being the whole sheet.
fn uv(sprite: Sprite) -> [f32; 4] {
    match sprite {
        Sprite::SheetPiece {
            piece: [uo, vo], ..
        } => [(uo + 1.0) / 4.0, uo / 4.0, vo / 4.0, (vo + 1.0) / 4.0],
        _ => [0.0, 1.0, 0.0, 1.0],
    }
}

/// What `extract` leaves and draws `partial` (0 or 1) of the way into the tick: the
/// colour it leaves, the light, and each square.
fn hash_extract(h: &mut Hash, p: &Particle, records: &[ParticleRecord], light: u32, end: bool) {
    let partial = if end { 1.0 } else { 0.0 };
    for v in p.colour_at(partial) {
        h.float(v);
    }
    h.word(light);
    let camera = [8.0, 66.0, 8.0];
    for r in records {
        h.word(u32::from(r.translucent));
        for i in 0..3 {
            let at = r.old[i] + f64::from(partial) * (r.position[i] - r.old[i]);
            h.float((at - camera[i]) as f32);
        }
        // The size at either end as the record has it (the straight line between them
        // may lose a tiny one).
        h.float(match (r.grow, end) {
            (Some(_), _) => r.size_at(partial),
            (None, false) => r.size,
            (None, true) => r.size_end,
        });
        for v in uv(r.sprite) {
            h.float(v);
        }
        h.word(pack_colour(if end { r.colour_end } else { r.colour }));
        h.word(if end { r.light_end } else { r.light });
    }
    h.word(records.len() as u32);
}

/// A particle made for the engine (a firework's spark or flash).
fn hash_made(h: &mut Hash, p: &Particle) {
    for v in p.pos {
        h.double(v);
    }
    // As floats: a firework's sparks are thrown by bell curves, whose last bits are the
    // JVM's own.
    for v in p.vel {
        h.float(v as f32);
    }
    h.word(p.age as u32);
    h.word(p.lifetime as u32);
    h.float(p.quad_size);
    for v in p.colour.into_iter().chain([p.alpha]) {
        h.float(v);
    }
    h.word(picture(p.sprite, 16));
    if let super::Behaviour::Special(Special::Spark {
        trail,
        twinkle,
        fade,
    }) = p.behaviour
    {
        h.word(u32::from(trail));
        h.word(u32::from(twinkle));
        h.word(u32::from(fade.is_some()));
        for v in fade.unwrap_or([0.0; 3]) {
            h.float(v);
        }
    }
}

/// What a tick asked of the level (heard), of the engine (made) and of the sound engine.
fn hash_asked(h: &mut Hash, engine: &mut ParticleEngine, made: &[Particle]) {
    let heard = engine.heard();
    for (options, pos, vel) in &heard {
        h.word(options.kind as u32);
        let (a, b) = match options.data {
            ParticleData::GeyserBase {
                water_blocks,
                burst_impulse_base,
            } => (water_blocks as f32, burst_impulse_base),
            ParticleData::Geyser { water_blocks } => (water_blocks as f32, -1.0),
            _ => (-1.0, -1.0),
        };
        h.float(a);
        h.float(b);
        for v in pos.iter().chain(vel) {
            h.double(*v);
        }
    }
    h.word(heard.len() as u32);
    for p in made {
        hash_made(h, p);
    }
    h.word(made.len() as u32);
    let sounds = engine.take_sounds();
    for s in &sounds {
        let event = s.event.trim_start_matches("minecraft:");
        let index = SOUNDS.iter().position(|&e| e == event).unwrap();
        h.word(index as u32);
        for v in s.position {
            h.double(v);
        }
        h.float(20.0);
        h.float(s.pitch);
        h.word(1);
    }
    h.word(sounds.len() as u32);
}

const SOUNDS: [&str; 6] = [
    "entity.firework_rocket.blast",
    "entity.firework_rocket.blast_far",
    "entity.firework_rocket.large_blast",
    "entity.firework_rocket.large_blast_far",
    "entity.firework_rocket.twinkle",
    "entity.firework_rocket.twinkle_far",
];

fn simple(kind: ParticleType) -> Options {
    Options::simple(kind)
}

/// The same seed for every particle made, as the golden tool gives them.
fn force(engine: &mut ParticleEngine, seed: i64) {
    engine.force_seeds(&vec![seed; 4096]);
}

/// Every kind of this group goes, tick for tick and bit for bit, as vanilla's own
/// classes take it: made by its provider from known seeds, thrown some way or none, in
/// the open or over a floor with slabs, a wall and a pool; and what it makes and plays.
#[test]
fn seeded_special_particles_go_as_vanillas() {
    use ParticleType as T;
    let blocks = blocks();
    let tags = BlockTags::new();
    let levels = [level(false), level(true)];
    let nowhere = |_: i32| None;
    let mut cases = Cases(0x4B32_5061_7274_6963);
    let mut wrong = Vec::new();
    let mut rotations = HashMap::new();
    for (c, &(lived, hash)) in golden::CASES.iter().enumerate() {
        let kind = c % golden::KINDS;
        let seed = (i64::from(cases.next()) << 32) ^ i64::from(cases.next());
        let engine_seed = cases.next();
        let spell_seed = cases.next();
        let level_seed = cases.next();
        let floor = cases.below(3) != 0;
        let x = 6.0 + f64::from(cases.below(4000)) / 1000.0;
        let mut y = if floor { 64.02 } else { 80.0 } + f64::from(cases.below(2000)) / 1000.0;
        let mut z = 6.0 + f64::from(cases.below(4000)) / 1000.0;
        let z_water = 2.0 + f64::from(cases.below(5000)) / 1000.0;
        let y_cloud = 68.0 + f64::from(cases.below(1000)) / 1000.0;
        let mut vel = [0.0; 3];
        if cases.below(4) != 0 {
            for v in &mut vel {
                *v = f64::from(cases.below(2001) - 1000) / 1000.0 * 0.6;
            }
        }
        let colour = cases.next() ^ (cases.next() << 16);
        let colour2 = cases.next() ^ (cases.next() << 16);
        let amount = 0.25 + cases.below(4000) as f32 / 1000.0;
        let extra = cases.below(40);
        if matches!(kind, 31..=34 | 38) && floor {
            z = z_water;
        }
        if kind == 40 {
            z = z_water;
            y = y_cloud;
        }
        let mut bursts = Vec::new();
        let mut play_sound = false;
        if kind == 46 {
            for _ in 0..1 + cases.below(3) {
                let shape = cases.below(5);
                let colours = (0..cases.below(4))
                    .map(|_| cases.next() & 0xFF_FFFF)
                    .collect();
                let fade_colours = (0..cases.below(3))
                    .map(|_| cases.next() & 0xFF_FFFF)
                    .collect();
                let trail = cases.below(2) == 1;
                let twinkle = cases.below(2) == 1;
                bursts.push(FireworkBurst {
                    shape,
                    colours,
                    fade_colours,
                    trail,
                    twinkle,
                });
            }
            play_sound = cases.below(4) != 0;
        }
        let pos = [x, y, z];
        let level = &levels[usize::from(floor)];
        let world = world(level, &blocks, &tags, &nowhere);
        let mut engine = ParticleEngine::new(0);
        engine.seed_generators(
            i64::from(engine_seed),
            i64::from(spell_seed),
            i64::from(level_seed),
        );
        engine.listen_only();
        force(&mut engine, seed);
        let wb = 1 + extra % 4;
        let options = match kind {
            0 => simple(T::Infested),
            1 => simple(T::RaidOmen),
            2 => simple(T::Witch),
            3 => simple(T::Sneeze),
            4 => simple(T::Spit),
            5 => simple(T::SquidInk),
            6 => simple(T::GlowSquidInk),
            7 => simple(T::Glow),
            8 => simple(T::WaxOn),
            9 => simple(T::WaxOff),
            10 => simple(T::ElectricSpark),
            11 => simple(T::Scrape),
            12 => Options {
                kind: T::DragonBreath,
                data: ParticleData::Power(amount),
            },
            13 => Options {
                kind: T::DustColorTransition,
                data: ParticleData::DustTransition {
                    from: colour & 0xFF_FFFF,
                    to: colour2 & 0xFF_FFFF,
                    scale: amount,
                },
            },
            14 => simple(T::DustPlume),
            15 => simple(T::PauseMobGrowth),
            16 => simple(T::ResetMobGrowth),
            17 => simple(T::TrialSpawnerDetection),
            18 => Options {
                kind: T::SculkCharge,
                data: ParticleData::SculkCharge { roll: amount - 2.0 },
            },
            19 => simple(T::SculkChargePop),
            20 => Options {
                kind: T::Shriek,
                data: ParticleData::Shriek { delay: extra % 5 },
            },
            21 => simple(T::SonicBoom),
            22 => simple(T::Gust),
            23 => simple(T::SmallGust),
            24 => simple(T::GustEmitterLarge),
            25 => simple(T::GustEmitterSmall),
            26 => Options {
                kind: T::Vibration,
                data: ParticleData::Vibration {
                    destination: PositionSource::Block([
                        2 + extra % 9,
                        64 + extra % 7,
                        3 + extra % 5,
                    ]),
                    arrival_in_ticks: 1 + extra,
                },
            },
            27 => Options {
                kind: T::Trail,
                data: ParticleData::Trail {
                    target: [x + vel[0] * 10.0, y + 2.0, z - vel[2] * 10.0],
                    colour,
                    duration: 1 + extra,
                },
            },
            28 => Options {
                kind: T::BlockMarker,
                data: ParticleData::Block(STONE as i32),
            },
            29 => simple(T::Firework),
            30 => Options {
                kind: T::Flash,
                data: ParticleData::Colour(colour),
            },
            31 => simple(T::Bubble),
            32 => simple(T::BubblePop),
            33 => simple(T::BubbleColumnUp),
            34 => simple(T::CurrentDown),
            35 => simple(T::Fishing),
            36 => simple(T::Rain),
            37 => simple(T::Snowflake),
            38 => simple(T::SulfurBubbles),
            39 => simple(T::NoxiousGas),
            40 => simple(T::NoxiousGasCloud),
            41 => Options {
                kind: T::Geyser,
                data: ParticleData::Geyser { water_blocks: wb },
            },
            42 | 43 => Options {
                kind: if kind == 42 {
                    T::GeyserBase
                } else {
                    T::GeyserPoof
                },
                data: ParticleData::GeyserBase {
                    water_blocks: wb,
                    burst_impulse_base: if kind == 42 { 1.5 } else { 2.0 },
                },
            },
            44 => Options {
                kind: T::GeyserPlume,
                data: ParticleData::Geyser { water_blocks: wb },
            },
            45 => simple(T::SulfurCubeGoo),
            _ => simple(T::Firework),
        };
        let mut h = Hash(0xcbf2_9ce4_8422_2325, Vec::new());
        let print = std::env::var("GOLDEN_CASE")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            == Some(c);
        let dump = |h: &mut Hash, tick: i32| {
            if print {
                let words: Vec<String> = h.1.iter().map(|w| format!("{w:08x}")).collect();
                println!("tick {tick}: {} ", words.join(" "));
            }
            h.1.clear();
        };
        let mut alive = 0;
        let unseen = matches!(kind, 24 | 25 | 40 | 41 | 46);
        if unseen {
            let mut seed_particle = if kind == 46 {
                let starter =
                    Starter::new(engine.next_particle_seed(), pos, vel, bursts, play_sound);
                SpecialSeed::Fireworks(Box::new(starter))
            } else {
                engine.create(&world, &options, pos, vel);
                let Some(NoRender::Special(s)) = engine.take_made().1.pop() else {
                    panic!("case {c}: an emitter");
                };
                *s
            };
            for tick in 0..=golden::TICKS {
                if tick > 0 {
                    force(&mut engine, seed);
                    seed_particle.tick(&mut engine, &world);
                }
                let made = engine.take_made().0;
                hash_asked(&mut h, &mut engine, &made);
                h.word(u32::from(seed_particle.removed()));
                dump(&mut h, tick);
                if seed_particle.removed() {
                    break;
                }
                alive = tick;
            }
        } else {
            engine.create(&world, &options, pos, vel);
            let mut p = engine.take_made().0.pop().expect("a particle");
            let pictures = if matches!(kind, 21 | 29) { 16 } else { 8 };
            let mut records = Vec::new();
            for tick in 0..=golden::TICKS {
                let mut spawn = Vec::new();
                if tick > 0 {
                    p.tick(&world, &mut spawn);
                }
                for v in p.pos.into_iter().chain(p.old).chain(p.vel) {
                    h.double(v);
                }
                h.word(p.age as u32);
                h.word(p.lifetime as u32);
                h.float(p.o_roll);
                h.float(p.roll);
                // The size half way the kind's own way (the renderer takes the straight
                // line between the tick's two ends).
                let record = p.record(&world);
                for partial in [0.0, 0.5, 1.0] {
                    let grows = record.grow.is_some();
                    h.float(if grows {
                        record.size_at(partial)
                    } else {
                        p.size_at(partial)
                    });
                }
                h.word(picture(p.sprite, pictures));
                if let super::Behaviour::Special(Special::Vibration { rot, pitch, .. }) =
                    p.behaviour
                {
                    for v in [rot[0], rot[1], pitch[0], pitch[1]] {
                        h.float(v);
                    }
                }
                records.clear();
                p.records(&world, &mut records);
                hash_extract(&mut h, &p, &records, record.light, false);
                hash_extract(&mut h, &p, &records, record.light_end, true);
                if matches!(kind, 20 | 26) && tick < 12 {
                    for (i, r) in records.iter().enumerate() {
                        if let Facing::Fixed { rotation } = r.facing {
                            rotations.insert((c, tick, 0, i), rotation[0]);
                            rotations.insert((c, tick, 1, i), rotation[1]);
                        }
                    }
                }
                let made: Vec<Particle> = spawn
                    .into_iter()
                    .map(|s| match s {
                        Spawned::Seeded(made) => made.make(seed),
                        other => panic!("case {c}: asked for {other:?}"),
                    })
                    .collect();
                hash_asked(&mut h, &mut engine, &made);
                h.word(u32::from(p.removed));
                dump(&mut h, tick);
                if p.removed {
                    break;
                }
                alive = tick;
            }
        }
        if (alive, h.0) != (lived, hash) {
            wrong.push((c, kind, alive, lived));
        }
    }
    let mut kinds: Vec<usize> = wrong.iter().map(|w| w.1).collect();
    kinds.dedup();
    kinds.sort_unstable();
    kinds.dedup();
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ, of kinds {kinds:?}; the first (case, kind, lived, vanilla's): {:?}",
        wrong.len(),
        golden::CASES.len(),
        &wrong[..wrong.len().min(12)]
    );
    // The squares the kinds that turn their own are turned as vanilla's, within what
    // JOML's sines and ours may differ by.
    for &(c, tick, partial, i, q) in golden::ROTATIONS.iter() {
        let ours = rotations
            .get(&(c, tick, partial, i))
            .unwrap_or_else(|| panic!("case {c} tick {tick}: no square {i}"));
        for k in 0..4 {
            assert!(
                (ours[k] - q[k]).abs() < 2.0e-6 || ours[k].is_nan() && q[k].is_nan(),
                "case {c} tick {tick} partial {partial} square {i}: {ours:?} against {q:?}"
            );
        }
    }
    assert!(golden::ROTATIONS.len() > 100);
}

/// A vibration to an entity flies to it, a block and a half above its feet as asked,
/// and on to where it was last seen once it is gone; one to an entity never found goes
/// at once.
#[test]
fn a_vibration_flies_to_an_entity_and_on_to_where_it_was_last_seen() {
    use std::cell::Cell;
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(false));
    let here = Cell::new(Some([10.0, 80.0, 8.0]));
    let entity = |id: i32| if id == 5 { here.get() } else { None };
    let world = world(&level, &blocks, &tags, &entity);
    let mut engine = ParticleEngine::new(3);
    let to = |id| Options {
        kind: ParticleType::Vibration,
        data: ParticleData::Vibration {
            destination: PositionSource::Entity { id, y_offset: 1.5 },
            arrival_in_ticks: 4,
        },
    };
    engine.create(&world, &to(5), [6.0, 80.0, 8.0], [0.0; 3]);
    engine.create(&world, &to(6), [6.0, 80.0, 8.0], [0.0; 3]);
    let mut made = engine.take_made().0;
    let mut lost = made.pop().unwrap();
    let mut p = made.pop().unwrap();
    lost.tick(&world, &mut Vec::new());
    assert!(lost.removed, "nothing to fly to");
    // A third of the way, then half of what is left, to where the entity is now.
    let lerp = |a: f64, from: f64, to: f64| from + a * (to - from);
    p.tick(&world, &mut Vec::new());
    let first = [lerp(1.0 / 3.0, 6.0, 10.0), lerp(1.0 / 3.0, 80.0, 81.5), 8.0];
    assert_eq!(p.pos, first);
    let mut records = Vec::new();
    p.records(&world, &mut records);
    assert_eq!(records.len(), 2, "two sides");
    here.set(Some([12.0, 80.0, 8.0]));
    p.tick(&world, &mut Vec::new());
    assert_eq!(
        p.pos,
        [lerp(0.5, first[0], 12.0), lerp(0.5, first[1], 81.5), 8.0]
    );
    here.set(None);
    p.tick(&world, &mut Vec::new());
    assert_eq!(p.pos, [12.0, 81.5, 8.0], "to where it was last seen");
    // Vanilla's last step is one over nothing left: nowhere, then gone.
    p.tick(&world, &mut Vec::new());
    assert!(p.pos[0].is_nan() && !p.removed);
    p.tick(&world, &mut Vec::new());
    assert!(p.removed);
}

/// A rocket's starter explodes into sparks and a flash in the engine's tick and is
/// heard, once a blast and later a twinkle; a silent one is not heard; one without
/// explosions puffs two to four poofs.
#[test]
fn fireworks_explode_and_are_heard() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(false));
    let nowhere = |_: i32| None;
    let world = world(&level, &blocks, &tags, &nowhere);
    let burst = FireworkBurst {
        shape: 0,
        colours: vec![0xFF_0000],
        fade_colours: vec![],
        trail: false,
        twinkle: true,
    };
    let mut engine = ParticleEngine::new(5);
    engine.create_fireworks(
        &world,
        [8.0, 76.0, 8.0],
        [0.0; 3],
        std::slice::from_ref(&burst),
    );
    let mut heard = Vec::new();
    for _ in 0..30 {
        engine.tick(&world, &|_| None);
        heard.extend(engine.take_sounds().into_iter().map(|s| s.event));
    }
    assert_eq!(
        heard,
        [
            "minecraft:entity.firework_rocket.blast",
            "minecraft:entity.firework_rocket.twinkle"
        ]
    );
    let sparks = engine
        .quads()
        .iter()
        .filter(|p| {
            matches!(
                p.behaviour,
                super::Behaviour::Special(Special::Spark { .. })
            )
        })
        .count();
    // A small ball: the 98 sparks on a cube's outside, two either way.
    assert_eq!(sparks, 98);
    assert!(engine.quads().iter().all(|p| p.colour == [1.0, 0.0, 0.0]
        || !matches!(
            p.behaviour,
            super::Behaviour::Special(Special::Spark { .. })
        )));

    let mut silent = ParticleEngine::new(5);
    silent.create_fireworks_with(&world, [8.0, 76.0, 8.0], [0.0; 3], &[burst], false);
    for _ in 0..30 {
        silent.tick(&world, &|_| None);
    }
    assert!(silent.take_sounds().is_empty());

    let mut puff = ParticleEngine::new(5);
    puff.create_fireworks(&world, [8.0, 76.0, 8.0], [0.0; 3], &[]);
    let poofs = puff.take_made().0;
    assert!((2..=4).contains(&poofs.len()), "{} poofs", poofs.len());
}
