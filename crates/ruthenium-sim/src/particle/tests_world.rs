//! The ambient and world kinds of particle against vanilla's own classes
//! ([`super::golden_world`]: the game's particle classes run headless with known seeds in a
//! level with pools of water and lava), and their engine's rules.

use ruthenium_data::v26_3::registries::{Block, ParticleType};
use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::engine::{EntitySpot, ParticleEngine};
use super::golden_world as golden;
use super::piece::{NearPlayer, Particle, Spawned, World};
use super::record::{Sprite, pack_colour};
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

/// Water four eighths high, flowing.
fn flowing_water() -> u32 {
    let state = Block::Water.default_state().with("level", "4");
    state.expect("a water level").id()
}

fn lava() -> u32 {
    Block::Lava.default_state().id()
}

/// Air, stone, a stone slab's lower half, water (a source and flowing) and a lava source
/// (which gives off light), by their real state ids.
fn blocks() -> Blocks {
    let state = |shape: u32, fluid: u8, light_emission: u8| StatePhysics {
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
        light_emission,
        light_shape: false,
        occlusion: [0; 6],
    };
    let cube = |top: f64, full: bool| ShapeData {
        coords: [vec![0.0, 1.0], vec![0.0, top], vec![0.0, 1.0]],
        full: vec![full],
    };
    let last = [slab(), water(), flowing_water(), lava()].into_iter().max();
    let mut states = vec![state(0, 0, 0); last.unwrap() as usize + 1];
    states[STONE as usize] = state(1, 0, 0);
    states[slab() as usize] = state(2, 0, 0);
    states[water() as usize] = state(0, StatePhysics::FLUID_WATER | 8 << 4, 0);
    let flowing = StatePhysics::FLUID_FLOWING_WATER | 4 << 4;
    states[flowing_water() as usize] = state(0, flowing, 0);
    states[lava() as usize] = state(0, StatePhysics::FLUID_LAVA | 8 << 4, 15);
    Blocks::new(&BlockPhysics {
        shapes: vec![cube(1.0, false), cube(1.0, true), cube(0.5, true)],
        states,
    })
}

/// The golden tool's level, block by block: a stone in the corner of every section;
/// with a floor, stone up to y 63, four slabs on it in the middle, pools a block deep
/// along three edges (water at x 6, flowing water at x 10, lava at z 6) and a wall from
/// x 11 up to y 69.
fn block_at(floor: bool, x: i32, y: i32, z: i32) -> u32 {
    if x == 0 && z == 0 && y & 15 == 0 {
        STONE
    } else if !floor {
        0
    } else if y <= 63 {
        STONE
    } else if y == 64 && (7..9).contains(&x) && (7..9).contains(&z) {
        slab()
    } else if y == 64 && x == 6 && (6..10).contains(&z) {
        water()
    } else if y == 64 && x == 10 && (6..10).contains(&z) {
        flowing_water()
    } else if y == 64 && z == 6 && (7..10).contains(&x) {
        lava()
    } else if x >= 11 && y < 70 {
        STONE
    } else {
        0
    }
}

