//! Mob effects as the client keeps them (`LivingEntity.activeEffects` on the client):
//! what the server sent last for each effect, the durations counted down each tick for
//! display (`MobEffectInstance.tickClient`). The client never ends an effect itself; the
//! server removes it, and its attribute modifiers arrive as attribute updates.
//!
//! Each effect also eases in and out as `MobEffectInstance.BlendState` does: Darkness
//! over 22 ticks, Nausea over 150 in and 20 out; the rest at once. What the drawing
//! needs of the effects that change the view is [`Sight`].

use std::collections::BTreeMap;

use ruthenium_data::v26_3::registries::MobEffect;
use ruthenium_protocol::packets::play::EFFECT_BLEND;

/// `MobEffectInstance.INFINITE_DURATION`.
pub const INFINITE: i32 = -1;

/// One effect (`MobEffectInstance`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Effect {
    /// The `minecraft:mob_effect` registry id.
    pub id: i32,
    pub amplifier: i32,
    /// Ticks left, or [`INFINITE`].
    pub duration: i32,
    /// `ClientboundUpdateMobEffectPacket`'s flags (`EFFECT_*`).
    pub flags: u8,
}

/// How an effect eases in and out: ticks to come in, ticks to go out, and how many
/// ticks before its end it starts to go (`MobEffect.setBlendDuration`,
/// `MobEffects.java:61,116`).
fn blend_ticks(id: i32) -> (i32, i32, i32) {
    if id == MobEffect::Darkness.id() as i32 {
        (22, 22, 22)
    } else if id == MobEffect::Nausea.id() as i32 {
        (150, 20, 60)
    } else {
        (0, 0, 0)
    }
}

/// How far an effect has eased in (`MobEffectInstance.BlendState`): as of the tick
/// before and as of the tick, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Blend {
    pub previous: f32,
    pub factor: f32,
}

impl Blend {
    /// The factor `partial` of the way from the tick before to the tick (`getFactor`).
    pub fn at(self, partial: f32) -> f32 {
        self.previous + partial * (self.factor - self.previous)
    }
}

impl Effect {
    /// `endsWithin`: not infinite, and `ticks` or fewer left.
    pub fn ends_within(&self, ticks: i32) -> bool {
        self.duration != INFINITE && self.duration <= ticks
    }

    /// `BlendState.hasEffect`: there, short of where it starts to go.
    fn blends_towards_on(&self) -> bool {
        !self.ends_within(blend_ticks(self.id).2)
    }
}

/// An entity's effects, by registry id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Effects {
    active: BTreeMap<i32, Effect>,
    /// How far each has eased in, by registry id.
    blends: BTreeMap<i32, Blend>,
}

impl Effects {
    /// `forceAddEffect` from `handleUpdateMobEffect`: the effect replaced as sent. A new
    /// one starts from nothing, or all there when the packet says not to blend
    /// (`skipBlending`); one replaced keeps how far it had eased (`copyBlendState`).
    pub fn update(&mut self, e: Effect) {
        if !self.active.contains_key(&e.id) {
            let start = if e.flags & EFFECT_BLEND == 0 && e.blends_towards_on() {
                1.0
            } else {
                0.0
            };
            self.blends.insert(
                e.id,
                Blend {
                    previous: start,
                    factor: start,
                },
            );
        }
        self.active.insert(e.id, e);
    }

    /// `removeEffectNoUpdate`.
    pub fn remove(&mut self, id: i32) {
        self.active.remove(&id);
        self.blends.remove(&id);
    }

    /// How far `effect` has eased in, `partial` of the way to the next tick; 0 without
    /// it (`getEffectBlendFactor`).
    pub fn blend_factor(&self, effect: MobEffect, partial: f32) -> f32 {
        self.blend(effect).map_or(0.0, |b| b.at(partial))
    }

    pub fn blend(&self, effect: MobEffect) -> Option<Blend> {
        self.blends.get(&(effect.id() as i32)).copied()
    }

    /// What of the effects changes how the world looks.
    pub fn sight(&self) -> Sight {
        let left = |e: MobEffect| self.get(e).map(|e| e.duration);
        Sight {
            blindness: left(MobEffect::Blindness),
            darkness: self.blend(MobEffect::Darkness),
            night_vision: left(MobEffect::NightVision),
            conduit_power: self.has(MobEffect::ConduitPower),
        }
    }

    pub fn get(&self, effect: MobEffect) -> Option<&Effect> {
        self.active.get(&(effect.id() as i32))
    }

