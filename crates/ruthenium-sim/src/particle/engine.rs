//! The particles of a level: vanilla's `ParticleEngine`, with the level's side of making
//! them (`ClientLevel.addParticle` and the Particles option's rule).
//!
//! A particle made during a tick or by a packet waits in a queue; the engine's tick
//! moves the particles it has, lets the emitters make theirs, and only then takes the
//! queue in. At most 16384 are kept; from 12288 on a new one gets in less and less
//! often. What is over is dropped: nothing here grows without bound or waits.

use std::sync::Arc;

use ruthenium_data::v26_3::registries::{Item, ParticleType, SoundEvent};
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::packets::ParticleStatus;
use ruthenium_protocol::particle::{Particle as Options, ParticleData};

use super::event_groups::{ElderGuardian, Pickup};
use super::piece::kinds_special::{self, FireworkSound, SpecialSeed, Starter};
use super::piece::{Particle, Spawned, World, channel};
use super::record::{ParticleSnapshot, Pick, Sprite};

/// `ParticleGroup.MAX_PARTICLES`: how many particles of one render type are kept.
pub const MAX_PARTICLES: usize = 16384;
/// `RESERVOIR_START`: from here on new particles are let in by chance.
const RESERVOIR_START: usize = 12288;
const RESERVOIR_SIZE: f32 = 4096.0;

/// Beyond this distance from the camera, squared, a particle that doesn't override the
/// limiter isn't made (`doAddParticle`: 32 blocks).
const MAX_DISTANCE_SQUARED: f64 = 1024.0;

/// An entity as the emitters that follow one read it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntitySpot {
    pub position: [f64; 3],
    pub width: f32,
    pub height: f32,
    pub delta: [f64; 3],
}

impl EntitySpot {
    /// `getX(progress)` and its like: from the feet's middle, in widths and heights.
    pub(crate) fn at(&self, progress: [f64; 3]) -> [f64; 3] {
        [
            self.position[0] + f64::from(self.width) * progress[0],
            self.position[1] + f64::from(self.height) * progress[1],
            self.position[2] + f64::from(self.width) * progress[2],
        ]
    }
}

/// `HugeExplosionSeedParticle`: eight ticks of six explosions each around where it is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExplosionSeed {
    pos: [f64; 3],
    random: LegacyRandom,
    age: i32,
    removed: bool,
}

const SEED_LIFETIME: i32 = 8;

impl ExplosionSeed {
    pub(crate) fn new(seed: i64, pos: [f64; 3]) -> ExplosionSeed {
        // The base particle's draws come first: its lifetime, its throw.
        let mut random = LegacyRandom::new(seed);
        for _ in 0..6 {
            random.next_float();
        }
        ExplosionSeed {
            pos,
            random,
            age: 0,
            removed: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_removed(&self) -> bool {
        self.removed
    }

    /// The six places and the size this tick's explosions are asked for with.
    pub(crate) fn tick(&mut self) -> [([f64; 3], f64); 6] {
        let size = f64::from(self.age as f32 / SEED_LIFETIME as f32);
        let r = &mut self.random;
        let mut spread = || {
            let (a, b) = (r.next_double(), r.next_double());
            (a - b) * 4.0
        };
        let mut out = [([0.0; 3], size); 6];
        for o in &mut out {
            let (dx, dy, dz) = (spread(), spread(), spread());
            o.0 = [self.pos[0] + dx, self.pos[1] + dy, self.pos[2] + dz];
        }
        self.age += 1;
        if self.age == SEED_LIFETIME {
            self.removed = true;
        }
        out
    }
}

/// `TrackingEmitter`: for a few ticks, up to sixteen particles a tick out of an entity's
/// middle.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TrackingEmitter {
    entity: i32,
    /// Where the entity was last seen: it goes on from there once the entity is gone.
    spot: EntitySpot,
    kind: ParticleType,
    random: LegacyRandom,
    life: i32,
    lifetime: i32,
}

/// A particle that is not drawn (`NoRenderParticle`): it makes others while it lives.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NoRender {
    /// `HugeExplosionSeedParticle`.
    Explosion(ExplosionSeed),
    /// The emitters of creatures, effects and special blocks ([`SpecialSeed`]).
    Special(Box<SpecialSeed>),
}

