//! The level's own particles against vanilla's (`golden_ambient`: 26.3's
//! `ClientLevel.doAnimateTick` run headless in a made-up box of blocks with known
//! seeds), and the rules the golden cases don't reach.

use ruthenium_data::v26_3::registries::{Block, ParticleType};
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::ambient::{Ambient, AnimateTick, Around, biome_particles_of};
use super::ambient_entities::{EntityTick, PlayerAt};
use super::engine::ParticleEngine;
use super::golden_ambient as golden;
use super::golden_entities;
use super::piece::{NearPlayer, World};
use crate::block::state;
use crate::block::testing::Fixture;
use crate::environment::Environment;
use crate::player::Env;
use crate::weather::Sky;

/// The blocks under test, as the golden tool has them.
const SUBJECTS: [&str; 73] = [
    "minecraft:candle[candles=1,lit=true]",
    "minecraft:candle[candles=2,lit=true]",
    "minecraft:white_candle[candles=3,lit=true]",
    "minecraft:candle[candles=4,lit=true]",
    "minecraft:candle_cake[lit=true]",
    "minecraft:creaking_heart",
    "minecraft:ender_chest",
    "minecraft:oak_leaves",
    "minecraft:cherry_leaves",
    "minecraft:pale_oak_leaves",
    "minecraft:azalea_leaves",
    "minecraft:birch_leaves",
    "minecraft:spruce_leaves",
    "minecraft:mangrove_leaves",
    "minecraft:red_poplar_leaves",
    "minecraft:yellow_poplar_leaves",
    "minecraft:bubble_column[drag=true]",
    "minecraft:bubble_column[drag=false]",
    "minecraft:beehive[honey_level=5]",
    "minecraft:bee_nest[honey_level=5]",
    "minecraft:nether_portal[axis=x]",
    "minecraft:nether_portal[axis=z]",
    "minecraft:suspicious_sand",
    "minecraft:crying_obsidian",
    "minecraft:sand",
    "minecraft:red_sand",
    "minecraft:gravel",
    "minecraft:mycelium",
    "minecraft:furnace[lit=true,facing=east]",
    "minecraft:blast_furnace[lit=true,facing=north]",
    "minecraft:smoker[lit=true]",
    "minecraft:brewing_stand",
    "minecraft:torch",
    "minecraft:soul_torch",
    "minecraft:copper_torch",
    "minecraft:wall_torch[facing=west]",
    "minecraft:soul_wall_torch[facing=south]",
    "minecraft:redstone_torch",
    "minecraft:redstone_wall_torch[facing=east]",
    "minecraft:respawn_anchor[charges=2]",
    "minecraft:campfire[lit=true]",
    "minecraft:soul_campfire[lit=true]",
    "minecraft:lever[powered=true,face=floor,facing=east]",
    "minecraft:lever[powered=true,face=wall,facing=north]",
    "minecraft:lever[powered=true,face=ceiling,facing=west]",
    "minecraft:end_rod[facing=up]",
    "minecraft:end_rod[facing=east]",
    "minecraft:dead_bush",
    "minecraft:enchanting_table",
    "minecraft:dried_ghast",
    "minecraft:dried_ghast[waterlogged=true]",
    "minecraft:firefly_bush",
    "minecraft:pointed_dripstone[vertical_direction=down,thickness=tip]",
    "minecraft:open_eyeblossom",
    "minecraft:pale_hanging_moss",
    "minecraft:wet_sponge",
    "minecraft:lightning_rod",
    "minecraft:fire",
    "minecraft:soul_fire",
    "minecraft:potent_sulfur[potent_sulfur_state=wet]",
    "minecraft:redstone_wire[power=15,north=side,south=up,east=none,west=side]",
    "minecraft:redstone_wire[power=7,north=none,south=none,east=none,west=none]",
    "minecraft:redstone_ore[lit=true]",
    "minecraft:short_dry_grass",
    "minecraft:tall_dry_grass",
    "minecraft:end_portal",
    "minecraft:end_gateway",
    "minecraft:spore_blossom",
    "minecraft:wither_rose",
    "minecraft:repeater[powered=true,delay=3,facing=south]",
    "minecraft:sculk_sensor[sculk_sensor_phase=active]",
    "minecraft:water",
    "minecraft:lava",
];

