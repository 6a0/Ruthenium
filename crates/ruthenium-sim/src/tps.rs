//! The server's ticks a second as the client can measure them, for the TPS module.
//!
//! A vanilla server sends the overworld's game time to every player every 20 of its
//! ticks (`MinecraftServer.tickChildren`, MinecraftServer.java:1079-1081, and
//! `forceGameTimeSynchronization`, :1145), and once more on joining and on every change
//! of a world clock (`ServerClockManager`, ServerClockManager.java:120, :129). The game
//! time goes on by one each tick the server runs normally (`ServerLevel.tick`,
//! ServerLevel.java:386-387, `tickTime`, :480-483), and not while it is frozen; the
//! packets keep coming then (the server's own tick count goes on). How far the game time
//! went over how long the client waited for it is the server's rate.
//!
//! The game time is the one field of `ClientboundSetTimePacket` no command sets: `/time
//! set` and `/time add` change the world clocks (the day), not the game time. A server
//! that is another (a proxy's, or after a restart) can send a lower one: the measure then
//! starts again, as it does on a login, a configuration and a change of the tick rate or
//! of freezing.

use std::collections::VecDeque;

/// How far back the measure looks, in milliseconds: the samples since then, and the one
/// before them, so that a slow server's packets (one every 20 ticks) still give two.
pub const WINDOW_MS: i64 = 5_000;
/// The server's ticks between two time packets (`MinecraftServer.java:1079`).
const SYNC_TICKS: f32 = 20.0;
/// Samples kept at most (a server that sends the time more often than vanilla's).
const KEPT: usize = 64;

/// What the TPS module shows: the server's rate as measured, and whether it is frozen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TpsReading {
    /// Ticks a second over the last [`WINDOW_MS`] or so; `None` until two time
    /// packets have come since the measure last started, and while frozen.
    pub measured: Option<f32>,
    /// The server froze the game (`/tick freeze`: `TickRateManager.isFrozen`).
    pub frozen: bool,
}

/// The time packets of the last while: when each arrived and the game time it carried.
#[derive(Debug, Clone, Default)]
pub struct TpsMeter {
    /// Arrival (the session's milliseconds) and game time, oldest first.
    samples: VecDeque<(i64, i64)>,
}

impl TpsMeter {
    /// A time packet with `game_time` arrived at `now`.
    pub fn time_packet(&mut self, now: i64, game_time: i64) {
        if let Some(&(at, time)) = self.samples.back()
            && (game_time < time || now < at)
        {
            // Another server's time, or a clock gone back: from here anew.
            self.samples.clear();
        }
        self.samples.push_back((now, game_time));
        while self.samples.len() > KEPT
            || (self.samples.len() > 2 && now - self.samples[1].0 >= WINDOW_MS)
        {
            self.samples.pop_front();
        }
    }

    /// The measure starts again: a new server, a new rate, freezing or thawing.
    pub fn reset(&mut self) {
        self.samples.clear();
    }