impl NoRender {
    /// Its tick: what it makes goes to `spawn`, or (`engine`) straight to the engine as
    /// vanilla's do.
    fn tick(&mut self, engine: &mut ParticleEngine, world: &World<'_>, spawn: &mut Vec<Spawned>) {
        match self {
            NoRender::Explosion(seed) => {
                for (pos, size) in seed.tick() {
                    spawn.push(Spawned::Add {
                        particle: Options::simple(ParticleType::Explosion),
                        pos,
                        vel: [size, 0.0, 0.0],
                    });
                }
            }
            NoRender::Special(seed) => seed.tick(engine, world),
        }
    }

    fn removed(&self) -> bool {
        match self {
            NoRender::Explosion(seed) => seed.removed,
            NoRender::Special(seed) => seed.removed(),
        }
    }
}

/// One explosion of a firework (`FireworkExplosion`), as a rocket's item says it. With no
/// colours it is black (`DyeColor.BLACK`'s firework colour).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FireworkBurst {
    /// `FireworkExplosion.Shape`'s id: small ball, large ball, star, creeper, burst.
    pub shape: i32,
    /// 0xRRGGBB.
    pub colours: Vec<i32>,
    pub fade_colours: Vec<i32>,
    pub trail: bool,
    pub twinkle: bool,
}

/// A particle asked for: kind and data, place, speed (tests).
#[cfg(test)]
pub(crate) type Heard = (Options, [f64; 3], [f64; 3]);

/// What waits for the engine's tick to be taken in.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pending {
    Quad(Box<Particle>),
    NoRender(NoRender),
    /// `ElderGuardianParticle` and `ItemPickupParticle`, each in a group of its own.
    Guardian(ElderGuardian),
    Pickup(Box<Pickup>),
}

/// Where the seeds of the particles' own generators come from (`RandomSupport`'s unique
/// seeds: a product that never repeats, mixed with the clock).
#[derive(Debug, Clone)]
struct Seeds {
    uniquifier: i64,
    salt: i64,
}

impl Seeds {
    fn new(salt: i64) -> Seeds {
        Seeds {
            uniquifier: 8_682_522_807_148_012,
            salt,
        }
    }

    fn next(&mut self) -> i64 {
        self.uniquifier = self.uniquifier.wrapping_mul(1_181_783_497_276_652_981);
        self.salt = self.salt.wrapping_add(0x9E37_79B9_7F4A_7C15_u64 as i64);
        self.uniquifier ^ self.salt
    }
}

/// An explosion whose blocks throw particles out this tick (`ClientExplosionTracker`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TrackedExplosion {
    pub center: [f64; 3],
    pub radius: f32,
    pub block_count: i32,
    pub particles: Vec<ruthenium_protocol::particle::ExplosionParticle>,
}

#[derive(Debug)]
pub struct ParticleEngine {
    quads: Vec<Particle>,
    seeds: Vec<NoRender>,
    emitters: Vec<TrackingEmitter>,
    pending: Vec<Pending>,
    /// `ParticleEngine.random`: the providers' choices and who gets in when it is full.
    pub(super) random: LegacyRandom,
    /// `SpellParticle.RANDOM`: what all effect particles drift by.
    pub(super) spell_random: LegacyRandom,
    /// The level's and the packet listener's generators, as far as particles draw on
    /// them: where a packet's particles land, what a level event throws.
    pub(crate) level_random: LegacyRandom,
    seed_source: Seeds,
    /// Seeds the next particles take instead (tests).
    forced_seeds: Vec<i64>,
    status: ParticleStatus,
    enabled: bool,
    pub(crate) explosions: Vec<TrackedExplosion>,
    snapshot: Arc<ParticleSnapshot>,
    sequence: u64,
    /// Particles dropped because the engine or its queue was full.
    dropped: u64,
    /// What particles' ticks asked for, kept from tick to tick.
    spawned: Vec<Spawned>,
    /// What was asked of `add_with`, while a test listens.
    #[cfg(test)]
    requests: Option<Vec<Heard>>,
    /// A test that listens only: what is asked is not made.
    #[cfg(test)]
    only_listening: bool,
    /// The sounds fireworks asked for since the session last took them.
    pub(crate) sounds: Vec<FireworkSound>,
    /// `trackedParticleCounts`: the particles kept or waiting that count against
    /// `ParticleLimit.SPORE_BLOSSOM`.
    limited: usize,
    /// What particles' ticks asked to be heard, for the session to play: the sound,
    /// its volume and where.
    world_sounds: Vec<(SoundEvent, f32, [f64; 3])>,
    /// The elder guardians' faces and the items flying to their pickers
    /// ([`super::event_groups`]).
    pub(crate) guardians: Vec<ElderGuardian>,
    pub(crate) pickups: Vec<Pickup>,
    /// The rain's sound the last weather tick asked for, for the session to play.
    pub(crate) rain_sound: Option<super::ambient::RainSound>,
}

