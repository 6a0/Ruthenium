//! `LightningBolt` on the client (LightningBolt.java): the thunder and the impact it
//! sounds on its first tick, the flashes it makes the sky give while it lives
//! (`level.setSkyFlashTime(2)`), the seed its jagged shape is drawn by, which a new
//! flash draws again, and when it leaves the level by itself.
//!
//! Vanilla's bolt draws from the entity's own random, which is seeded from the clock
//! (`Entity.random`, `RandomSource.create()`): the client's flashes and shapes are its
//! own, not the server's. Here the seed comes from the bolt's UUID and id, and the draws
//! follow vanilla's order from there: the UUID's two longs (`Mth.createInsecureUUID` in
//! the constructor), the seed, the number of flashes, then each tick's.
//!
//! Not here: a bolt striking water draws `Entity.baseTick`'s splash from the same
//! random; fire, copper and lightning rods are the server's (`spawnFire` does nothing
//! on the client).

use ruthenium_javamath::random::JavaRandom;

use super::Entities;

/// The thunder a bolt sounds as it strikes, and the impact (`SoundEvents`).
pub const THUNDER: &str = "minecraft:entity.lightning_bolt.thunder";
pub const IMPACT: &str = "minecraft:entity.lightning_bolt.impact";
/// Their volumes (LightningBolt.java:80-101): the thunder is heard across the loaded
/// world, the impact from 32 blocks.
pub const THUNDER_VOLUME: f32 = 10000.0;
pub const IMPACT_VOLUME: f32 = 2.0;
/// `setSkyFlashTime(2)`: the ticks a flash lasts from the bolt's tick.
pub const SKY_FLASH_TICKS: i32 = 2;

/// `random.nextLong()`.
fn next_long(random: &mut JavaRandom) -> i64 {
    (i64::from(random.next(32)) << 32).wrapping_add(i64::from(random.next(32)))
}

/// One bolt's own state (`life`, `flashes`, `seed` and its random).
#[derive(Debug, Clone, PartialEq)]
pub struct Bolt {
    life: i32,
    flashes: i32,
    seed: i64,
    random: JavaRandom,
}

/// What one tick of a bolt does.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BoltTick {
    /// On its first tick, unless it is silent: the thunder's pitch and the impact's.
    pub sounds: Option<(f32, f32)>,
    /// It flashes this tick: the sky flashes for [`SKY_FLASH_TICKS`] from now.
    pub flash: bool,
    /// It has done its flashes and leaves the level (`discard`).
    pub discard: bool,
}

impl Bolt {
    /// The constructor (LightningBolt.java:43-47) on a random seeded with `seed`, after
    /// `Entity`'s own draw of a UUID.
    pub fn new(seed: i64) -> Bolt {
        let mut random = JavaRandom::new(seed);
        next_long(&mut random);
        next_long(&mut random);
        let seed = next_long(&mut random);
        let flashes = random.next_int(3) + 1;
        Bolt {
            life: 2,
            flashes,
            seed,
            random,
        }
    }

    /// It has not ticked yet.
    pub fn is_new(&self) -> bool {
        self.life == 2
    }

    /// The seed its shape is drawn by (`LightningBoltRenderState.seed`).
    pub fn seed(&self) -> i64 {
        self.seed
    }

    /// `LightningBolt.tick` on the client (LightningBolt.java:75-158).
    pub fn tick(&mut self, silent: bool) -> BoltTick {
        let mut out = BoltTick::default();
        if self.life == 2 && !silent {
            let thunder = 0.8 + self.random.next_float() * 0.2;
            let impact = 0.5 + self.random.next_float() * 0.2;
            out.sounds = Some((thunder, impact));
        }
        self.life -= 1;
        if self.life < 0 {
            if self.flashes == 0 {
                out.discard = true;
            } else if self.life < -self.random.next_int(10) {
                self.flashes -= 1;
                self.life = 1;
                self.seed = next_long(&mut self.random);
            }
        }
        out.flash = self.life >= 0;
        out
    }
}

