//! Where events hand things to the particles of [`crate::particle::events`] and its
//! neighbours: entity events, level events, the elder guardian's curse, an item picked
//! up. What it keeps between ticks: arrows' colours and the wolves shaking water off.

use std::collections::HashMap;

use ruthenium_javamath::mth;
use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::packets::play::DataValue;
use ruthenium_protocol::particle::Particle as Options;

use super::particles::spot_of;
use super::*;
use crate::entity::look::Look;
use crate::particle::events::Drip;
use crate::particle::{EventAfter, EventClass, EventEntity, firework_bursts};

/// `ClientboundGameEventPacket.GUARDIAN_ELDER_EFFECT`.
const GAME_EVENT_ELDER_GUARDIAN: u8 = 10;

/// The entities followed at once (see [`super::particles`]).
const MAX_FOLLOWED: usize = 4096;

/// What the event particles keep of the level's entities.
#[derive(Debug, Default)]
pub(super) struct EventParticles {
    /// Arrows' colours (`Arrow.ID_EFFECT_COLOR`), of those that have one.
    arrow_colours: HashMap<i32, i32>,
    /// The wolves shaking water off, and how far each is (`shakeAnim`).
    shaking: HashMap<i32, f32>,
}

/// A stack as an item particle's options carry it.
fn template(stack: &crate::item::Stack) -> ItemStack {
    if stack.is_empty() {
        return ItemStack::default();
    }
    ItemStack {
        item: stack.item,
        count: stack.count.max(1),
        ..ItemStack::default()
    }
}

impl Game {
    /// A new level: none of what was kept is in it.
    pub(super) fn event_level_changed(&mut self) {
        self.event_particles.arrow_colours.clear();
        self.event_particles.shaking.clear();
    }

    pub(super) fn event_entities_removed(&mut self, ids: &[i32]) {
        for id in ids {
            self.event_particles.arrow_colours.remove(id);
            self.event_particles.shaking.remove(id);
        }
    }

    /// An arrow's colour, from its synched data.
    pub(super) fn event_entity_data(&mut self, entity_id: i32, values: &[(u8, DataValue)]) {
        let Some(w) = &self.world else {
            return;
        };
        let Some(field) = w
            .entities
            .get(entity_id)
            .and_then(|e| e.info().events.arrow_colour_field)
        else {
            return;
        };
        let colours = &mut self.event_particles.arrow_colours;
        for (f, value) in values {
            if let (true, DataValue::Int(colour)) = (*f == field, value) {
                if *colour == -1 {
                    colours.remove(&entity_id);
                } else if colours.len() < MAX_FOLLOWED || colours.contains_key(&entity_id) {
                    colours.insert(entity_id, *colour);
                }
            }
        }
    }

    /// `handleEntityEvent`'s particles of the classes [`crate::particle::entity_events`]
    /// knows (the totem, a death's poof and broken items are [`super::particles`]').
    pub(super) fn event_entity_event(&mut self, entity_id: i32, event: u8) {
        let colours = &self.event_particles.arrow_colours;
        let Some(w) = &self.world else {
            return;
        };
        let Some(spot) = spot_of(w, entity_id) else {
            return;
        };
        let entity = if entity_id == w.player.entity_id {
            let p = &w.player;
            EventEntity {
                class: EventClass::PLAYER,
                spot,
                old_position: p.old_position,
                bounding_box: p.bounding_box(),
                rotation: (p.y_rot, p.x_rot),
                main_hand: template(p.hand(Hand::Main)),
                item: ItemStack::default(),
                arrow_colour: -1,
                fireworks: Vec::new(),
            }
        } else {
            let Some(e) = w.entities.get(entity_id) else {
                return;
            };
            let (item, fireworks) = match &e.look {
                Some(Look::Thrown { stack, .. }) => (template(stack), Vec::new()),
                Some(Look::Firework { stack, .. }) => {
                    (ItemStack::default(), firework_bursts(&stack.patch))
                }
                _ => (ItemStack::default(), Vec::new()),
            };
            EventEntity {
                class: e.info().events,
                spot,
                old_position: e.old_position,
                bounding_box: e.bounding_box,
                rotation: (e.y_rot, e.x_rot),
                main_hand: e
                    .mob
                    .as_deref()
                    .map_or_else(ItemStack::default, |m| template(&m.held[0])),
                item,
                arrow_colour: colours.get(&entity_id).copied().unwrap_or(-1),
                fireworks,
            }
        };
        let mut after = EventAfter::Nothing;
        self.particle_with(|p, world, _| {
            after = p.engine.entity_event(world, &entity, event);
            if after == EventAfter::Sprint {
                // `Entity.spawnSprintParticle`, on the block under it
                // (`getOnPosLegacy`).
                let at = spot.position;
                let on = [
                    mth::floor(at[0]),
                    mth::floor(at[1] - f64::from(0.2_f32)),
                    mth::floor(at[2]),
                ];
                p.engine.sprint(world, spot, on);
            }
        });
        let shaking = &mut self.event_particles.shaking;
        match after {
            EventAfter::StartShaking => {
                if shaking.len() < MAX_FOLLOWED || shaking.contains_key(&entity_id) {
                    shaking.insert(entity_id, 0.0);
                }
            }
            EventAfter::StopShaking => {
                shaking.remove(&entity_id);
            }
            EventAfter::Nothing | EventAfter::Sprint => {}
        }
    }