impl ParticleEngine {
    /// An engine whose generators start from `seed` (the clock, outside tests).
    pub fn new(seed: i64) -> ParticleEngine {
        ParticleEngine {
            quads: Vec::new(),
            seeds: Vec::new(),
            emitters: Vec::new(),
            pending: Vec::new(),
            random: LegacyRandom::new(seed ^ 0x5041_5254),
            spell_random: LegacyRandom::new(seed ^ 0x5350_454C),
            level_random: LegacyRandom::new(seed ^ 0x4C45_564C),
            seed_source: Seeds::new(seed),
            forced_seeds: Vec::new(),
            status: ParticleStatus::All,
            enabled: true,
            explosions: Vec::new(),
            snapshot: ParticleSnapshot::empty(),
            sequence: 0,
            dropped: 0,
            spawned: Vec::new(),
            #[cfg(test)]
            requests: None,
            #[cfg(test)]
            only_listening: false,
            limited: 0,
            world_sounds: Vec::new(),
            sounds: Vec::new(),
            guardians: Vec::new(),
            pickups: Vec::new(),
            rain_sound: None,
        }
    }

    /// From now on, remembers every particle asked of `add_with` (whether made or not),
    /// for a test of what makes particles.
    #[cfg(test)]
    pub(crate) fn listen(&mut self) {
        self.requests = Some(Vec::new());
    }

    /// As `listen`, but what is asked is not made (as the golden tools' levels do).
    #[cfg(test)]
    pub(crate) fn listen_only(&mut self) {
        self.listen();
        self.only_listening = true;
    }

