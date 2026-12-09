//! `LightningBolt` on the client (LightningBolt.java): `Entity.baseTick`'s water splash
//! (`Entity.java:530-578, 1682-1747`) when a bolt enters water after its first tick, the
//! thunder and the impact it sounds on its first tick, the flashes it makes the sky give
//! while it lives (`level.setSkyFlashTime(2)`), the seed its jagged shape is drawn by,
//! which a new flash draws again, and when it leaves the level by itself.
//!
//! Vanilla's bolt draws from the entity's own random, which is seeded from the clock
//! (`Entity.random`, `RandomSource.create()`): the client's flashes and shapes are its
//! own, not the server's. Here the seed comes from the bolt's UUID and id, and the draws
//! follow vanilla's order from there: the UUID's two longs (`Mth.createInsecureUUID` in
//! the constructor), the seed, the number of flashes, then each tick's (`super.tick()`
//! before `LightningBolt.tick`).
//!
//! Fire, copper and lightning rods are the server's (`spawnFire` does nothing on the
//! client).

use ruthenium_javamath::{mth, random::JavaRandom};

use crate::player::Env;

use super::{Entities, touches_water};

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

/// One bolt's own state (`life`, `flashes`, `seed`, water state and its random).
#[derive(Debug, Clone, PartialEq)]
pub struct Bolt {
    life: i32,
    flashes: i32,
    seed: i64,
    /// `Entity.wasTouchingWater`; `None` on the first tick (`Entity.firstTick`,
    /// Entity.java:256, 578, 1688).
    was_in_water: Option<bool>,
    random: JavaRandom,
}

/// `Entity.doWaterSplashEffect` (Entity.java:1708-1747) for a zero-width lightning bolt
/// (`EntityTypes.java:627`): one bubble and one splash particle at `(x, floor(y) + 1, z)`.
/// On the client `Entity.playSound` sends `except = null` to `ClientLevel.playSeededSound`
/// (Entity.java:1526, ClientLevel.java:691), so no client-side splash sound plays, though
/// its pitch draws still advance the bolt's random.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoltSplash {
    /// Bubble particle spawn position `[x, floor(y) as f32 as f64 + 1.0, z]`.
    pub position: [f64; 3],
    /// Bubble velocity (`movement.y - random.nextDouble() * 0.2F`).
    pub bubble_vel: [f64; 3],
    /// Splash velocity (`movement`).
    pub splash_vel: [f64; 3],
}

