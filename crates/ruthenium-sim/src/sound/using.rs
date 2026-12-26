//! The sounds of what the player uses (`level.playSound(player, ...)` and
//! `player.playSound(...)`). Vanilla's client plays them itself and the server sends
//! them to everyone else, so a client that doesn't hears nothing of its own doors,
//! buckets and tools. A sound played with `null` for the player is the server's to
//! send to everyone, the player among them, and isn't made here (a lever's, a fire
//! charge's, a berry bush's).

use std::borrow::Cow;

use ruthenium_audio::{SoundInstance, SoundSource};

use super::{GameSounds, Pitch};

/// Where a used thing sounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SoundAt {
    /// The middle of a block (`playSound(player, pos, ...)`).
    Block([i32; 3]),
    /// A point: the player's feet.
    Point([f64; 3]),
    /// With an entity, wherever it goes (`EntityBoundSoundInstance`).
    Entity { id: i32, position: [f64; 3] },
}

/// One sound of the player's own use of something.
#[derive(Debug, Clone, PartialEq)]
pub struct UseSound {
    pub event: Cow<'static, str>,
    pub source: SoundSource,
    pub volume: f32,
    pub pitch: Pitch,
    pub at: SoundAt,
}

impl UseSound {
    /// A block's, at volume and pitch 1.
    pub fn block(pos: [i32; 3], event: impl Into<Cow<'static, str>>) -> UseSound {
        UseSound {
            event: event.into(),
            source: SoundSource::Blocks,
            volume: 1.0,
            pitch: Pitch::Fixed(1.0),
            at: SoundAt::Block(pos),
        }
    }

    /// The player's own (`player.playSound(event, 1, 1)`), at its feet.
    pub fn player(position: [f64; 3], event: impl Into<Cow<'static, str>>) -> UseSound {
        UseSound {
            source: SoundSource::Players,
            at: SoundAt::Point(position),
            ..UseSound::block([0; 3], event)
        }
    }

    pub fn volume(self, volume: f32) -> UseSound {
        UseSound { volume, ..self }
    }

    pub fn pitch(self, pitch: Pitch) -> UseSound {
        UseSound { pitch, ..self }
    }

    pub fn source(self, source: SoundSource) -> UseSound {
        UseSound { source, ..self }
    }
}

/// What opens and shuts, or is pressed, and sounds by its `BlockSetType` or
/// `WoodType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moving {
    Door {
        open: bool,
    },
    Trapdoor {
        open: bool,
    },
    FenceGate {
        open: bool,
    },
    /// Pressed (its release is the server's to tell).
    Button,
}

/// The sound of `what` in the set (`BlockSetType.name`, `WoodType.name`) `set`.
pub fn set_sound(set: &str, what: Moving) -> String {
    let wood = match set {
        "cherry" => Some("cherry_wood"),
        "bamboo" => Some("bamboo_wood"),
        "crimson" | "warped" => Some("nether_wood"),
        _ => None,
    };
    let metal = matches!(set, "iron" | "gold" | "stone" | "polished_blackstone");
    let door = match set {
        "copper" => "copper",
        _ if metal => "iron",
        _ => wood.unwrap_or("wooden"),
    };
    let way = |open: bool| if open { "open" } else { "close" };
    match what {
        Moving::Door { open } => format!("minecraft:block.{door}_door.{}", way(open)),
        Moving::Trapdoor { open } => format!("minecraft:block.{door}_trapdoor.{}", way(open)),
        Moving::FenceGate { open } => match wood {
            Some(w) => format!("minecraft:block.{w}_fence_gate.{}", way(open)),
            None => format!("minecraft:block.fence_gate.{}", way(open)),
        },
        Moving::Button => {
            let button = if metal || set == "copper" {
                "stone"
            } else {
                wood.unwrap_or("wooden")
            };
            format!("minecraft:block.{button}_button.click_on")
        }
    }
}

impl GameSounds {
    /// Plays a sound of the player's own use of something.
    pub fn use_sound(&mut self, s: UseSound) {
        let pitch = self.pitch(s.pitch);
        let (id, position) = match s.at {
            SoundAt::Block(pos) => {
                let p = pos.map(|v| f64::from(v) + 0.5);
                return self.local_at(s.event, s.source, s.volume, pitch, p, false);
            }
            SoundAt::Point(p) => {
                return self.local_at(s.event, s.source, s.volume, pitch, p, false);
            }
            SoundAt::Entity { id, position } => (id, position),
        };
        #[cfg(test)]
        self.local_played.push(s.event.to_string());
        if !self.handle.is_on() {
            return;
        }
        let seed = self.seed();
        self.handle.play(SoundInstance::entity(
            s.event, s.source, s.volume, pitch, seed, id, position,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_data::v26_3::registries::SoundEvent;

    /// Every set's sounds are events the game has.
    #[test]
    fn every_sets_sounds_exist() {
        for set in [
            "iron",
            "copper",
            "gold",
            "stone",
            "polished_blackstone",
            "oak",
            "spruce",
            "birch",
            "acacia",
            "cherry",
            "jungle",
            "dark_oak",
            "pale_oak",
            "poplar",
            "crimson",
            "warped",
            "mangrove",
            "bamboo",
        ] {
            for open in [true, false] {
                for what in [
                    Moving::Door { open },
                    Moving::Trapdoor { open },
                    Moving::FenceGate { open },
                    Moving::Button,
                ] {
                    let name = set_sound(set, what);
                    assert!(SoundEvent::NAMES.contains(&name.as_str()), "{name}");
                }
            }
        }
        let gold = |what| set_sound("gold", what);
        assert_eq!(
            gold(Moving::Door { open: true }),
            "minecraft:block.iron_door.open"
        );
        assert_eq!(
            set_sound("copper", Moving::Button),
            "minecraft:block.stone_button.click_on"
        );
    }
}
