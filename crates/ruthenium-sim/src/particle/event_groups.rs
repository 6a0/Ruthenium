//! The particles that are not squares: an elder guardian's face before the camera
//! (`ElderGuardianParticle`, drawn by `ElderGuardianParticleGroup`) and an item, orb or
//! arrow flying into whoever picked it up (`ItemPickupParticle`,
//! `ItemPickupParticleGroup`). The engine keeps them in groups of their own and
//! publishes what drawing needs of them.

use super::engine::EntitySpot;
use crate::scene::EntityRecord;

/// `ElderGuardianParticle`: thirty ticks of an elder guardian's face swimming past the
/// camera. It never moves.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ElderGuardian {
    age: i32,
    pub(crate) removed: bool,
}

/// `ElderGuardianParticle`'s lifetime.
const GUARDIAN_LIFETIME: i32 = 30;

impl ElderGuardian {
    pub(crate) fn new() -> ElderGuardian {
        ElderGuardian {
            age: 0,
            removed: false,
        }
    }

    /// `Particle.tick`: older by one, gone past its lifetime (it has no speed).
    pub(crate) fn tick(&mut self) {
        let age = self.age;
        self.age += 1;
        if age >= GUARDIAN_LIFETIME {
            self.removed = true;
        }
    }

    pub(crate) fn record(&self) -> GuardianRecord {
        GuardianRecord {
            age: self.age,
            lifetime: GUARDIAN_LIFETIME,
        }
    }
}

/// An elder guardian's face as a frame draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuardianRecord {
    pub age: i32,
    pub lifetime: i32,
}

impl GuardianRecord {
    /// `ElderGuardianParticleRenderState.fromParticle`: how far through its life it is
    /// `partial` of the way into the tick, its alpha then (faint, strongest halfway),
    /// and how far it is turned down about the camera's x axis, in degrees (from 60 up
    /// to 90 down).
    pub fn at(&self, partial: f32) -> (f32, f32) {
        let scale = (self.age as f32 + partial) / self.lifetime as f32;
        let alpha =
            0.05 + 0.5 * ruthenium_javamath::mth::sin(f64::from(scale * std::f32::consts::PI));
        (alpha, 60.0 - 150.0 * scale)
    }
}

/// `ElderGuardianParticleGroup`'s scale of the model (`0.42553192F`), flipped on y and
/// z, and where it is put from the camera (`translate(0, -0.56, 3.5)` after the scale).
pub const GUARDIAN_SCALE: f32 = 0.425_531_92;
pub const GUARDIAN_OFFSET: [f32; 3] = [0.0, -0.56, 3.5];

/// `ItemPickupParticle`: what was picked up, flying for three ticks into whoever
/// picked it up.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pickup {
    /// The entity as it was drawn when it was picked up (`extractEntity(from, 1)`).
    entity: EntityRecord,
    target: i32,
    /// The picker's eye height: it flies to halfway up to the eyes.
    eye_height: f32,
    life: i32,
    at: [f64; 3],
    old: [f64; 3],
    pub(crate) removed: bool,
}

impl Pickup {
    /// What was picked up (`entity`, as it is drawn), by whom (`target`, standing at
    /// `feet` with its eyes `eye_height` up).
    pub(crate) fn new(
        entity: EntityRecord,
        target: i32,
        feet: [f64; 3],
        eye_height: f32,
    ) -> Pickup {
        let mut p = Pickup {
            entity,
            target,
            eye_height,
            life: 0,
            at: [0.0; 3],
            old: [0.0; 3],
            removed: false,
        };
        p.update_position(feet);
        p.old = p.at;
        p
    }

    /// `updatePosition`: halfway up the picker from its feet to its eyes.
    fn update_position(&mut self, feet: [f64; 3]) {
        let y = feet[1];
        let eye = y + f64::from(self.eye_height);
        self.at = [feet[0], (y + eye) / 2.0, feet[2]];
    }

    /// `ItemPickupParticle.tick`: gone at the third; else the picker's place is taken
    /// again (where it was last seen, if it is gone).
    pub(crate) fn tick(&mut self, entity: &dyn Fn(i32) -> Option<EntitySpot>) {
        self.life += 1;
        if self.life == 3 {
            self.removed = true;
        }
        self.old = self.at;
        if let Some(spot) = entity(self.target) {
            self.update_position(spot.position);
        }
    }

    pub(crate) fn record(&self) -> PickupRecord {
        PickupRecord {
            entity: self.entity.clone(),
            life: self.life,
            target_old: self.old,
            target: self.at,
        }
    }
}

/// An item, orb or arrow flying into its picker, as a frame draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct PickupRecord {
    /// The entity as it was when it was picked up.
    pub entity: EntityRecord,
    pub life: i32,
    /// Where it flies to, a tick ago and now.
    pub target_old: [f64; 3],
    pub target: [f64; 3],
}

impl PickupRecord {
    /// `ItemPickupParticleGroup.ParticleInstance.fromParticle`: where it is drawn
    /// `partial` of the way into the tick: from where it lay to its picker, faster
    /// and faster (by the square of the time).
    pub fn position(&self, partial: f32) -> [f64; 3] {
        let time = (self.life as f32 + partial) / 3.0;
        let time = f64::from(time * time);
        let partial = f64::from(partial);
        std::array::from_fn(|i| {
            let target =
                ruthenium_javamath::mth::lerp_f64(partial, self.target_old[i], self.target[i]);
            ruthenium_javamath::mth::lerp_f64(time, self.entity.position[i], target)
        })
    }
}