/// The level's one chunk as a chunk packet carries it.
fn chunk(floor: bool) -> Vec<u8> {
    let palette = [0, STONE, slab(), water(), flowing_water(), lava()];
    let mut data = Vec::new();
    for section in 0..24 {
        let mut longs = [0u64; 256];
        let (mut solid, mut fluids) = (0i16, 0i16);
        for i in 0..4096 {
            let (x, z, y) = (i & 15, i >> 4 & 15, i >> 8);
            let state = block_at(floor, x, section * 16 - 64 + y, z);
            let index = palette.iter().position(|&p| p == state).unwrap() as u64;
            solid += i16::from(state != 0);
            fluids += i16::from(index >= 3);
            longs[i as usize / 16] |= index << (i % 16 * 4);
        }
        data.extend(solid.to_be_bytes());
        data.extend(fluids.to_be_bytes());
        data.push(4);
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

/// The golden tool's level: one chunk at the origin, lit by height (sky 11 from y 48,
/// 13 and block light 7 from 64, 15 and 3 from 80 to 95; else the open sky's).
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

/// An FNV-1a hash, the words it took kept while a case is printed; `loose` takes doubles
/// as floats (a swirling leaf's: its sway is HotSpot's `Math.sin` and `Math.cos`,
/// whose last bit is not every library's).
struct Hash(u64, Option<Vec<u32>>, bool);

impl Hash {
    fn word(&mut self, word: u32) {
        if let Some(words) = &mut self.1 {
            words.push(word);
        }
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }

    fn double(&mut self, d: f64) {
        if self.2 {
            self.float(d as f32);
            return;
        }
        let bits = d.to_bits();
        self.word(bits as u32);
        self.word((bits >> 32) as u32);
    }

    fn float(&mut self, f: f32) {
        self.word(f.to_bits());
    }
}

/// The golden tool's kinds, in its order.
const KINDS: [ParticleType; golden::KINDS] = {
    use ParticleType as T;
    [
        T::Flame,
        T::SmallFlame,
        T::Lava,
        T::DrippingLava,
        T::FallingLava,
        T::LandingLava,
        T::DrippingWater,
        T::FallingWater,
        T::DrippingHoney,
        T::FallingHoney,
        T::LandingHoney,
        T::FallingNectar,
        T::FallingSporeBlossom,
        T::DrippingObsidianTear,
        T::FallingObsidianTear,
        T::LandingObsidianTear,
        T::DrippingDripstoneWater,
        T::FallingDripstoneWater,
        T::DrippingDripstoneLava,
        T::FallingDripstoneLava,
        T::FallingDust,
        T::Ash,
        T::WhiteAsh,
        T::Underwater,
        T::SporeBlossomAir,
        T::WarpedSpore,
        T::Mycelium,
        T::HappyVillager,
        T::Composter,
        T::Dolphin,
        T::EggCrack,
        T::Note,
        T::Heart,
        T::AngryVillager,
        T::Portal,
        T::ReversePortal,
        T::Enchant,
        T::Nautilus,
        T::VaultConnection,
        T::OminousSpawning,
        T::EndRod,
        T::Soul,
        T::SculkSoul,
        T::CherryLeaves,
        T::PaleOakLeaves,
        T::TintedLeaves,
        T::Firefly,
        T::CampfireCosySmoke,
        T::CampfireSignalSmoke,
        T::WhiteSmoke,
    ]
};

/// The blocks of the golden tool's falling dust, in its order.
const DUSTS: [Block; 12] = [
    Block::Sand,
    Block::RedSand,
    Block::Gravel,
    Block::DamagedAnvil,
    Block::WhiteConcretePowder,
    Block::LimeConcretePowder,
    Block::Anvil,
    Block::DragonEgg,
    Block::SuspiciousSand,
    Block::SuspiciousGravel,
    Block::Air,
    Block::Barrier,
];

/// Every kind of the world goes, tick for tick and bit for bit, as vanilla's own
/// classes take it: made by its provider from a known seed, thrown some way or none, in
/// the open or over a floor with slabs, pools and a wall; drawn the same at the tick's
/// start, middle and end; asking for the same particles and sounds.
#[test]
fn seeded_world_particles_go_as_vanillas() {
    let blocks = blocks();
    let tags = BlockTags::new();
    let levels = [level(false), level(true)];
    let mut cases = Cases(0x576F_726C_6450_6172);
    let mut wrong = Vec::new();
    let (mut landed, mut spawned, mut heard) = (0, 0, 0);
    for (c, &(lived, hash)) in golden::CASES.iter().enumerate() {
        let kind = KINDS[c % golden::KINDS];
        let seed = (i64::from(cases.next()) << 32) ^ i64::from(cases.next());
        let engine_seed = cases.next();
        let level_seed = cases.next();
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
        let dust = DUSTS[cases.below(DUSTS.len() as i32) as usize];
        let pos = [x, y, z];
        let world = world(&levels[usize::from(floor)], &blocks, &tags);
        let mut engine = ParticleEngine::new(0);
        engine.seed_generators(i64::from(engine_seed), 0, i64::from(level_seed));
        engine.force_seeds(&[seed]);
        let data = match kind {
            ParticleType::FallingDust => ParticleData::Block(dust.default_state().id() as i32),
            ParticleType::TintedLeaves => ParticleData::Colour(colour),
            _ => ParticleData::None,
        };
        engine.create(&world, &Options { kind, data }, pos, vel);
        let printing = std::env::var("GOLDEN_CASE").ok() == Some(c.to_string());
        let swirls = matches!(
            kind,
            ParticleType::PaleOakLeaves | ParticleType::TintedLeaves
        );
        let mut h = Hash(0xcbf2_9ce4_8422_2325, printing.then(Vec::new), swirls);
        let mut alive = -1;
        match engine.take_made().0.pop() {
            None => h.word(u32::MAX),
            Some(mut p) => {
                let mut spawn = Vec::new();
                for tick in 0..=golden::TICKS {
                    spawn.clear();
                    if tick > 0 {
                        p.tick(&world, &mut spawn);
                    }
                    hash_tick(&mut h, &p, &world, &spawn);
                    if let Some(words) = &mut h.1 {
                        let line: Vec<String> = words.iter().map(|w| format!("{w:08x}")).collect();
                        eprintln!("tick {tick}: {}", line.join(" "));
                        words.clear();
                    }
                    spawned += spawn
                        .iter()
                        .filter(|s| matches!(s, Spawned::Add { .. }))
                        .count();
                    heard += spawn
                        .iter()
                        .filter(|s| matches!(s, Spawned::Sound { .. }))
                        .count();
                    if p.removed {
                        break;
                    }
                    alive = tick;
                }
                if floor && p.on_ground_now() {
                    landed += 1;
                }
            }
        }
        // A falling leaf flows and sways by the system library's `pow`, `cos` and `sin`
        // (as vanilla's by HotSpot's), whose last bit is the platform's: the golden was
        // made on x86-64 Linux, where glibc's agree with HotSpot's, so elsewhere only a
        // leaf's lifetime is held to it.
        let bit_exact = cfg!(all(target_arch = "x86_64", target_os = "linux"))
            || !matches!(
                kind,
                ParticleType::CherryLeaves
                    | ParticleType::PaleOakLeaves
                    | ParticleType::TintedLeaves
            );
        if alive != lived || (bit_exact && h.0 != hash) {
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
    // The cases reach what they are there for: drops and leaves that land, the
    // particles and sounds ticks make.
    assert!(landed > 40, "only {landed} particles met the floor");
    assert!(
        spawned > 50 && heard > 3,
        "{spawned} particles, {heard} sounds made"
    );
}

/// What the golden tool hashes of a tick: what the tick left, and what `extract` draws.
fn hash_tick(h: &mut Hash, p: &Particle, world: &World<'_>, spawn: &[Spawned]) {
    for v in p.pos.into_iter().chain(p.old).chain(p.vel) {
        h.double(v);
    }
    h.word(p.age as u32);
    h.word(p.lifetime as u32);
    for v in p.colour.into_iter().chain([p.roll, p.o_roll]) {
        h.float(v);
    }
    let record = p.record(world);
    let Sprite::Sheet { pick, .. } = record.sprite else {
        panic!("a sheet's picture");
    };
    h.word(pick.index(8) as u32);
    // `getQuadSize`: as the renderer grows the kinds that grow, else the kind's own.
    let size = |partial: f32| match record.grow {
        Some(_) => record.size_at(partial),
        None => p.size_at(partial),
    };
    h.float(size(0.0));
    h.word(pack_colour(record.colour));
    h.word(record.light);
    h.float(size(0.5));
    h.float(size(1.0));
    h.word(pack_colour(record.colour_end));
    h.word(record.light_end);
    h.word(u32::from(record.translucent));
    h.float(record.colour_end[3]);
    let mut added = 0;
    for s in spawn {
        if let Spawned::Add { particle, pos, vel } = s {
            h.double(f64::from(particle.kind.id()));
            for v in pos.iter().chain(vel) {
                h.double(*v);
            }
            added += 1;
        }
    }
    h.word(added);
    let mut sounds = 0;
    for s in spawn {
        if let Spawned::Sound { event, volume, .. } = s {
            h.float(*volume);
            h.float(event.id() as f32);
            sounds += 2;
        }
    }
    h.word(sounds);
    h.word(u32::from(p.removed));
}

impl Particle {
    /// On the ground after its last move (tests).
    fn on_ground_now(&self) -> bool {
        self.on_ground || self.pos[1] < 65.0 && self.vel[1] == 0.0
    }
}

fn no_entities(_: i32) -> Option<EntitySpot> {
    None
}

fn simple(kind: ParticleType) -> Options {
    Options::simple(kind)
}

/// Every kind of the world has its provider: each makes a particle that shows a picture
/// of its own kind, but falling dust of a block that is not drawn.
#[test]
fn every_world_kind_is_made() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(3);
    let mut made = 0;
    for &kind in ParticleType::ALL {
        if !super::kinds_world::is_world_kind(kind) {
            continue;
        }
        let data = match kind {
            ParticleType::FallingDust => {
                ParticleData::Block(Block::Sand.default_state().id() as i32)
            }
            ParticleType::TintedLeaves => ParticleData::Colour(0x80FF_8000u32 as i32),
            _ => ParticleData::None,
        };
        e.create(
            &world,
            &Options { kind, data },
            [8.5, 70.0, 8.5],
            [0.0, 0.1, 0.0],
        );
        let p = e
            .take_made()
            .0
            .pop()
            .unwrap_or_else(|| panic!("{kind:?} made"));
        let Sprite::Sheet { set, .. } = p.sprite else {
            panic!("{kind:?} shows a sheet's picture");
        };
        assert_eq!(set, kind);
        made += 1;
    }
    assert_eq!(made, 56);
    // Tinted leaves take the colour asked for, not its alpha.
    let leaves = Options {
        kind: ParticleType::TintedLeaves,
        data: ParticleData::Colour(0x80FF_8000u32 as i32),
    };
    e.create(&world, &leaves, [8.5, 70.0, 8.5], [0.0; 3]);
    let p = e.take_made().0.pop().unwrap();
    assert_eq!(p.colour, [1.0, 128.0 / 255.0, 0.0]);
    // A barrier's dust is not made; air's is black.
    let dust = |block: Block| Options {
        kind: ParticleType::FallingDust,
        data: ParticleData::Block(block.default_state().id() as i32),
    };
    e.create(&world, &dust(Block::Barrier), [8.5, 70.0, 8.5], [0.0; 3]);
    e.create(&world, &dust(Block::Water), [8.5, 70.0, 8.5], [0.0; 3]);
    assert!(e.take_made().0.is_empty());
    e.create(&world, &dust(Block::CaveAir), [8.5, 70.0, 8.5], [0.0; 3]);
    assert_eq!(e.take_made().0.pop().unwrap().colour, [0.0; 3]);
}

/// `SuspendedParticle.CrimsonSporeProvider`: a spore that hardly drifts, by three bell
/// curves of the engine's generator, then a picture by it. (Not among the golden cases:
/// a bell curve's last bit is the JVM's own.)
#[test]
fn a_crimson_spore_drifts_by_bell_curves() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(0);
    e.seed_generators(29, 0, 0);
    e.force_seeds(&[77]);
    e.create(
        &world,
        &simple(ParticleType::CrimsonSpore),
        [8.5, 70.0, 8.5],
        [0.0; 3],
    );
    let p = e.take_made().0.pop().unwrap();
    let mut r = ruthenium_javamath::random::LegacyRandom::new(29);
    let bells = [r.next_gaussian(), r.next_gaussian(), r.next_gaussian()];
    let picture = r.next(31);
    assert!(matches!(
        p.sprite,
        Sprite::Sheet { pick: super::record::Pick::Drawn(bits), .. } if bits == picture
    ));
    assert_eq!(p.colour, [0.9, 0.4, 0.5]);
    assert_eq!(p.pos, [8.5, 70.0 - 0.125, 8.5]);
    // Thrown (`Particle(level, x, y, z, xa, ya, za)`, by its own generator) the way the
    // bell curves say.
    let xa = bells[0] * 9.999_999_974_752_427E-7;
    let ya = bells[1] * 9.999_999_747_378_752E-5;
    let za = bells[2] * 9.999_999_974_752_427E-7;
    let thrown = Particle::suspended_for_test(77, [8.5, 70.0, 8.5], [xa, ya, za]);
    assert_eq!(p.vel, thrown.vel);
    assert_eq!(p.lifetime, thrown.lifetime);
}

/// `ParticleLimit.SPORE_BLOSSOM`: a thousand of a spore blossom's spores at most, waiting
/// or kept; those that go make room.
#[test]
fn spore_blossoms_spores_are_limited() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(5);
    let spore = simple(ParticleType::SporeBlossomAir);
    for _ in 0..1200 {
        e.create(&world, &spore, [8.5, 75.0, 8.5], [0.0; 3]);
    }
    assert_eq!(e.counts().1, 1000, "a thousand wait");
    // Other kinds are not limited by them.
    e.create(
        &world,
        &simple(ParticleType::Underwater),
        [8.5, 75.0, 8.5],
        [0.0; 3],
    );
    assert_eq!(e.counts().1, 1001);
    e.tick(&world, &no_entities);
    assert_eq!(e.counts().0, 1001);
    e.create(&world, &spore, [8.5, 75.0, 8.5], [0.0; 3]);
    assert_eq!(e.counts().1, 0, "still a thousand kept");
    // They live 500 to 1000 ticks: once all are gone, as many can come again.
    for _ in 0..1001 {
        e.tick(&world, &no_entities);
    }
    assert_eq!(e.counts().0, 0);
    for _ in 0..1200 {
        e.create(&world, &spore, [8.5, 75.0, 8.5], [0.0; 3]);
    }
    assert_eq!(e.counts().1, 1000);
    e.clear();
    e.create(&world, &spore, [8.5, 75.0, 8.5], [0.0; 3]);
    assert_eq!(e.counts().1, 1, "a new level counts anew");
}

/// A drop hangs under a pointed dripstone, falls, and lands on the floor as a splash with
/// a drip's sound: each stage made by the one before through the engine.
#[test]
fn a_drop_hangs_falls_and_lands_through_the_engine() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(9);
    e.listen();
    let drop = simple(ParticleType::DrippingDripstoneWater);
    e.add(&world, &drop, [8.5, 67.9, 5.5], [0.0; 3]);
    let mut seen = Vec::new();
    let mut sounds = Vec::new();
    for _ in 0..120 {
        e.tick(&world, &no_entities);
        for (options, _, _) in e.heard() {
            seen.push(options.kind);
        }
        sounds.extend(e.take_world_sounds());
    }
    use ParticleType as T;
    assert_eq!(
        seen,
        [
            T::DrippingDripstoneWater,
            T::FallingDripstoneWater,
            T::Splash
        ]
    );
    assert_eq!(sounds.len(), 1, "{sounds:?}");
    let (event, volume, pos) = sounds[0];
    assert_eq!(
        event,
        ruthenium_data::v26_3::registries::SoundEvent::BlockPointedDripstoneDripWater
    );
    assert!((0.3..1.0).contains(&volume));
    assert_eq!(pos[1], 64.0, "on the floor");
    // A drop of water into a pool of water is gone without a splash.
    let mut e = ParticleEngine::new(9);
    e.listen();
    e.add(&world, &simple(T::FallingWater), [6.5, 66.0, 7.5], [0.0; 3]);
    for _ in 0..60 {
        e.tick(&world, &no_entities);
    }
    let kinds: Vec<_> = e.heard().into_iter().map(|h| h.0.kind).collect();
    assert_eq!(kinds, [T::FallingWater]);
    assert_eq!(e.counts(), (0, 0, 0));
}

