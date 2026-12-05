//! What is published of the particles for drawing: one record for each, as the tick left
//! it. The level's side knows no pictures: a record says which picture is meant, and the
//! renderer finds it in the resources it has loaded.

use std::sync::Arc;

use ruthenium_data::v26_3::registries::ParticleType;

/// Which of a kind's pictures a particle shows (`SpriteSet`): the resources say how
/// many there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// `first()`.
    First,
    /// `get(age, lifetime)`: through the pictures in order as the particle ages.
    Aged { age: i32, lifetime: i32 },
    /// `get(random)`: any of them, by 31 random bits.
    Drawn(i32),
}

impl Pick {
    /// The picture's place among `pictures` of them.
    pub fn index(self, pictures: usize) -> usize {
        let n = pictures.max(1) as i64;
        let index = match self {
            Pick::First => 0,
            // `index * (size - 1) / max`, in whole numbers.
            Pick::Aged { age, lifetime } => {
                if lifetime == 0 {
                    0
                } else {
                    i64::from(age) * (n - 1) / i64::from(lifetime)
                }
            }
            // `nextInt(size)` of those bits.
            Pick::Drawn(bits) => {
                if n & (n - 1) == 0 {
                    (n * i64::from(bits)) >> 31
                } else {
                    i64::from(bits) % n
                }
            }
        };
        index.clamp(0, n - 1) as usize
    }
}

/// Which picture a particle shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sprite {
    /// One of the pictures the resources list for a kind of particle.
    Sheet { set: ParticleType, pick: Pick },
    /// A piece of the picture a block's model names for its particles: a quarter of it
    /// each way, from `piece` quarters in (0 to 3, not whole). `tint_at` is the block
    /// whose biome colours it takes, where the block is one that is coloured.
    Block {
        state: u32,
        tint_at: [i32; 3],
        piece: [f32; 2],
    },
    /// The same of the picture an item's model names (`item` is its registry id).
    Item { item: i32, piece: [f32; 2] },
    /// The whole of the picture a block's model names for its particles, untinted
    /// (`BlockMarker`).
    BlockWhole { state: u32 },
    /// A piece of a kind's first picture, as `Block`'s of a block's
    /// (`BreakingItemParticle` of a particle sprite: sulfur cube goo).
    SheetPiece { set: ParticleType, piece: [f32; 2] },
}

/// Which way a particle's square faces (`SingleQuadParticle.FacingCameraMode`, or the
/// rotation a kind gives its quads itself).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Facing {
    /// `LOOKAT_XYZ`: the camera, turned `roll` radians about the line of sight (at the
    /// tick's start and end: `oRoll` and `roll`).
    Camera { roll: [f32; 2] },
    /// `LOOKAT_Y`: only the camera's turn about the vertical, standing upright.
    Upright { roll: [f32; 2] },
    /// A rotation of its own, as a quaternion (x, y, z, w) at the tick's start and end:
    /// the square's x and y axes turned by it. One side shows: a kind seen from both
    /// sides gives two records.
    Fixed { rotation: [[f32; 4]; 2] },
}

impl Facing {
    /// Facing the camera, not turned.
    pub const CAMERA: Facing = Facing::Camera { roll: [0.0; 2] };
}

/// A particle as a frame draws it: a square, drawn between how the last tick left it and
/// how the next one will (its size, colour and light at the tick's start and end; a
/// frame takes the straight line between them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParticleRecord {
    /// Where it was a tick ago and where it is: drawn between the two.
    pub old: [f64; 3],
    pub position: [f64; 3],
    /// Half its side, in blocks (`getQuadSize(0)` but for the growth below).
    pub size: f32,
    /// The same a tick on (`getQuadSize(1)`).
    pub size_end: f32,
    /// For the kinds that grow into their size: age and lifetime, the size being
    /// `size * clamp((age + partial) / lifetime * 32, 0, 1)`.
    pub grow: Option<(i32, i32)>,
    /// Red, green, blue and alpha its picture is multiplied by, each 0 to 1.
    pub colour: [f32; 4],
    /// The same a tick on.
    pub colour_end: [f32; 4],
    /// Packed light as vanilla's (`LightCoordsUtil.pack`): block light in bits 4 to 7,
    /// sky light in bits 20 to 23; in sixteenths of a level (`smoothPack`), block
    /// light in bits 0 to 7 and sky light in bits 16 to 23.
    pub light: u32,
    /// The same a tick on.
    pub light_end: u32,
    pub facing: Facing,
    pub sprite: Sprite,
    /// Blended over what is behind it (a kind's own choice; for a block's or an item's
    /// picture the picture decides, and this is unset).
    pub translucent: bool,
}