    /// What was asked since `listen` or the last call: kind and data, place, speed.
    #[cfg(test)]
    pub(crate) fn heard(&mut self) -> Vec<Heard> {
        self.requests
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The Particles option (All, Decreased, Minimal).
    pub fn set_status(&mut self, status: ParticleStatus) {
        self.status = status;
    }

    pub fn status(&self) -> ParticleStatus {
        self.status
    }

    /// Switched off, nothing is made and what there is goes (a development switch).
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled && !enabled {
            self.clear();
        }
        self.enabled = enabled;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// `clearParticles`: a new level, or new resources.
    pub fn clear(&mut self) {
        let had = !self.snapshot.records.is_empty()
            || self.snapshot.unseen != 0
            || !self.snapshot.guardians.is_empty()
            || !self.snapshot.pickups.is_empty();
        self.quads.clear();
        self.guardians.clear();
        self.pickups.clear();
        self.seeds.clear();
        self.emitters.clear();
        self.pending.clear();
        self.explosions.clear();
        self.limited = 0;
        self.sounds.clear();
        self.world_sounds.clear();
        if had {
            self.sequence += 1;
            self.snapshot = Arc::new(ParticleSnapshot {
                sequence: self.sequence,
                ..ParticleSnapshot::default()
            });
        }
    }

    /// How many particles are drawn, how many wait for the next tick, and how many
    /// were dropped for want of room.
    pub fn counts(&self) -> (usize, usize, u64) {
        (self.quads.len(), self.pending.len(), self.dropped)
    }

    /// What the last tick left, for drawing.
    pub fn snapshot(&self) -> &Arc<ParticleSnapshot> {
        &self.snapshot
    }

    #[cfg(test)]
    pub(crate) fn force_seeds(&mut self, seeds: &[i64]) {
        self.forced_seeds = seeds.iter().rev().copied().collect();
    }

    #[cfg(test)]
    pub(crate) fn quads(&self) -> &[Particle] {
        &self.quads
    }

    /// Starts the engine's, the spell particles' and the level's generators anew (tests).
    #[cfg(test)]
    pub(crate) fn seed_generators(&mut self, engine: i64, spell: i64, level: i64) {
        self.random = LegacyRandom::new(engine);
        self.spell_random = LegacyRandom::new(spell);
        self.level_random = LegacyRandom::new(level);
    }

    /// What waits for the next tick, taken out of the queue (tests).
    #[cfg(test)]
    pub(crate) fn take_made(&mut self) -> (Vec<Particle>, Vec<NoRender>) {
        let (mut quads, mut seeds) = (Vec::new(), Vec::new());
        for made in self.pending.drain(..) {
            match made {
                Pending::Quad(p) => quads.push(*p),
                Pending::NoRender(s) => seeds.push(s),
                Pending::Guardian(_) | Pending::Pickup(_) => {}
            }
        }
        (quads, seeds)
    }

    #[cfg(test)]
    pub(crate) fn emitter_count(&self) -> usize {
        self.emitters.len()
    }

    /// The seed of the next particle's own generator.
    pub(crate) fn next_particle_seed(&mut self) -> i64 {
        self.next_seed()
    }

    fn next_seed(&mut self) -> i64 {
        match self.forced_seeds.pop() {
            Some(seed) => seed,
            None => self.seed_source.next(),
        }
    }

    /// `calculateParticleLevel`: Decreased drops one in three; Minimal lets one in ten
    /// of those that should always show through as Decreased.
    fn particle_level(&mut self, always_show: bool) -> ParticleStatus {
        let mut level = self.status;
        if always_show && level == ParticleStatus::Minimal && self.level_random.next_int(10) == 0 {
            level = ParticleStatus::Decreased;
        }
        if level == ParticleStatus::Decreased && self.level_random.next_int(3) == 0 {
            level = ParticleStatus::Minimal;
        }
        level
    }

    /// `ClientLevel.addParticle(particle, x, y, z, xd, yd, zd)`.
    pub fn add(&mut self, world: &World<'_>, particle: &Options, pos: [f64; 3], vel: [f64; 3]) {
        self.add_with(world, particle, false, false, pos, vel);
    }

    /// `ClientLevel.addParticle` with its flags (`doAddParticle`): a kind that overrides
    /// the limiter is always made; another only within 32 blocks of the camera, and
    /// not when the option's rule says Minimal.
    pub fn add_with(
        &mut self,
        world: &World<'_>,
        particle: &Options,
        override_limiter: bool,
        always_show: bool,
        pos: [f64; 3],
        vel: [f64; 3],
    ) {
        if !self.enabled {
            return;
        }
        #[cfg(test)]
        if let Some(heard) = &mut self.requests {
            heard.push((particle.clone(), pos, vel));
            if self.only_listening {
                return;
            }
        }
        let override_limiter = override_limiter || overrides_limiter(particle.kind);
        let level = self.particle_level(always_show);
        let d = [
            world.camera[0] - pos[0],
            world.camera[1] - pos[1],
            world.camera[2] - pos[2],
        ];
        let far = d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > MAX_DISTANCE_SQUARED;
        if override_limiter || (!far && level != ParticleStatus::Minimal) {
            self.create(world, particle, pos, vel);
        }
    }

    /// `ParticleEngine.createParticle`: the kind's provider makes it, if the kind has one
    /// here, and it joins the queue.
    pub fn create(&mut self, world: &World<'_>, particle: &Options, pos: [f64; 3], vel: [f64; 3]) {
        if !self.enabled {
            return;
        }
        if let Some(made) = self.make(world, particle, pos, vel) {
            self.queue(made);
        }
    }

    /// `ParticleEngine.add`: straight into the queue, whatever the option says.
    pub(crate) fn add_quad(&mut self, particle: Particle) {
        if self.enabled {
            self.queue(Pending::Quad(Box::new(particle)));
        }
    }

    /// `ParticleEngine.add` of an `ItemPickupParticle`: `entity` flying into `target`
    /// (at `feet`, its eyes `eye_height` up) over the next three ticks.
    pub fn pickup(
        &mut self,
        entity: crate::scene::EntityRecord,
        target: i32,
        feet: [f64; 3],
        eye_height: f32,
    ) {
        if self.enabled {
            let p = Pickup::new(entity, target, feet, eye_height);
            self.queue(Pending::Pickup(Box::new(p)));
        }
    }

    /// `ClientLevel.createFireworks`: a rocket's explosions, as `FireworkParticles.Starter`
    /// makes them (`vel`: the rocket's speed), with their sounds. A rocket with none
    /// puffs two to four poofs.
    pub fn create_fireworks(
        &mut self,
        world: &World<'_>,
        pos: [f64; 3],
        vel: [f64; 3],
        bursts: &[FireworkBurst],
    ) {
        self.create_fireworks_with(world, pos, vel, bursts, true);
    }

    /// `createFireworks` of a rocket that is silent (`play_sound` false) or not: a
    /// silent one's starter plays nothing, and so draws no pitch.
    pub fn create_fireworks_with(
        &mut self,
        world: &World<'_>,
        pos: [f64; 3],
        vel: [f64; 3],
        bursts: &[FireworkBurst],
        play_sound: bool,
    ) {
        if !self.enabled {
            return;
        }
        if bursts.is_empty() {
            // The loop draws its bound anew every time round.
            let mut i = 0;
            while i < self.level_random.next_int(3) + 2 {
                let x = self.level_random.next_gaussian() * 0.05;
                let z = self.level_random.next_gaussian() * 0.05;
                self.add(
                    world,
                    &Options::simple(ParticleType::Poof),
                    pos,
                    [x, 0.005, z],
                );
                i += 1;
            }
            return;
        }
        let starter = Starter::new(self.next_seed(), pos, vel, bursts.to_vec(), play_sound);
        let seed = SpecialSeed::Fireworks(Box::new(starter));
        self.queue(Pending::NoRender(NoRender::Special(Box::new(seed))));
    }

    /// The sounds fireworks asked for since the last call (`playLocalSound`'s blasts and
    /// twinkles), oldest first.
    pub fn take_sounds(&mut self) -> Vec<FireworkSound> {
        std::mem::take(&mut self.sounds)
    }

    fn queue(&mut self, made: Pending) {
        // `ParticleEngine.add`: a kind with a limit is not made past it.
        if let Pending::Quad(p) = &made
            && p.limited()
        {
            if self.limited >= SPORE_BLOSSOM_LIMIT {
                return;
            }
            self.limited += 1;
        }
        // What the engine could never take in is not kept either.
        if self.pending.len() >= MAX_PARTICLES {
            self.dropped += 1;
            self.forget_limited(&made);
        } else {
            self.pending.push(made);
        }
    }

    /// Whether the queue is as full as it gets: more particles would only be dropped.
    pub(crate) fn queue_full(&self) -> bool {
        self.pending.len() >= MAX_PARTICLES
    }

    /// A picture any of a kind's, by the engine's generator (`SpriteSet.get(random)`).
    pub(super) fn drawn(&mut self, set: ParticleType) -> Sprite {
        Sprite::Sheet {
            set,
            pick: Pick::Drawn(self.random.next(31)),
        }
    }

    /// The kind's provider (`ParticleResources.registerProviders`), for the kinds a
    /// fight shows. `None` for the others, and for a block that leaves no pieces.
    fn make(
        &mut self,
        world: &World<'_>,
        particle: &Options,
        pos: [f64; 3],
        vel: [f64; 3],
    ) -> Option<Pending> {
        use ParticleType as T;
        let kind = particle.kind;
        let quad = |p: Particle| Some(Pending::Quad(Box::new(p)));
        match (kind, &particle.data) {
            (T::Crit, _) => {
                let sprite = self.drawn(kind);
                quad(Particle::crit(self.next_seed(), pos, vel, sprite))
            }
            (T::EnchantedHit, _) => {
                let sprite = self.drawn(kind);
                quad(Particle::enchanted_hit(self.next_seed(), pos, vel, sprite))
            }
            (T::DamageIndicator, _) => {
                let sprite = self.drawn(kind);
                quad(Particle::damage_indicator(
                    self.next_seed(),
                    pos,
                    vel,
                    sprite,
                ))
            }
            (T::SweepAttack, _) => quad(Particle::sweep(self.next_seed(), pos, vel[0], kind)),
            (T::Explosion, _) => quad(Particle::explosion(self.next_seed(), pos, vel[0], kind)),
            (T::ExplosionEmitter, _) => Some(Pending::NoRender(NoRender::Explosion(
                ExplosionSeed::new(self.next_seed(), pos),
            ))),
            (T::Poof, _) => quad(Particle::poof(self.next_seed(), pos, vel, kind)),
            (T::Smoke, _) => quad(Particle::smoke(self.next_seed(), pos, vel, 1.0, kind)),
            (T::LargeSmoke, _) => quad(Particle::smoke(self.next_seed(), pos, vel, 2.5, kind)),
            (T::Cloud, _) => quad(Particle::cloud(self.next_seed(), pos, vel, kind)),
            (T::TotemOfUndying, _) => quad(Particle::totem(self.next_seed(), pos, vel, kind)),
            (T::Splash, _) => {
                let sprite = self.drawn(kind);
                quad(Particle::splash(self.next_seed(), pos, vel, sprite))
            }
            (T::Dust, &ParticleData::Dust { colour, scale }) => quad(Particle::dust(
                self.next_seed(),
                pos,
                vel,
                colour,
                scale,
                kind,
            )),
            // `SpellParticle.InstantProvider` makes both: the colour and the power asked
            // for.
            (T::Effect | T::InstantEffect, &ParticleData::Spell { colour, power }) => {
                let mut p = self.spell(world, pos, vel, kind);
                p.colour = [16, 8, 0].map(|shift| channel(colour, shift));
                p.set_power(power);
                quad(p)
            }
            // `SpellParticle.MobEffectProvider`: the colour, and its alpha to fade in to.
            (T::EntityEffect, &ParticleData::Colour(colour)) => {
                let mut p = self.spell(world, pos, vel, kind);
                p.colour = [16, 8, 0].map(|shift| channel(colour, shift));
                p.set_alpha(channel(colour, 24));
                quad(p)
            }
            (T::Block | T::BlockCrumble | T::DustPillar, &ParticleData::Block(state)) => {
                let state = u32::try_from(state).ok()?;
                if !leaves_pieces(world, state) {
                    return None;
                }
                let at = pos.map(ruthenium_javamath::mth::floor);
                let mut p = Particle::terrain(self.next_seed(), pos, vel, state, at);
                match kind {
                    // `CrumblingProvider`: falls from where it is, for up to half a
                    // second.
                    T::BlockCrumble => {
                        p.vel = [0.0; 3];
                        p.lifetime = self.random.next_int(10) + 1;
                    }
                    // `DustPillarProvider`: thrown up, hardly sideways, for one to two
                    // seconds.
                    T::DustPillar => {
                        let r = &mut self.random;
                        let x = r.next_gaussian() / 30.0;
                        let y = vel[1] + r.next_gaussian() / 2.0;
                        let z = r.next_gaussian() / 30.0;
                        p.vel = [x, y, z];
                        p.lifetime = r.next_int(20) + 20;
                    }
                    _ => {}
                }
                quad(p)
            }
            (T::Item, ParticleData::Item(stack)) => {
                quad(Particle::item(self.next_seed(), pos, Some(vel), stack.item))
            }
            (T::ItemSlime, _) => self.item_piece(pos, Item::SlimeBall),
            (T::ItemSnowball, _) => self.item_piece(pos, Item::Snowball),
            (T::ItemCobweb, _) => self.item_piece(pos, Item::Cobweb),
            (T::ElderGuardian, _) => Some(Pending::Guardian(ElderGuardian::new())),
            (kind, _) if kinds_special::provides(kind) => {
                self.make_special(world, particle, pos, vel)
            }
            (kind, _) if super::kinds_world::is_world_kind(kind) => self
                .make_world(particle, pos, vel)
                .map(|p| Pending::Quad(Box::new(p))),
            _ => None,
        }
    }

    fn item_piece(&mut self, pos: [f64; 3], item: Item) -> Option<Pending> {
        let p = Particle::item(self.next_seed(), pos, None, item as i32);
        Some(Pending::Quad(Box::new(p)))
    }

    pub(super) fn spell(
        &mut self,
        world: &World<'_>,
        pos: [f64; 3],
        vel: [f64; 3],
        set: ParticleType,
    ) -> Particle {
        let jitter = [
            0.5 - self.spell_random.next_double(),
            0.5 - self.spell_random.next_double(),
        ];
        Particle::spell(self.next_seed(), pos, vel, jitter, set, world.scoping_eye)
    }

    /// `ParticleEngine.createTrackingEmitter`: particles of `kind` out of the entity for
    /// `lifetime` ticks, the first of them now.
    pub fn track(
        &mut self,
        world: &World<'_>,
        entity: i32,
        spot: EntitySpot,
        kind: ParticleType,
        lifetime: i32,
    ) {
        if !self.enabled {
            return;
        }
        // The emitter is a particle thrown as its entity moves: its generator has
        // drawn a lifetime and a throw before the emitter's first tick.
        let mut random = LegacyRandom::new(self.next_seed());
        for _ in 0..6 {
            random.next_float();
        }
        let mut emitter = TrackingEmitter {
            entity,
            spot,
            kind,
            random,
            life: 0,
            lifetime,
        };
        self.tick_emitter(world, &mut emitter);
        if emitter.life < emitter.lifetime && self.emitters.len() < MAX_EMITTERS {
            self.emitters.push(emitter);
        }
    }

    /// `TrackingEmitter.tick`: sixteen tries; each inside the unit ball makes a particle
    /// a quarter of the entity's size from its middle, flying outwards and up.
    fn tick_emitter(&mut self, world: &World<'_>, e: &mut TrackingEmitter) {
        let particle = Options::simple(e.kind);
        for _ in 0..16 {
            let xa = f64::from(e.random.next_float() * 2.0 - 1.0);
            let ya = f64::from(e.random.next_float() * 2.0 - 1.0);
            let za = f64::from(e.random.next_float() * 2.0 - 1.0);
            if xa * xa + ya * ya + za * za > 1.0 {
                continue;
            }
            let pos = e.spot.at([xa / 4.0, 0.5 + ya / 4.0, za / 4.0]);
            self.add(world, &particle, pos, [xa, ya + 0.2, za]);
        }
        e.life += 1;
    }

    /// `ParticleEngine.tick`, run by a client tick while the level runs normally: the
    /// particles tick and the dead go; the emitters make theirs (`entity` says where
    /// each one's entity is now); then the queue is taken in as far as there is room.
    pub fn tick(&mut self, world: &World<'_>, entity: &dyn Fn(i32) -> Option<EntitySpot>) {
        if !self.enabled {
            return;
        }
        let mut spawned = std::mem::take(&mut self.spawned);
        for p in &mut self.quads {
            p.tick(world, &mut spawned);
        }
        let gone = self.quads.iter().filter(|p| p.removed && p.limited());
        self.limited -= gone.count();
        self.quads.retain(|p| !p.removed);
        self.take_spawned(world, &mut spawned);
        // Each one's own particles are made before the next one ticks, as vanilla
        // makes them at once.
        let mut seeds = std::mem::take(&mut self.seeds);
        for s in &mut seeds {
            s.tick(self, world, &mut spawned);
            self.take_spawned(world, &mut spawned);
        }
        seeds.retain(|s| !s.removed());
        self.seeds = seeds;
        self.spawned = spawned;
        let mut emitters = std::mem::take(&mut self.emitters);
        for e in &mut emitters {
            if let Some(spot) = entity(e.entity) {
                e.spot = spot;
            }
            self.tick_emitter(world, e);
        }
        emitters.retain(|e| e.life < e.lifetime);
        self.emitters = emitters;
        for g in &mut self.guardians {
            g.tick();
        }
        self.guardians.retain(|g| !g.removed);
        for p in &mut self.pickups {
            p.tick(entity);
        }
        self.pickups.retain(|p| !p.removed);
        for made in std::mem::take(&mut self.pending) {
            let size = match &made {
                Pending::Quad(_) => self.quads.len(),
                Pending::NoRender(_) => self.seeds.len(),
                Pending::Guardian(_) => self.guardians.len(),
                Pending::Pickup(_) => self.pickups.len(),
            };
            if !self.admit(size) {
                self.dropped += 1;
                self.forget_limited(&made);
                continue;
            }
            match made {
                Pending::Quad(p) => self.quads.push(*p),
                Pending::NoRender(s) => self.seeds.push(s),
                Pending::Guardian(g) => self.guardians.push(g),
                Pending::Pickup(p) => self.pickups.push(*p),
            }
        }
        self.publish(world);
    }

    /// What particles' ticks asked for, in order.
    fn take_spawned(&mut self, world: &World<'_>, spawned: &mut Vec<Spawned>) {
        for s in spawned.drain(..) {
            match s {
                Spawned::Add { particle, pos, vel } => self.add(world, &particle, pos, vel),
                Spawned::Create { particle, pos, vel } => {
                    self.create(world, &particle, pos, vel);
                }
                Spawned::Quad(p) => self.add_quad(*p),
                Spawned::Seeded(made) => {
                    let seed = self.next_seed();
                    self.add_quad(made.make(seed));
                }
                Spawned::Sound { event, volume, pos } => {
                    if self.world_sounds.len() < MAX_SOUNDS {
                        self.world_sounds.push((event, volume, pos));
                    }
                }
            }
        }
    }

    /// `ParticleGroup.add`: none past the most; in the last quarter, by the square of the
    /// room left.
    fn admit(&mut self, size: usize) -> bool {
        if size >= MAX_PARTICLES {
            return false;
        }
        if size >= RESERVOIR_START {
            let free = (MAX_PARTICLES - size) as f32 / RESERVOIR_SIZE;
            if self.random.next_float() >= free * free {
                return false;
            }
        }
        true
    }

    fn publish(&mut self, world: &World<'_>) {
        let unseen = (self.seeds.len() + self.emitters.len()) as u32;
        let others = |s: &ParticleSnapshot| !s.guardians.is_empty() || !s.pickups.is_empty();
        if self.quads.is_empty()
            && self.snapshot.records.is_empty()
            && self.guardians.is_empty()
            && self.pickups.is_empty()
            && !others(&self.snapshot)
        {
            return;
        }
        self.sequence += 1;
        let mut records = Vec::with_capacity(self.quads.len());
        for p in &self.quads {
            p.records(world, &mut records);
        }
        self.snapshot = Arc::new(ParticleSnapshot {
            sequence: self.sequence,
            records,
            unseen,
            guardians: self.guardians.iter().map(ElderGuardian::record).collect(),
            pickups: self.pickups.iter().map(Pickup::record).collect(),
        });
    }
}

/// The emitters kept at once: more than a fight makes, few enough that a server that
/// asks for one every packet costs nothing.
const MAX_EMITTERS: usize = 1024;

/// `ParticleLimit.SPORE_BLOSSOM`: how many of a spore blossom's floating spores are kept.
const SPORE_BLOSSOM_LIMIT: usize = 1000;

/// The particles' sounds kept for the session between two of its reads.
const MAX_SOUNDS: usize = 64;

impl ParticleEngine {
    /// A particle dropped on its way in no longer counts against its limit.
    fn forget_limited(&mut self, made: &Pending) {
        if let Pending::Quad(p) = made
            && p.limited()
        {
            self.limited -= 1;
        }
    }

