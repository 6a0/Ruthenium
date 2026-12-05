//! The entities' own particles against vanilla's (`golden_creatures`: the methods their
//! ticks call, run headless on entities with seeded generators).

use ruthenium_data::v26_3::registries::{Item, ParticleType};
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::creatures::{Cloud, view_vector};
use super::engine::{EntitySpot, ParticleEngine};
use super::golden_creatures::CASES;
use super::piece::{NearPlayer, World};
use crate::world::Level;

/// How many sources the golden tool takes turns with.
const SOURCES: usize = 34;

/// Stone's state id: the golden level is stone up to y 63, air above.
const STONE: u32 = 1;

fn nobody(_: [f64; 3]) -> Option<NearPlayer> {
    None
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

    /// One asked-for particle as the golden tool hashes it.
    fn particle(&mut self, (options, pos, vel): &(Options, [f64; 3], [f64; 3])) {
        self.word(u32::from(options.kind as u8));
        match &options.data {
            ParticleData::Colour(c) | ParticleData::Block(c) => self.word(*c as u32),
            ParticleData::Spell { colour, power } => {
                self.word(*colour as u32);
                self.word(power.to_bits());
            }
            ParticleData::Power(power) => self.word(power.to_bits()),
            ParticleData::Item(stack) => self.word(stack.item as u32),
            _ => {}
        }
        for d in pos.iter().chain(vel) {
            self.double(*d);
        }
    }
}

fn simple(kind: ParticleType) -> Options {
    Options::simple(kind)
}

fn spot(position: [f64; 3], (width, height): (f32, f32), delta: [f64; 3]) -> EntitySpot {
    EntitySpot {
        position,
        width,
        height,
        delta,
    }
}