/// A bolt's tick as the level hears and sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoltEvent {
    /// Where it is (its feet).
    pub position: [f64; 3],
    pub tick: BoltTick,
}

/// A bolt as drawing needs it (`LightningBoltRenderState`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoltRecord {
    pub position: [f64; 3],
    pub seed: i64,
}

/// The seed a bolt the server adds is given in place of vanilla's clock.
pub(crate) fn bolt_seed(uuid: u128, id: i32) -> i64 {
    (uuid as i64) ^ ((uuid >> 64) as i64).rotate_left(17) ^ i64::from(id)
}

impl Entities {
    /// A bolt's tick: what it sounds and flashes is kept for the level
    /// ([`Entities::take_bolt_events`]); one that is done leaves.
    pub(super) fn bolt_tick(&mut self, id: i32) {
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let silent = e.silent;
        let position = e.position;
        let Some(bolt) = e.bolt.as_deref_mut() else {
            return;
        };
        let tick = bolt.tick(silent);
        if tick.discard {
            e.removed = true;
        }
        if tick.sounds.is_some() || tick.flash {
            self.bolt_events.push(BoltEvent { position, tick });
        }
    }

    /// What the bolts sounded and flashed since the last call.
    pub fn take_bolt_events(&mut self) -> Vec<BoltEvent> {
        std::mem::take(&mut self.bolt_events)
    }

    /// The bolts in the level, to draw.
    pub fn bolt_records(&self) -> impl Iterator<Item = BoltRecord> + '_ {
        self.entities
            .values()
            .filter(|e| !e.removed)
            .filter_map(|e| {
                e.bolt.as_deref().map(|b| BoltRecord {
                    position: e.position,
                    seed: b.seed(),
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("lightning_golden.rs");

    /// A bolt's ticks until it leaves, as the golden writes them: per tick the sounds'
    /// pitches' bits (or 0), whether it flashed, its seed after the tick; and the tick it
    /// leaves on.
    fn run(seed: i64, silent: bool) -> (Vec<(u32, u32, bool, i64)>, usize) {
        let mut bolt = Bolt::new(seed);
        let mut ticks = Vec::new();
        for n in 0..200 {
            let t = bolt.tick(silent);
            let (thunder, impact) = t.sounds.map_or((0, 0), |(a, b)| (a.to_bits(), b.to_bits()));
            ticks.push((thunder, impact, t.flash, bolt.seed()));
            if t.discard {
                return (ticks, n);
            }
        }
        (ticks, usize::MAX)
    }

    #[test]
    fn bolts_flash_and_sound_as_vanillas_do_from_the_same_seed() {
        for &(seed, silent, first_seed, flashes, ticks, end) in BOLTS {
            let bolt = Bolt::new(seed);
            assert_eq!(
                (bolt.seed, bolt.flashes),
                (first_seed, flashes),
                "seed {seed}"
            );
            let (got, got_end) = run(seed, silent);
            assert_eq!(got_end, end, "seed {seed}");
            assert_eq!(got, ticks.to_vec(), "seed {seed}");
        }
    }

    #[test]
    fn a_bolt_sounds_once_flashes_from_its_first_tick_and_leaves_after_its_flashes() {
        let (ticks, end) = run(7, false);
        assert!(ticks[0].0 != 0 && ticks[0].2, "{ticks:?}");
        assert!(ticks[1..].iter().all(|t| t.0 == 0));
        // Two ticks a flash, one tick dark at least between them.
        let flashes = ticks.windows(2).filter(|w| w[1].2 && !w[0].2).count() + 1;
        assert_eq!(flashes, Bolt::new(7).flashes as usize + 1);
        assert!(!ticks[end].2);
        // A silent bolt makes no sound (and draws no pitches).
        let (quiet, _) = run(7, true);
        assert!(quiet.iter().all(|t| t.0 == 0) && quiet[0].2);
    }
}
