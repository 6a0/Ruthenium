//! What drawing needs of the entities that are neither avatars nor mobs: dropped and
//! thrown items, firework rockets, arrows, tridents, experience orbs, primed TNT,
//! falling blocks, end crystals and wind charges (the renderers `EntityRenderers`
//! gives their types). Each keeps what the server's entity data says of its kind and
//! what its own tick counts on the client.
//!
//! None of it feeds back into the player's physics or into what the client sends.

use ruthenium_data::v26_3::registries::{Block, Item};
use ruthenium_prepare::exporters::EntityTypeData;
use ruthenium_protocol::packets::play::{AddEntity, DataValue};

use crate::item::{Items, Stack};

/// `Entity.DATA_SHARED_FLAGS_ID`'s bits that drawing reads.
pub mod shared {
    pub const ON_FIRE: u8 = 1;
    pub const INVISIBLE: u8 = 1 << 5;
    pub const GLOWING: u8 = 1 << 6;
}

/// How an arrow's picture is chosen (`TippableArrowRenderer`, `SpectralArrowRenderer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tip {
    Plain,
    /// One with an effect's colour (`Arrow.getColor() > 0`).
    Tipped,
    Spectral,
}

/// How a type is drawn, and which fields of its entity data say how.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Item {
        stack: Option<u8>,
    },
    /// `ThrownItemRenderer`: the stack, or the item its class throws.
    Thrown {
        stack: Option<u8>,
        default: &'static str,
        scale: f32,
        bright: bool,
    },
    Firework {
        stack: Option<u8>,
        angled: Option<u8>,
        attached: Option<u8>,
    },
    Arrow {
        colour: Option<u8>,
        spectral: bool,
    },
    Trident {
        foil: Option<u8>,
    },
    Orb {
        value: Option<u8>,
    },
    Tnt {
        fuse: Option<u8>,
        state: Option<u8>,
    },
    FallingBlock {
        start: Option<u8>,
    },
    EndCrystal {
        beam: Option<u8>,
        bottom: Option<u8>,
    },
    WindCharge,
}

impl Kind {
    /// A type's kind, as `EntityRenderers` gives it a renderer.
    pub(crate) fn of(d: &EntityTypeData) -> Option<Kind> {
        let thrown = |default, scale, bright| {
            let stack = d
                .field("ThrowableItemProjectile.DATA_ITEM_STACK")
                .or(d.field("EyeOfEnder.DATA_ITEM_STACK"))
                .or(d.field("Fireball.DATA_ITEM_STACK"));
            Some(Kind::Thrown {
                stack,
                default,
                scale,
                bright,
            })
        };
        match d.key.strip_prefix("minecraft:")? {
            "item" => Some(Kind::Item {
                stack: d.field("ItemEntity.DATA_ITEM"),
            }),
            "egg" => thrown("minecraft:egg", 1.0, false),
            "ender_pearl" => thrown("minecraft:ender_pearl", 1.0, false),
            "experience_bottle" => thrown("minecraft:experience_bottle", 1.0, false),
            "snowball" => thrown("minecraft:snowball", 1.0, false),
            "splash_potion" => thrown("minecraft:splash_potion", 1.0, false),
            "lingering_potion" => thrown("minecraft:lingering_potion", 1.0, false),
            "eye_of_ender" => thrown("minecraft:ender_eye", 1.0, true),
            "fireball" => thrown("minecraft:fire_charge", 3.0, true),
            "small_fireball" => thrown("minecraft:fire_charge", 0.75, true),
            "firework_rocket" => Some(Kind::Firework {
                stack: d.field("FireworkRocketEntity.DATA_ID_FIREWORKS_ITEM"),
                angled: d.field("FireworkRocketEntity.DATA_SHOT_AT_ANGLE"),
                attached: d.field("FireworkRocketEntity.DATA_ATTACHED_TO_TARGET"),
            }),
            "arrow" => Some(Kind::Arrow {
                colour: d.field("Arrow.ID_EFFECT_COLOR"),
                spectral: false,
            }),
            "spectral_arrow" => Some(Kind::Arrow {
                colour: None,
                spectral: true,
            }),
            "trident" => Some(Kind::Trident {
                foil: d.field("ThrownTrident.ID_FOIL"),
            }),
            "experience_orb" => Some(Kind::Orb {
                value: d.field("ExperienceOrb.DATA_VALUE"),
            }),
            "tnt" => Some(Kind::Tnt {
                fuse: d.field("PrimedTnt.DATA_FUSE_ID"),
                state: d.field("PrimedTnt.DATA_BLOCK_STATE_ID"),
            }),
            "falling_block" => Some(Kind::FallingBlock {
                start: d.field("FallingBlockEntity.DATA_START_POS"),
            }),
            "end_crystal" => Some(Kind::EndCrystal {
                beam: d.field("EndCrystal.DATA_BEAM_TARGET"),
                bottom: d.field("EndCrystal.DATA_SHOW_BOTTOM"),
            }),
            "wind_charge" | "breeze_wind_charge" => Some(Kind::WindCharge),
            _ => None,
        }
    }
}

