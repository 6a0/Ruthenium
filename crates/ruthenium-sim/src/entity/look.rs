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

use std::sync::Arc;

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
    /// `ArmorStandRenderer`: its flags, and how its six parts are turned ([`Stand::poses`]).
    ArmorStand {
        flags: Option<u8>,
        poses: [Option<u8>; 6],
    },
}

/// An armour stand as drawing needs it (`ArmorStandRenderState`).
#[derive(Debug, Clone, PartialEq)]
pub struct Stand {
    /// `CLIENT_FLAG_SMALL`, `SHOW_ARMS`, not `NO_BASEPLATE`, and `MARKER`.
    pub small: bool,
    pub arms: bool,
    pub plate: bool,
    pub marker: bool,
    /// How its head, body, left arm, right arm, left leg and right leg are turned, in
    /// degrees about x, y and z.
    pub poses: [[f32; 3]; 6],
    /// What its main hand and its other hand hold.
    pub held: [Stack; 2],
    /// What it wears on its head, chest, legs and feet.
    pub worn: [Stack; 4],
    /// The game time it was last struck at (`lastHit`): it wobbles for a moment after.
    pub last_hit: i64,
}

/// The places of [`Stand::poses`].
pub mod stand {
    pub const HEAD: usize = 0;
    pub const BODY: usize = 1;
    pub const LEFT_ARM: usize = 2;
    pub const RIGHT_ARM: usize = 3;
    pub const LEFT_LEG: usize = 4;
    pub const RIGHT_LEG: usize = 5;
}