    /// The reading at `now`, for a server that announced `tick_rate` and `frozen`. A
    /// server that has sent nothing for half as long again as its packets are apart
    /// (and half a second) is taken to have run no tick since its last one: the rate
    /// falls while it hangs.
    pub fn reading(&self, now: i64, tick_rate: f32, frozen: bool) -> TpsReading {
        if frozen {
            return TpsReading {
                measured: None,
                frozen,
            };
        }
        let measured = match (self.samples.front(), self.samples.back()) {
            (Some(&(t0, g0)), Some(&(t1, g1))) if t1 > t0 => {
                let apart = SYNC_TICKS / tick_rate.max(0.1) * 1000.0;
                let silent = (now - t1) as f32;
                let end = if silent > 1.5 * apart + 500.0 {
                    now
                } else {
                    t1
                };
                Some((g1 - g0) as f32 * 1000.0 / (end - t0) as f32)
            }
            _ => None,
        };
        TpsReading { measured, frozen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Time packets every `every` ms from `from`, the game time going on by `ticks`
    /// each.
    fn feed(m: &mut TpsMeter, from: (i64, i64), every: i64, ticks: i64, count: i64) -> (i64, i64) {
        let (mut at, mut time) = from;
        for _ in 0..count {
            at += every;
            time += ticks;
            m.time_packet(at, time);
        }
        (at, time)
    }

    #[test]
    fn the_rate_is_the_game_time_over_the_wait_for_it() {
        let mut m = TpsMeter::default();
        // One packet is no measure.
        m.time_packet(1_000, 100);
        assert_eq!(m.reading(1_000, 20.0, false).measured, None);
        // A packet a second, 20 ticks apart: 20 a second.
        let (at, time) = feed(&mut m, (1_000, 100), 1_000, 20, 3);
        assert_eq!(m.reading(at, 20.0, false).measured, Some(20.0));
        // A server at half its rate: its packets come every two seconds with 20 ticks;
        // once the window holds only those, it reads 10.
        let (at, time) = feed(&mut m, (at, time), 2_000, 20, 4);
        assert_eq!(m.reading(at, 20.0, false).measured, Some(10.0));
        // In between, the window's two ends: 20 + 20 + 20 ticks over 1 + 2 + 2 s.
        let mut mixed = TpsMeter::default();
        let end = feed(&mut mixed, (0, 0), 1_000, 20, 2);
        let (at2, _) = feed(&mut mixed, end, 2_000, 20, 2);
        assert_eq!(mixed.reading(at2, 20.0, false).measured, Some(12.0));
        // A slow server's packets 20 s apart (`/tick rate 1`) still give a rate.
        let mut slow = TpsMeter::default();
        let (at3, _) = feed(&mut slow, (0, 0), 20_000, 20, 2);
        assert_eq!(slow.reading(at3, 1.0, false).measured, Some(1.0));
        // The window: only the last five seconds, and the sample before them.
        assert!(m.samples.len() <= 4, "{:?}", m.samples);
        let _ = time;
    }

    #[test]
    fn a_frozen_or_hung_server_reads_as_such() {
        let mut m = TpsMeter::default();
        let (at, _) = feed(&mut m, (0, 0), 1_000, 20, 6);
        assert_eq!(m.reading(at, 20.0, false).measured, Some(20.0));
        // Frozen: no number, the state.
        let frozen = m.reading(at, 20.0, true);
        assert_eq!(
            frozen,
            TpsReading {
                measured: None,
                frozen: true
            }
        );
        // Nothing for 1.5 s and a half more than a packet's gap: still the last measure.
        assert_eq!(m.reading(at + 2_000, 20.0, false).measured, Some(20.0));
        // Longer: no tick since the last packet, so the rate falls with the wait.
        let hung = m.reading(at + 5_000, 20.0, false).measured.unwrap();
        assert_eq!(hung, 100.0 * 1000.0 / 10_000.0);
        // At `/tick rate 10` the packets are 2 s apart: 2.6 s of nothing is no hang yet.
        let mut half = TpsMeter::default();
        let (at, _) = feed(&mut half, (0, 0), 2_000, 20, 3);
        assert_eq!(half.reading(at + 2_600, 10.0, false).measured, Some(10.0));
    }

    #[test]
    fn another_server_or_a_new_start_measures_anew() {
        let mut m = TpsMeter::default();
        let (at, _) = feed(&mut m, (0, 50_000), 1_000, 20, 3);
        // A lower game time (a proxy's other server): only the new one counts.
        m.time_packet(at + 1_000, 300);
        assert_eq!(m.reading(at + 1_000, 20.0, false).measured, None);
        m.time_packet(at + 2_000, 320);
        assert_eq!(m.reading(at + 2_000, 20.0, false).measured, Some(20.0));
        m.reset();
        assert_eq!(m.reading(at + 2_000, 20.0, false).measured, None);
    }
}
