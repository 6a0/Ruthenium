//! The session's particles: the engine, what of the entities it follows, and where the
//! packets and the ticks hand things to it. Particles are only seen: nothing here
//! sends a packet or touches the player.

use std::collections::HashMap;

use ruthenium_data::v26_3::registries::ParticleType;
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::packets::ParticleStatus;
use ruthenium_protocol::packets::play::{DataValue, ExplosionEffects};
use ruthenium_protocol::particle::{LevelParticles, Particle as Options};

use super::*;
use crate::attributes::{Attribute, AttributeSystem, Sample};
use crate::direction::Direction;
use crate::particle::creatures::{Creatures, LocalSplash, TickView};
use crate::particle::{Around, EntityTick, PlayerAt};
use crate::particle::{EntitySpot, NearPlayer, ParticleEngine, ParticleWorld};
use crate::sound::BlockSound;

/// `Entity.DATA_SHARED_FLAGS_ID`: the first synched field of every entity.
const SHARED_FLAGS_FIELD: u8 = 0;
/// `LivingEntity.DATA_EFFECT_PARTICLES` and `DATA_EFFECT_AMBIENCE_ID`: a living entity's
/// third and fourth fields after the eight every entity has (`LivingEntity.java:186`).
const EFFECT_PARTICLES_FIELD: u8 = 10;
const EFFECT_AMBIENCE_FIELD: u8 = 11;

/// `ClientboundAnimatePacket`'s actions that make particles.
const ANIMATE_CRITICAL_HIT: u8 = 1;
const ANIMATE_MAGIC_CRITICAL_HIT: u8 = 2;

/// `EntityEvent`s that make particles.
const ENTITY_EVENT_POOF: u8 = 60;
const ENTITY_EVENT_BREAK_FIRST: u8 = 47;
const ENTITY_EVENT_BREAK_LAST: u8 = 52;
/// `LivingEntity.handleEntityEvent` 65 and 68: the body slot's item broke (a wolf's
/// armour), and the saddle slot's.
const ENTITY_EVENT_BREAK_BODY: u8 = 65;
const ENTITY_EVENT_BREAK_SADDLE: u8 = 68;
/// The slots of [`Game::particle_item_pieces`] after the six of events 47 to 52.
const SLOT_BODY: usize = 6;
const SLOT_SADDLE: usize = 7;

/// The entities followed at once: every one with effects or a sprint is one a server
/// sent, but a server decides how many it sends.
const MAX_FOLLOWED: usize = 4096;

/// What the particles keep of an entity's synched data: whether it sprints or is
/// invisible, and the particles of its effects.
#[derive(Debug, Clone, Default)]
struct Followed {
    flags: u8,
    effects: Vec<Options>,
    ambient: bool,
}

impl Followed {
    fn is_default(&self) -> bool {
        self.flags == 0 && self.effects.is_empty() && !self.ambient
    }
}

/// The particles of a session.
#[derive(Debug)]
pub(super) struct Particles {
    pub(super) engine: ParticleEngine,
    followed: HashMap<i32, Followed>,
    /// Blocks the player's own hands hit or broke this tick, with the face hit.
    block_effects: Vec<(BlockSound, Option<Direction>)>,
    /// What the level's own particle ticks keep (blocks, block entities, rain).
    ambient: AmbientTicks,
    /// What the entities' own ticks throw off.
    pub(super) creatures: Creatures,
    /// The local player fell into water this tick.
    pub(super) local_splash: bool,
}

/// The level's own particle ticks' state, and the dimension's attributes for the sky's
/// darkness.
#[derive(Debug, Default)]
struct AmbientTicks {
    ambient: crate::particle::Ambient,
    attributes: Option<(
        std::sync::Arc<crate::environment::Environment>,
        bool,
        AttributeSystem,
    )>,
    clocks: Vec<crate::scene::ClockSample>,
}

impl Particles {
    pub(super) fn new() -> Particles {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i64);
        Particles {
            engine: ParticleEngine::new(seed),
            followed: HashMap::new(),
            block_effects: Vec::new(),
            ambient: AmbientTicks {
                ambient: crate::particle::Ambient::new(),
                ..AmbientTicks::default()
            },
            creatures: Creatures::default(),
            local_splash: false,
        }
    }

    /// The blocks the player's own hands hit or broke this tick, for the tick's end.
    pub(super) fn note_blocks(&mut self, sounds: &[BlockSound], face: Option<Direction>) {
        for s in sounds {
            if self.block_effects.len() < 64 {
                self.block_effects.push((*s, face));
            }
        }
    }
}

