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
            for s in w.player.sounds.drain(..) {
                self.sounds.player_sound(s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
