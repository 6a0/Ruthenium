//! The clocks: the wall clock in the system's time zone and how the system's locale
//! writes it, and vanilla's monotonic clock.
//!
//! The wall clock is SDL's `SDL_time.h`: the same on every platform SDL runs on (the C
//! library's local time on Unix, the system's time zone on Windows), and nothing added
//! to the binary. How times and dates are written is the system's locale's (Linux's
//! `LC_TIME`, Windows' and macOS's region settings), as vanilla's own dates are: it
//! formats them by the JVM's default locale, which is the system's
//! (`Util.localizedDateFormatter`, WorldSelectionList.java:73). Vanilla's language files
//! have no month or day names.

use std::sync::OnceLock;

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
    /// Seconds the local time is ahead of UTC then (negative west of Greenwich).
    pub utc_offset: i32,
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
        utc_offset: dt.utc_offset,
    })
}

/// The order a date's numbers are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateOrder {
    YearMonthDay,
    DayMonthYear,
    MonthDayYear,
}

/// How the system's locale writes times and dates; each `None` where it cannot say
/// (the C locale, an unknown one).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClockLocale {
    /// A 12-hour clock with AM and PM.
    pub twelve_hour: Option<bool>,
    pub date_order: Option<DateOrder>,
    /// What stands between a short date's numbers (`.`, `/`, `-`).
    pub date_separator: Option<char>,
    /// The months' names from January, and the days' from Sunday, in the locale's
    /// language (Linux and Windows; macOS's are not read).
    pub months: Option<[String; 12]>,
    pub weekdays: Option<[String; 7]>,
}

/// The system's [`ClockLocale`], read once (a change shows after a restart). Any
/// thread.
pub fn clock_locale() -> &'static ClockLocale {
    static LOCALE: OnceLock<ClockLocale> = OnceLock::new();
    LOCALE.get_or_init(read_clock_locale)
}

/// What a C library's date and time formats (`nl_langinfo`'s `D_FMT` and `T_FMT`)
/// say: the order of the day (`%d`, `%e`), the month (`%m`, `%b`) and the year
/// (`%y`, `%Y`), the first character between them, and whether the time has a
/// 12-hour field (`%I`, `%l`, `%p`, or `%r`, which is them).
pub fn clock_locale_from_formats(date: &str, time: &str) -> ClockLocale {
    let mut fields = Vec::new();
    let mut separator = None;
    let mut chars = date.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            // (Punctuation only: not `年`, which is a word.)
            if !fields.is_empty()
                && fields.len() < 3
                && separator.is_none()
                && c.is_ascii_punctuation()
            {
                separator = Some(c);
            }
            continue;
        }
        // (Modifiers: `%Ey`, `%Od`, `%-d`.)
        let mut f = chars.next();
        while matches!(f, Some('E' | 'O' | '-' | '_' | '0' | '^' | '#')) {
            f = chars.next();
        }
        match f {
            Some('d' | 'e') => fields.push('d'),
            Some('m' | 'b' | 'B' | 'h') => fields.push('m'),
            Some('y' | 'Y' | 'C' | 'G') => fields.push('y'),
            // A whole date in one field.
            Some('F') => fields.extend(['y', 'm', 'd']),
            Some('D' | 'x') => fields.extend(['m', 'd', 'y']),
            _ => {}
        }
    }
    let order = match fields.as_slice() {
        ['y', 'm', 'd', ..] => Some(DateOrder::YearMonthDay),
        ['d', 'm', 'y', ..] => Some(DateOrder::DayMonthYear),
        ['m', 'd', 'y', ..] => Some(DateOrder::MonthDayYear),
        _ => None,
    };
    let twelve = ["%I", "%l", "%p", "%r", "%OI"]
        .iter()
        .any(|f| time.contains(f));
    ClockLocale {
        twelve_hour: (!time.is_empty()).then_some(twelve),
        date_order: order,
        date_separator: order.and(separator),
        months: None,
        weekdays: None,
    }
}

/// Linux: the C library's `LC_TIME` locale as the environment names it (`LC_ALL`,
/// `LC_TIME`, `LANG`, as `setlocale` reads them), opened on its own with
/// `newlocale`, so the process's locale is not changed.
#[cfg(target_os = "linux")]
fn read_clock_locale() -> ClockLocale {
    let named = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()));
    match named {
        Some(name) => linux_clock_locale(&name),
        None => ClockLocale::default(),
    }
}

