//! The sounds the client plays by itself for living entities: the local player's
//! falls and what it eats or drinks, and the break of any living entity's item.
//!
//! Only the local player's are the client's: `LocalPlayer.playSound` plays at once
//! (LocalPlayer.java:557), where `Player.playSound` leaves out the player it is for
//! (Player.java:400) and `Entity.playSound` plays nothing on a client
//! (Entity.java:1524, ClientLevel.java:680); the server sends those to everyone else.
//! An item breaking is the entity event's own `playLocalSound`, for any living entity
//! (LivingEntity.java:1444).

use std::borrow::Cow;
use std::sync::Arc;

use ruthenium_data::v26_3::registries::SoundEvent;
use ruthenium_protocol::packets::play::SoundEventRef;


/// A sound an item names: its consumable's, its break sound. An entry of the
/// `sound_event` registry, or one written out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemSound {
    Registry(u32),
    Named(Arc<str>),
}

impl ItemSound {
    /// `Consumable`'s and `ItemStack`'s default: `entity.generic.eat`.
    pub fn eat() -> ItemSound {
        ItemSound::named("minecraft:entity.generic.eat")
    }

    /// By name, as the item report has it: the registry's entry if there is one.
    pub fn named(name: &str) -> ItemSound {
        let full = if name.contains(':') {
            Cow::Borrowed(name)
        } else {
            Cow::Owned(format!("minecraft:{name}"))
        };
        match SoundEvent::from_name(&full) {
            Some(s) => ItemSound::Registry(s.id()),
            None => ItemSound::Named(Arc::from(full.as_ref())),
        }
    }

    /// The item report's value: a name, or `{"sound_id": name, "range": ...}`.
    pub fn from_json(v: &serde_json::Value) -> Option<ItemSound> {
        v.as_str()
            .or_else(|| v.get("sound_id").and_then(serde_json::Value::as_str))
            .map(ItemSound::named)
    }

    /// As the network sends it (`SoundEvent.STREAM_CODEC`).
    pub fn from_wire(s: &SoundEventRef) -> Option<ItemSound> {
        match s {
            SoundEventRef::Registry(id) => u32::try_from(*id).ok().map(ItemSound::Registry),
            SoundEventRef::Direct { id, .. } => Some(ItemSound::Named(Arc::from(id.as_str()))),
        }
    }

    /// The event's name, as the engine's events are keyed (none for an id past the
    /// registry).
    pub fn event(&self) -> Option<Cow<'static, str>> {
        match self {
            ItemSound::Registry(id) => SoundEvent::NAMES
                .get(*id as usize)
                .map(|n| Cow::Borrowed(*n)),
            ItemSound::Named(n) => Some(Cow::Owned(n.to_string())),
        }
    }
}