    /// What particles' ticks asked to be heard since the last call: the sound, its
    /// volume and where (`ClientLevel.playLocalSound` among the blocks).
    /// The rain's sound the weather asked for, taken.
    pub fn take_rain_sound(&mut self) -> Option<super::ambient::RainSound> {
        self.rain_sound.take()
    }

    pub fn take_world_sounds(&mut self) -> Vec<(SoundEvent, f32, [f64; 3])> {
        std::mem::take(&mut self.world_sounds)
    }
}

/// The kinds registered to override the limiter (`ParticleTypes`): made at any
/// distance, whatever the Particles option says.
pub fn overrides_limiter(kind: ParticleType) -> bool {
    use ParticleType as T;
    matches!(
        kind,
        T::BlockMarker
            | T::Geyser
            | T::GeyserBase
            | T::GeyserPoof
            | T::GeyserPlume
            | T::DamageIndicator
            | T::ElderGuardian
            | T::ExplosionEmitter
            | T::Explosion
            | T::Gust
            | T::GustEmitterLarge
            | T::GustEmitterSmall
            | T::SonicBoom
            | T::SculkCharge
            | T::SculkChargePop
            | T::Poof
            | T::Spit
            | T::SquidInk
            | T::SweepAttack
            | T::CampfireCosySmoke
            | T::CampfireSignalSmoke
            | T::GlowSquidInk
            | T::Glow
            | T::WaxOn
            | T::WaxOff
            | T::ElectricSpark
            | T::Scrape
            | T::TrialSpawnerDetection
            | T::TrialSpawnerDetectionOminous
            | T::VaultConnection
            | T::OminousSpawning
            | T::Vibration
    )
}

/// Whether a block state leaves pieces when a terrain particle is asked of it
/// (`TerrainParticle.createTerrainParticle`): not air, not a moving piston, and not one
/// of the two blocks made without terrain particles.
pub(crate) fn leaves_pieces(world: &World<'_>, state: u32) -> bool {
    let Some(env) = &world.env else {
        return false;
    };
    if state as usize >= env.blocks.len() || env.blocks.is_air(state) {
        return false;
    }
    !matches!(
        env.blocks.name(state),
        "minecraft:moving_piston" | "minecraft:barrier" | "minecraft:structure_void"
    )
}