impl ParticleRecord {
    /// `getQuadSize(partial)`: half its side `partial` of the way into the tick. (The
    /// renderer's vertex shader works out the same.)
    pub fn size_at(&self, partial: f32) -> f32 {
        match self.grow {
            Some((age, lifetime)) => {
                let grown = (age as f32 + partial) / lifetime as f32 * 32.0;
                self.base_size_at(partial) * grown.clamp(0.0, 1.0)
            }
            None => self.base_size_at(partial),
        }
    }

    fn base_size_at(&self, partial: f32) -> f32 {
        if self.size == self.size_end {
            self.size
        } else {
            self.size + (self.size_end - self.size) * partial
        }
    }

    /// A record of a square facing the camera whose look stays the same through the
    /// tick.
    pub fn still(
        old: [f64; 3],
        position: [f64; 3],
        size: f32,
        colour: [f32; 4],
        light: u32,
        sprite: Sprite,
    ) -> ParticleRecord {
        ParticleRecord {
            old,
            position,
            size,
            size_end: size,
            grow: None,
            colour,
            colour_end: colour,
            light,
            light_end: light,
            facing: Facing::CAMERA,
            sprite,
            translucent: false,
        }
    }
}

/// `ARGB.colorFromFloat`: each channel times 255, rounded down, as 0xAARRGGBB.
pub fn pack_colour([r, g, b, a]: [f32; 4]) -> u32 {
    let channel = |v: f32| (ruthenium_javamath::mth::floor_f32(v * 255.0) as u32) & 0xFF;
    channel(a) << 24 | channel(r) << 16 | channel(g) << 8 | channel(b)
}

/// `LightCoordsUtil.FULL_BRIGHT` and `FULL_SKY`.
pub const FULL_BRIGHT: u32 = 15 << 4 | 15 << 20;
pub const FULL_SKY: u32 = 15 << 20;

/// The particles as one tick left them. A new one is published only when a tick ran
/// (or the level changed), so the frames between two ticks share one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParticleSnapshot {
    /// Counts up with every snapshot of a session: readers tell them apart by it.
    pub sequence: u64,
    pub records: Vec<ParticleRecord>,
    /// Particles the engine holds that are not drawn (emitters).
    pub unseen: u32,
    /// Elder guardians' faces before the camera, and things flying to who picked them up
    /// ([`super::event_groups`]).
    pub guardians: Vec<super::event_groups::GuardianRecord>,
    pub pickups: Vec<super::event_groups::PickupRecord>,
}

impl ParticleSnapshot {
    /// The snapshot of no particles.
    pub fn empty() -> Arc<ParticleSnapshot> {
        static EMPTY: std::sync::OnceLock<Arc<ParticleSnapshot>> = std::sync::OnceLock::new();
        EMPTY
            .get_or_init(|| Arc::new(ParticleSnapshot::default()))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_follow_the_age_in_whole_numbers() {
        // Eight pictures over a lifetime of 20: 7 only at the very end.
        let at = |age| Pick::Aged { age, lifetime: 20 }.index(8);
        assert_eq!(
            [0, 2, 3, 10, 19, 20].map(at),
            [0, 0, 1, 3, 6, 7],
            "age * 7 / 20"
        );
        assert_eq!(Pick::First.index(8), 0);
        // One picture, or none listed: always the first.
        assert_eq!(
            Pick::Aged {
                age: 5,
                lifetime: 9
            }
            .index(1),
            0
        );
        assert_eq!(Pick::Drawn(i32::MAX).index(0), 0);
        // nextInt of a power of two takes the high bits, of another number the rest.
        assert_eq!(Pick::Drawn(0x4000_0000).index(4), 2);
        assert_eq!(Pick::Drawn(0x7FFF_FFFF).index(4), 3);
        assert_eq!(Pick::Drawn(10).index(3), 1);
    }

    #[test]
    fn colours_round_down() {
        assert_eq!(pack_colour([1.0, 0.6, 0.0, 1.0]), 0xFFFF_9900);
        assert_eq!(pack_colour([0.999, 0.5, 0.25, 0.5]), 0x7FFE_7F3F);
    }
}