impl Default for Stand {
    /// `ArmorStand`'s own poses (`DEFAULT_HEAD_POSE` and the rest), with a base plate
    /// and nothing on it.
    fn default() -> Stand {
        Stand {
            small: false,
            arms: false,
            plate: true,
            marker: false,
            poses: [
                [0.0; 3],
                [0.0; 3],
                [-10.0, 0.0, -10.0],
                [-15.0, 0.0, 10.0],
                [-1.0, 0.0, -1.0],
                [1.0, 0.0, 1.0],
            ],
            held: Default::default(),
            worn: Default::default(),
            last_hit: i64::MIN / 2,
        }
    }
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
            "armor_stand" => Some(Kind::ArmorStand {
                flags: d.field("ArmorStand.DATA_CLIENT_FLAGS"),
                poses: [
                    "ArmorStand.DATA_HEAD_POSE",
                    "ArmorStand.DATA_BODY_POSE",
                    "ArmorStand.DATA_LEFT_ARM_POSE",
                    "ArmorStand.DATA_RIGHT_ARM_POSE",
                    "ArmorStand.DATA_LEFT_LEG_POSE",
                    "ArmorStand.DATA_RIGHT_LEG_POSE",
                ]
                .map(|name| d.field(name)),
            }),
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
    /// An armour stand. (Shared, not copied, each time a frame takes it.)
    ArmorStand(Arc<Stand>),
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
            Kind::ArmorStand { .. } => Look::ArmorStand(Arc::default()),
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
            (Look::ArmorStand(stand), Kind::ArmorStand { flags, .. }, DataValue::Byte(b))
                if is(flags) =>
            {
                let s = Arc::make_mut(stand);
                s.small = b & 1 != 0;
                s.arms = b & 4 != 0;
                s.plate = b & 8 == 0;
                s.marker = b & 16 != 0;
            }
            (Look::ArmorStand(stand), Kind::ArmorStand { poses, .. }, DataValue::Rotations(r)) => {
                if let Some(part) = poses.iter().position(is) {
                    Arc::make_mut(stand).poses[part] = *r;
                }
            }
            _ => {}
        }
    }

    /// `handleSetEquipment` for one that shows what it holds and wears (an armour
    /// stand): slot 0 and 1 are its hands, 2 to 5 its feet, legs, chest and head.
    pub(crate) fn set_equipment(&mut self, slot: u8, stack: Stack) {
        if let Look::ArmorStand(stand) = self {
            let s = Arc::make_mut(stand);
            match slot {
                0 | 1 => s.held[usize::from(slot)] = stack,
                2..=5 => s.worn[usize::from(5 - slot)] = stack,
                _ => {}
            }
        }
    }

    /// `ArmorStand.handleEntityEvent` 32: it was struck now.
    pub(crate) fn struck(&mut self, game_time: i64) {
        if let Look::ArmorStand(stand) = self {
            Arc::make_mut(stand).last_hit = game_time;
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

    fn data(key: &str, fields: &[(&str, u8)]) -> EntityTypeData {
        EntityTypeData {
            id: 0,
            key: key.into(),
            width: 0.5,
            height: 0.5,
            eye_height: 0.4,
            fixed: false,
            update_interval: 20,
            classes: Vec::new(),
            fields: fields
                .iter()
                .map(|(n, id)| ((*n).to_owned(), *id, 0))
                .collect(),
            baby: None,
            passenger_points: Vec::new(),
            vehicle_points: Vec::new(),
            attributes: Vec::new(),
        }
    }

    fn added(data: i32, position: [f64; 3]) -> AddEntity {
        AddEntity {
            entity_id: 7,
            uuid: 0x1234_5678_9abc_def0_1122_3344_5566_7788,
            entity_type: 0,
            position,
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data,
        }
    }

    /// A kind, a look new from its add packet, and that look after the data.
    fn after(d: &EntityTypeData, p: &AddEntity, values: &[(u8, DataValue)]) -> (Look, Look) {
        let items = Items::new(&[], &std::collections::HashMap::new());
        let kind = Kind::of(d).expect("the type has a look");
        let new = Look::new(&kind, p);
        let mut look = new.clone();
        for (field, v) in values {
            look.set_data(&kind, *field, v, &items);
        }
        (new, look)
    }

    #[test]
    fn each_type_has_the_look_its_renderer_draws() {
        let kind = |key: &str| Kind::of(&data(key, &[]));
        assert!(matches!(kind("minecraft:item"), Some(Kind::Item { .. })));
        for (key, item, large, lit) in [
            ("minecraft:snowball", "minecraft:snowball", 1.0, false),
            ("minecraft:ender_pearl", "minecraft:ender_pearl", 1.0, false),
            ("minecraft:eye_of_ender", "minecraft:ender_eye", 1.0, true),
            ("minecraft:fireball", "minecraft:fire_charge", 3.0, true),
            (
                "minecraft:small_fireball",
                "minecraft:fire_charge",
                0.75,
                true,
            ),
        ] {
            let Some(Kind::Thrown {
                default,
                scale,
                bright,
                ..
            }) = kind(key)
            else {
                panic!("{key}");
            };
            assert_eq!((default, scale, bright), (item, large, lit), "{key}");
        }
        assert!(matches!(
            kind("minecraft:spectral_arrow"),
            Some(Kind::Arrow { spectral: true, .. })
        ));
        assert_eq!(kind("minecraft:breeze_wind_charge"), Some(Kind::WindCharge));
        // Mobs and avatars have none.
        assert_eq!(kind("minecraft:zombie"), None);
        assert_eq!(kind("minecraft:player"), None);
    }

    #[test]
    fn an_arrow_is_tipped_by_a_colour_above_none() {
        let d = data("minecraft:arrow", &[("Arrow.ID_EFFECT_COLOR", 11)]);
        let tip = |colour| match after(&d, &added(0, [0.0; 3]), &[(11, DataValue::Int(colour))]).1 {
            Look::Arrow { tip, .. } => tip,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            [tip(-1), tip(0), tip(1), tip(0xFF_0000)],
            [Tip::Plain, Tip::Plain, Tip::Tipped, Tip::Tipped]
        );
        // Another field of the same kind of value is not its colour.
        let (new, same) = after(&d, &added(0, [0.0; 3]), &[(12, DataValue::Int(5))]);
        assert_eq!(new, same);
        // A spectral arrow stays one.
        let d = data("minecraft:spectral_arrow", &[]);
        let (new, _) = after(&d, &added(0, [0.0; 3]), &[]);
        assert_eq!(
            new,
            Look::Arrow {
                tip: Tip::Spectral,
                shake: 0
            }
        );
    }

    #[test]
    fn the_data_of_each_kind_sets_its_look() {
        let p = added(0, [0.0; 3]);
        let d = data("minecraft:trident", &[("ThrownTrident.ID_FOIL", 12)]);
        assert_eq!(
            after(&d, &p, &[(12, DataValue::Boolean(true))]),
            (Look::Trident { foil: false }, Look::Trident { foil: true })
        );
        let d = data(
            "minecraft:experience_orb",
            &[("ExperienceOrb.DATA_VALUE", 8)],
        );
        assert_eq!(
            after(&d, &p, &[(8, DataValue::Int(40))]),
            (Look::Orb { icon: 0 }, Look::Orb { icon: 4 })
        );
        let d = data(
            "minecraft:end_crystal",
            &[
                ("EndCrystal.DATA_BEAM_TARGET", 8),
                ("EndCrystal.DATA_SHOW_BOTTOM", 9),
            ],
        );
        let (new, look) = after(
            &d,
            &p,
            &[
                (8, DataValue::OptionalBlockPos(Some([1, 2, 3]))),
                (9, DataValue::Boolean(false)),
            ],
        );
        let Look::EndCrystal { time, bottom, beam } = new else {
            panic!("{new:?}");
        };
        assert!((0..100_000).contains(&time) && bottom && beam.is_none());
        assert_eq!(
            look,
            Look::EndCrystal {
                time,
                bottom: false,
                beam: Some([1, 2, 3])
            }
        );
        let d = data(
            "minecraft:firework_rocket",
            &[
                ("FireworkRocketEntity.DATA_ATTACHED_TO_TARGET", 9),
                ("FireworkRocketEntity.DATA_SHOT_AT_ANGLE", 10),
            ],
        );
        let (_, look) = after(
            &d,
            &p,
            &[
                (9, DataValue::OptionalUnsignedInt(Some(4))),
                (10, DataValue::Boolean(true)),
            ],
        );
        assert!(matches!(
            look,
            Look::Firework {
                angled: true,
                attached: true,
                ..
            }
        ));
    }

    #[test]
    fn tnt_and_falling_blocks_start_as_their_packets_and_classes_say() {
        let d = data(
            "minecraft:tnt",
            &[
                ("PrimedTnt.DATA_FUSE_ID", 8),
                ("PrimedTnt.DATA_BLOCK_STATE_ID", 9),
            ],
        );
        let tnt = Block::from_name("minecraft:tnt")
            .unwrap()
            .default_state()
            .id();
        let (new, mut look) = after(
            &d,
            &added(0, [0.0; 3]),
            &[(8, DataValue::Int(30)), (9, DataValue::BlockState(1))],
        );
        assert_eq!(
            new,
            Look::Tnt {
                fuse: 80,
                state: tnt
            }
        );
        assert_eq!(look, Look::Tnt { fuse: 30, state: 1 });
        // Its own tick counts the fuse down.
        look.tick();
        assert_eq!(look, Look::Tnt { fuse: 29, state: 1 });
        // A falling block is the state its add packet names, and began where it was.
        let d = data(
            "minecraft:falling_block",
            &[("FallingBlockEntity.DATA_START_POS", 8)],
        );
        let (new, look) = after(
            &d,
            &added(77, [-0.5, 64.2, 3.9]),
            &[(8, DataValue::BlockPos([5, 6, 7]))],
        );
        assert_eq!(
            new,
            Look::FallingBlock {
                state: 77,
                start: [-1, 64, 3]
            }
        );
        assert_eq!(
            look,
            Look::FallingBlock {
                state: 77,
                start: [5, 6, 7]
            }
        );
    }

    #[test]
    fn an_armour_stand_is_as_its_flags_poses_and_slots_say() {
        let d = data(
            "minecraft:armor_stand",
            &[
                ("ArmorStand.DATA_CLIENT_FLAGS", 15),
                ("ArmorStand.DATA_HEAD_POSE", 16),
                ("ArmorStand.DATA_BODY_POSE", 17),
                ("ArmorStand.DATA_LEFT_ARM_POSE", 18),
                ("ArmorStand.DATA_RIGHT_ARM_POSE", 19),
                ("ArmorStand.DATA_LEFT_LEG_POSE", 20),
                ("ArmorStand.DATA_RIGHT_LEG_POSE", 21),
            ],
        );
        let (new, mut look) = after(
            &d,
            &added(0, [0.0; 3]),
            &[
                (15, DataValue::Byte(1 | 4 | 8)),
                (16, DataValue::Rotations([10.0, 20.0, 30.0])),
                (21, DataValue::Rotations([-5.0, 0.0, 5.0])),
                // (Not one of its fields.)
                (22, DataValue::Rotations([1.0, 1.0, 1.0])),
            ],
        );
        let Look::ArmorStand(rest) = &new else {
            panic!("{new:?}");
        };
        assert_eq!(**rest, Stand::default());
        assert!(rest.plate && !rest.small && !rest.arms && !rest.marker);
        assert_eq!(rest.poses[stand::RIGHT_ARM], [-15.0, 0.0, 10.0]);
        assert_eq!(rest.poses[stand::LEFT_LEG], [-1.0, 0.0, -1.0]);
        let one = |n: i32| Stack {
            identity: 1,
            item: n,
            count: 1,
            ..Stack::empty()
        };
        // The hands, then the feet, legs, chest and head.
        for slot in 0..6 {
            look.set_equipment(slot, one(i32::from(slot) + 1));
        }
        look.set_equipment(7, one(99));
        look.struck(1234);
        let Look::ArmorStand(s) = &look else {
            panic!("{look:?}");
        };
        assert!(s.small && s.arms && !s.plate && !s.marker);
        assert_eq!(s.poses[stand::HEAD], [10.0, 20.0, 30.0]);
        assert_eq!(s.poses[stand::RIGHT_LEG], [-5.0, 0.0, 5.0]);
        assert_eq!(s.poses[stand::BODY], [0.0; 3]);
        assert_eq!(s.held.each_ref().map(|s| s.item), [1, 2]);
        assert_eq!(s.worn.each_ref().map(|s| s.item), [6, 5, 4, 3]);
        assert_eq!(s.last_hit, 1234);
        // The one a frame took earlier is not changed under it.
        assert_eq!(**rest, Stand::default());
    }

    #[test]
    fn a_crystal_and_an_arrow_count_their_own_ticks() {
        let mut crystal = Look::EndCrystal {
            time: 5,
            bottom: true,
            beam: None,
        };
        crystal.tick();
        assert!(matches!(crystal, Look::EndCrystal { time: 6, .. }));
        let mut arrow = Look::Arrow {
            tip: Tip::Plain,
            shake: 1,
        };
        arrow.tick();
        arrow.tick();
        assert_eq!(
            arrow,
            Look::Arrow {
                tip: Tip::Plain,
                shake: 0
            }
        );
    }
}
