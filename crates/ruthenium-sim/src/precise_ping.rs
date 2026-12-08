//! The round trip to the server, timed with the game's own ping, for the Precise Ping
//! module.
//!
//! Vanilla sends `ServerboundPingRequestPacket` with its millisecond clock every tick
//! while the debug screen's network charts are open (`ClientPacketListener.tick`,
//! ClientPacketListener.java:2784-2786; `PingDebugMonitor.tick`, PingDebugMonitor.java:17-19),
//! and the server echoes the number at once on its network thread
//! (`ServerGamePacketListenerImpl.handlePingRequest`, ServerGamePacketListenerImpl.java:1863-1865),
//! so the wait for the echo is the connection's round trip without the server's tick in
//! it. The player list's latency, the Ping module's, is the server's own smoothed measure
//! of its keep-alives, updated every few seconds.
//!
//! The module sends the same packet at the same rate, and only while it is on and the
//! server has not turned it off (its id is [`ID`]). The requests carry vanilla's own
//! number, `Util.getMillis` (the system's monotonic clock, which the client reads and
//! tells the session). Each echo is timed when the connection's thread read it, as
//! vanilla times it on its network thread, against the session's microsecond clock, so
//! a round trip under a millisecond still reads.

use std::collections::VecDeque;

/// The module's id, in profiles and in a server's `ruthenium:policy`.
pub const ID: &str = "precise_ping";
/// Round trips averaged: a second of ticks at 20 a second.
pub const WINDOW: usize = 20;
/// Requests waited on at most (five seconds of ticks); older ones are given up.
const PENDING: usize = 100;

/// What the Precise Ping module shows, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PingReading {
    /// The last round trip.
    pub latest: f32,
    /// The mean of the last [`WINDOW`] round trips.
    pub average: f32,
    /// The mean change from one round trip to the next over the same ones (0 with one).
    pub jitter: f32,
}

/// The requests sent and not yet echoed, and the round trips of the last while.
#[derive(Debug, Clone, Default)]
pub struct PingMeter {
    /// What each request carried and when it went (the session's microseconds), oldest
    /// first.
    pending: VecDeque<(i64, i64)>,
    /// Round trips, in milliseconds, oldest first.
    samples: VecDeque<f32>,
}

impl PingMeter {
    /// A request carrying `time` went at `at_us`.
    pub fn sent(&mut self, time: i64, at_us: i64) {
        if self.pending.len() == PENDING {
            self.pending.pop_front();
        }
        self.pending.push_back((time, at_us));
    }

    /// The server echoed `time` at `at_us`. An echo of nothing sent (or given up) is
    /// ignored. The connection keeps the order, so requests sent before the one echoed
    /// are not waited on any more.
    pub fn pong(&mut self, time: i64, at_us: i64) {
        let Some(i) = self.pending.iter().position(|&(t, _)| t == time) else {
            return;
        };
        let (_, sent) = self.pending[i];
        self.pending.drain(..=i);
        if self.samples.len() == WINDOW {
            self.samples.pop_front();
        }
        self.samples
            .push_back((at_us - sent).max(0) as f32 / 1000.0);
    }

    /// Nothing waited on and nothing measured: the module was turned off, or the server
    /// may be another.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.samples.clear();
    }

    /// The reading at `now_us` (`None` before the first echo). A request waited on
    /// for longer than a round trip measured is one at least that long: the latest and
    /// the average read no less, so a connection that stalls reads as rising.
    pub fn reading(&self, now_us: i64) -> Option<PingReading> {
        let &latest = self.samples.back()?;
        let n = self.samples.len() as f32;
        let average = self.samples.iter().sum::<f32>() / n;
        let jitter = if self.samples.len() > 1 {
            let steps = self.samples.iter().zip(self.samples.iter().skip(1));
            steps.map(|(a, b)| (b - a).abs()).sum::<f32>() / (n - 1.0)
        } else {
            0.0
        };
        let waiting = self
            .pending
            .front()
            .map_or(0.0, |&(_, sent)| (now_us - sent).max(0) as f32 / 1000.0);
        Some(PingReading {
            latest: latest.max(waiting),
            average: average.max(waiting),
            jitter,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_echo_times_its_request() {
        let mut m = PingMeter::default();
        assert_eq!(m.reading(0), None);
        m.sent(100, 100_000);
        // Waiting is no reading yet.
        assert_eq!(m.reading(150_000), None);
        m.pong(100, 112_400);
        let r = m.reading(112_400).unwrap();
        assert_eq!((r.latest, r.average, r.jitter), (12.4, 12.4, 0.0));
        // Under a millisecond still reads.
        m.sent(150, 150_000);
        m.pong(150, 150_300);
        assert_eq!(m.reading(150_300).unwrap().latest, 0.3);
        // An echo of nothing sent, or a second echo, is no round trip.
        m.pong(150, 160_000);
        m.pong(999, 160_000);
        assert_eq!(m.reading(160_000).unwrap().latest, 0.3);
    }

    #[test]
    fn the_average_and_the_jitter_are_over_the_last_second() {
        let mut m = PingMeter::default();
        // Round trips of 10 and 20 ms in turn: a mean of 15, changing by 10 each time.
        for i in 0..40i64 {
            let at = i * 50_000;
            m.sent(i, at);
            m.pong(i, at + if i % 2 == 0 { 10_000 } else { 20_000 });
        }
        let r = m.reading(2_000_000).unwrap();
        assert_eq!((r.latest, r.average, r.jitter), (20.0, 15.0, 10.0));
        assert_eq!(m.samples.len(), WINDOW);
        // A steady connection has no jitter, once the window holds only it.
        for i in 40..60i64 {
            let at = i * 50_000;
            m.sent(i, at);
            m.pong(i, at + 30_000);
        }
        let r = m.reading(3_000_000).unwrap();
        assert_eq!((r.latest, r.average, r.jitter), (30.0, 30.0, 0.0));
    }

    #[test]
    fn a_stall_reads_as_rising_and_old_requests_are_given_up() {
        let mut m = PingMeter::default();
        m.sent(1, 0);
        m.pong(1, 20_000);
        // Requests unanswered for 500 ms: at least that.
        m.sent(2, 50_000);
        m.sent(3, 100_000);
        let r = m.reading(550_000).unwrap();
        assert_eq!((r.latest, r.average), (500.0, 500.0));
        // Not before the wait passes the measure.
        assert_eq!(m.reading(60_000).unwrap().latest, 20.0);
        // The later echo comes: the earlier request is not waited on any more.
        m.pong(3, 600_000);
        assert!(m.pending.is_empty());
        assert_eq!(m.reading(600_000).unwrap().latest, 500.0);
        // At most five seconds of requests are waited on.
        for i in 0..(PENDING as i64 + 10) {
            m.sent(100 + i, 1_000_000 + i);
        }
        assert_eq!(m.pending.len(), PENDING);
        assert_eq!(m.pending[0].0, 110);
        m.reset();
        assert_eq!(m.reading(2_000_000), None);
        assert!(m.pending.is_empty());
    }
}