    /// The wolves shaking water off, in their ticks (`Wolf.tick`): before the engine's
    /// tick, as the level's entities tick before the particles.
    pub(super) fn event_tick(&mut self) {
        if self.event_particles.shaking.is_empty() {
            return;
        }
        let mut shaking = std::mem::take(&mut self.event_particles.shaking);
        self.particle_with(|p, world, w| {
            shaking.retain(|&id, shake| {
                let Some(e) = w.entities.get(id).filter(|e| !e.removed) else {
                    return false;
                };
                if e.health <= 0.0 {
                    return true;
                }
                let Some(spot) = spot_of(w, id) else {
                    return false;
                };
                // `isInWaterOrRain`: water where it stands, or rain at its feet or
                // at the top of its box.
                let feet = e.position.map(mth::floor);
                let top = [feet[0], mth::floor(e.bounding_box.max[1]), feet[2]];
                let wet = world.env.as_ref().is_some_and(|env| {
                    env.fluid(feet).fluid.is_water()
                        || [feet, top].into_iter().any(|at| {
                            crate::weather::Sky {
                                level: env.level,
                                weather: env.level.weather,
                                blocks: env.blocks,
                                tags: env.tags,
                            }
                            .is_raining_at(at)
                        })
                });
                p.engine.wolf_shake(world, spot, shake, wet)
            });
        });
        self.event_particles.shaking = shaking;
    }

    /// `LevelEventHandler.levelEvent`'s particles; a dripstone drips what the place's
    /// environment says.
    pub(super) fn event_level_event(&mut self, event: i32, pos: [i32; 3], data: i32) {
        let drip = self.world.as_ref().map_or_else(Drip::default, |w| {
            let biome = w.level.biome_id(pos);
            Drip {
                water_evaporates: w.environment.water_evaporates(biome),
                lava_by_default: w.environment.dripstone_drips_lava(biome),
            }
        });
        self.particle_with(|p, world, _| p.engine.level_event_in(world, event, pos, data, drip));
    }

    /// `handleGameEvent`: an elder guardian's curse shows its face (as a particle where
    /// the player is).
    pub(super) fn event_game_event(&mut self, event: u8) {
        if event != GAME_EVENT_ELDER_GUARDIAN {
            return;
        }
        self.particle_with(|p, world, w| {
            let at = w.player.position;
            let face =
                Options::simple(ruthenium_data::v26_3::registries::ParticleType::ElderGuardian);
            p.engine.add(world, &face, at, [0.0; 3]);
        });
    }

    /// `handleTakeItemEntity`: what was picked up flies into its picker
    /// (`ItemPickupParticle`, if the picker is known), and leaves the level: an item
    /// once all of it is taken, an arrow at once; an orb stays until the server takes
    /// it away.
    pub(super) fn event_take_item(&mut self, item_id: i32, picker: i32, amount: i32) {
        let Some(w) = &self.world else {
            return;
        };
        let Some(e) = w.entities.get(item_id) else {
            return;
        };
        let target = if picker == w.player.entity_id {
            let p = &w.player;
            Some((p.position, (p.eye_position()[1] - p.position[1]) as f32))
        } else {
            w.entities
                .get(picker)
                .filter(|t| t.info().living)
                .map(|t| (t.position, (t.eye_y() - t.position[1]) as f32))
        };
        // `extractEntity(from, 1)`: as it is drawn at the end of its tick.
        let record = EntityRecord {
            id: e.id,
            uuid: e.uuid,
            entity_type: e.entity_type,
            position: e.position,
            old_position: e.position,
            y_rot: e.y_rot,
            x_rot: e.x_rot,
            old_rot: (e.y_rot, e.x_rot),
            on_ground: e.on_ground,
            pose: e.pose,
            baby: e.baby,
            age: e.tick_count + 1,
            size: [e.size.width, e.size.height],
            eye_height: e.eye_height(),
            flags: e.shared_flags,
            vehicle: e.vehicle,
            look: e.look.clone(),
            mob: None,
            avatar: None,
            name: None,
            outline: None,
            leash: None,
        };
        if let Some((feet, eye_height)) = target {
            self.particles
                .engine
                .pickup(record, picker, feet, eye_height);
        }
        let Some(w) = &mut self.world else {
            return;
        };
        if w.entities.picked_up(item_id, amount) {
            self.particle_entities_removed(&[item_id]);
            self.event_entities_removed(&[item_id]);
        }
    }
}
