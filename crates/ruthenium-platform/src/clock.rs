//! The wall clock in the system's time zone, through SDL's `SDL_time.h`: the same on every
//! platform SDL runs on (the C library's local time on Unix, the system's time zone on
//! Windows), and nothing added to the binary.

use sdl3_sys::time::{SDL_DateTime, SDL_GetCurrentTime, SDL_TimeToDateTime};

/// A moment as the calendar and the clock on the wall have it, in the system's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// 0 (Sunday) to 6.
    pub weekday: u8,
    /// 0 to 23.
    pub hour: u8,
    pub minute: u8,
    /// 0 to 60 (a leap second).
    pub second: u8,
}

/// Now, in the system's time zone; `None` if the system cannot say. Any thread; SDL need
/// not be up.
pub fn local_now() -> Option<LocalDateTime> {
    let mut ticks = 0;
    let mut dt = SDL_DateTime::default();
    // SAFETY: both pointers are to live locals of the types SDL writes; neither call
    // keeps them.
    let ok = unsafe { SDL_GetCurrentTime(&mut ticks) && SDL_TimeToDateTime(ticks, &mut dt, true) };
    if !ok {
        return None;
    }
    let small = |v: i32| u8::try_from(v).ok();
    Some(LocalDateTime {
        year: dt.year,
        month: small(dt.month)?,
        day: small(dt.day)?,
        weekday: small(dt.day_of_week)?,
        hour: small(dt.hour)?,
        minute: small(dt.minute)?,
        second: small(dt.second)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_time_is_a_moment_of_the_calendar() {
        let now = local_now().expect("SDL tells the time without being up");
        assert!(now.year >= 2025, "{now:?}");
        assert!((1..=12).contains(&now.month) && (1..=31).contains(&now.day));
        assert!(now.weekday < 7 && now.hour < 24 && now.minute < 60 && now.second <= 60);
    }
}