/// An entity for the emitters that follow one: the local player or another.
pub(super) fn spot_of(w: &World, id: i32) -> Option<EntitySpot> {
    if id == w.player.entity_id {
        let d = w.player.dimensions();
        return Some(EntitySpot {
            position: w.player.position,
            width: d.width,
            height: d.height,
            delta: w.player.delta,
        });
    }
    w.entities.get(id).map(|e| EntitySpot {
        position: e.position,
        width: e.size.width,
        height: e.size.height,
        delta: e.delta,
    })
}

/// `getNearestPlayer(x, y, z, 2.0, false)`: the nearest player less than two blocks away.
fn nearest_player(w: &World, player_type: i32, at: [f64; 3]) -> Option<NearPlayer> {
    let distance = |p: [f64; 3]| {
        let d = [p[0] - at[0], p[1] - at[1], p[2] - at[2]];
        d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
    };
    let mut best: Option<(f64, NearPlayer)> = None;
    let own = (w.player.position, w.player.delta[1]);
    let others = w
        .entities
        .iter()
        .filter(|e| e.entity_type == player_type && !e.removed)
        .map(|e| (e.position, e.delta[1]));
    for (position, y_speed) in std::iter::once(own).chain(others) {
        let d = distance(position);
        if d < 4.0 && best.is_none_or(|(b, _)| d < b) {
            best = Some((
                d,
                NearPlayer {
                    y: position[1],
                    y_speed,
                },
            ));
        }
    }
    best.map(|(_, p)| p)
}

/// A stack as a particle's options carry it: the item is what its pieces show.
fn pieces_of(stack: &crate::item::Stack) -> ItemStack {
    ItemStack {
        item: stack.item,
        count: stack.count.max(1),
        ..ItemStack::default()
    }
}

/// `Consumable.shouldEmitParticlesAndSounds`: every fourth tick once the first fifth
/// or so of the item's use is over.
fn eats_now(c: &crate::item::Components, remaining: i32) -> bool {
    c.consumable.as_ref().is_some_and(|consumable| {
        let ticks = consumable.ticks();
        let used = ticks - remaining;
        let wait = (ticks as f32 * 0.21875) as i32;
        consumable.has_consume_particles && used > wait && remaining % 4 == 0
    })
}