/// What one tick of a bolt does.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BoltTick {
    /// Entering water after the first tick (`Entity.doWaterSplashEffect`).
    pub splash: Option<BoltSplash>,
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
            was_in_water: None,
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

    /// `Entity.doWaterSplashEffect` (Entity.java:1708-1747) for a bolt (`width == 0.0`,
    /// so `1.0 + width * 20.0 == 1.0`: one bubble, one splash).
    fn water_splash(&mut self, position: [f64; 3], movement: [f64; 3]) -> BoltSplash {
        // Sound pitch argument evaluated before `Entity.playSound` (Entity.java:1718-1720).
        let _ = self.random.next_float();
        let _ = self.random.next_float();
        let yt = mth::floor(position[1]) as f32;
        let y = f64::from(yt + 1.0);
        // Bubble loop (1 iteration; width is 0 so xo and zo are 0, still advancing random).
        let _ = self.random.next_double();
        let _ = self.random.next_double();
        let yd = movement[1] - self.random.next_double() * 0.200_000_002_980_232_24;
        // Splash loop (1 iteration).
        let _ = self.random.next_double();
        let _ = self.random.next_double();
        BoltSplash {
            position: [position[0], y, position[2]],
            bubble_vel: [movement[0], yd, movement[2]],
            splash_vel: movement,
        }
    }

    /// `LightningBolt.tick` on the client (LightningBolt.java:75-158), starting with
    /// `super.tick()` -> `Entity.baseTick()` -> `updateFluidInteraction()`
    /// (Entity.java:530-578, 1682-1747).
    pub fn tick(
        &mut self,
        silent: bool,
        in_water: bool,
        position: [f64; 3],
        movement: [f64; 3],
    ) -> BoltTick {
        let mut out = BoltTick::default();
        if in_water && self.was_in_water == Some(false) {
            out.splash = Some(self.water_splash(position, movement));
        }
        self.was_in_water = Some(in_water);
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
    /// A bolt's tick: what it splashes, sounds and flashes is kept for the level
    /// ([`Entities::take_bolt_events`]); one that is done leaves.
    pub(super) fn bolt_tick(&mut self, id: i32, env: &Env<'_>) {
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let silent = e.silent;
        let position = e.position;
        let movement = e.delta;
        let in_water = touches_water(env, &e.bounding_box);
        let Some(bolt) = e.bolt.as_deref_mut() else {
            return;
        };
        let tick = bolt.tick(silent, in_water, position, movement);
        if tick.discard {
            e.removed = true;
        }
        if tick.sounds.is_some() || tick.flash || tick.splash.is_some() {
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
            let t = bolt.tick(silent, false, [0.0; 3], [0.0; 3]);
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

    #[test]
    fn water_splash_runs_only_on_entering_water_after_first_tick_and_draws_from_bolt_random() {
        let pos = [1.5, 64.25, -2.5];
        let vel = [0.1, -0.5, 0.2];
        // Spawning in water (first tick): `firstTick` suppresses the splash (Entity.java:1688).
        let mut wet_start = Bolt::new(11);
        let t0 = wet_start.tick(false, true, pos, vel);
        assert_eq!(t0.splash, None);
        // Staying in water on tick 2: `wasTouchingWater` is already true, still no splash.
        let t1 = wet_start.tick(false, true, pos, vel);
        assert_eq!(t1.splash, None);
        // Leaving water then re-entering splashes on re-entry.
        let t2 = wet_start.tick(false, false, pos, vel);
        assert_eq!(t2.splash, None);
        let t3 = wet_start.tick(false, true, pos, vel);
        let splash = t3.splash.expect("re-entering water splashes");
        assert_eq!(splash.position, [1.5, 65.0, -2.5]);
        assert_eq!(splash.splash_vel, vel);
        assert!(splash.bubble_vel[1] <= vel[1] && splash.bubble_vel[1] >= vel[1] - 0.200_000_01);

        // Entering water on tick 2 after dry tick 1 advances the bolt's own random
        // by 2 floats + 5 doubles before `LightningBolt.tick`'s own draws.
        let mut dry = Bolt::new(42);
        let mut enters = Bolt::new(42);
        dry.tick(false, false, pos, vel);
        enters.tick(false, false, pos, vel);
        // Expected random draw sequence for `water_splash`:
        let mut expected_rng = enters.random;
        let _ = expected_rng.next_float();
        let _ = expected_rng.next_float();
        let _ = expected_rng.next_double();
        let _ = expected_rng.next_double();
        let expected_yd = vel[1] - expected_rng.next_double() * 0.200_000_002_980_232_24;
        let _ = expected_rng.next_double();
        let _ = expected_rng.next_double();

        let splashed = enters.tick(false, true, pos, vel);
        let s = splashed.splash.expect("entering water on tick 2 splashes");
        assert_eq!(s.position, [1.5, 65.0, -2.5]);
        assert_eq!(s.bubble_vel, [vel[0], expected_yd, vel[2]]);
        assert_eq!(s.splash_vel, vel);
        assert_eq!(enters.random, expected_rng);
        // Staying in water on tick 3 does not splash again, and its random diverged from dry's.
        let again = enters.tick(false, true, pos, vel);
        assert_eq!(again.splash, None);
        dry.tick(false, false, pos, vel);
        assert_ne!(enters.random, dry.random);
    }
}
