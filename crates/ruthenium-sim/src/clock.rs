//! The tick clock (`DeltaTracker.Timer`): game ticks counted on vanilla's millisecond
//! clock, so they fall on the same milliseconds as a vanilla client's. Drawing
//! interpolates on its own nanosecond clock; this one only decides when ticks run.

/// Vanilla's 20 ticks a second.
pub const DEFAULT_MS_PER_TICK: f32 = 50.0;
/// The most ticks run at once after a stall (`Minecraft.runTick`); the rest are dropped.
pub const MAX_TICKS_AT_ONCE: u32 = 10;

#[derive(Debug, Clone)]
pub struct TickClock {
    last_ms: i64,
    residual: f32,
}

impl TickClock {
    pub fn new(now_ms: i64) -> TickClock {
        TickClock {
            last_ms: now_ms,
            residual: 0.0,
        }
    }

    /// Ticks due at `now_ms` at `ms_per_tick` (`advanceGameTime`), already capped at
    /// [`MAX_TICKS_AT_ONCE`] as `runTick` caps them.
    pub fn advance(&mut self, now_ms: i64, ms_per_tick: f32) -> u32 {
        // Java: (float)(currentMs - lastMs) / mspt, in floats.
        let delta = (now_ms - self.last_ms) as f32 / ms_per_tick;
        self.last_ms = now_ms;
        self.residual += delta;
        let ticks = self.residual as i32;
        self.residual -= ticks as f32;
        (ticks.max(0) as u32).min(MAX_TICKS_AT_ONCE)
    }

    /// How far into the current tick the clock's last reading was, 0 to 1 (vanilla's
    /// partial tick for that frame).
    pub fn partial_tick(&self) -> f32 {
        self.residual.clamp(0.0, 1.0)
    }

    /// The clock's last reading.
    pub fn last_ms(&self) -> i64 {
        self.last_ms
    }

    /// The millisecond at which the next tick falls due.
    pub fn next_tick_ms(&self, ms_per_tick: f32) -> i64 {
        let need = ((1.0 - self.residual) * ms_per_tick).max(0.0);
        self.last_ms + need.ceil() as i64
    }
}

/// The level's `TickRateManager` as the client keeps it: the server's rate, whether it froze
/// the game (`handleTickingState`), and the ticks a `/tick step` lets run while frozen
/// (`handleTickingStep`). The game runs normally (`runsNormally`) when not frozen or while
/// stepping; that is decided once a client tick, at its start (`tick`), so a packet
/// changes nothing until the next tick begins. A new level has a new one
/// (`ClientLevel`'s constructor, ClientLevel.java:253).
#[derive(Debug, Clone, PartialEq)]
pub struct TickRateManager {
    tick_rate: f32,
    frozen: bool,
    frozen_ticks_to_run: i32,
    run_game_elements: bool,
}

impl Default for TickRateManager {
    fn default() -> TickRateManager {
        TickRateManager {
            tick_rate: 20.0,
            frozen: false,
            frozen_ticks_to_run: 0,
            run_game_elements: true,
        }
    }
}

impl TickRateManager {
    /// `setTickRate`: never under 1 a second.
    pub fn set_tick_rate(&mut self, rate: f32) {
        self.tick_rate = rate.max(1.0);
    }

    pub fn tick_rate(&self) -> f32 {
        self.tick_rate
    }

    pub fn set_frozen(&mut self, frozen: bool) {
        self.frozen = frozen;
    }

    /// `isFrozen`: the server froze the game (`/tick freeze`), stepping or not.
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// `setFrozenTicksToRun`: the ticks a `/tick step` runs (0 for `/tick step stop`).
    pub fn set_frozen_ticks_to_run(&mut self, ticks: i32) {
        self.frozen_ticks_to_run = ticks;
    }

    /// `isSteppingForward`.
    pub fn is_stepping_forward(&self) -> bool {
        self.frozen_ticks_to_run > 0
    }

    /// `runsNormally`: as the start of the current tick decided.
    pub fn runs_normally(&self) -> bool {
        self.run_game_elements
    }

