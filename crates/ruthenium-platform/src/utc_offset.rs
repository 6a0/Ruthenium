//! The local time's offset from UTC, as the system has it now (SDL's calendar time).

/// Seconds the local time is ahead of UTC now (negative west of Greenwich); 0 where the
/// system cannot say.
pub fn utc_offset() -> i32 {
    let mut now: sdl3_sys::stdinc::SDL_Time = 0;
    // SAFETY: SDL_GetCurrentTime writes one SDL_Time through the pointer it is given;
    // it needs no subsystem started.
    if !unsafe { sdl3_sys::time::SDL_GetCurrentTime(&mut now) } {
        return 0;
    }
    // SAFETY: SDL_DateTime is plain integers, for which all zeros is a valid value;
    // SDL_TimeToDateTime writes the whole of it through the pointer.
    let mut date: sdl3_sys::time::SDL_DateTime = unsafe { std::mem::zeroed() };
    if !unsafe { sdl3_sys::time::SDL_TimeToDateTime(now, &mut date, true) } {
        return 0;
    }
    date.utc_offset
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_offset_is_within_a_day() {
        // (Whatever the zone of the machine the tests run on: from UTC-12 to UTC+14.)
        let offset = super::utc_offset();
        assert!((-12 * 3600..=14 * 3600).contains(&offset), "{offset}");
        assert_eq!(offset % 900, 0, "zones are whole quarter hours: {offset}");
    }
}