    pub fn has(&self, effect: MobEffect) -> bool {
        self.get(effect).is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.active.values()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    /// `tickEffects` on the client: every effect with time left counts down (an
    /// infinite one stays), then eases one tick towards being there or gone
    /// (`tickClient`).
    pub fn tick(&mut self) {
        for e in self.active.values_mut() {
            if e.duration > 0 {
                e.duration -= 1;
            }
            let b = self.blends.entry(e.id).or_default();
            b.previous = b.factor;
            let on = e.blends_towards_on();
            let target = if on { 1.0 } else { 0.0 };
            if b.factor != target {
                let (into, out, _) = blend_ticks(e.id);
                let ticks = if on { into } else { out };
                if ticks == 0 {
                    b.factor = target;
                } else {
                    let step = 1.0 / ticks as f32;
                    b.factor += (target - b.factor).clamp(-step, step);
                }
            }
        }
    }
}

/// The effects on the player that change how the world looks, for drawing it: the
/// fog, the sky and the light map (`FogRenderer`, `LightmapRenderStateExtractor`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sight {
    /// Ticks of Blindness left, or [`INFINITE`].
    pub blindness: Option<i32>,
    /// How far Darkness has eased in.
    pub darkness: Option<Blend>,
    /// Ticks of Night Vision left, or [`INFINITE`].
    pub night_vision: Option<i32>,
    pub conduit_power: bool,
}

/// How the view spins and stretches under Nausea or in a nether portal
/// (`LocalPlayer.spinningEffectTime`, `spinningEffectSpeed`): ticked after the
/// portal's effect each tick (`aiStep`, `tickSpinningEffect`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spinning {
    /// Degrees turned so far, and a tick's turn.
    pub time: f32,
    pub speed: f32,
}

impl Spinning {
    /// `tickSpinningEffect` with the portal effect's intensity and Nausea's blend factor
    /// as of the tick: 20 degrees a tick in a portal, 7 under Nausea, weighed by the two;
    /// still without either.
    pub fn tick(&mut self, portal: f32, nausea: f32) {
        if portal <= 0.0 && nausea <= 0.0 {
            self.speed = 0.0;
        } else {
            self.speed = (portal * 20.0 + nausea * 7.0) / (portal + nausea);
            self.time += self.speed;
        }
    }

    /// `getSpinningEffectAngle`: degrees, `partial` of the way to the next tick.
    pub fn angle(&self, partial: f32) -> f32 {
        self.time + partial * self.speed
    }
}

/// What the view's warp under Nausea or in a nether portal is made from, for the
/// drawing (`PlayerRenderState.portalEffectIntensity`, `nauseaEffectIntensity`,
/// `spinningEffectAngle`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScreenWarp {
    /// The portal effect's intensity as of the tick before and of the tick.
    pub portal: [f32; 2],
    /// How far Nausea has eased in, if it is on.
    pub nausea: Option<Blend>,
    pub spinning: Spinning,
}