impl Game {
    /// Runs `f` with the engine and the level as particles read it.
    pub(super) fn particle_with(
        &mut self,
        f: impl FnOnce(&mut Particles, &ParticleWorld<'_>, &World),
    ) {
        let player_type = self.player_type();
        let Some(w) = &self.world else {
            return;
        };
        let env = self.physics.as_ref().map(|physics| Env {
            level: &w.level,
            blocks: &physics.blocks,
            tags: &self.tags,
            colliders: &[],
            others: None,
        });
        let nearest = |at: [f64; 3]| nearest_player(w, player_type, at);
        let entity_position = |id: i32| spot_of(w, id).map(|spot| spot.position);
        let eye = w.player.eye_position();
        let world = ParticleWorld {
            level: &w.level,
            env,
            camera: eye,
            // (`SpellParticle.isCloseToScopingPlayer`: in the first person only.)
            scoping_eye: (w.player.is_scoping() && self.camera_state.perspective.is_first_person())
                .then_some(eye),
            nearest_player: &nearest,
            entity_position: &entity_position,
        };
        f(&mut self.particles, &world, w);
    }

    /// The Particles option and the development switch.
    pub(super) fn particle_options(&mut self, status: ParticleStatus, enabled: bool) {
        self.particles.engine.set_status(status);
        self.particles.engine.set_enabled(enabled);
    }

    /// `ParticleEngine.setLevel`: a new level starts with none.
    pub(super) fn particle_level_changed(&mut self) {
        self.particles.engine.clear();
        self.particles.followed.clear();
        self.particles.block_effects.clear();
        // A new `ClientLevel`: its rain's sound time and its block entities start anew.
        let old = &self.particles.ambient.ambient;
        let (radius, hidden) = (old.weather_radius, old.weather_hidden);
        self.particles.ambient.ambient = crate::particle::Ambient::new();
        self.particles.ambient.ambient.weather_radius = radius;
        self.particles.ambient.ambient.weather_hidden = hidden;
        self.particles.creatures.clear();
        self.particles.local_splash = false;
    }

    /// The Weather Radius option, kept to vanilla's 3 to 10, and whether rain and snow
    /// are drawn at all (Ruthenium's Weather option).
    pub(super) fn ambient_weather(&mut self, radius: i32, on: bool) {
        self.particles.ambient.ambient.weather_radius = radius.clamp(3, 10);
        self.particles.ambient.ambient.weather_hidden = !on;
    }

    /// `handleParticleEvent`.
    pub(super) fn particle_packet(&mut self, packet: &LevelParticles) {
        self.particle_with(|p, world, _| p.engine.level_particles(world, packet));
    }

    /// `handleExplosion`'s particles.
    pub(super) fn particle_explosion(&mut self, effects: &ExplosionEffects) {
        self.particle_with(|p, world, _| p.engine.explosion(world, effects));
    }

    /// `handleAnimate`: a critical or an enchanted hit on an entity throws its stars
    /// out of it for three ticks.
    pub(super) fn particle_animate(&mut self, entity_id: i32, action: u8) {
        let kind = match action {
            ANIMATE_CRITICAL_HIT => ParticleType::Crit,
            ANIMATE_MAGIC_CRITICAL_HIT => ParticleType::EnchantedHit,
            _ => return,
        };
        self.particle_track(entity_id, kind, 3);
    }

    fn particle_track(&mut self, entity_id: i32, kind: ParticleType, lifetime: i32) {
        self.particle_with(|p, world, w| {
            if let Some(spot) = spot_of(w, entity_id) {
                p.engine.track(world, entity_id, spot, kind, lifetime);
            }
        });
    }

    /// `handleEntityEvent`'s particles: a totem's glitter for a second and a half, the
    /// poof of a death, the pieces of an item that broke.
    pub(super) fn particle_entity_event(&mut self, entity_id: i32, event: u8) {
        self.creature_entity_event(entity_id, event);
        match event {
            crate::sound::ENTITY_EVENT_TOTEM => {
                self.particle_track(entity_id, ParticleType::TotemOfUndying, 30);
            }
            ENTITY_EVENT_POOF => self.particle_with(|p, world, w| {
                if let Some(spot) = spot_of(w, entity_id) {
                    p.engine.death_poof(world, spot);
                }
            }),
            ENTITY_EVENT_USE_ITEM_COMPLETE => {
                if self
                    .world
                    .as_ref()
                    .is_some_and(|w| w.player.entity_id == entity_id)
                {
                    self.particle_consumed();
                }
            }
            ENTITY_EVENT_BREAK_FIRST..=ENTITY_EVENT_BREAK_LAST => {
                let slot = usize::from(event - ENTITY_EVENT_BREAK_FIRST);
                self.particle_item_pieces(entity_id, Some(slot), 5);
            }
            ENTITY_EVENT_BREAK_BODY => self.particle_item_pieces(entity_id, Some(SLOT_BODY), 5),
            ENTITY_EVENT_BREAK_SADDLE => {
                self.particle_item_pieces(entity_id, Some(SLOT_SADDLE), 5);
            }
            _ => {}
        }
    }

    /// `spawnItemParticles` of what an entity holds or wears (`slot`: main hand, off
    /// hand, head, chest, legs, feet, body, saddle: `getItemBySlot`) or, without a slot,
    /// of what it is using.
    fn particle_item_pieces(&mut self, entity_id: i32, slot: Option<usize>, count: u32) {
        let held = self
            .slot_stack(entity_id, slot)
            .map(|(stack, eye, rotation)| (pieces_of(&stack), eye, rotation));
        if let Some((stack, eye, rotation)) = held {
            self.particle_with(|p, world, _| {
                p.engine.item_pieces(world, eye, rotation, &stack, count);
            });
        }
    }

    /// `getItemBySlot` of a living entity (the local player, an avatar or a mob) by
    /// an entity event's slot (`None`: the item in use), with its eyes and rotation.
    pub(super) fn slot_stack(
        &self,
        entity_id: i32,
        slot: Option<usize>,
    ) -> Option<(crate::item::Stack, [f64; 3], (f32, f32))> {
        let (teams, name) = (&self.teams, &self.name);
        let w = self.world.as_ref()?;
        let p = &w.player;
        if entity_id == p.entity_id {
            let stack = match slot {
                Some(0) => Some(p.hand(Hand::Main)),
                Some(1) => Some(p.hand(Hand::Off)),
                // `getItemBySlot`: what it wears, from its inventory's armour slots.
                Some(worn @ 2..=5) => {
                    use crate::item::EquipmentSlot::{Chest, Feet, Head, Legs};
                    let slot = [Head, Chest, Legs, Feet][worn - 2];
                    Some(p.inventory.get(p.inventory.slot_of(slot)))
                }
                // The body and the saddle: a player wears neither.
                Some(_) => None,
                None => Some(p.active_item()),
            };
            stack.map(|s| (s.clone(), p.eye_position(), (p.y_rot, p.x_rot)))
        } else {
            w.entities.get(entity_id).and_then(|e| {
                let Some(record) = w.entities.avatar_record(e, teams, p.spectator, name) else {
                    // A mob: what its equipment holds; it uses nothing that breaks.
                    let m = e.mob.as_deref()?;
                    let stack = match slot? {
                        hand @ (0 | 1) => &m.held[hand],
                        worn @ 2..=5 => &m.worn[worn - 2],
                        SLOT_BODY => &m.body_item,
                        SLOT_SADDLE => &m.saddle_item,
                        _ => return None,
                    };
                    let eye = [e.position[0], e.eye_y(), e.position[2]];
                    return Some((stack.clone(), eye, (e.y_rot, e.x_rot)));
                };
                let stack = match slot {
                    Some(hand @ (0 | 1)) => &record.held[hand],
                    // Head, chest, legs, feet, as the avatar's record has them.
                    Some(worn) => record.worn.get(worn - 2)?,
                    None => &record.held[usize::from(record.using?.1)],
                };
                let eye = [
                    e.position[0],
                    e.position[1] + f64::from(record.eye_height),
                    e.position[2],
                ];
                Some((stack.clone(), eye, (e.y_rot, e.x_rot)))
            })
        }
    }

    /// The local player finished what it ate or drank (`Consumable.onConsume`):
    /// sixteen pieces of it.
    pub(super) fn particle_consumed(&mut self) {
        let Some(w) = &self.world else {
            return;
        };
        let p = &w.player;
        let eats = p
            .active_item()
            .c
            .consumable
            .as_ref()
            .is_some_and(|c| c.has_consume_particles);
        if p.is_using_item() && eats {
            self.particle_item_pieces(p.entity_id, None, 16);
        }
    }

    /// What an entity's synched data says of its particles: its flags and its effects.
    pub(super) fn particle_entity_data(&mut self, entity_id: i32, values: &[(u8, DataValue)]) {
        self.creature_entity_data(entity_id, values);
        let relevant = |field: u8| {
            matches!(
                field,
                SHARED_FLAGS_FIELD | EFFECT_PARTICLES_FIELD | EFFECT_AMBIENCE_FIELD
            )
        };
        if !values.iter().any(|(field, _)| relevant(*field)) {
            return;
        }
        let followed = &mut self.particles.followed;
        if !followed.contains_key(&entity_id) && followed.len() >= MAX_FOLLOWED {
            return;
        }
        let entry = followed.entry(entity_id).or_default();
        for (field, value) in values {
            match (*field, value) {
                (SHARED_FLAGS_FIELD, DataValue::Byte(flags)) => entry.flags = *flags as u8,
                (EFFECT_PARTICLES_FIELD, DataValue::Particles(list)) => {
                    entry.effects.clone_from(list);
                }
                (EFFECT_AMBIENCE_FIELD, DataValue::Boolean(ambient)) => entry.ambient = *ambient,
                _ => {}
            }
        }
        if entry.is_default() {
            followed.remove(&entity_id);
        }
    }

    pub(super) fn particle_entities_removed(&mut self, ids: &[i32]) {
        for id in ids {
            self.particles.followed.remove(id);
        }
        self.particles.creatures.removed(ids);
    }

    /// What of an entity's synched data its own ticks' particles read.
    fn creature_entity_data(&mut self, entity_id: i32, values: &[(u8, DataValue)]) {
        let Some(e) = self.world.as_ref().and_then(|w| w.entities.get(entity_id)) else {
            return;
        };
        let kind = e.info.creature;
        self.particles
            .creatures
            .entity_data(entity_id, &kind, values);
    }

    /// Entity events that start what an entity's ticks then throw off.
    fn creature_entity_event(&mut self, entity_id: i32, event: u8) {
        let Some(e) = self.world.as_ref().and_then(|w| w.entities.get(entity_id)) else {
            return;
        };
        let kind = e.info.creature;
        self.particles
            .creatures
            .entity_event(entity_id, &kind, event);
    }

    /// An entity was added: what it throws off as it comes (llama spit).
    pub(super) fn creature_added(&mut self, entity_id: i32) {
        self.particle_with(|p, world, w| {
            if let Some(e) = w.entities.get(entity_id) {
                Creatures::added(&mut p.engine, world, e);
            }
        });
    }

    /// The entities' own ticks' particles, and the local player's splash into water.
    fn creature_tick(&mut self) {
        let splashed = std::mem::take(&mut self.particles.local_splash);
        self.particle_with(|p, world, w| {
            let Some(local) = spot_of(w, w.player.entity_id) else {
                return;
            };
            if splashed {
                Creatures::local_splash(&mut p.engine, world, LocalSplash { spot: local });
            }
            let view = TickView {
                entities: &w.entities,
                local_id: w.player.entity_id,
                local,
                runs_normally: w.tick_rate_manager.runs_normally(),
                // The time the entities' ticks saw: the level's tick came after them.
                game_time: w.game_time - 1,
            };
            p.creatures.tick(&mut p.engine, world, &view);
        });
    }

    /// The end of a client tick, where vanilla's `Minecraft.tick` has the level's tick
    /// and the particle engine's: what the entities and the player's hands threw off this
    /// tick; the tick's explosions; and, while the level runs normally, the engine.
    pub(super) fn particle_tick(&mut self) {
        let player_type = self.player_type();
        let (teams, name) = (&self.teams, &self.name);
        // What the avatars in view are eating, found before the engine is borrowed.
        let mut eaters: Vec<i32> = Vec::new();
        if let Some(w) = &self.world
            && self.particles.engine.enabled()
        {
            let p = &w.player;
            if p.is_using_item() && eats_now(&p.active_item().c, p.use_remaining()) {
                eaters.push(p.entity_id);
            }
            for e in w.entities.iter().filter(|e| e.entity_type == player_type) {
                if let Some(record) = w.entities.avatar_record(e, teams, p.spectator, name)
                    && let Some((_, off_hand)) = record.using
                    && eats_now(&record.held[usize::from(off_hand)].c, record.use_remaining)
                {
                    eaters.push(e.id);
                }
            }
        }
        for id in eaters {
            self.particle_item_pieces(id, None, 5);
        }
        self.creature_tick();
        let uuid = self.uuid;
        // What the level makes of its weather for itself follows the weather drawn.
        let look = self.weather_look;
        self.particle_with(|p, world, w| {
            let weather = look.applied(w.level.weather);
            let Particles {
                engine,
                followed,
                block_effects,
                ambient,
                ..
            } = p;
            // The player's own hands: a block broken throws its pieces (level event
            // 2001 on the client itself); one hit for the first time, one piece off
            // the face hit (`addBreakingBlockEffects`).
            for (sound, face) in block_effects.drain(..) {
                match sound {
                    BlockSound::Break { pos, state } => engine.destroy_block(world, pos, state),
                    BlockSound::Hit { pos, .. } => {
                        if let Some(face) = face {
                            engine.crack(world, pos, face);
                        }
                    }
                    BlockSound::Place { .. } => {}
                }
            }
            // The local player's own flags are its own fields.
            let player = &w.player;
            let on_block = |position: [f64; 3], supporting: Option<[i32; 3]>| {
                let y = ruthenium_javamath::mth::floor(position[1] - f64::from(0.2_f32));
                match supporting {
                    Some(s) => [s[0], y, s[2]],
                    None => [
                        ruthenium_javamath::mth::floor(position[0]),
                        y,
                        ruthenium_javamath::mth::floor(position[2]),
                    ],
                }
            };
            let wet = |position: [f64; 3]| {
                world.env.as_ref().is_some_and(|env| {
                    !env.fluid(position.map(ruthenium_javamath::mth::floor))
                        .is_empty()
                })
            };
            // `canSpawnSprintParticle`: sprinting, alive, out of fluids, not sneaking,
            // no spectator; the local player not while it flies.
            if player.sprinting
                && player.is_alive()
                && !player.is_dead_or_dying()
                && !player.spectator
                && !player.abilities.flying
                && player.pose != crate::player::Pose::Crouching
                && !wet(player.position)
                && let Some(spot) = spot_of(w, player.entity_id)
            {
                let on = on_block(player.position, player.supporting_block());
                engine.sprint(world, spot, on);
            }
            // (`tickEffects` is a part of the entity's tick: not of a frozen one's.)
            let runs_normally = w.tick_rate_manager.runs_normally();
            for (&id, f) in followed.iter() {
                if w.entities.tick_entity_frozen(id, runs_normally) {
                    continue;
                }
                let (spot, sprints, invisible) = if id == player.entity_id {
                    let invisible = player.data.flags & crate::player::flag::INVISIBLE != 0;
                    (spot_of(w, id), false, invisible)
                } else {
                    let Some(e) = w.entities.get(id).filter(|e| !e.removed) else {
                        continue;
                    };
                    let sprints = f.flags & crate::player::flag::SPRINTING != 0
                        && e.health > 0.0
                        && e.pose != crate::player::Pose::Crouching.id()
                        && !wet(e.position);
                    let invisible = f.flags & crate::player::flag::INVISIBLE != 0;
                    (spot_of(w, id), sprints, invisible)
                };
                let Some(spot) = spot else {
                    continue;
                };
                if sprints {
                    engine.sprint(world, spot, on_block(spot.position, None));
                }
                engine.effect_tick(world, spot, &f.effects, f.ambient, invisible);
            }
            // The level's own: block entities' ticks and rain's splashes come before
            // the explosions' (the level's tick), its blocks' after.
            let level_ticks = (w.tick_rate_manager.runs_normally() && engine.enabled())
                .then_some(world.env)
                .flatten();
            if let Some(env) = level_ticks {
                ambient_level_tick(engine, ambient, world, w, env, weather, uuid, player_type);
            }
            engine.tick_explosions(world);
            if let Some(env) = level_ticks {
                ambient_animate(engine, ambient, world, w, env, weather);
            }
            if w.tick_rate_manager.runs_normally() {
                engine.tick(world, &|id| spot_of(w, id));
            }
        });
        // What fireworks asked to be heard (`playLocalSound` at the starter).
        for s in self.particles.engine.take_sounds() {
            let source = ruthenium_audio::SoundSource::Ambient;
            self.sounds
                .local_at(s.event, source, 20.0, s.pitch, s.position, true);
        }
        // The rain's (`ClientLevel.tickWeatherEffects`), with the level's seed.
        if let Some(rain) = self.particles.engine.take_rain_sound() {
            let (event, volume, pitch) = rain.sound();
            let source = ruthenium_audio::SoundSource::Weather;
            let sound = ruthenium_audio::SoundInstance::at(
                event,
                source,
                volume,
                pitch,
                rain.seed,
                rain.position,
            );
            self.sounds.handle().play(sound);
        }
        // What the particles' ticks made heard (drops landing).
        for (event, volume, pos) in self.particles.engine.take_world_sounds() {
            let source = ruthenium_audio::SoundSource::Blocks;
            self.sounds
                .local_at(event.name(), source, volume, 1.0, pos, false);
        }
    }
}

/// The sky's darkness, `getSkyDarken`: 15 less the dimension's sky light level now.
fn ambient_sky_darken(ambient: &mut AmbientTicks, w: &World, weather: Weather) -> i32 {
    let possible = weather.possible;
    let fresh = ambient
        .attributes
        .as_ref()
        .is_some_and(|(e, p, _)| std::sync::Arc::ptr_eq(e, &w.environment) && *p == possible);
    if !fresh {
        let system = AttributeSystem::new(&w.environment, possible);
        ambient.attributes = Some((w.environment.clone(), possible, system));
    }
    w.clocks.samples(&mut ambient.clocks);
    let Some((_, _, system)) = &ambient.attributes else {
        return 0;
    };
    let sample = Sample {
        clocks: &ambient.clocks,
        rain: weather.rain,
        thunder: weather.thunder * weather.rain,
        biomes: None,
        biome: None,
    };
    (15.0 - system.value(Attribute::SkyLightLevel, &sample).float()) as i32
}

/// `getClientLeafTintColor` as the particles read it: the foliage colour the biome
/// names, else vanilla's default (the colour maps belong to the renderer).
fn ambient_foliage(w: &World, pos: [i32; 3]) -> i32 {
    /// `FoliageColor.FOLIAGE_DEFAULT`.
    const FOLIAGE_DEFAULT: i32 = -12_012_264;
    let biome = w.level.noise_biome_id(pos.map(|v| v >> 2));
    let colour = biome
        .and_then(|b| w.environment.biomes.get(usize::from(b)))
        .and_then(|b| b.effects.get("foliage_color"))
        .and_then(|c| match c {
            serde_json::Value::Number(n) => n.as_i64(),
            serde_json::Value::String(s) => i64::from_str_radix(s.trim_start_matches('#'), 16).ok(),
            _ => None,
        });
    colour.map_or(FOLIAGE_DEFAULT, |c| {
        (0xFF00_0000_u32 | (c as u32 & 0xFF_FFFF)) as i32
    })
}

/// The level's ticks with particles before the explosions': block entities' client
/// ticks (with the game time before this tick's) and the rain's splashes.
#[allow(clippy::too_many_arguments)]
fn ambient_level_tick(
    engine: &mut ParticleEngine,
    ambient: &mut AmbientTicks,
    world: &ParticleWorld<'_>,
    w: &World,
    env: crate::player::Env<'_>,
    weather: Weather,
    uuid: u128,
    player_type: i32,
) {
    let player = &w.player;
    let mut players = vec![PlayerAt {
        uuid,
        position: player.position,
        height: player.dimensions().height,
        counts: player.is_alive() && !player.spectator,
    }];
    players.extend(
        w.entities
            .iter()
            .filter(|e| e.entity_type == player_type && !e.removed)
            .map(|e| PlayerAt {
                uuid: e.uuid,
                position: e.position,
                height: e.size.height,
                counts: e.health > 0.0,
            }),
    );
    let tick = EntityTick {
        env,
        game_time: w.game_time - 1,
        players: &players,
    };
    engine.tick_block_entities(world, &mut ambient.ambient, &tick);
    let sky_darken = ambient_sky_darken(ambient, w, weather);
    let foliage = |pos: [i32; 3]| ambient_foliage(w, pos);
    let around = Around {
        sky: crate::weather::Sky {
            level: env.level,
            weather,
            blocks: env.blocks,
            tags: env.tags,
        },
        game_time: w.game_time,
        sky_darken,
        environment: &w.environment,
        foliage: &foliage,
    };
    engine.tick_rain(world, &mut ambient.ambient, &around);
}

/// `ClientLevel.animateTick` around the player's block, with the markers of a barrier or
/// light block held in creative (`getMarkerParticleTarget`).
fn ambient_animate(
    engine: &mut ParticleEngine,
    ambient: &mut AmbientTicks,
    world: &ParticleWorld<'_>,
    w: &World,
    env: crate::player::Env<'_>,
    weather: Weather,
) {
    use ruthenium_data::v26_3::registries::{Block, Item};
    let player = &w.player;
    let marker = if player.game_type() == ruthenium_protocol::packets::play::CREATIVE {
        let held = player.hand(crate::inventory::Hand::Main).item;
        if held == Item::Barrier as i32 {
            Some(Block::Barrier as u32)
        } else if held == Item::Light as i32 {
            Some(Block::Light as u32)
        } else {
            None
        }
    } else {
        None
    };
    let sky_darken = ambient_sky_darken(ambient, w, weather);
    let foliage = |pos: [i32; 3]| ambient_foliage(w, pos);
    let around = Around {
        sky: crate::weather::Sky {
            level: env.level,
            weather,
            blocks: env.blocks,
            tags: env.tags,
        },
        game_time: w.game_time,
        sky_darken,
        environment: &w.environment,
        foliage: &foliage,
    };
    let centre = player.position.map(ruthenium_javamath::mth::floor);
    engine.animate_tick(world, &mut ambient.ambient, &around, centre, marker);
}