    /// `tick` (TickRateManager.java:56-61), first in `Minecraft.tick`
    /// (Minecraft.java:1763-1766): the game runs this tick unless frozen with no step left,
    /// and a step uses one of its ticks up.
    pub fn tick(&mut self) {
        self.run_game_elements = !self.frozen || self.frozen_ticks_to_run > 0;
        if self.frozen_ticks_to_run > 0 {
            self.frozen_ticks_to_run -= 1;
        }
    }

    /// The tick length the game runs at now ([`ms_per_tick`]).
    pub fn ms_per_tick(&self) -> f32 {
        ms_per_tick(self.tick_rate, self.run_game_elements)
    }
}

/// The tick length the game runs at (`Minecraft.getTickTargetMillis`): the server's
/// rate when it runs normally (never faster than vanilla's 20 a second), else 20 a second.
pub fn ms_per_tick(tick_rate: f32, runs_normally: bool) -> f32 {
    if !runs_normally {
        return DEFAULT_MS_PER_TICK;
    }
    // `TickRateManager`: nanoseconds per tick as a long, then milliseconds as a float.
    let rate = tick_rate.max(1.0);
    let nanos = (1_000_000_000f64 / f64::from(rate)) as i64;
    let ms = nanos as f32 / 1_000_000f32;
    DEFAULT_MS_PER_TICK.max(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_fall_on_the_millisecond_clock() {
        let mut c = TickClock::new(1000);
        assert_eq!(c.advance(1049, 50.0), 0);
        assert_eq!(c.next_tick_ms(50.0), 1050);
        assert_eq!(c.advance(1050, 50.0), 1);
        assert_eq!(c.advance(1175, 50.0), 2);
        // Half a tick is left over.
        assert_eq!(c.next_tick_ms(50.0), 1200);
        // A stall runs ten ticks and drops the rest.
        assert_eq!(c.advance(3000, 50.0), 10);
        assert_eq!(c.advance(3010, 50.0), 0);
    }

    #[test]
    fn tick_rates() {
        assert_eq!(ms_per_tick(20.0, true), 50.0);
        // Faster than 20 a second still ticks at 20 on the client.
        assert_eq!(ms_per_tick(40.0, true), 50.0);
        assert_eq!(ms_per_tick(10.0, true), 100.0);
        assert_eq!(ms_per_tick(3.0, true), 333.33334);
        assert_eq!(ms_per_tick(10.0, false), 50.0);
    }

    /// `/tick step 3` while frozen runs exactly three ticks, each decided at its start; a
    /// step while not frozen changes nothing but is used up all the same.
    #[test]
    fn a_step_runs_its_ticks_while_frozen() {
        let mut m = TickRateManager::default();
        m.set_tick_rate(10.0);
        m.set_frozen(true);
        // Not until the next tick begins.
        assert!(m.runs_normally());
        m.tick();
        assert!(!m.runs_normally());
        assert_eq!(m.ms_per_tick(), DEFAULT_MS_PER_TICK);
        m.set_frozen_ticks_to_run(3);
        assert!(m.is_stepping_forward() && !m.runs_normally());
        let mut ran = Vec::new();
        for _ in 0..5 {
            m.tick();
            ran.push((m.runs_normally(), m.is_stepping_forward(), m.ms_per_tick()));
        }
        assert_eq!(
            ran,
            [
                (true, true, 100.0),
                (true, true, 100.0),
                (true, false, 100.0),
                (false, false, 50.0),
                (false, false, 50.0)
            ]
        );
        assert!(m.is_frozen());
        let mut thawed = TickRateManager::default();
        thawed.set_frozen_ticks_to_run(2);
        thawed.tick();
        assert!(thawed.runs_normally() && thawed.is_stepping_forward());
        thawed.tick();
        assert!(thawed.runs_normally() && !thawed.is_stepping_forward());
        thawed.set_tick_rate(0.5);
        assert_eq!(thawed.tick_rate(), 1.0);
    }
}