/// `FireflyParticle`: at the end of its life a firefly fades out, its picture over the
/// last three tenths and its glow over the last tenth. (It lives longer than the golden
/// cases run.)
#[test]
fn a_firefly_fades_out_at_the_end_of_its_life() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(6);
    e.create(
        &world,
        &simple(ParticleType::Firefly),
        [8.5, 75.0, 8.5],
        [0.0; 3],
    );
    let mut p = e.take_made().0.pop().unwrap();
    let lifetime = p.lifetime;
    assert!((200..=300).contains(&lifetime));
    p.age = lifetime - 12;
    p.tick(&world, &mut Vec::new());
    assert!(!p.removed);
    let progress = (lifetime - 11) as f32 / lifetime as f32;
    assert_eq!(p.alpha, (1.0 - progress) / 0.3);
    let record = p.record(&world);
    assert_eq!(
        record.light,
        (255.0 * ((1.0 - progress) / 0.1)) as i32 as u32
    );
    assert!(record.light < 255 && record.light > 0);
    // Midway it is whole, and its glow too.
    p.age = lifetime / 2;
    p.tick(&world, &mut Vec::new());
    assert_eq!(p.alpha, 1.0);
    assert_eq!(p.record(&world).light, 255);
}

/// Lava sparks smoke as they fall, less as they age: the smoke is the engine's own kind.
#[test]
fn lava_smokes() {
    let (blocks, tags, level) = (blocks(), BlockTags::new(), level(true));
    let world = world(&level, &blocks, &tags);
    let mut e = ParticleEngine::new(4);
    e.listen();
    for _ in 0..10 {
        e.add(
            &world,
            &simple(ParticleType::Lava),
            [8.5, 66.0, 8.5],
            [0.0; 3],
        );
    }
    e.tick(&world, &no_entities);
    e.tick(&world, &no_entities);
    let smoke = e
        .heard()
        .iter()
        .filter(|h| h.0.kind == ParticleType::Smoke)
        .count();
    assert!(smoke > 3, "{smoke} smoke");
}
