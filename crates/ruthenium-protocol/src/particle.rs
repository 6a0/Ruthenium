//! Particles as the network writes them: a kind (its id in the `particle_type` registry)
//! and what that kind carries (`ParticleTypes.STREAM_CODEC`, which dispatches on the
//! kind to the kind's own codec). Every kind of 26.3 is read to its end, so whatever
//! follows a particle in a packet stays aligned whether the client draws the kind or not.

use ruthenium_data::v26_3::registries::{ParticleType, PositionSourceType};

use crate::item::ItemStack;
use crate::wire::{Reader, WireError};

/// Where a vibration is headed (`PositionSource.STREAM_CODEC`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PositionSource {
    Block([i32; 3]),
    /// An entity by its network id, and how far above its feet.
    Entity {
        id: i32,
        y_offset: f32,
    },
}

/// What a kind of particle carries besides its kind.
#[derive(Debug, Clone, PartialEq)]
pub enum ParticleData {
    /// Nothing (`SimpleParticleType`).
    None,
    /// A block state's network id (`BlockParticleOption`).
    Block(i32),
    /// A colour, 0xAARRGGBB (`ColorParticleOption`).
    Colour(i32),
    /// A colour, 0xRRGGBB, and a scale, as sent (`DustParticleOptions`; the game
    /// clamps the scale to 0.01..=4 when it makes the options).
    Dust { colour: i32, scale: f32 },
    /// `DustColorTransitionOptions`.
    DustTransition { from: i32, to: i32, scale: f32 },
    /// A colour and a power (`SpellParticleOption`).
    Spell { colour: i32, power: f32 },
    /// `PowerParticleOption`.
    Power(f32),
    /// `ItemParticleOption`: an item stack template.
    Item(Box<ItemStack>),
    /// `VibrationParticleOption`.
    Vibration {
        destination: PositionSource,
        arrival_in_ticks: i32,
    },
    /// `TrailParticleOption`.
    Trail {
        target: [f64; 3],
        colour: i32,
        duration: i32,
    },
    /// `ShriekParticleOption`.
    Shriek { delay: i32 },
    /// `SculkChargeParticleOptions`.
    SculkCharge { roll: f32 },
    /// `GeyserParticleOptions`.
    Geyser { water_blocks: i32 },
    /// `GeyserBaseParticleOptions`.
    GeyserBase {
        water_blocks: i32,
        burst_impulse_base: f32,
    },
}

/// A particle's options (`ParticleOptions`).
#[derive(Debug, Clone, PartialEq)]
pub struct Particle {
    pub kind: ParticleType,
    pub data: ParticleData,
}

impl Particle {
    /// A kind that carries nothing.
    pub const fn simple(kind: ParticleType) -> Particle {
        Particle {
            kind,
            data: ParticleData::None,
        }
    }

    /// `ParticleTypes.STREAM_CODEC`: the kind's registry id, then the kind's own fields.
    pub fn read(r: &mut Reader<'_>) -> Result<Particle, WireError> {
        use ParticleType as T;
        let id = r.varint()?;
        let kind = u32::try_from(id)
            .ok()
            .and_then(T::from_id)
            .ok_or(WireError::Invalid("particle type"))?;
        let data = match kind {
            T::Block | T::BlockMarker | T::FallingDust | T::DustPillar | T::BlockCrumble => {
                ParticleData::Block(r.varint()?)
            }
            T::EntityEffect | T::TintedLeaves | T::Flash => ParticleData::Colour(r.i32()?),
            T::Dust => ParticleData::Dust {
                colour: r.i32()?,
                scale: r.f32()?,
            },
            T::DustColorTransition => ParticleData::DustTransition {
                from: r.i32()?,
                to: r.i32()?,
                scale: r.f32()?,
            },
            T::Effect | T::InstantEffect => ParticleData::Spell {
                colour: r.i32()?,
                power: r.f32()?,
            },
            T::DragonBreath => ParticleData::Power(r.f32()?),
            T::Item => ParticleData::Item(Box::new(ItemStack::read_template(r)?)),
            T::Vibration => {
                let source = u32::try_from(r.varint()?)
                    .ok()
                    .and_then(PositionSourceType::from_id)
                    .ok_or(WireError::Invalid("position source type"))?;
                let destination = match source {
                    PositionSourceType::Block => {
                        PositionSource::Block(crate::packets::play::unpack_block_pos(r.i64()?))
                    }
                    PositionSourceType::Entity => PositionSource::Entity {
                        id: r.varint()?,
                        y_offset: r.f32()?,
                    },
                };
                ParticleData::Vibration {
                    destination,
                    arrival_in_ticks: r.varint()?,
                }
            }
            T::Trail => ParticleData::Trail {
                target: [r.f64()?, r.f64()?, r.f64()?],
                colour: r.i32()?,
                duration: r.varint()?,
            },
            T::Shriek => ParticleData::Shriek { delay: r.varint()? },
            T::SculkCharge => ParticleData::SculkCharge { roll: r.f32()? },
            T::Geyser | T::GeyserPlume => ParticleData::Geyser {
                water_blocks: r.i32()?,
            },
            T::GeyserBase | T::GeyserPoof => ParticleData::GeyserBase {
                water_blocks: r.i32()?,
                burst_impulse_base: r.f32()?,
            },
            _ => ParticleData::None,
        };
        Ok(Particle { kind, data })
    }