/// What one such entity looks like now.
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    /// A dropped item (`ItemEntity`): its stack, and where in its bobbing it began
    /// (`bobOffs`).
    Item {
        stack: Stack,
        bob: f32,
    },
    /// An item turned to the camera, this large, in full block light or the level's.
    Thrown {
        stack: Stack,
        scale: f32,
        bright: bool,
    },
    /// A firework rocket: its stack, whether it was shot from a crossbow, and whether
    /// it is the one that carries a gliding entity (which is not drawn).
    Firework {
        stack: Stack,
        angled: bool,
        attached: bool,
    },
    /// An arrow; the ticks it still shakes for after it struck (`shakeTime`).
    Arrow {
        tip: Tip,
        shake: i32,
    },
    Trident {
        foil: bool,
    },
    /// An experience orb: which of its eleven pictures (`ExperienceOrb.getIcon`).
    Orb {
        icon: u8,
    },
    /// Primed TNT: the ticks until it goes off, and the block it is drawn as.
    Tnt {
        fuse: i32,
        state: u32,
    },
    /// A falling block: its state, and where it began to fall.
    FallingBlock {
        state: u32,
        start: [i32; 3],
    },
    /// An end crystal: its own count of ticks (`EndCrystal.time`), whether its slab is
    /// shown, and the block its beam goes to.
    EndCrystal {
        time: i32,
        bottom: bool,
        beam: Option<[i32; 3]>,
    },
    WindCharge,
}

/// `PrimedTnt.DEFAULT_FUSE_TIME`.
const DEFAULT_FUSE: i32 = 80;

/// `ExperienceOrb.getIcon`.
pub fn orb_icon(value: i32) -> u8 {
    const STEPS: [i32; 10] = [3, 7, 17, 37, 73, 149, 307, 617, 1237, 2477];
    STEPS.iter().filter(|s| value >= **s).count() as u8
}

/// A float as Java's `Random.nextFloat` makes them (24 bits), from bits that stand for
/// the entity's own random numbers: the client makes those up for each entity, so
/// nothing the server knows depends on them.
fn unit_float(bits: u128) -> f32 {
    (bits as u32 >> 8) as f32 / (1 << 24) as f32
}

impl Look {
    /// As the entity is when the add packet made it (its constructor and
    /// `recreateFromPacket`), before any of its data came.
    pub(crate) fn new(kind: &Kind, p: &AddEntity) -> Look {
        match *kind {
            Kind::Item { .. } => Look::Item {
                stack: Stack::empty(),
                bob: unit_float(p.uuid) * std::f32::consts::PI * 2.0,
            },
            Kind::Thrown { scale, bright, .. } => Look::Thrown {
                stack: Stack::empty(),
                scale,
                bright,
            },
            Kind::Firework { .. } => Look::Firework {
                stack: Stack::empty(),
                angled: false,
                attached: false,
            },
            Kind::Arrow { spectral, .. } => Look::Arrow {
                tip: if spectral { Tip::Spectral } else { Tip::Plain },
                shake: 0,
            },
            Kind::Trident { .. } => Look::Trident { foil: false },
            Kind::Orb { .. } => Look::Orb { icon: 0 },
            Kind::Tnt { .. } => Look::Tnt {
                fuse: DEFAULT_FUSE,
                state: Block::from_name("minecraft:tnt").map_or(0, |b| b.default_state().id()),
            },
            // `FallingBlockEntity.recreateFromPacket`.
            Kind::FallingBlock { .. } => Look::FallingBlock {
                state: u32::try_from(p.data).unwrap_or(0),
                start: p.position.map(|c| c.floor() as i32),
            },
            Kind::EndCrystal { .. } => Look::EndCrystal {
                time: ((p.uuid >> 32) as u32 % 100_000) as i32,
                bottom: true,
                beam: None,
            },
            Kind::WindCharge => Look::WindCharge,
        }
    }

