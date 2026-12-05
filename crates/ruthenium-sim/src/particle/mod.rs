//! Particles: the pieces a broken block throws off, the stars of a critical hit, an
//! explosion's flash, the swirls of potion effects. Vanilla's `ParticleEngine`, the
//! particle classes of the kinds a fight shows, and the places they come from.
//!
//! - [`piece`]: one particle and how each kind is made and ticks.
//! - [`kinds_world`]: the kinds of the world's own life: flames, drips, spores, portals,
//!   leaves, smoke and the like.
//! - [`engine`]: the particles of a level: the queue, the tick, the limits, and the
//!   Particles option's rule.
//! - [`sources`]: what makes them: the `level_particles` packet, level events,
//!   explosions, breaking blocks, entities.
//! - [`record`]: what is published of them for drawing.
//!
//! Particles are only seen. Nothing here writes to the level, the player or the
//! connection; kinds the engine has no provider for are read off the wire and dropped.

pub mod ambient;
mod ambient_blocks;
mod ambient_entities;
pub mod creatures;
pub mod engine;
pub(crate) mod kinds_world;
pub mod piece;
pub mod record;
pub mod sources;

#[cfg(test)]
mod ambient_tests;
#[cfg(test)]
mod creature_tests;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod golden_ambient;
#[cfg(test)]
mod golden_creatures;
#[cfg(test)]
mod golden_entities;
#[cfg(test)]
mod golden_world;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_world;

pub use ambient::{Ambient, Around};
pub use ambient_entities::{EntityTick, PlayerAt};
pub use engine::{EntitySpot, FireworkBurst, MAX_PARTICLES, ParticleEngine};
pub use piece::{NearPlayer, World as ParticleWorld};
pub use record::{
    FULL_BRIGHT, FULL_SKY, Facing, ParticleRecord, ParticleSnapshot, Pick, Sprite, pack_colour,
};