impl ScreenWarp {
    /// The portal's intensity, Nausea's and the angle in degrees, `partial` of the way
    /// through the tick (`LevelExtractor.extractPlayerState`).
    pub fn at(&self, partial: f32) -> (f32, f32, f32) {
        let portal = ruthenium_javamath::mth::lerp(partial, self.portal[0], self.portal[1]);
        let nausea = self.nausea.map_or(0.0, |b| b.at(partial));
        (portal, nausea, self.spinning.angle(partial))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_spins_faster_in_a_portal_than_under_nausea() {
        let mut s = Spinning::default();
        s.tick(0.0, 0.0);
        assert_eq!(s, Spinning::default());
        // Nausea alone: 7 degrees a tick; a portal alone, 20; both, weighed.
        s.tick(0.0, 0.5);
        assert_eq!((s.time, s.speed), (7.0, 7.0));
        s.tick(1.0, 0.0);
        assert_eq!((s.time, s.speed), (27.0, 20.0));
        s.tick(0.5, 0.5);
        assert_eq!((s.time, s.speed), (40.5, 13.5));
        assert_eq!(s.angle(0.5), 40.5 + 6.75);
        // Neither: it stops where it was.
        s.tick(0.0, 0.0);
        assert_eq!((s.time, s.speed, s.angle(0.9)), (40.5, 0.0, 40.5));
        let warp = ScreenWarp {
            portal: [0.2, 0.4],
            nausea: Some(Blend {
                previous: 0.0,
                factor: 0.5,
            }),
            spinning: Spinning {
                time: 10.0,
                speed: 2.0,
            },
        };
        assert_eq!(warp.at(0.5), (0.3, 0.25, 11.0));
        assert_eq!(ScreenWarp::default().at(0.5), (0.0, 0.0, 0.0));
    }

    #[test]
    fn durations_count_down_and_stop_at_zero() {
        let mut effects = Effects::default();
        let jump = MobEffect::JumpBoost.id() as i32;
        effects.update(Effect {
            id: jump,
            amplifier: 1,
            duration: 2,
            flags: 0,
        });
        effects.update(Effect {
            id: MobEffect::NightVision.id() as i32,
            amplifier: 0,
            duration: INFINITE,
            flags: 0,
        });
        for _ in 0..3 {
            effects.tick();
        }
        // Expired effects stay until the server removes them.
        assert_eq!(effects.get(MobEffect::JumpBoost).unwrap().duration, 0);
        assert_eq!(
            effects.get(MobEffect::NightVision).unwrap().duration,
            INFINITE
        );
        effects.remove(jump);
        assert!(!effects.has(MobEffect::JumpBoost));
    }

    fn darkness(duration: i32, flags: u8) -> Effect {
        Effect {
            id: MobEffect::Darkness.id() as i32,
            amplifier: 0,
            duration,
            flags,
        }
    }

    #[test]
    fn darkness_eases_in_and_out_over_22_ticks_as_its_blend_state_does() {
        let mut effects = Effects::default();
        // A new effect sent to blend starts from nothing.
        effects.update(darkness(100, EFFECT_BLEND));
        assert_eq!(effects.blend_factor(MobEffect::Darkness, 1.0), 0.0);
        effects.tick();
        let b = effects.blend(MobEffect::Darkness).unwrap();
        assert_eq!((b.previous, b.factor), (0.0, 1.0 / 22.0));
        assert_eq!(effects.blend_factor(MobEffect::Darkness, 0.5), 0.5 / 22.0);
        for _ in 0..30 {
            effects.tick();
        }
        assert_eq!(effects.blend_factor(MobEffect::Darkness, 0.0), 1.0);
        // The server's refresh keeps how far it had come.
        effects.update(darkness(100, EFFECT_BLEND));
        assert_eq!(effects.blend_factor(MobEffect::Darkness, 0.0), 1.0);
        // 22 ticks before its end it starts to go, a 22nd a tick.
        effects.update(darkness(24, EFFECT_BLEND));
        effects.tick(); // 23 left
        assert_eq!(effects.blend(MobEffect::Darkness).unwrap().factor, 1.0);
        effects.tick(); // 22 left: going
        let b = effects.blend(MobEffect::Darkness).unwrap();
        assert_eq!((b.previous, b.factor), (1.0, 1.0 - 1.0 / 22.0));
        // At its end the server removes it, and with it the blend.
        effects.remove(MobEffect::Darkness.id() as i32);
        assert_eq!(effects.blend_factor(MobEffect::Darkness, 1.0), 0.0);
        assert_eq!(effects.sight(), Sight::default());
    }

    #[test]
    fn an_effect_sent_not_to_blend_is_there_at_once() {
        let mut effects = Effects::default();
        effects.update(darkness(INFINITE, 0));
        let b = effects.blend(MobEffect::Darkness).unwrap();
        assert_eq!((b.previous, b.factor), (1.0, 1.0));
        // One about to end is gone at once (`setImmediate` asks `hasEffect`).
        let mut effects = Effects::default();
        effects.update(darkness(10, 0));
        assert_eq!(effects.blend_factor(MobEffect::Darkness, 1.0), 0.0);
        // Effects with no blend time follow their time left within the tick.
        let mut effects = Effects::default();
        let blind = Effect {
            id: MobEffect::Blindness.id() as i32,
            amplifier: 0,
            duration: 1,
            flags: EFFECT_BLEND,
        };
        effects.update(blind);
        assert_eq!(effects.blend_factor(MobEffect::Blindness, 1.0), 0.0);
        effects.update(Effect {
            duration: 2,
            ..blind
        });
        effects.tick();
        assert_eq!(effects.blend_factor(MobEffect::Blindness, 1.0), 1.0);
        effects.tick();
        assert_eq!(effects.blend_factor(MobEffect::Blindness, 1.0), 0.0);
        assert_eq!(effects.sight().blindness, Some(0));
    }
}
