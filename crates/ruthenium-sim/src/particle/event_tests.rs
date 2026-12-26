//! The event particles against vanilla's own (`golden_events`: 26.3's
//! `LevelEventHandler.levelEvent` and entity classes' `handleEntityEvent` run
//! headless with seeded generators), and their rules.

use ruthenium_data::v26_3::registries::{Item, ParticleType};
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::engine::{EntitySpot, ParticleEngine};
use super::entity_events::{EventAfter, EventClass, EventEntity, firework_bursts, read_bursts};
use super::event_groups::{ElderGuardian, GuardianRecord, Pickup, PickupRecord};
use super::events::Drip;
use super::golden_events;
use super::piece::{NearPlayer, World};
use crate::block::testing::Fixture;
use crate::player::Env;
use crate::shape::Aabb;

struct Hash(u64);

impl Hash {
    fn word(&mut self, word: u32) {
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }

    fn float(&mut self, f: f32) {
        self.word(f.to_bits());
    }

    /// What the golden tool hashes of what was asked: kind, data, place, speed, and
    /// how many.
    fn heard(&mut self, heard: &[(Options, [f64; 3], [f64; 3])]) {
        for (particle, pos, vel) in heard {
            self.word(particle.kind as u32);
            match &particle.data {
                ParticleData::Block(state) | ParticleData::Colour(state) => {
                    self.word(*state as u32)
                }
                ParticleData::Item(stack) => self.word(stack.item as u32),
                ParticleData::Spell { colour, power } => {
                    self.word(*colour as u32);
                    self.float(*power);
                }
                ParticleData::Power(power) => self.float(*power),
                ParticleData::Shriek { delay } => self.word(*delay as u32),
                ParticleData::SculkCharge { roll } => self.float(*roll),
                _ => {}
            }
            // To 2^-32: a bell curve's last bit is the JVM's own (`Math.log`).
            for v in pos.iter().chain(vel) {
                let q = (v * 4_294_967_296.0).round_ties_even() as i64;
                self.word(q as u32);
                self.word((q >> 32) as u32);
            }
        }
        self.word(heard.len() as u32);
    }
}

fn nobody(_: [f64; 3]) -> Option<NearPlayer> {
    None
}

/// The golden tool's block layouts around an event's place.
fn layout(f: &mut Fixture, which: i32, pos: [i32; 3]) {
    let up = [pos[0], pos[1] + 1, pos[2]];
    let above = |n: i32| [pos[0], pos[1] + 1 + n, pos[2]];
    let below = [pos[0], pos[1] - 1, pos[2]];
    match which {
        0 => {}
        1 => f.set(pos, "minecraft:stone"),
        2 => f.set(pos, "minecraft:stone_slab"),
        3 => f.set(pos, "minecraft:composter[level=3]"),
        4 => f.set(pos, "minecraft:composter[level=7]"),
        5 => {
            f.set(pos, "minecraft:grass_block");
            f.set(below, "minecraft:dirt");
        }
        6 => {
            f.set(pos, "minecraft:wheat");
            f.set(below, "minecraft:farmland");
        }
        7 => {
            f.set(pos, "minecraft:water");
            f.set(below, "minecraft:sand");
        }
        8 => f.set(pos, "minecraft:mangrove_leaves"),
        9 | 10 | 11 | 16..=18 => {
            f.set(
                pos,
                "minecraft:pointed_dripstone[thickness=tip,vertical_direction=down]",
            );
            f.set(
                up,
                "minecraft:pointed_dripstone[thickness=frustum,vertical_direction=down]",
            );
            f.set(above(1), "minecraft:stone");
            let over = match which {
                9 => "minecraft:water",
                10 => "minecraft:lava",
                11 | 18 => "minecraft:mud",
                _ => "minecraft:air",
            };
            f.set(above(2), over);
        }
        12 => f.set(pos, "minecraft:sculk_shrieker"),
        13 => f.set(pos, "minecraft:sculk_shrieker[waterlogged=true]"),
        14 => f.set(pos, "minecraft:vault"),
        15 => f.set(pos, "minecraft:pointed_dripstone[vertical_direction=up]"),
        _ => panic!("layout {which}"),
    }
}