/// Each source's particles go bit for bit as vanilla's own entity code asks for them,
/// drawing from the entity's generator in the same order.
#[test]
fn creature_particles_go_as_vanillas() {
    let level = Level::new(-64, 384);
    let world = World {
        level: &level,
        env: None,
        camera: [0.0, 66.0, 0.0],
        scoping_eye: None,
        nearest_player: &nobody,
        entity_position: &|_| None,
    };
    let stone_below = |p: [i32; 3]| (p[1] <= 63).then_some(STONE);
    let mut cases = Cases(0x4372_6561_7475_7265);
    let mut wrong = Vec::new();
    for (c, &(hash, count)) in CASES.iter().enumerate() {
        let source = c % SOURCES;
        let seed = (i64::from(cases.next()) << 31) ^ i64::from(cases.next());
        let x = f64::from(cases.below(4096)) / 128.0 - 16.0;
        let y = 64.0 + f64::from(cases.below(512)) / 128.0;
        let z = f64::from(cases.below(4096)) / 128.0 - 16.0;
        let mut d = [0.0; 3];
        for v in &mut d {
            *v = f64::from(cases.below(512) - 256) / 512.0;
        }
        let a1 = cases.below(720) as f32 / 2.0 - 180.0;
        let a2 = cases.below(360) as f32 / 2.0 - 90.0;
        let a3 = cases.below(720) as f32 / 2.0 - 180.0;
        let k1 = cases.below(64);
        let k2 = cases.below(64);
        let k3 = cases.below(1 << 24);
        let pos = [x, y, z];
        let ground = [x, 64.0, z];
        let mut e = ParticleEngine::new(0);
        e.seed_generators(0, 0, seed);
        // As the golden tool's level: asked for, not made (a provider may draw from the
        // level's generator too, as ominous spawning's size does).
        e.listen_only();
        match source {
            0 => {
                let size = [(1.95, 2.2), (0.6, 1.95), (0.25, 0.25)][k1 as usize % 3];
                e.creature_splash(&world, spot(pos, size, d), d);
            }
            1 => {
                let particle = match k2 / 2 % 3 {
                    0 => Options {
                        kind: ParticleType::EntityEffect,
                        data: ParticleData::Colour(0xFF00_0000_u32 as i32 | k3),
                    },
                    1 => Options {
                        kind: ParticleType::EntityEffect,
                        data: ParticleData::Colour(-1),
                    },
                    _ => simple(ParticleType::Smoke),
                };
                let cloud = Cloud {
                    radius: (k1 + 1) as f32 / 10.0,
                    waiting: k2 % 2 == 1,
                    particle,
                };
                e.creature_cloud(&world, pos, &cloud);
            }
            2 => {
                let colour = if k1 % 5 == 0 {
                    -1
                } else {
                    0xFF00_0000_u32 as i32 | k3
                };
                e.creature_tipped(&world, spot(pos, (0.5, 0.5), [0.0; 3]), colour, 1 + k2 % 2);
            }
            3..=5 => e.creature_bubbles(&world, pos, d),
            6 => {
                let trail = if k1 % 2 == 0 {
                    simple(ParticleType::Smoke)
                } else {
                    Options {
                        kind: ParticleType::DragonBreath,
                        data: ParticleData::Power(1.0),
                    }
                };
                e.creature_trail(&world, pos, &trail);
            }
            7 => e.creature_eye(&world, pos, d, k1 % 2 == 1),
            8 => e.creature_stunned(&world, pos, (1.95, 2.2), a1),
            9 => {
                let held = ItemStack {
                    item: Item::Bamboo as i32,
                    count: 1,
                    ..ItemStack::default()
                };
                let held = (k2 % 4 != 0).then_some(&held);
                let eye_y = y + f64::from(1.25_f32 * 0.85);
                e.creature_panda_eats(&world, pos, eye_y, (a1, a2), a3, k1, held);
            }
            10 => {
                let eye_y = y + f64::from(1.25_f32 * 0.85);
                e.creature_sneeze(&world, spot(pos, (1.3, 1.25), d), eye_y, a1);
            }
            11 => e.creature_nautilus(&world, pos, d, (a1, a2)),
            12 => e.creature_sniffer(&world, ground, (a1, a2), 1000, 1000 - k1 * 2, &stone_below),
            13 => e.creature_warden_digs(&world, ground, 1000, 1000 - k1 * 2, Some(STONE)),
            14 => e.creature_breeze_ground(&world, ground, 0.6, 1 + k1 % 20, Some(STONE)),
            15 => {
                if k1 % 7 < 5 {
                    e.creature_breeze_jump(&world, ground, d, STONE);
                }
            }
            16 => e.creature_ominous(&world, pos),
            17 => e.creature_blaze(&world, spot(pos, (0.6, 1.8), [0.0; 3]), k1 % 2 == 1),
            18 => e.creature_portal(&world, spot(pos, (0.6, 2.9), [0.0; 3]), -0.25),
            19 => {
                if k1 % 6 != 0 {
                    e.creature_spell(&world, pos, a1, k2 * 7, 1.0, k1 % 6);
                }
            }
            20 => {
                let from = [x, y + 8.0, z];
                if k1 % 2 == 1 {
                    e.creature_arrow_flight(&world, from, d, None, true);
                }
                e.creature_spectral(&world, [from[0] + d[0], from[1] + d[1], from[2] + d[2]]);
            }
            21 => e.creature_bullet(&world, pos, d),
            22 => {
                // The fangs' closing sound's pitch, as the event comes.
                e.level_random.next_float();
                e.creature_fangs(&world, pos, 0.5);
            }
            23 | 24 => e.creature_above(&world, pos, 0.5, ParticleType::Smoke),
            25 => e.creature_furnace_cart(&world, pos),
            26 => {
                let kind = if k1 % 2 == 0 {
                    ParticleType::Explosion
                } else {
                    // `checkCrystals`' look for a crystal.
                    e.level_random.next_int(10);
                    ParticleType::ExplosionEmitter
                };
                e.creature_dragon_blast(&world, pos, kind);
            }
            27 => e.creature_wither(&world, pos, a1, 1.0, k1 % 2 == 1, k2 % 2 == 1),
            28 => e.creature_glow(&world, spot(pos, (0.8, 0.8), [0.0; 3])),
            29 => e.creature_portal(&world, spot(pos, (0.4, 0.3), [0.0; 3]), 0.0),
            30 => e.creature_phantom(&world, spot(pos, (0.9, 0.5), [0.0; 3]), k1 + 1, k2 * 13, a1),
            31 => {
                // Hurt a tick ago.
                if k1 % 3 == 1 {
                    e.creature_illusion(&world, spot(pos, (0.6, 1.95), [0.0; 3]));
                }
            }
            32 => {
                // `Mob.baseTick`'s ambient sound's chance.
                e.level_random.next_int(1000);
                e.creature_bee(&world, spot(pos, (0.55, 0.5), [0.0; 3]));
            }
            _ => {
                let eye_y = y + f64::from(0.425_f32);
                let view = view_vector(a2, a1);
                let s = spot(pos, (0.85, 0.85), [0.0; 3]);
                e.creature_guardian(&world, s, eye_y, view, true, k1 % 2 == 1, None, false);
            }
        }
        let heard = e.heard();
        let mut h = Hash(0xcbf2_9ce4_8422_2325);
        for p in &heard {
            h.particle(p);
        }
        if (h.0, heard.len() as u32) != (hash, count) {
            wrong.push((c, source, heard.len(), count));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} wrong (case, source, ours, vanilla's): {:?}",
        wrong.len(),
        CASES.len(),
        &wrong[..wrong.len().min(20)]
    );
}