/// Linux: the C library's locale `name` (`de_DE.UTF-8`) as [`ClockLocale`]; nothing
/// for the C locale, which says nothing of the player's ways, or one not installed.
#[cfg(target_os = "linux")]
fn linux_clock_locale(name: &str) -> ClockLocale {
    use std::ffi::{CStr, CString};
    if matches!(name, "C" | "POSIX") || name.starts_with("C.") {
        return ClockLocale::default();
    }
    let Ok(c_name) = CString::new(name) else {
        return ClockLocale::default();
    };
    // SAFETY: a NUL-terminated name, and a null base: a new locale, freed below; nothing
    // it gives outlives it.
    let locale =
        unsafe { libc::newlocale(libc::LC_TIME_MASK, c_name.as_ptr(), std::ptr::null_mut()) };
    if locale.is_null() {
        return ClockLocale::default();
    }
    let item = |item: libc::nl_item| {
        // SAFETY: `locale` is a live locale; the string returned lives as long as it,
        // and is copied out at once.
        let p = unsafe { libc::nl_langinfo_l(item, locale) };
        if p.is_null() {
            return String::new();
        }
        // SAFETY: as above; it is NUL-terminated.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    };
    let mut out = clock_locale_from_formats(&item(libc::D_FMT), &item(libc::T_FMT));
    // Names only where they are in UTF-8.
    let codeset = item(libc::CODESET).to_ascii_uppercase().replace('-', "");
    if codeset == "UTF8" {
        out.months = Some(std::array::from_fn(|k| {
            item(libc::MON_1 + k as libc::nl_item)
        }));
        out.weekdays = Some(std::array::from_fn(|k| {
            item(libc::DAY_1 + k as libc::nl_item)
        }));
    }
    // SAFETY: made above, used by nothing after this.
    unsafe { libc::freelocale(locale) };
    out
}

/// Windows and macOS: SDL's reading of the region settings (`GetLocaleInfoEx` on
/// Windows, `CFDateFormatter` on macOS), and on Windows the names of the months and
/// days from `GetLocaleInfoEx`. (Not run by the tests, which run on Linux.)
#[cfg(not(target_os = "linux"))]
fn read_clock_locale() -> ClockLocale {
    use sdl3_sys::time::{
        SDL_DATE_FORMAT_DDMMYYYY, SDL_DATE_FORMAT_MMDDYYYY, SDL_DATE_FORMAT_YYYYMMDD,
        SDL_DateFormat, SDL_GetDateTimeLocalePreferences, SDL_TIME_FORMAT_12HR, SDL_TimeFormat,
    };
    let mut date = SDL_DateFormat::default();
    let mut time = SDL_TimeFormat::default();
    // SAFETY: both pointers are to live locals SDL writes once; it needs no subsystem.
    if !unsafe { SDL_GetDateTimeLocalePreferences(&mut date, &mut time) } {
        return ClockLocale::default();
    }
    let date_order = if date == SDL_DATE_FORMAT_YYYYMMDD {
        Some(DateOrder::YearMonthDay)
    } else if date == SDL_DATE_FORMAT_DDMMYYYY {
        Some(DateOrder::DayMonthYear)
    } else if date == SDL_DATE_FORMAT_MMDDYYYY {
        Some(DateOrder::MonthDayYear)
    } else {
        None
    };
    #[cfg(windows)]
    let (months, weekdays) = windows_names();
    #[cfg(not(windows))]
    let (months, weekdays) = (None, None);
    ClockLocale {
        twelve_hour: Some(time == SDL_TIME_FORMAT_12HR),
        date_order,
        date_separator: None,
        months,
        weekdays,
    }
}

/// The user's region's month names from January and day names from Sunday
/// (`LOCALE_SMONTHNAME1` on, `LOCALE_SDAYNAME1` being Monday).
#[cfg(windows)]
fn windows_names() -> (Option<[String; 12]>, Option<[String; 7]>) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocaleInfoEx(name: *const u16, lc_type: u32, data: *mut u16, len: i32) -> i32;
    }
    const LOCALE_SMONTHNAME1: u32 = 0x38;
    const LOCALE_SDAYNAME1: u32 = 0x2A;
    let name = |lc_type: u32| -> Option<String> {
        let mut buf = [0u16; 80];
        // SAFETY: a null name is the user's default locale; the buffer's length is
        // given in UTF-16 units, and the call writes at most that many.
        let n = unsafe { GetLocaleInfoEx(std::ptr::null(), lc_type, buf.as_mut_ptr(), 80) };
        let n = usize::try_from(n).ok().filter(|&n| n > 1)?;
        String::from_utf16(&buf[..n - 1]).ok()
    };
    let months: Option<Vec<String>> = (0..12).map(|k| name(LOCALE_SMONTHNAME1 + k)).collect();
    // Sunday is the seventh of Windows' days.
    let days: Option<Vec<String>> = (0..7)
        .map(|k| name(LOCALE_SDAYNAME1 + (k + 6) % 7))
        .collect();
    (
        months.and_then(|m| m.try_into().ok()),
        days.and_then(|d| d.try_into().ok()),
    )
}

