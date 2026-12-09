//! The rain's splashes and sound against vanilla's (`golden_rain`: 26.3's
//! `ClientLevel.tickWeatherEffects` run headless over made-up columns with known seeds).

use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::packets::ParticleStatus;

use super::ambient::{Ambient, Around};
use super::engine::ParticleEngine;
use super::golden_rain::CASES;
use super::piece::{NearPlayer, World};
use crate::block::testing::Fixture;
use crate::environment::Environment;
use crate::player::Env;
use crate::weather::{Sky, Weather};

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
}

/// FNV-1a over little-endian words, as the tool hashes.
struct Hash(u64);

impl Hash {
    fn word(&mut self, word: i32) {
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }

    fn long(&mut self, v: i64) {
        self.word(v as i32);
        self.word((v >> 32) as i32);
    }
}

fn nobody(_: [f64; 3]) -> Option<NearPlayer> {
    None
}

fn foliage(_: [i32; 3]) -> i32 {
    -12_012_264
}

/// `nextLong`.
fn next_long(random: &mut LegacyRandom) -> i64 {
    let high = i64::from(random.next(32));
    (high << 32).wrapping_add(i64::from(random.next(32)))
}

/// Every case of the golden tool: the same splashes, the same sounds (above or not,
/// place, volume, pitch, seed) and the same sound time after each tick.
#[test]
fn rain_splashes_and_sounds_as_vanillas_weather_tick_does() {
    let Some(mut f) = Fixture::new() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let stone = Fixture::state("minecraft:stone");
    let air = Fixture::state("minecraft:air");
    let environment = Environment::default();
    let mut cases = Cases(0x5261_696e_536f_756e);
    // The stones of the last case, taken away for the next.
    let mut placed: Vec<[i32; 3]> = Vec::new();
    for (n, &(particles_want, sounds_want, hash_want)) in CASES.iter().enumerate() {
        let high = i64::from(cases.next());
        let seed = (high << 32) ^ (i64::from(cases.next()) & 0xFFFF_FFFF);
        let place = |cases: &mut Cases| {
            f64::from(cases.below(40) - 20) + f64::from(cases.below(1000)) / 1000.0
        };
        let cam_x = place(&mut cases);
        let cam_y = f64::from(cases.below(250) - 50) + f64::from(cases.below(1000)) / 1000.0;
        let cam_z = place(&mut cases);
        let camera = [cam_x, cam_y, cam_z];
        let [cx, cy, cz] = camera.map(|v| v.floor() as i32);
        let radius = 3 + cases.below(8);
        let status = [
            ParticleStatus::All,
            ParticleStatus::Decreased,
            ParticleStatus::Minimal,
        ][cases.below(3) as usize];
        let rain = if cases.below(4) == 0 {
            1.0
        } else {
            cases.below(1001) as f32 / 1000.0
        };
        let mut time = if cases.below(4) == 0 {
            i64::from(cases.below(1 << 30)) * 4096 + i64::from(cases.below(4096))
        } else {
            i64::from(cases.below(300_000))
        };
        let spread = 1 + cases.below(16);
        for p in placed.drain(..) {
            f.level.set_block(p[0], p[1], p[2], air);
        }
        for i in 0..441 {
            let h = if cases.below(10) == 0 {
                -64
            } else {
                (cy + cases.below(2 * spread + 1) - spread).max(-63)
            };
            let (x, z) = (cx - 10 + i % 21, cz - 10 + i / 21);
            if h > -64 {
                f.level.set_block(x, h - 1, z, stone);
                placed.push([x, h - 1, z]);
            }
        }
        // The weather drawn is the sky's (the Weather Changer's when it is on); the
        // level's, the server's, is left clear: only the sky's may count.
        let drawn = Weather {
            rain,
            thunder: 0.0,
            possible: true,
        };
        f.level.weather = Weather { rain: 0.0, ..drawn };
        let mut ambient = Ambient::new();
        ambient.weather_radius = radius;
        ambient.rain_sound_time = cases.below(4);
        let mut engine = ParticleEngine::new(seed);
        engine.set_status(status);
        engine.listen_only();
        let ticks = 1 + cases.below(12);
        let mut hash = Hash(0xcbf2_9ce4_8422_2325);
        let (mut particles, mut sounds) = (0, 0);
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
            camera,
            scoping_eye: None,
            nearest_player: &nobody,
            entity_position: &|_| None,
        };
        for _ in 0..ticks {
            let around = Around {
                sky: Sky {
                    level,
                    weather: drawn,
                    blocks,
                    tags,
                },
                game_time: time,
                sky_darken: 0,
                environment: &environment,
                foliage: &foliage,
            };
            engine.tick_rain(&world, &mut ambient, &around);
            for (p, at, _) in engine.heard() {
                particles += 1;
                hash.word(9);
                hash.word(p.kind.id() as i32);
                for v in at {
                    hash.long(v.to_bits() as i64);
                }
            }
            if let Some(sound) = engine.take_rain_sound() {
                sounds += 1;
                let (event, volume, pitch) = sound.sound();
                hash.word(10);
                hash.word(if sound.above { 2 } else { 1 });
                assert_eq!(event.ends_with(".above"), sound.above);
                // `SoundSource.WEATHER`'s ordinal.
                hash.word(3);
                for v in sound.position {
                    hash.long(v.to_bits() as i64);
                }
                hash.word(volume.to_bits() as i32);
                hash.word(pitch.to_bits() as i32);
                hash.long(next_long(&mut LegacyRandom::new(sound.seed)));
            }
            hash.word(ambient.rain_sound_time);
            time += 1;
        }
        assert_eq!(
            (particles, sounds, hash.0),
            (particles_want, sounds_want, hash_want),
            "case {n}: camera {camera:?}, radius {radius}, {status:?}, rain {rain}"
        );
    }
}
