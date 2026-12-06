//! Sounds the client moves each tick (`AbstractTickableSoundInstance`), through the
//! engine's ticking sounds ([`SoundInstance::instance_ticking`]): each is ticked
//! just before the engine's tick sends its values on, as `tickInGameSound` ticks each
//! instance (SoundEngine.java:230).
//!
//! Only the elytra's is played now. Vanilla's others: a minecart's rolling
//! (`MinecartSoundInstance`, `RidingMinecartSoundInstance`), bees
//! (`BeeFlyingSoundInstance`, `BeeAggressiveSoundInstance`), a guardian's beam
//! (`GuardianAttackSoundInstance`), the underwater loops
//! (`UnderwaterAmbientSoundInstances`), a sniffer digging (`SnifferSoundInstance`),
//! riding a happy ghast (`RidingHappyGhastSoundInstance`) and the biome's ambient
//! loop (`BiomeAmbientSoundsHandler`).

use ruthenium_audio::{Engine, InstanceId, SoundInstance, SoundSource};

/// What a ticking sound is this tick: where and how loud, or stopped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tick {
    Play {
        position: [f64; 3],
        volume: f32,
        pitch: f32,
    },
    Stop,
}

/// What a tickable sound reads of the local player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerView {
    /// `isRemoved`, or the player was replaced (a respawn's new player).
    pub removed: bool,
    pub fall_flying: bool,
    pub position: [f64; 3],
    pub delta: [f64; 3],
}

/// `ElytraOnPlayerSoundInstance`: the wind of a glide, louder with speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ElytraSound {
    time: i32,
}

impl ElytraSound {
    pub const EVENT: &'static str = "minecraft:item.elytra.flying";

    /// The instance as it is played: a player's loop at 0.1, at the origin until its
    /// first tick (its x, y and z aren't set before).
    pub fn sound(seed: i64) -> SoundInstance {
        SoundInstance {
            looping: true,
            delay: 0,
            ..SoundInstance::instance_ticking(
                ElytraSound::EVENT,
                SoundSource::Players,
                0.1,
                1.0,
                seed,
                [0.0; 3],
            )
        }
    }

    /// `tick`: for its first second, then while the player glides, it follows the
    /// player at the speed's volume, faded in over its second second; else it stops.
    pub fn tick(&mut self, p: &PlayerView) -> Tick {
        self.time += 1;
        if p.removed || !(self.time <= 20 || p.fall_flying) {
            return Tick::Stop;
        }
        let d = p.delta;
        let speed = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]) as f32;
        let mut volume = if speed >= 1.0E-7 {
            (speed / 4.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.time < 20 {
            volume = 0.0;
        } else if self.time < 40 {
            volume *= (self.time - 20) as f32 / 20.0;
        }
        let pitch = if volume > 0.8 {
            1.0 + (volume - 0.8)
        } else {
            1.0
        };
        Tick::Play {
            position: p.position.map(|v| f64::from(v as f32)),
            volume,
            pitch,
        }
    }
}

/// A tickable sound the game plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Elytra(ElytraSound),
}

/// One playing: its instance in the engine and its own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticking {
    pub id: InstanceId,
    pub kind: Kind,
    /// Its player is gone (replaced by a respawn's new one).
    pub orphaned: bool,
}

/// Ticks each sound: moves it, or stops it and lets it go. One the engine no longer
/// has (stopped by a reload, or never started) goes too.
pub fn tick_all(ticking: &mut Vec<Ticking>, engine: &mut Engine, player: &PlayerView) {
    ticking.retain_mut(|t| {
        if !engine.is_active(t.id) {
            return false;
        }
        let view = PlayerView {
            removed: player.removed || t.orphaned,
            ..*player
        };
        let tick = match &mut t.kind {
            Kind::Elytra(e) => e.tick(&view),
        };
        match tick {
            Tick::Play {
                position,
                volume,
                pitch,
            } => {
                engine.instance_set(t.id, volume, pitch, position);
                true
            }
            Tick::Stop => {
                engine.instance_stop(t.id);
                false
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::living_golden::ELYTRA;

    /// Vanilla's own `ElytraOnPlayerSoundInstance.tick`, run headless over gliding,
    /// landing, gliding again and being removed, at speeds about the thresholds.
    #[test]
    fn the_elytra_loop_ticks_as_vanillas() {
        let mut rows = 0;
        for (run, ticks) in ELYTRA.iter().enumerate() {
            let mut s = ElytraSound::default();
            for (t, &(flags, pos, delta, stopped, xyz, volume, pitch)) in ticks.iter().enumerate() {
                let view = PlayerView {
                    removed: flags & 2 != 0,
                    fall_flying: flags & 1 != 0,
                    position: pos.map(f64::from_bits),
                    delta: delta.map(f64::from_bits),
                };
                let at = format!("run {run}, tick {t}");
                match s.tick(&view) {
                    Tick::Stop => assert!(stopped, "{at}: stopped early"),
                    Tick::Play {
                        position,
                        volume: v,
                        pitch: p,
                    } => {
                        assert!(!stopped, "{at}: plays on");
                        // Vanilla's x, y and z are floats.
                        let want = xyz.map(|b| f64::from(f32::from_bits(b)));
                        assert_eq!(position.map(f64::to_bits), want.map(f64::to_bits), "{at}");
                        assert_eq!((v.to_bits(), p.to_bits()), (volume, pitch), "{at}");
                    }
                }
                rows += 1;
            }
        }
        assert!(rows > 600, "{rows}");
        // Some runs end by landing, some by removal; a landing in the first second
        // plays on.
        assert!(
            ELYTRA
                .iter()
                .any(|r| r.last().is_some_and(|t| t.3 && t.0 & 2 != 0))
        );
        assert!(
            ELYTRA
                .iter()
                .any(|r| r.last().is_some_and(|t| t.3 && t.0 == 0))
        );
        assert!(ELYTRA.iter().any(|r| r.iter().any(|t| !t.3 && t.0 == 0)));
    }

    #[test]
    fn it_is_played_as_vanillas_instance_is() {
        let s = ElytraSound::sound(5);
        assert_eq!(s.event, ElytraSound::EVENT);
        assert_eq!(s.source, SoundSource::Players);
        assert_eq!((s.volume, s.pitch, s.position), (0.1, 1.0, [0.0; 3]));
        assert!(s.looping && s.delay == 0 && s.linear && !s.relative);
        assert_eq!(s.follow, ruthenium_audio::Follow::Caller);
    }
}