/// Vanilla's clock, in nanoseconds: `System.nanoTime` as HotSpot reads it, which
/// `Util.getMillis` divides (Util.java:180). That is the monotonic clock from about the
/// system's start: `CLOCK_MONOTONIC` on Linux; `QueryPerformanceCounter` on Windows
/// and `mach_absolute_time` on macOS, which SDL's performance counter reads. Any
/// thread; SDL need not be up.
pub fn nano_time() -> i64 {
    #[cfg(target_os = "linux")]
    {
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `t` is a live timespec the call writes.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) } == 0 {
            // (Narrower than i64 on 32-bit systems.)
            #[allow(clippy::useless_conversion)]
            let (s, ns) = (i64::from(t.tv_sec), i64::from(t.tv_nsec));
            return s * 1_000_000_000 + ns;
        }
    }
    // SAFETY: neither needs SDL to be up.
    let (count, rate) = unsafe {
        (
            sdl3_sys::timer::SDL_GetPerformanceCounter(),
            sdl3_sys::timer::SDL_GetPerformanceFrequency(),
        )
    };
    (u128::from(count) * 1_000_000_000 / u128::from(rate.max(1))) as i64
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
        // (Whatever the zone of the machine the tests run on: from UTC-12 to UTC+14.)
        let offset = now.utc_offset;
        assert!((-12 * 3600..=14 * 3600).contains(&offset), "{offset}");
        assert_eq!(offset % 900, 0, "zones are whole quarter hours: {offset}");
    }

    #[test]
    fn a_locale_s_formats_say_its_order_its_separator_and_its_hours() {
        use DateOrder::*;
        // glibc's en_US, en_GB, de_DE, sv_SE, ja_JP and the C locale.
        let read = |d, t| {
            let l = clock_locale_from_formats(d, t);
            (l.date_order, l.date_separator, l.twelve_hour)
        };
        assert_eq!(
            read("%m/%d/%Y", "%r"),
            (Some(MonthDayYear), Some('/'), Some(true))
        );
        assert_eq!(
            read("%d/%m/%y", "%T"),
            (Some(DayMonthYear), Some('/'), Some(false))
        );
        assert_eq!(
            read("%d.%m.%Y", "%T"),
            (Some(DayMonthYear), Some('.'), Some(false))
        );
        assert_eq!(
            read("%Y-%m-%d", "%H:%M:%S"),
            (Some(YearMonthDay), Some('-'), Some(false))
        );
        assert_eq!(
            read("%Y年%m月%d日", "%H時%M分%S秒"),
            (Some(YearMonthDay), None, Some(false))
        );
        assert_eq!(
            read("%-d/%-m/%Y", "%l:%M:%S %p"),
            (Some(DayMonthYear), Some('/'), Some(true))
        );
        assert_eq!(read("%D", ""), (Some(MonthDayYear), None, None));
        assert_eq!(read("", "%T"), (None, None, Some(false)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_locale_gives_its_ways_and_its_names() {
        // (Only where the machine has these locales.)
        let de = linux_clock_locale("de_DE.UTF-8");
        if let (Some(months), Some(days)) = (&de.months, &de.weekdays) {
            assert_eq!(de.date_order, Some(DateOrder::DayMonthYear));
            assert_eq!(
                (de.date_separator, de.twelve_hour),
                (Some('.'), Some(false))
            );
            assert_eq!((months[2].as_str(), days[0].as_str()), ("März", "Sonntag"));
        }
        let us = linux_clock_locale("en_US.UTF-8");
        if let Some(months) = &us.months {
            assert_eq!(us.date_order, Some(DateOrder::MonthDayYear));
            assert_eq!(us.twelve_hour, Some(true));
            assert_eq!(months[11], "December");
        }
        assert_eq!(linux_clock_locale("C.UTF-8"), ClockLocale::default());
        assert_eq!(linux_clock_locale("xx_NOWHERE"), ClockLocale::default());
    }

    #[test]
    fn vanillas_clock_runs_on_from_the_systems_start() {
        let a = nano_time();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = nano_time();
        assert!(a > 0 && b - a >= 2_000_000, "{a} {b}");
        // The same clock as std's monotonic one: they move together.
        let start = std::time::Instant::now();
        let n0 = nano_time();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let moved = nano_time() - n0;
        let std_moved = start.elapsed().as_nanos() as i64;
        assert!((moved - std_moved).abs() < 2_000_000, "{moved} {std_moved}");
        // The system's locale is read without failing, whatever it is.
        let _ = clock_locale();
    }
}
