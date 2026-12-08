//! The local player's portal state as the client keeps it (`Entity.portalProcess`,
//! `portalCooldown`, `LocalPlayer.portalEffectIntensity`). The client never
//! teleports anyone (`handlePortal` runs on the server only): it learns which portal the
//! player stands in and whether it did this tick, which drives
//! `LocalPlayer.handlePortalTransitionEffect`: the portal's trigger sound, the effect's
//! intensity, and closing a screen not allowed in portals.
//!
//! Only the nether portal is followed. The end portal's `entityInside` also sets a
//! portal process on the client, but its transition is `NONE`, so it never reaches the
//! effect; the end gateway sets none there (`!level.isClientSide()`).

/// The portal the player stands in (`PortalProcessor`, of which the client only uses
/// the portal and whether the player was inside it this tick: `portalTime` counts on
/// the server only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortalProcess {
    /// `entryPosition`: the portal block it was last found in.
    pub entry: [i32; 3],
    /// `insidePortalThisTick`.
    pub inside_this_tick: bool,
}

/// See the module docs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PortalState {
    /// `portalProcess`: a nether portal's (the only one followed here).
    pub process: Option<PortalProcess>,
    /// `portalCooldown`: the ticks left before a portal counts again (the spawn info's,
    /// then 10 for a player every tick it stands in one meanwhile).
    pub cooldown: i32,
    /// `portalEffectIntensity` and `oPortalEffectIntensity` (the nausea overlay's,
    /// which isn't drawn yet).
    pub effect_intensity: f32,
    pub o_effect_intensity: f32,
}

/// `Player.getDimensionChangingDelay`.
const PLAYER_DIMENSION_CHANGING_DELAY: i32 = 10;

/// What [`PortalState::transition_effect`] found this tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PortalTick {
    /// In a nether portal: a screen not allowed in portals closes
    /// (LocalPlayer.java:961).
    pub close_screen: bool,
    /// The effect starts: `block.portal.trigger` sounds.
    pub trigger_sound: bool,
}

impl PortalState {
    /// `Entity.setAsInsidePortal` for a nether portal block at `pos`
    /// (`NetherPortalBlock.entityInside`, once `canUsePortal(false)`): on cooldown, the
    /// cooldown starts over; else the portal counts for this tick.
    pub fn set_as_inside(&mut self, pos: [i32; 3]) {
        if self.cooldown > 0 {
            self.cooldown = PLAYER_DIMENSION_CHANGING_DELAY;
            return;
        }
        match &mut self.process {
            None => {
                self.process = Some(PortalProcess {
                    entry: pos,
                    inside_this_tick: true,
                });
            }
            Some(p) if !p.inside_this_tick => {
                p.entry = pos;
                p.inside_this_tick = true;
            }
            Some(_) => {}
        }
    }

    /// The start of `LocalPlayer.aiStep` (not while the level loading screen shows):
    /// `handlePortalTransitionEffect` for a nether portal's `CONFUSION`, then
    /// `processPortalCooldown`. Inside a portal this tick the intensity rises by 0.0125
    /// (the trigger sound when it starts from nothing) and a screen not allowed in
    /// portals closes; else it falls by 0.05.
    pub fn tick(&mut self) -> PortalTick {
        let mut out = PortalTick::default();
        self.o_effect_intensity = self.effect_intensity;
        let mut step = 0.0;
        if let Some(p) = &mut self.process
            && p.inside_this_tick
        {
            out.close_screen = true;
            out.trigger_sound = self.effect_intensity == 0.0;
            step = 0.0125;
            p.inside_this_tick = false;
        } else if self.effect_intensity > 0.0 {
            step = -0.05;
        }
        self.effect_intensity = (self.effect_intensity + step).clamp(0.0, 1.0);
        if self.cooldown > 0 {
            self.cooldown -= 1;
        }
        out
    }

    /// `handleRespawn`'s new player: no portal process, the spawn info's cooldown, the
    /// old player's intensities.
    pub fn respawned(&self, cooldown: i32) -> PortalState {
        PortalState {
            process: None,
            cooldown,
            effect_intensity: self.effect_intensity,
            o_effect_intensity: self.o_effect_intensity,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_in_a_portal_closes_screens_and_the_effect_builds_up() {
        let mut s = PortalState::default();
        assert_eq!(s.tick(), PortalTick::default());
        s.set_as_inside([1, 64, 2]);
        let t = s.tick();
        assert!(t.close_screen && t.trigger_sound);
        assert_eq!(s.effect_intensity, 0.0125);
        // Still inside: no sound again.
        s.set_as_inside([1, 65, 2]);
        assert_eq!(
            s.tick(),
            PortalTick {
                close_screen: true,
                trigger_sound: false
            }
        );
        assert_eq!(s.process.unwrap().entry, [1, 65, 2]);
        assert_eq!(s.o_effect_intensity, 0.0125);
        // Out of it: nothing closes, the effect fades.
        assert_eq!(s.tick(), PortalTick::default());
        assert_eq!(s.effect_intensity, 0.0);
        assert!(s.process.is_some());
    }

    #[test]
    fn on_cooldown_a_portal_only_starts_the_cooldown_over() {
        let mut s = PortalState {
            cooldown: 3,
            ..PortalState::default()
        };
        s.set_as_inside([0, 0, 0]);
        assert_eq!(s.cooldown, 10);
        assert!(s.process.is_none());
        assert_eq!(s.tick(), PortalTick::default());
        assert_eq!(s.cooldown, 9);
        let mut r = s.respawned(0);
        r.set_as_inside([0, 0, 0]);
        assert!(r.tick().close_screen);
    }
}