/// What fills the box around the block under test ("@" is that block).
const PALETTE: [&str; 17] = [
    "minecraft:stone",
    "minecraft:water",
    "minecraft:water[level=3]",
    "minecraft:water[level=8]",
    "minecraft:lava",
    "minecraft:oak_log",
    "minecraft:glass",
    "minecraft:stone_slab[type=bottom]",
    "minecraft:stone_slab[type=top]",
    "minecraft:mud",
    "minecraft:barrier",
    "minecraft:light",
    "minecraft:oak_fence",
    "minecraft:sand",
    "@",
    "@",
    "@",
];

/// The golden tool's case generator.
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

    /// A seed of two draws, the first the high half.
    fn seed(&mut self) -> i64 {
        let high = i64::from(self.next());
        let low = i64::from(self.next()) & 0xFFFF_FFFF;
        (high << 32) ^ low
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

    fn particle(&mut self, p: &Options) {
        self.word(p.kind.id());
        match p.data {
            ParticleData::Block(s) | ParticleData::Colour(s) => self.word(s as u32),
            ParticleData::Dust { colour, scale } => {
                self.word(colour as u32);
                self.word(scale.to_bits());
            }
            ParticleData::DustTransition { from, to, scale } => {
                self.word(from as u32);
                self.word(to as u32);
                self.word(scale.to_bits());
            }
            _ => {}
        }
    }
}

fn nobody(_: [f64; 3]) -> Option<NearPlayer> {
    None
}

/// `FoliageColor.FOLIAGE_DEFAULT`, the golden tool's biome tint.
fn foliage(_: [i32; 3]) -> i32 {
    -12_012_264
}

fn index(dx: i32, dy: i32, dz: i32) -> usize {
    (((dx + 3) * 7 + (dy + 3)) * 7 + (dz + 3)) as usize
}