    /// `ByteBufCodecs.list()` of particles: an entity's effect particles.
    pub fn read_list(r: &mut Reader<'_>) -> Result<Vec<Particle>, WireError> {
        let n = r.count(usize::MAX)?;
        let mut out = Vec::with_capacity(n.min(64));
        for _ in 0..n {
            out.push(Particle::read(r)?);
        }
        Ok(out)
    }
}

/// How a `level_particles` packet spreads its particles
/// (`ClientboundLevelParticlesPacket.RandomizationType`; an id out of range reads as the
/// first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Randomization {
    /// Bell curves around the place and around no speed.
    Default,
    /// Evenly within the box from the place, at the speed as sent.
    Alternative,
    /// The same, at an even share of the speed.
    AlternativeWithSpeed,
}

/// `ClientboundLevelParticlesPacket`.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelParticles {
    pub particle: Particle,
    pub override_limiter: bool,
    pub always_show: bool,
    pub position: [f64; 3],
    pub dist: [f32; 3],
    pub max_speed: [f32; 3],
    pub count: i32,
    pub randomization: Randomization,
}

impl LevelParticles {
    pub fn read(r: &mut Reader<'_>) -> Result<LevelParticles, WireError> {
        Ok(LevelParticles {
            particle: Particle::read(r)?,
            override_limiter: r.bool()?,
            always_show: r.bool()?,
            position: [r.f64()?, r.f64()?, r.f64()?],
            dist: [r.f32()?, r.f32()?, r.f32()?],
            max_speed: [r.f32()?, r.f32()?, r.f32()?],
            count: r.varint()?,
            randomization: match r.varint()? {
                1 => Randomization::Alternative,
                2 => Randomization::AlternativeWithSpeed,
                _ => Randomization::Default,
            },
        })
    }
}

/// One of the kinds of particle an explosion throws out of its blocks
/// (`ExplosionParticleInfo`), with its weight among them.
#[derive(Debug, Clone, PartialEq)]
pub struct ExplosionParticle {
    pub particle: Particle,
    pub scaling: f32,
    pub speed: f32,
    pub weight: i32,
}

