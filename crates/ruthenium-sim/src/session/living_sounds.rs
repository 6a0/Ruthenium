//! The session's side of living entities' own sounds: an item of any living entity
//! breaking (its entity event), the totem's category, and the local player's sounds
//! that a packet starts (the last bite on `USE_ITEM_COMPLETE`) played at once, as
//! vanilla plays them in the packet's handling.

use ruthenium_audio::SoundSource;

use super::*;

/// `LivingEntity.handleEntityEvent` (LivingEntity.java:2093): the slot of the item an
/// event breaks (main hand, off hand, head, chest, legs, feet, body, saddle).
fn broken_slot(event: u8) -> Option<usize> {
    match event {
        47..=52 => Some(usize::from(event - 47)),
        65 => Some(6),
        68 => Some(7),
        _ => None,
    }
}

impl Game {
    /// Where an entity is, whether it is silent and its category (`getSoundSource`).
    fn sounding(&self, entity_id: i32) -> Option<([f64; 3], bool, SoundSource)> {
        let w = self.world.as_ref()?;
        if entity_id == w.player.entity_id {
            let p = &w.player;
            return Some((p.position, p.data.silent, SoundSource::Players));
        }
        let e = w.entities.get(entity_id)?;
        Some((e.position, e.silent, e.sound_source()))
    }

    /// An entity event's sounds of this module (after its particles).
    pub(super) fn living_entity_event(&mut self, entity_id: i32, event: u8) {
        if let Some(slot) = broken_slot(event)
            && let Some((stack, ..)) = self.slot_stack(entity_id, Some(slot))
            && !stack.is_empty()
            && let Some((at, silent, source)) = self.sounding(entity_id)
        {
            // `breakItem`: at the entity, by its category.
            self.sounds
                .instance_item_break(stack.c.break_sound.as_ref(), silent, source, at);
        }
        if event == crate::sound::ENTITY_EVENT_TOTEM
            && let Some((at, _, source)) = self.sounding(entity_id)
        {
            // ClientPacketListener's own `playLocalSound`, for any entity.
            self.sounds.totem(at, source);
        }
        // What the event made the local player play (`USE_ITEM_COMPLETE`'s last bite).
        if let Some(w) = &mut self.world {
            for s in std::mem::take(&mut w.player.sounds) {
                self.local_player_sound(s);
            }
        }
    }

    /// A sound the local player made, played as vanilla plays it. A bundle's throws draw
    /// from the level's random, which the particles draw from too (as a bundle's clicks
    /// do, [`super::containers`]): the remove sound's pitch and `playLocalSound`'s seed,
    /// and the unplayed drop sound's pitch. The rest go to [`GameSounds::player_sound`].
    ///
    /// [`GameSounds::player_sound`]: crate::sound::GameSounds::player_sound
    pub(super) fn local_player_sound(&mut self, s: crate::sound::PlayerSound) {
        use crate::sound::PlayerSound;
        let random = &mut self.particles.engine.level_random;
        match s {
            PlayerSound::BundleRemoveOne { at } => {
                let pitch = 0.8 + random.next_float() * 0.4;
                random.next(32);
                random.next(32);
                let event = crate::sound::BUNDLE_REMOVE_ONE;
                (self.sounds).local_at(event, SoundSource::Players, 0.8, pitch, at, false);
            }
            PlayerSound::BundleDropContents => {
                random.next_float();
            }
            s => self.sounds.player_sound(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{DEFAULT_DIRTY_CAPACITY, Scene};
    use crate::sound::PlayerSound;
    use ruthenium_net::connection::Connection;
    use ruthenium_protocol::packets::ClientInformation;

    /// A bundle's throw draws from the level's random as vanilla's client does: the remove
    /// sound's pitch, its seed (two words) and the drop sound's pitch; other sounds of the
    /// player don't touch it.
    #[test]
    fn a_bundles_throw_draws_four_words_from_the_levels_random() {
        let (connection, _remote) = Connection::detached();
        let (publisher, _scene) = Scene::new(DEFAULT_DIRTY_CAPACITY);
        let (tx, _events) = std::sync::mpsc::channel();
        let info = ClientInformation::default();
        let mut game = Game::new(connection, Vec::new(), None, tx, publisher, info);
        let mut want = game.particles.engine.level_random;
        game.local_player_sound(PlayerSound::BundleRemoveOne { at: [0.0; 3] });
        game.local_player_sound(PlayerSound::BundleDropContents);
        game.local_player_sound(PlayerSound::ElytraStart);
        want.next_float();
        want.next(32);
        want.next(32);
        want.next_float();
        assert_eq!(game.particles.engine.level_random, want);
    }

    #[test]
    fn break_events_name_vanillas_slots() {
        let slots: Vec<_> = (0..=u8::MAX)
            .filter_map(|e| broken_slot(e).map(|s| (e, s)))
            .collect();
        assert_eq!(
            slots,
            [
                (47, 0),
                (48, 1),
                (49, 2),
                (50, 3),
                (51, 4),
                (52, 5),
                (65, 6),
                (68, 7)
            ]
        );
    }
}