/// With the prepared game (`RUTHENIUM_GAME_DIR`, for its blocks and tags); skipped without
/// it.
#[test]
fn animate_ticks_ask_for_what_vanillas_do() {
    let Some(mut f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let blocks = f.blocks();
    let tags = f.tags();
    let parse = |s: &str| state::parse(s).unwrap_or_else(|| panic!("no state {s}"));
    let subjects: Vec<u32> = SUBJECTS.iter().map(|s| parse(s)).collect();
    let palette: Vec<Option<u32>> = PALETTE
        .iter()
        .map(|s| (*s != "@").then(|| parse(s)))
        .collect();
    let environment = Environment::default();
    let mut ambient = Ambient::new();
    let table = ambient.table(blocks);
    let print: Option<usize> = std::env::var("AMBIENT_CASE")
        .ok()
        .and_then(|c| c.parse().ok());
    let mut cases = Cases(0x416D_6269_656E_7421);
    let mut failed = Vec::new();
    assert_eq!(golden::CASES.len(), SUBJECTS.len() * golden::PER_SUBJECT);
    for (c, &(count, hash)) in golden::CASES.iter().enumerate() {
        let subject = subjects[c % SUBJECTS.len()];
        let mut cells = [0_u32; 343];
        for cell in &mut cells {
            *cell = if cases.below(2) == 0 {
                0
            } else {
                palette[cases.below(palette.len() as i32) as usize].unwrap_or(subject)
            };
        }
        cells[index(0, 0, 0)] = subject;
        let bright = cases.below(16);
        let marker = match cases.below(4) {
            0 => Some(Block::Barrier as u32),
            1 => Some(Block::Light as u32),
            _ => None,
        };
        let (animate_seed, level_seed) = (cases.seed(), cases.seed());
        for dx in -3..=3 {
            for dy in -3..=3 {
                for dz in -3..=3 {
                    f.level.set_block(dx, 64 + dy, dz, cells[index(dx, dy, dz)]);
                }
            }
        }
        let level = &f.level;
        // The golden tool's brightness is the case's: the sky here is full and there
        // is no block light, so the sky's darkness makes it.
        assert_eq!(
            (level.sky_light(0, 64, 0), level.block_light(0, 64, 0)),
            (15, 0)
        );
        let env = Env {
            level,
            blocks,
            tags,
            colliders: &[],
            others: None,
        };
        let world = World {
            level,
            env: Some(env),
            camera: [0.5, 64.5, 0.5],
            scoping_eye: None,
            nearest_player: &nobody,
            entity_position: &|_| None,
        };
        let around = Around {
            sky: Sky {
                level,
                weather: level.weather,
                blocks,
                tags,
            },
            game_time: 0,
            sky_darken: 15 - bright,
            environment: &environment,
            foliage: &foliage,
        };
        let tick = AnimateTick {
            world: &world,
            env: &env,
            around: &around,
            table: &table,
            biomes: None,
            marker,
        };
        let mut engine = ParticleEngine::new(0);
        engine.level_random = LegacyRandom::new(level_seed);
        engine.listen();
        let mut animate = LegacyRandom::new(animate_seed);
        for _ in 0..golden::ROUNDS {
            engine.do_animate_tick(&tick, [0, 64, 0], golden::RADIUS, &mut animate);
        }
        let heard = engine.heard();
        let mut h = Hash(0xcbf2_9ce4_8422_2325);
        for (p, pos, vel) in &heard {
            h.particle(p);
            for v in pos.iter().chain(vel) {
                h.double(*v);
            }
            if print == Some(c) {
                eprintln!("{:?} {:?} at {pos:?} moving {vel:?}", p.kind, p.data);
            }
        }
        let ends = (animate.next(32), engine.level_random.next(32));
        h.word(ends.0 as u32);
        h.word(ends.1 as u32);
        if print == Some(c) {
            eprintln!(
                "case {c}: {}: {} particles, ends {ends:?}",
                SUBJECTS[c % SUBJECTS.len()],
                heard.len()
            );
        }
        if (heard.len(), h.0) != (count, hash) {
            failed.push(format!(
                "{c} {} ({} of {count})",
                SUBJECTS[c % SUBJECTS.len()],
                heard.len()
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases differ: {failed:#?}",
        failed.len()
    );
}

/// The golden tool's player, by its UUID.
const PLAYER_UUID: u128 = 0x0123_4567_89AB_CDEF_0FED_CBA9_8765_4321;

fn int_array_of(uuid: u128) -> Tag {
    Tag::IntArray(
        (0..4)
            .map(|i| (uuid >> (96 - 32 * i)) as u32 as i32)
            .collect(),
    )
}

fn compound(entries: Vec<(&str, Tag)>) -> Tag {
    let mut c = Compound::new();
    for (name, tag) in entries {
        c.put(name, tag);
    }
    Tag::Compound(c)
}

/// A stack of beef, as a block entity's data holds one.
fn beef() -> Vec<(&'static str, Tag)> {
    vec![
        ("id", Tag::String("minecraft:beef".into())),
        ("count", Tag::Int(1)),
    ]
}

/// With the prepared game; skipped without it.
#[test]
fn block_entities_tick_as_vanillas_do() {
    use ruthenium_data::v26_3::registries::BlockEntityType as T;
    let Some(mut f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let blocks = f.blocks();
    let tags = f.tags();
    let parse = |s: &str| state::parse(s).unwrap_or_else(|| panic!("no state {s}"));
    let print: Option<usize> = std::env::var("AMBIENT_CASE")
        .ok()
        .and_then(|c| c.parse().ok());
    let facings = ["south", "west", "north", "east"];
    let mut cases = Cases(0x416D_6269_656E_7421);
    let mut failed = Vec::new();
    let pos = [0, 64, 0];
    for (c, &(count, hash)) in golden_entities::CASES.iter().enumerate() {
        for dx in -3..=3 {
            for dy in -3..=3 {
                for dz in -3..=3 {
                    f.level.set_block(dx, 64 + dy, dz, 0);
                }
            }
        }
        let game_time = i64::from(cases.below(100));
        let level_seed = cases.seed();
        let px = f64::from(cases.below(13) - 6) + 0.25;
        let py = f64::from(64 + cases.below(9) - 4) + 0.5;
        let pz = f64::from(cases.below(13) - 6) + 0.75;
        let anyone = cases.below(4) != 0;
        let mut ambient = Ambient::new();
        let (kind, block, tag) = match c % 5 {
            0 => {
                let soul = cases.below(2) == 0;
                let signal = cases.below(2) == 0;
                let facing = facings[cases.below(4) as usize];
                let name = if soul { "soul_campfire" } else { "campfire" };
                let block = parse(&format!(
                    "minecraft:{name}[lit=true,signal_fire={signal},facing={facing}]"
                ));
                let mut items = Vec::new();
                for slot in 0..4 {
                    if cases.below(2) == 0 {
                        let mut entries = beef();
                        entries.push(("Slot", Tag::Byte(slot)));
                        items.push(compound(entries));
                    }
                }
                (
                    T::Campfire,
                    block,
                    compound(vec![("Items", Tag::List(items))]),
                )
            }
            1 => {
                let shows = cases.below(4) != 0;
                let range = 2 + cases.below(15);
                let mut entries = vec![("RequiredPlayerRange", Tag::Int(range))];
                if shows {
                    let entity = compound(vec![("id", Tag::String("minecraft:pig".into()))]);
                    entries.push(("SpawnData", compound(vec![("entity", entity)])));
                }
                (T::MobSpawner, parse("minecraft:spawner"), compound(entries))
            }
            2 => {
                let states = [
                    "inactive",
                    "waiting_for_players",
                    "active",
                    "waiting_for_reward_ejection",
                    "ejecting_reward",
                    "cooldown",
                ];
                let st = states[cases.below(6) as usize];
                let ominous = cases.below(2) == 0;
                let block = parse(&format!(
                    "minecraft:trial_spawner[trial_spawner_state={st},ominous={ominous}]"
                ));
                (T::TrialSpawner, block, compound(Vec::new()))
            }
            3 => {
                let ominous = cases.below(2) == 0;
                let shows = cases.below(2) == 0;
                let connected = cases.below(2) == 0;
                let range = 1.5 + f64::from(cases.below(8));
                let facing = facings[cases.below(4) as usize];
                let block = parse(&format!(
                    "minecraft:vault[ominous={ominous},facing={facing}]"
                ));
                let mut shared = vec![("connected_particles_range", Tag::Double(range))];
                if shows {
                    shared.push(("display_item", compound(beef())));
                }
                if connected {
                    shared.push((
                        "connected_players",
                        Tag::List(vec![int_array_of(PLAYER_UUID)]),
                    ));
                }
                (
                    T::Vault,
                    block,
                    compound(vec![("shared_data", compound(shared))]),
                )
            }
            _ => {
                let names = ["wet", "dormant", "erupting", "continuous", "dry"];
                let name = names[cases.below(5) as usize];
                let block = parse(&format!(
                    "minecraft:potent_sulfur[potent_sulfur_state={name}]"
                ));
                let water = cases.below(7);
                for i in 1..=water.min(3) {
                    f.level.set_block(0, 64 + i, 0, parse("minecraft:water"));
                }
                if water <= 3 {
                    let tops = [
                        "minecraft:air",
                        "minecraft:stone",
                        "minecraft:glass",
                        "minecraft:oak_sign",
                        "minecraft:water[level=3]",
                    ];
                    let top = (water != 3).then(|| parse(tops[cases.below(4) as usize + 1]));
                    if let Some(top) = top
                        && cases.below(2) == 0
                    {
                        f.level.set_block(0, 64 + water + 1, 0, top);
                    }
                }
                let eruption = game_time - i64::from(cases.below(100));
                ambient.entities.eruptions.insert(pos, (eruption, 0));
                (T::PotentSulfur, block, compound(Vec::new()))
            }
        };
        f.level.set_block(pos[0], pos[1], pos[2], block);
        f.level.set_block_entity_data(pos, kind as i32, Some(tag));
        let level = &f.level;
        let env = Env {
            level,
            blocks,
            tags,
            colliders: &[],
            others: None,
        };
        let world = World {
            level,
            env: Some(env),
            camera: [0.5, 64.5, 0.5],
            scoping_eye: None,
            nearest_player: &nobody,
            entity_position: &|_| None,
        };
        let players: Vec<PlayerAt> = anyone
            .then_some(PlayerAt {
                uuid: PLAYER_UUID,
                position: [px, py, pz],
                height: 1.8,
                counts: true,
            })
            .into_iter()
            .collect();
        let tick = EntityTick {
            env,
            game_time,
            players: &players,
        };
        let mut engine = ParticleEngine::new(0);
        engine.level_random = LegacyRandom::new(level_seed);
        engine.listen();
        engine.tick_block_entities(&world, &mut ambient, &tick);
        let heard = engine.heard();
        let mut h = Hash(0xcbf2_9ce4_8422_2325);
        for (p, at, vel) in &heard {
            h.particle(p);
            for v in at.iter().chain(vel) {
                h.double(*v);
            }
            if print == Some(c) {
                eprintln!("{:?} {:?} at {at:?} moving {vel:?}", p.kind, p.data);
            }
        }
        let end = engine.level_random.next(32);
        h.word(end as u32);
        if print == Some(c) {
            eprintln!("case {c}: {} particles, ends {end}", heard.len());
        }
        if (heard.len(), h.0) != (count, hash) {
            failed.push(format!("{c} ({} of {count})", heard.len()));
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases differ: {failed:?}",
        failed.len()
    );
}

fn ambient_entry(particle: &str, probability: f64) -> serde_json::Value {
    serde_json::json!({"particle": {"type": particle}, "probability": probability})
}

/// The dimension's list, then each biome's modifier on it: an append adds, a bare list
/// overrides, a biome without one keeps the dimension's.
#[test]
fn biomes_change_the_dimensions_ambient_particles() {
    let mut environment = Environment::default();
    environment.attributes.insert(
        "minecraft:visual/ambient_particles".into(),
        serde_json::json!([ambient_entry("minecraft:ash", 0.25)]),
    );
    let biome = |attributes: serde_json::Value| crate::environment::BiomeLook {
        attributes,
        ..crate::environment::BiomeLook::default()
    };
    environment.biomes = vec![
        biome(serde_json::json!({"minecraft:visual/ambient_particles": {
            "modifier": "append", "argument": [ambient_entry("white_ash", 0.5)]}})),
        biome(serde_json::json!({"minecraft:visual/ambient_particles": []})),
        biome(serde_json::json!({})),
    ];
    let list = biome_particles_of(&environment);
    let kinds = |l: &[(Options, f32)]| l.iter().map(|(p, c)| (p.kind, *c)).collect::<Vec<_>>();
    assert_eq!(kinds(&list.base), [(ParticleType::Ash, 0.25)]);
    assert_eq!(
        kinds(list.biomes[0].as_ref().unwrap()),
        [(ParticleType::Ash, 0.25), (ParticleType::WhiteAsh, 0.5)]
    );
    assert!(list.biomes[1].as_ref().unwrap().is_empty());
    assert!(list.biomes[2].is_none());
}

/// A sure ambient particle shows in every block the animate tick finds that isn't a
/// full block, somewhere in it; none in stone.
#[test]
fn ambient_particles_fill_the_air_but_not_the_stone() {
    let Some(mut f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let mut environment = Environment::default();
    environment.attributes.insert(
        "minecraft:visual/ambient_particles".into(),
        serde_json::json!([ambient_entry("minecraft:ash", 1.0)]),
    );
    let list = biome_particles_of(&environment);
    for (fill, expected) in [("minecraft:air", 24), ("minecraft:stone", 0)] {
        for dx in -3..=3 {
            for dy in -3..=3 {
                for dz in -3..=3 {
                    f.set([dx, 64 + dy, dz], fill);
                }
            }
        }
        let (blocks, tags, level) = (f.blocks(), f.tags(), &f.level);
        let env = Env {
            level,
            blocks,
            tags,
            colliders: &[],
            others: None,
        };
        let world = World {
            level,
            env: Some(env),
            camera: [0.5, 64.5, 0.5],
            scoping_eye: None,
            nearest_player: &nobody,
            entity_position: &|_| None,
        };
        let around = Around {
            sky: Sky {
                level,
                weather: level.weather,
                blocks,
                tags,
            },
            game_time: 0,
            sky_darken: 0,
            environment: &environment,
            foliage: &foliage,
        };
        let table = Ambient::new().table(blocks);
        let tick = AnimateTick {
            world: &world,
            env: &env,
            around: &around,
            table: &table,
            biomes: Some(&list),
            marker: None,
        };
        let mut engine = ParticleEngine::new(0);
        engine.listen();
        let mut random = LegacyRandom::new(5);
        for _ in 0..24 {
            engine.do_animate_tick(&tick, [0, 64, 0], 3, &mut random);
        }
        let heard = engine.heard();
        assert_eq!(heard.len(), expected, "{fill}");
        for (p, at, _) in heard {
            assert_eq!(p.kind, ParticleType::Ash);
            // In a block the tick found: two either way of the middle.
            assert!((-2.0..3.0).contains(&at[0]) && (62.0..67.0).contains(&at[1]));
            assert!((-2.0..3.0).contains(&at[2]));
        }
    }
}

/// Rain splashes on the tops around the camera: 0.225 tries per column of the
/// weather's square at full rain, on what is there (smoke on magma), none at a
/// Particles option of Minimal.
#[test]
fn rain_splashes_on_the_tops_around_the_camera() {
    use ruthenium_protocol::packets::ParticleStatus;
    let Some(mut f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    f.floor();
    f.set([1, -61, 1], "minecraft:magma_block");
    f.level.weather = crate::weather::Weather {
        rain: 1.0,
        thunder: 0.0,
        possible: true,
    };
    let environment = Environment::default();
    let (blocks, tags, level) = (f.blocks(), f.tags(), &f.level);
    let env = Env {
        level,
        blocks,
        tags,
        colliders: &[],
        others: None,
    };
    let world = World {
        level,
        env: Some(env),
        camera: [0.5, -58.4, 0.5],
        scoping_eye: None,
        nearest_player: &nobody,
        entity_position: &|_| None,
    };
    let around = Around {
        sky: Sky {
            level,
            weather: level.weather,
            blocks,
            tags,
        },
        game_time: 1234,
        sky_darken: 0,
        environment: &environment,
        foliage: &foliage,
    };
    let mut ambient = Ambient::new();
    ambient.weather_radius = 3;
    let mut engine = ParticleEngine::new(0);
    engine.listen();
    engine.tick_rain(&world, &mut ambient, &around);
    let heard = engine.heard();
    // A square of 7 by 7: 11 tries (0.225 times 49), every one on the floor.
    assert_eq!(heard.len(), 11);
    // The same tries again: the generator is the game time's.
    let mut random = LegacyRandom::new(1234_i64 * 312_987_231);
    for (p, at, vel) in &heard {
        let x = random.next_int(7) - 3;
        let z = random.next_int(7) - 3;
        let (bx, bz) = (random.next_double(), random.next_double());
        assert_eq!(*at, [f64::from(x) + bx, -60.0, f64::from(z) + bz]);
        assert_eq!(*vel, [0.0; 3]);
        let magma = (x, z) == (1, 1);
        let kind = if magma {
            ParticleType::Smoke
        } else {
            ParticleType::Rain
        };
        assert_eq!(p.kind, kind);
    }
    // Half as many at Decreased; none at Minimal, though rain was found.
    engine.set_status(ParticleStatus::Decreased);
    engine.tick_rain(&world, &mut ambient, &around);
    assert_eq!(engine.heard().len(), 5);
    engine.set_status(ParticleStatus::Minimal);
    engine.tick_rain(&world, &mut ambient, &around);
    assert!(engine.heard().is_empty());
    // With the Weather option off there are none at All either, and the rain is heard
    // when it is at Minimal.
    engine.take_rain_sound();
    let mut sounds = |status, hidden| {
        let mut ambient = Ambient::new();
        (ambient.weather_radius, ambient.weather_hidden) = (3, hidden);
        engine.set_status(status);
        let heard: Vec<bool> = (0..20)
            .map(|_| {
                engine.tick_rain(&world, &mut ambient, &around);
                assert!(engine.heard().is_empty());
                engine.take_rain_sound().is_some()
            })
            .collect();
        heard
    };
    let minimal = sounds(ParticleStatus::Minimal, false);
    assert!(minimal.contains(&true));
    assert_eq!(sounds(ParticleStatus::All, true), minimal);
}