impl ExplosionParticle {
    /// `WeightedList.streamCodec(ExplosionParticleInfo.STREAM_CODEC)`.
    pub fn read_list(r: &mut Reader<'_>) -> Result<Vec<ExplosionParticle>, WireError> {
        let n = r.count(usize::MAX)?;
        let mut out = Vec::with_capacity(n.min(16));
        for _ in 0..n {
            out.push(ExplosionParticle {
                particle: Particle::read(r)?,
                scaling: r.f32()?,
                speed: r.f32()?,
                weight: r.varint()?,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::play::{Clientbound, DataValue};
    use crate::wire::{write_f32, write_f64, write_i32, write_varint};
    use ruthenium_data::v26_3::packets::play as pl;

    fn kind_bytes(kind: ParticleType) -> Vec<u8> {
        let mut b = Vec::new();
        write_varint(&mut b, kind.id() as i32);
        b
    }

    /// Every kind is read to its own end and no further: what follows it is still there.
    #[test]
    fn every_kind_leaves_what_follows_it() {
        for &kind in ParticleType::ALL {
            let mut b = kind_bytes(kind);
            // An item's pieces are of an item (one, of the first after air).
            if kind == ParticleType::Item {
                b.extend_from_slice(&[1, 1]);
            }
            // More bytes than any kind takes, none of which reads as a long VarInt or a
            // count: zeroes.
            b.extend_from_slice(&[0; 64]);
            let mut r = Reader::new(&b);
            let p = Particle::read(&mut r).unwrap_or_else(|e| panic!("{kind:?}: {e:?}"));
            assert_eq!(p.kind, kind);
            let read = b.len() - r.remaining() - kind_bytes(kind).len();
            use ParticleData as D;
            let expected = match p.data {
                D::None => 0,
                D::Block(_) => 1,
                D::Colour(_) | D::Power(_) | D::SculkCharge { .. } | D::Geyser { .. } => 4,
                D::Dust { .. } | D::Spell { .. } | D::GeyserBase { .. } => 8,
                D::DustTransition { .. } => 12,
                // The item (air), its count, and a patch that adds and removes nothing.
                D::Item(_) => 4,
                // A block source (a long) and the ticks.
                D::Vibration { .. } => 1 + 8 + 1,
                D::Trail { .. } => 24 + 4 + 1,
                D::Shriek { .. } => 1,
            };
            assert_eq!(read, expected, "{kind:?}");
        }
    }

    #[test]
    fn kinds_carry_what_their_codecs_write() {
        let read = |kind: ParticleType, body: &dyn Fn(&mut Vec<u8>)| {
            let mut b = kind_bytes(kind);
            body(&mut b);
            let mut r = Reader::new(&b);
            let p = Particle::read(&mut r).unwrap();
            r.finish().unwrap();
            p.data
        };
        assert_eq!(
            read(ParticleType::Block, &|b| write_varint(b, 300)),
            ParticleData::Block(300)
        );
        assert_eq!(
            read(ParticleType::Dust, &|b| {
                write_i32(b, 0xFF0000);
                write_f32(b, 1.5);
            }),
            ParticleData::Dust {
                colour: 0xFF0000,
                scale: 1.5
            }
        );
        assert_eq!(
            read(ParticleType::EntityEffect, &|b| write_i32(
                b,
                0x80112233u32 as i32
            )),
            ParticleData::Colour(0x80112233u32 as i32)
        );
        assert_eq!(
            read(ParticleType::InstantEffect, &|b| {
                write_i32(b, -1);
                write_f32(b, 2.0);
            }),
            ParticleData::Spell {
                colour: -1,
                power: 2.0
            }
        );
        assert_eq!(
            read(ParticleType::Vibration, &|b| {
                write_varint(b, 1);
                write_varint(b, 77);
                write_f32(b, 0.5);
                write_varint(b, 20);
            }),
            ParticleData::Vibration {
                destination: PositionSource::Entity {
                    id: 77,
                    y_offset: 0.5
                },
                arrival_in_ticks: 20
            }
        );
        assert_eq!(read(ParticleType::Crit, &|_| {}), ParticleData::None);
    }

    fn decode(kind: pl::Clientbound, body: &[u8]) -> Clientbound {
        Clientbound::decode(kind.id(), body).unwrap()
    }

    #[test]
    fn the_particles_packet_is_read_field_for_field() {
        let body = |randomization: i32| {
            let mut b = kind_bytes(ParticleType::Dust);
            write_i32(&mut b, 0x33_66_99);
            write_f32(&mut b, 0.5);
            b.extend([1, 0]);
            for v in [1.5, -64.25, 1e6] {
                write_f64(&mut b, v);
            }
            for v in [0.25f32, 0.5, 0.75, 1.0, 2.0, 3.0] {
                write_f32(&mut b, v);
            }
            write_varint(&mut b, 300);
            write_varint(&mut b, randomization);
            b
        };
        let expected = |randomization| LevelParticles {
            particle: Particle {
                kind: ParticleType::Dust,
                data: ParticleData::Dust {
                    colour: 0x33_66_99,
                    scale: 0.5,
                },
            },
            override_limiter: true,
            always_show: false,
            position: [1.5, -64.25, 1e6],
            dist: [0.25, 0.5, 0.75],
            max_speed: [1.0, 2.0, 3.0],
            count: 300,
            randomization,
        };
        for (id, randomization) in [
            (0, Randomization::Default),
            (1, Randomization::Alternative),
            (2, Randomization::AlternativeWithSpeed),
            // An id out of range is the first.
            (9, Randomization::Default),
        ] {
            assert_eq!(
                decode(pl::Clientbound::LevelParticles, &body(id)),
                Clientbound::LevelParticles(Box::new(expected(randomization)))
            );
        }
        // A byte more is refused, as any packet's.
        let mut long = body(0);
        long.push(0);
        assert!(Clientbound::decode(pl::Clientbound::LevelParticles.id(), &long).is_err());
    }

    #[test]
    fn an_explosion_carries_its_particles() {
        let mut b = Vec::new();
        for v in [4.5, 70.0, -8.5] {
            write_f64(&mut b, v);
        }
        write_f32(&mut b, 4.0);
        write_i32(&mut b, 37);
        // The knockback, then the explosion's particle, its sound (a registry id, one
        // more than it is) and the two kinds its blocks throw out.
        b.push(1);
        for v in [0.1, 0.2, 0.3] {
            write_f64(&mut b, v);
        }
        b.extend(kind_bytes(ParticleType::ExplosionEmitter));
        write_varint(&mut b, 12);
        write_varint(&mut b, 2);
        for (kind, scaling, weight) in [
            (ParticleType::Poof, 0.5f32, 1),
            (ParticleType::Smoke, 1.0, 3),
        ] {
            b.extend(kind_bytes(kind));
            write_f32(&mut b, scaling);
            write_f32(&mut b, 1.25);
            write_varint(&mut b, weight);
        }
        b.push(1);
        let Clientbound::Explode {
            player_knockback,
            particle_effects: e,
        } = decode(pl::Clientbound::Explode, &b)
        else {
            panic!("not an explosion");
        };
        assert_eq!(player_knockback, Some([0.1, 0.2, 0.3]));
        assert_eq!(
            (e.center, e.radius, e.block_count),
            ([4.5, 70.0, -8.5], 4.0, 37)
        );
        assert_eq!(e.particle, Particle::simple(ParticleType::ExplosionEmitter));
        assert_eq!(e.sound, crate::packets::play::SoundEventRef::Registry(11));
        assert!(e.play_sound);
        assert_eq!(
            e.block_particles,
            [
                ExplosionParticle {
                    particle: Particle::simple(ParticleType::Poof),
                    scaling: 0.5,
                    speed: 1.25,
                    weight: 1
                },
                ExplosionParticle {
                    particle: Particle::simple(ParticleType::Smoke),
                    scaling: 1.0,
                    speed: 1.25,
                    weight: 3
                },
            ]
        );
    }

    #[test]
    fn hits_and_entity_data_carry_particles() {
        let mut b = Vec::new();
        write_varint(&mut b, 300);
        b.push(2);
        assert_eq!(
            decode(pl::Clientbound::Animate, &b),
            Clientbound::Animate {
                entity_id: 300,
                action: 2
            }
        );
        // An entity's effect particles (a list: serializer 17), a particle of its own
        // (16), and a value after them that is still read.
        let mut b = Vec::new();
        write_varint(&mut b, 9);
        b.extend([10, 17, 2]);
        b.extend(kind_bytes(ParticleType::EntityEffect));
        write_i32(&mut b, 0x80FF_0000u32 as i32);
        b.extend(kind_bytes(ParticleType::Flame));
        b.extend([8, 16]);
        b.extend(kind_bytes(ParticleType::Block));
        write_varint(&mut b, 1);
        b.extend([11, 8, 1, 255]);
        let Clientbound::SetEntityData {
            values, complete, ..
        } = decode(pl::Clientbound::SetEntityData, &b)
        else {
            panic!("not entity data");
        };
        assert!(complete);
        assert_eq!(
            values,
            [
                (
                    10,
                    DataValue::Particles(vec![
                        Particle {
                            kind: ParticleType::EntityEffect,
                            data: ParticleData::Colour(0x80FF_0000u32 as i32)
                        },
                        Particle::simple(ParticleType::Flame),
                    ])
                ),
                (
                    8,
                    DataValue::Particle(Box::new(Particle {
                        kind: ParticleType::Block,
                        data: ParticleData::Block(1)
                    }))
                ),
                (11, DataValue::Boolean(true)),
            ]
        );
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        let mut b = Vec::new();
        write_varint(&mut b, ParticleType::ALL.len() as i32);
        assert!(Particle::read(&mut Reader::new(&b)).is_err());
        let mut b = Vec::new();
        write_varint(&mut b, -1);
        assert!(Particle::read(&mut Reader::new(&b)).is_err());
    }
}
