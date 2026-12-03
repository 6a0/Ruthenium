//! Clicks a second: the presses of a binding within the last second.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How far back presses count.
const WINDOW: Duration = Duration::from_secs(1);

/// The times of a binding's presses, the oldest first.
#[derive(Debug, Clone, Default)]
pub struct Clicks {
    presses: VecDeque<Instant>,
}

impl Clicks {
    pub fn press(&mut self, at: Instant) {
        self.presses.push_back(at);
    }

    /// How many presses there were in the second up to `now`; older ones are forgotten.
    pub fn count(&mut self, now: Instant) -> u32 {
        while self
            .presses
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= WINDOW)
        {
            self.presses.pop_front();
        }
        self.presses.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_count_for_a_second() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut c = Clicks::default();
        assert_eq!(c.count(at(0)), 0);
        for ms in [0, 100, 200, 950] {
            c.press(at(ms));
        }
        assert_eq!(c.count(at(960)), 4);
        // The first is a second old.
        assert_eq!(c.count(at(1000)), 3);
        assert_eq!(c.count(at(1199)), 2);
        assert_eq!(c.count(at(1949)), 1);
        assert_eq!(c.count(at(1950)), 0);
        // A clock read before the press counts it.
        c.press(at(3000));
        assert_eq!(c.count(at(2990)), 1);
    }
}