    /// The stack a thrown item or a rocket has before its data says: one of the item
    /// its class throws (`getDefaultItem`).
    pub(crate) fn set_default_stack(&mut self, kind: &Kind, items: &Items) {
        let name = match kind {
            Kind::Thrown { default, .. } => default,
            Kind::Firework { .. } => "minecraft:firework_rocket",
            _ => return,
        };
        if let (Look::Thrown { stack, .. } | Look::Firework { stack, .. }, Some(item)) =
            (self, Item::from_name(name))
        {
            *stack = items.new_stack(item.id() as i32, 1);
        }
    }

    /// One field of the entity's data, if it is one of its kind's.
    pub(crate) fn set_data(&mut self, kind: &Kind, field: u8, value: &DataValue, items: &Items) {
        let is = |f: &Option<u8>| *f == Some(field);
        match (self, kind, value) {
            (Look::Item { stack, .. }, Kind::Item { stack: f }, DataValue::Item(s))
            | (Look::Thrown { stack, .. }, Kind::Thrown { stack: f, .. }, DataValue::Item(s))
            | (Look::Firework { stack, .. }, Kind::Firework { stack: f, .. }, DataValue::Item(s))
                if is(f) =>
            {
                *stack = items.stack(s);
            }
            (
                Look::Firework { angled, .. },
                Kind::Firework { angled: f, .. },
                DataValue::Boolean(b),
            ) if is(f) => *angled = *b,
            (
                Look::Firework { attached, .. },
                Kind::Firework { attached: f, .. },
                DataValue::OptionalUnsignedInt(id),
            ) if is(f) => *attached = id.is_some(),
            (
                Look::Arrow { tip, .. },
                Kind::Arrow {
                    colour: f,
                    spectral: false,
                },
                DataValue::Int(c),
            ) if is(f) => *tip = if *c > 0 { Tip::Tipped } else { Tip::Plain },
            (Look::Trident { foil }, Kind::Trident { foil: f }, DataValue::Boolean(b)) if is(f) => {
                *foil = *b;
            }
            (Look::Orb { icon }, Kind::Orb { value: f }, DataValue::Int(v)) if is(f) => {
                *icon = orb_icon(*v);
            }
            (Look::Tnt { fuse, .. }, Kind::Tnt { fuse: f, .. }, DataValue::Int(v)) if is(f) => {
                *fuse = *v;
            }
            (Look::Tnt { state, .. }, Kind::Tnt { state: f, .. }, DataValue::BlockState(s))
                if is(f) =>
            {
                *state = u32::try_from(*s).unwrap_or(0);
            }
            (
                Look::FallingBlock { start, .. },
                Kind::FallingBlock { start: f },
                DataValue::BlockPos(p),
            ) if is(f) => *start = *p,
            (
                Look::EndCrystal { beam, .. },
                Kind::EndCrystal { beam: f, .. },
                DataValue::OptionalBlockPos(p),
            ) if is(f) => *beam = *p,
            (
                Look::EndCrystal { bottom, .. },
                Kind::EndCrystal { bottom: f, .. },
                DataValue::Boolean(b),
            ) if is(f) => *bottom = *b,
            _ => {}
        }
    }

    /// The kind's own count in its entity's tick (`EndCrystal.tick`, `PrimedTnt.tick`,
    /// `AbstractArrow.tick`).
    pub(crate) fn tick(&mut self) {
        match self {
            Look::EndCrystal { time, .. } => *time = time.wrapping_add(1),
            Look::Tnt { fuse, .. } => *fuse = fuse.wrapping_sub(1),
            Look::Arrow { shake, .. } if *shake > 0 => *shake -= 1,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbs_grow_with_their_worth() {
        let icons = [
            0, 2, 3, 6, 7, 17, 36, 37, 73, 149, 307, 617, 1237, 2476, 2477, 9000,
        ]
        .map(orb_icon);
        assert_eq!(icons, [0, 0, 1, 1, 2, 3, 3, 4, 5, 6, 7, 8, 9, 9, 10, 10]);
    }

    #[test]
    fn made_up_floats_are_below_one() {
        assert_eq!(unit_float(0), 0.0);
        assert!(unit_float(u128::MAX) < 1.0);
    }
}