/// Every level event's particles are asked for as vanilla's own `levelEvent` asks:
/// kind, data, place and speed, bit for bit, the level's generator drawn as often.
#[test]
fn level_events_ask_for_vanillas_particles() {
    let Some(mut f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let mut wrong = Vec::new();
    for (c, &(event, data, which, seed, pos, count, hash)) in
        golden_events::LEVEL_EVENTS.iter().enumerate()
    {
        layout(&mut f, which, pos);
        let (blocks, tags) = (f.blocks(), f.tags());
        let world = World {
            level: &f.level,
            env: Some(Env {
                level: &f.level,
                blocks,
                tags,
                colliders: &[],
                others: None,
            }),
            camera: [0.0, -40.0, 0.0],
            scoping_eye: None,
            nearest_player: &nobody,
            entity_position: &|_| None,
        };
        let mut e = ParticleEngine::new(0);
        e.seed_generators(1, 2, seed);
        e.listen_only();
        let dry = which == 17 || which == 18;
        let drip = Drip {
            water_evaporates: dry,
            lava_by_default: dry,
        };
        e.level_event_in(&world, event, pos, data, drip);
        let heard = e.heard();
        let mut h = Hash(0xcbf2_9ce4_8422_2325);
        h.heard(&heard);
        h.word(e.level_random.next(32) as u32);
        if (heard.len(), h.0) != (count, hash) {
            wrong.push(format!(
                "case {c}: event {event} data {data} layout {which}: {} particles, {count} wanted",
                heard.len()
            ));
        }
        // Back to air.
        for y in -3..=3 {
            f.set([pos[0], pos[1] + y, pos[2]], "minecraft:air");
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The golden tool's classes, by what each is and extends.
fn class(index: usize) -> EventClass {
    let classes: &[&str] = match index {
        0 => &["LivingEntity", "Mob", "AbstractVillager", "Villager"],
        1 => &["LivingEntity", "Mob", "Dolphin"],
        2 => &["LivingEntity", "Mob", "Witch"],
        3 => &["LivingEntity", "Mob", "Allay"],
        4 => &["LivingEntity", "Mob", "Ravager"],
        5 => &["LivingEntity", "Mob", "Animal", "Fox"],
        6 => &["LivingEntity", "Mob", "Animal", "Ocelot"],
        7 => &["LivingEntity", "Mob", "Animal", "TamableAnimal", "Wolf"],
        8 => &["LivingEntity", "Mob", "Animal", "AbstractHorse", "Horse"],
        9 => &["LivingEntity", "Mob", "Animal", "Cow"],
        10 => &["LivingEntity", "Mob", "Zombie"],
        11 => &["Snowball"],
        12 => &["ThrownEgg"],
        13 => &["Arrow"],
        14 => &["FireworkRocketEntity"],
        15 => &["LivingEntity", "Mob", "Animal", "TamableAnimal", "Cat"],
        _ => panic!("class {index}"),
    };
    EventClass::of_classes(|c| classes.contains(&c), None)
}

fn stack(item: Item) -> ItemStack {
    ItemStack {
        item: item as i32,
        count: 1,
        ..ItemStack::default()
    }
}

/// Every entity event made here asks for vanilla's own particles, as its class's
/// `handleEntityEvent` does, from the entity's generator (a firework's, the level's).
#[test]
fn entity_events_ask_for_vanillas_particles() {
    let Some(f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let (blocks, tags) = (f.blocks(), f.tags());
    let world = World {
        level: &f.level,
        env: Some(Env {
            level: &f.level,
            blocks,
            tags,
            colliders: &[],
            others: None,
        }),
        camera: [0.0, -40.0, 0.0],
        scoping_eye: None,
        nearest_player: &nobody,
        entity_position: &|_| None,
    };
    let mut wrong = Vec::new();
    for (c, row) in golden_events::ENTITY_EVENTS.iter().enumerate() {
        let &(index, event, extra, seed, at, old, size, speed, rot, count, hash) = row;
        let class = class(index);
        let [x, y, z] = at.map(f64::from_bits);
        let [w, h] = size.map(f32::from_bits);
        // `EntityDimensions.makeBoundingBox`.
        let half = f64::from(w / 2.0);
        let entity = EventEntity {
            class,
            spot: EntitySpot {
                position: [x, y, z],
                width: w,
                height: h,
                delta: speed.map(f64::from_bits),
            },
            old_position: old.map(f64::from_bits),
            bounding_box: Aabb {
                min: [x - half, y, z - half],
                max: [x + half, y + f64::from(h), z + half],
            },
            rotation: (f32::from_bits(rot[0]), f32::from_bits(rot[1])),
            main_hand: if extra == 1 && index <= 10 {
                stack(Item::SweetBerries)
            } else {
                ItemStack::default()
            },
            item: if extra == 1 && (index == 11 || index == 12) {
                stack(Item::SlimeBall)
            } else {
                ItemStack::default()
            },
            arrow_colour: if index == 13 { extra } else { -1 },
            fireworks: Vec::new(),
        };
        let mut e = ParticleEngine::new(0);
        e.seed_generators(1, 2, seed);
        e.listen_only();
        e.entity_event(&world, &entity, event);
        let heard = e.heard();
        let mut hash_of = Hash(0xcbf2_9ce4_8422_2325);
        hash_of.heard(&heard);
        hash_of.word(e.level_random.next(32) as u32);
        if (heard.len(), hash_of.0) != (count, hash) {
            wrong.push(format!(
                "case {c}: class {index} event {event} extra {extra}: {} particles, {count} wanted",
                heard.len()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A level with nothing in it, for what reads no blocks.
fn empty_world<'a>(level: &'a crate::world::Level) -> World<'a> {
    World {
        level,
        env: None,
        camera: [0.0, 64.0, 0.0],
        scoping_eye: None,
        nearest_player: &nobody,
        entity_position: &|_| None,
    }
}

fn varint(out: &mut Vec<u8>, mut v: i32) {
    loop {
        let byte = (v & 0x7F) as u8;
        v = ((v as u32) >> 7) as i32;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// `Fireworks.STREAM_CODEC`: the flight, then each explosion's shape, colours, fading
/// colours, trail and twinkle; a count past 256 or a short read gives none.
#[test]
fn a_rockets_explosions_are_read_from_its_component() {
    let mut data = Vec::new();
    varint(&mut data, 2);
    varint(&mut data, 2);
    for (shape, colours, fade, trail, twinkle) in [
        (1, vec![0x00FF_0000], vec![], true, false),
        (4, vec![], vec![0x0000_FF00, 0x0000_00FF], false, true),
    ] {
        varint(&mut data, shape);
        for list in [&colours, &fade] {
            varint(&mut data, list.len() as i32);
            for c in list {
                data.extend_from_slice(&i32::to_be_bytes(*c));
            }
        }
        data.push(u8::from(trail));
        data.push(u8::from(twinkle));
    }
    let bursts = read_bursts(&data).unwrap();
    assert_eq!(bursts.len(), 2);
    assert_eq!(
        (
            bursts[0].shape,
            &bursts[0].colours[..],
            bursts[0].trail,
            bursts[0].twinkle
        ),
        (1, &[0x00FF_0000][..], true, false)
    );
    assert_eq!(bursts[1].fade_colours, vec![0x0000_FF00, 0x0000_00FF]);
    assert!(bursts[1].twinkle && !bursts[1].trail);
    assert!(read_bursts(&data[..data.len() - 1]).is_none(), "cut short");
    let mut many = Vec::new();
    varint(&mut many, 1);
    varint(&mut many, 257);
    assert!(read_bursts(&many).is_none(), "more than 256");
    // A rocket with none: no component, no explosions.
    assert!(firework_bursts(&ruthenium_protocol::item::ComponentPatch::default()).is_empty());
}

/// A firework without explosions puffs two to four poofs where it is, from the level's
/// generator.
#[test]
fn a_firework_without_explosions_puffs() {
    let level = crate::world::Level::new(-64, 384);
    let world = empty_world(&level);
    let mut e = ParticleEngine::new(0);
    e.seed_generators(1, 2, 3);
    e.listen_only();
    e.fireworks(&world, [1.0, 70.0, 2.0], [0.0, 0.5, 0.0], &[]);
    let heard = e.heard();
    assert!((2..=4).contains(&heard.len()), "{}", heard.len());
    assert!(heard.iter().all(|(p, at, v)| p.kind == ParticleType::Poof
        && *at == [1.0, 70.0, 2.0]
        && v[1] == 0.005));
}

/// Events 8 and 56 start and stop a wolf's shake; no other class shakes.
#[test]
fn only_wolves_shake() {
    let level = crate::world::Level::new(-64, 384);
    let world = empty_world(&level);
    let wolf = EventEntity {
        class: class(7),
        spot: EntitySpot {
            position: [0.0, 64.0, 0.0],
            width: 0.6,
            height: 0.85,
            delta: [0.0; 3],
        },
        old_position: [0.0, 64.0, 0.0],
        bounding_box: Aabb {
            min: [-0.3, 64.0, -0.3],
            max: [0.3, 64.85, 0.3],
        },
        rotation: (0.0, 0.0),
        main_hand: ItemStack::default(),
        item: ItemStack::default(),
        arrow_colour: -1,
        fireworks: Vec::new(),
    };
    let mut e = ParticleEngine::new(0);
    assert_eq!(e.entity_event(&world, &wolf, 8), EventAfter::StartShaking);
    assert_eq!(e.entity_event(&world, &wolf, 56), EventAfter::StopShaking);
    let cow = EventEntity {
        class: class(9),
        ..wolf.clone()
    };
    assert_eq!(e.entity_event(&world, &cow, 8), EventAfter::Nothing);
    assert_eq!(e.entity_event(&world, &cow, 56), EventAfter::Nothing);
}

/// `Wolf.tick`: a shake lasts forty-one ticks; drops fly once it is past 0.4, as many
/// as a sine says, and none while the wolf stays wet.
#[test]
fn a_wolf_shakes_water_off_for_two_seconds() {
    let level = crate::world::Level::new(-64, 384);
    let world = empty_world(&level);
    let spot = EntitySpot {
        position: [0.5, 64.0, 0.5],
        width: 0.6,
        height: 0.85,
        delta: [0.0; 3],
    };
    let mut e = ParticleEngine::new(0);
    e.listen_only();
    let mut shake = 0.0_f32;
    assert!(e.wolf_shake(&world, spot, &mut shake, true));
    assert_eq!((shake, e.heard().len()), (0.0, 0), "held while wet");
    let mut ticks = 0;
    let mut drops = 0;
    while e.wolf_shake(&world, spot, &mut shake, false) {
        ticks += 1;
        let heard = e.heard();
        assert!(heard.iter().all(|(p, at, _)| p.kind == ParticleType::Splash
            && (at[1] - 64.8).abs() < 1e-5
            && (at[0] - 0.5).abs() <= 0.3));
        drops += heard.len();
        assert!(ticks < 100);
    }
    assert_eq!(ticks, 41);
    assert_eq!(shake, 0.0);
    // Σ (int)(sin((s - 0.4)π)·7) over the ticks past 0.4 (none once the sine is below
    // zero).
    assert_eq!(drops, 81);
}

/// `ElderGuardianParticle`: made at any distance, thirty-one ticks in the snapshot, faint
/// at both ends and strongest halfway, turning from 60° up to 90° down.
#[test]
fn an_elder_guardians_face_lives_thirty_ticks() {
    let level = crate::world::Level::new(-64, 384);
    let world = empty_world(&level);
    let mut e = ParticleEngine::new(0);
    let face = Options::simple(ParticleType::ElderGuardian);
    e.add(&world, &face, [5000.0, 64.0, 0.0], [0.0; 3]);
    let mut seen = 0;
    for _ in 0..40 {
        e.tick(&world, &|_| None);
        if let Some(g) = e.snapshot().guardians.first() {
            seen += 1;
            assert!(g.age < 31);
        }
    }
    assert_eq!(seen, 31);
    assert!(e.snapshot().guardians.is_empty());
    let half = GuardianRecord {
        age: 15,
        lifetime: 30,
    };
    let (alpha, angle) = half.at(0.0);
    assert!((alpha - 0.55).abs() < 1e-4 && (angle + 15.0).abs() < 1e-4);
    let (alpha, angle) = GuardianRecord {
        age: 0,
        lifetime: 30,
    }
    .at(0.0);
    assert_eq!((alpha, angle), (0.05, 60.0));
    let _ = ElderGuardian::new();
}

fn record(position: [f64; 3]) -> crate::scene::EntityRecord {
    crate::scene::EntityRecord {
        id: 9,
        uuid: 0,
        entity_type: 0,
        position,
        old_position: position,
        y_rot: 0.0,
        x_rot: 0.0,
        old_rot: (0.0, 0.0),
        on_ground: true,
        pose: 0,
        baby: false,
        age: 1,
        size: [0.25, 0.25],
        eye_height: 0.2125,
        flags: 0,
        vehicle: None,
        look: None,
        mob: None,
        avatar: None,
        name: None,
        outline: None,
        leash: None,
    }
}

/// `ItemPickupParticle`: three ticks from where it lay to halfway up its picker, by the
/// square of the time, following the picker as it moves.
#[test]
fn a_picked_up_item_flies_into_its_picker() {
    let level = crate::world::Level::new(-64, 384);
    let world = empty_world(&level);
    let mut e = ParticleEngine::new(0);
    e.pickup(record([0.0, 64.0, 0.0]), 7, [3.0, 64.0, 0.0], 1.5);
    let walking = |id: i32| {
        (id == 7).then_some(EntitySpot {
            position: [4.0, 64.0, 0.0],
            width: 0.6,
            height: 1.8,
            delta: [0.0; 3],
        })
    };
    e.tick(&world, &walking);
    let p = e.snapshot().pickups[0].clone();
    assert_eq!(p.life, 0);
    assert_eq!(p.target_old, [3.0, 64.75, 0.0]);
    // Where it lay at the start, a ninth of the way at the end of the first tick.
    assert_eq!(p.position(0.0), [0.0, 64.0, 0.0]);
    let ninth = p.position(1.0);
    assert!((ninth[0] - 3.0 / 9.0).abs() < 1e-6, "{ninth:?}");
    assert!((ninth[1] - (64.0 + 0.75 / 9.0)).abs() < 1e-6, "{ninth:?}");
    let mut seen = 1;
    for _ in 0..5 {
        e.tick(&world, &walking);
        if let Some(p) = e.snapshot().pickups.first() {
            seen += 1;
            assert_eq!(p.target, [4.0, 64.75, 0.0], "following its picker");
        }
    }
    assert_eq!(seen, 3);
    let last = PickupRecord {
        entity: record([0.0, 64.0, 0.0]),
        life: 2,
        target_old: [4.0, 64.75, 0.0],
        target: [4.0, 64.75, 0.0],
    };
    assert_eq!(last.position(1.0), [4.0, 64.75, 0.0], "there at the end");
    let _ = Pickup::new(record([0.0; 3]), 7, [0.0; 3], 1.0);
}
