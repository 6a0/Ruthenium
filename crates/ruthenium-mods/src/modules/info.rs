//! Readouts that are not the game's: the server the player is on, the time and the date
//! on the player's own clock, and how long the player has been on the server. None of
//! them is about the world, so none hides when a server reduces the debug information.

use crate::module::SPACE_STYLE;
use std::time::Duration;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, PAD_X, PAD_Y, SHADOW, colour, line};
use crate::module::{
    Category, ClockLocale, DateOrder, GLYPH_HEIGHT, HudCtx, HudModule, JoinedServer, LocalTime,
    Painter, SettingDef,
};
use crate::place::{Anchor, Placement};
use ruthenium_ui::hud::HudImage;
use ruthenium_ui::modern::Symbol;

/// What the editor shows where a value is not known.
const PREVIEW_SERVER: JoinedServer<'static> = JoinedServer {
    name: "Example Server",
    address: "mc.example.io",
};
const PREVIEW_TIME: LocalTime = LocalTime {
    year: 2026,
    month: 12,
    day: 3,
    weekday: 4,
    hour: 15,
    minute: 7,
    second: 9,
};
const PREVIEW_PLAYTIME: Duration = Duration::from_secs(3909);

fn value(values: &[usize], i: usize) -> usize {
    values.get(i).copied().unwrap_or(0)
}

#[derive(Debug)]
pub(crate) struct ServerAddress;

/// Its settings past the first three.
const ADDRESS_SHOW: usize = LINE_SETTINGS;
const ADDRESS_ICON: usize = LINE_SETTINGS + 1;

/// A line of text as [`line`] draws it, after `icon` if there is one: the icon as tall
/// as the text's glyphs (8 units; the client makes it as many pixels as that is,
/// [`server_icon_pixels`]), then the room the ground leaves at the edges, then the
/// text. No icon, no room for one.
fn icon_line(
    p: &mut Painter<'_>,
    icon: Option<HudImage>,
    text: &str,
    values: &[usize],
) -> [f32; 2] {
    let Some(icon) = icon else {
        return line(p, text, values);
    };
    let lead = GLYPH_HEIGHT + PAD_X;
    let size = [
        p.width(text) + 2.0 * PAD_X + lead,
        GLYPH_HEIGHT + 2.0 * PAD_Y,
    ];
    if value(values, 0) != 0 {
        p.ground(0.0, 0.0, size[0], size[1]);
    }
    p.image(icon, PAD_X, PAD_Y, GLYPH_HEIGHT, GLYPH_HEIGHT);
    p.text(
        format_args!("{text}"),
        PAD_X + lead,
        PAD_Y,
        colour(values, 2),
        value(values, 1) != 0,
    );
    size
}

/// What Server Address says of `server`: `show` is its Show setting.
fn address_text(server: JoinedServer<'_>, show: usize) -> String {
    let name = server.name.trim();
    // A name that is the address (`--join`), or none: the address alone.
    let named = !name.is_empty() && name != server.address;
    match show {
        1 if named => name.to_owned(),
        2 if named => format!("{name} | {}", server.address),
        _ => server.address.to_owned(),
    }
}

/// Whether Server Address is on and shows the server's icon: the client looks for the
/// icon only then.
pub fn server_icon_wanted(profile: &crate::profile::Profile) -> bool {
    crate::module::by_id(ServerAddress.id()).is_some_and(|i| {
        let state = profile.state(i);
        state.enabled && value(&state.values, ADDRESS_ICON) != 0
    })
}

/// How many pixels tall Server Address draws the server's icon: as tall as the text's
/// glyphs, at its size factor, at `px` pixels a GUI unit. The client makes the icon
/// that large, so that it is drawn texel for pixel.
pub fn server_icon_pixels(profile: &crate::profile::Profile, px: f32) -> u32 {
    let scale =
        crate::module::by_id(ServerAddress.id()).map_or(1.0, |i| profile.state(i).placement.scale);
    (GLYPH_HEIGHT * scale * px).round().max(1.0) as u32
}

impl HudModule for ServerAddress {
    fn id(&self) -> &'static str {
        "server_address"
    }
    fn category(&self) -> Category {
        Category::Info
    }
    fn symbol(&self) -> Symbol {
        Symbol::Server
    }
    fn name(&self) -> &'static str {
        "Server Address"
    }
    fn about(&self) -> &'static str {
        "The server you are on, as your server list has it, and its icon"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 90.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 2 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "show",
                "Text",
                "Your typed address, its name in your list, or both",
                &[("address", "Address"), ("name", "Name"), ("both", "Both")],
            ),
            SettingDef::switch(
                "icon",
                "Icon",
                "The server's icon before the text, as your server list shows it",
                true,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let server = cx.joined.or(cx.preview.then_some(PREVIEW_SERVER))?;
        let text = address_text(server, value(values, ADDRESS_SHOW));
        let icon = cx.server_icon.filter(|_| value(values, ADDRESS_ICON) != 0);
        Some(icon_line(p, icon, &text, values))
    }
}

#[derive(Debug)]
pub(crate) struct Clock;

/// Its settings past the first three.
const CLOCK_HOURS: usize = LINE_SETTINGS;
const CLOCK_SECONDS: usize = LINE_SETTINGS + 1;

/// Whether the Hours setting's place `hours` is a 12-hour clock: Automatic as the
/// system's locale has it (24 hours where it does not say).
fn clock_twelve(hours: usize, locale: ClockLocale<'_>) -> bool {
    match hours {
        1 => false,
        2 => true,
        _ => locale.twelve_hour.unwrap_or(false),
    }
}

/// The time on a 24-hour clock (`15:07`) or a 12-hour one (`3:07 PM`, midnight
/// `12:00 AM`), with the seconds or without.
fn clock_text(t: LocalTime, twelve: bool, seconds: bool) -> String {
    let secs = if seconds {
        format!(":{:02}", t.second)
    } else {
        String::new()
    };
    if twelve {
        let hour = (u32::from(t.hour) + 11) % 12 + 1;
        let half = if t.hour < 12 { "AM" } else { "PM" };
        format!("{hour}:{:02}{secs} {half}", t.minute)
    } else {
        format!("{:02}:{:02}{secs}", t.hour, t.minute)
    }
}

impl HudModule for Clock {
    fn id(&self) -> &'static str {
        "clock"
    }
    fn category(&self) -> Category {
        Category::Info
    }
    fn symbol(&self) -> Symbol {
        Symbol::Clock
    }
    fn name(&self) -> &'static str {
        "Clock"
    }
    fn about(&self) -> &'static str {
        "The time on your computer's clock"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 104.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 2 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "hours",
                "Hours",
                "Automatic: as your system's region settings have it",
                &[("auto", "Automatic"), ("24", "24-Hour"), ("12", "12-Hour")],
            ),
            SettingDef::switch("seconds", "Seconds", "", false),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let t = cx.clock.or(cx.preview.then_some(PREVIEW_TIME))?;
        let text = clock_text(
            t,
            clock_twelve(value(values, CLOCK_HOURS), cx.clock_locale),
            value(values, CLOCK_SECONDS) != 0,
        );
        Some(line(p, &text, values))
    }
}

#[derive(Debug)]
pub(crate) struct Date;

/// Its settings past the first three.
const DATE_FORMAT: usize = LINE_SETTINGS;
const DATE_WEEKDAY: usize = LINE_SETTINGS + 1;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// From Sunday, as the system counts them.
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// The date in `format` (the Format setting's place), after the day's name if
/// `weekday`. Automatic writes the numbers in the system's order with its separator
/// (ISO where it does not say); the month and day names are the system's language's
/// where it has them (vanilla's language files have none), else English.
fn date_text(t: LocalTime, format: usize, weekday: bool, locale: ClockLocale<'_>) -> String {
    let k = usize::from(t.month.clamp(1, 12)) - 1;
    let month = locale.months.map_or(MONTHS[k], |m| m[k].as_str());
    let (y, m, d) = (t.year, t.month, t.day);
    let date = match format {
        1 => format!("{y:04}-{m:02}-{d:02}"),
        2 => format!("{d} {month} {y}"),
        3 => format!("{month} {d}, {y}"),
        4 => format!("{d:02}/{m:02}/{y}"),
        5 => format!("{m:02}/{d:02}/{y}"),
        _ => automatic_date(t, locale),
    };
    if weekday {
        let k = usize::from(t.weekday % 7);
        let day = locale.weekdays.map_or(WEEKDAYS[k], |w| w[k].as_str());
        format!("{day}, {date}")
    } else {
        date
    }
}

/// The date as the system writes it short: its order and separator, four-figure years.
fn automatic_date(t: LocalTime, locale: ClockLocale<'_>) -> String {
    let (y, m, d) = (t.year, t.month, t.day);
    match locale.date_order {
        Some(DateOrder::DayMonthYear) => {
            let s = locale.date_separator.unwrap_or('/');
            format!("{d:02}{s}{m:02}{s}{y}")
        }
        Some(DateOrder::MonthDayYear) => {
            let s = locale.date_separator.unwrap_or('/');
            format!("{m:02}{s}{d:02}{s}{y}")
        }
        Some(DateOrder::YearMonthDay) => {
            let s = locale.date_separator.unwrap_or('-');
            format!("{y:04}{s}{m:02}{s}{d:02}")
        }
        None => format!("{y:04}-{m:02}-{d:02}"),
    }
}

impl HudModule for Date {
    fn id(&self) -> &'static str {
        "date"
    }
    fn category(&self) -> Category {
        Category::Info
    }
    fn symbol(&self) -> Symbol {
        Symbol::Calendar
    }
    fn name(&self) -> &'static str {
        "Date"
    }
    fn about(&self) -> &'static str {
        "Today's date on your computer's calendar"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 118.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 2 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "format",
                "Format",
                "Automatic: as your system's region settings write it",
                &[
                    ("auto", "Automatic"),
                    ("iso", "2026-12-31"),
                    ("day_month_year", "31 December 2026"),
                    ("month_day_year", "December 31, 2026"),
                    ("dd_mm_yyyy", "31/12/2026"),
                    ("mm_dd_yyyy", "12/31/2026"),
                ],
            ),
            SettingDef::switch(
                "weekday",
                "Weekday",
                "The day's name before the date",
                false,
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let t = cx.clock.or(cx.preview.then_some(PREVIEW_TIME))?;
        let text = date_text(
            t,
            value(values, DATE_FORMAT),
            value(values, DATE_WEEKDAY) != 0,
            cx.clock_locale,
        );
        Some(line(p, &text, values))
    }
}

#[derive(Debug)]
pub(crate) struct Playtime;

/// Its settings past the first three.
const PLAYTIME_FORMAT: usize = LINE_SETTINGS;
const PLAYTIME_LABEL: usize = LINE_SETTINGS + 1;
const PLAYTIME_COUNT: usize = LINE_SETTINGS + 2;

/// A time played as a clock has it (`1:05:09`, `0:04:02`) or in words (`1h 5m`, and
/// `4m 2s` within the first hour).
fn playtime_text(played: Duration, words: bool) -> String {
    let s = played.as_secs();
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    match (words, h) {
        (false, _) => format!("{h}:{m:02}:{s:02}"),
        (true, 0) => format!("{m}m {s}s"),
        (true, _) => format!("{h}h {m}m"),
    }
}

impl HudModule for Playtime {
    fn id(&self) -> &'static str {
        "playtime"
    }
    fn category(&self) -> Category {
        Category::Info
    }
    fn symbol(&self) -> Symbol {
        Symbol::Hourglass
    }
    fn name(&self) -> &'static str {
        "Playtime"
    }
    fn about(&self) -> &'static str {
        "How long you have been on this server since you joined, or in all"
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 132.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 3 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "format",
                "Format",
                "",
                &[("clock", "1:05:09"), ("words", "1h 5m")],
            ),
            SettingDef::switch("label", "Label", "\"Playtime:\" before the time", true),
            SettingDef::choice(
                "count",
                "Count",
                "Since you joined, or all your time in the world on this server",
                &[("session", "This Session"), ("all", "All Time Here")],
            ),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let counted = match value(values, PLAYTIME_COUNT) {
            1 => cx.playtime_all,
            _ => cx.playtime,
        };
        let played = counted.or(cx.preview.then_some(PREVIEW_PLAYTIME))?;
        let time = playtime_text(played, value(values, PLAYTIME_FORMAT) == 1);
        let text = if value(values, PLAYTIME_LABEL) != 0 {
            format!("Playtime: {time}")
        } else {
            time
        };
        Some(line(p, &text, values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, MODULES, by_id};
    use ruthenium_ui::hud::HudExtras;

    /// What the module `id` says and how large it is, with its default settings but
    /// for `set` (each a setting's place and value).
    fn said(id: &str, cx: &HudCtx<'_>, set: &[(usize, usize)]) -> Option<(String, [f32; 2])> {
        let m = MODULES[by_id(id).unwrap()];
        let mut values: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
        for &(i, v) in set {
            values[i] = v;
        }
        let mut out = HudExtras::new();
        let size = m.draw(
            cx,
            &values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        let texts: Vec<String> = out.texts().iter().map(|t| t.text.clone()).collect();
        match size {
            Some(size) => {
                assert_eq!(texts.len(), 1, "{id}: one line");
                Some((texts[0].clone(), size))
            }
            None => {
                assert!(texts.is_empty() && out.quads().is_empty(), "{id}");
                None
            }
        }
    }

    const NIGHT: LocalTime = LocalTime {
        year: 2027,
        month: 1,
        day: 9,
        weekday: 6,
        hour: 0,
        minute: 4,
        second: 5,
    };

    #[test]
    fn the_clock_tells_the_time_both_ways() {
        let names = KeyNames::default();
        let cx = HudCtx {
            clock: Some(PREVIEW_TIME),
            ..HudCtx::empty(&names)
        };
        // 24 hours without seconds by default: five characters on the line's ground.
        assert_eq!(
            said("clock", &cx, &[]),
            Some(("15:07".into(), [36.0, 12.0]))
        );
        assert_eq!(
            said("clock", &cx, &[(CLOCK_SECONDS, 1)]).unwrap().0,
            "15:07:09"
        );
        assert_eq!(
            said("clock", &cx, &[(CLOCK_HOURS, 2)]).unwrap().0,
            "3:07 PM"
        );
        assert_eq!(
            said("clock", &cx, &[(CLOCK_HOURS, 2), (CLOCK_SECONDS, 1)])
                .unwrap()
                .0,
            "3:07:09 PM"
        );
        // Automatic, the default, as the system has it; 24 hours where it does not
        // say. A choice of hours is the player's whatever the system says.
        let twelve = ClockLocale {
            twelve_hour: Some(true),
            ..ClockLocale::default()
        };
        let us = HudCtx {
            clock_locale: twelve,
            ..cx
        };
        assert_eq!(said("clock", &us, &[]).unwrap().0, "3:07 PM");
        assert_eq!(said("clock", &us, &[(CLOCK_HOURS, 1)]).unwrap().0, "15:07");
        assert_eq!(said("clock", &cx, &[(CLOCK_HOURS, 0)]).unwrap().0, "15:07");
        // Midnight and noon on a 12-hour clock; the small hours on a 24-hour one.
        assert_eq!(clock_text(NIGHT, true, false), "12:04 AM");
        assert_eq!(clock_text(NIGHT, false, true), "00:04:05");
        let noon = LocalTime { hour: 12, ..NIGHT };
        assert_eq!(clock_text(noon, true, false), "12:04 PM");
        let eleven = LocalTime { hour: 23, ..NIGHT };
        assert_eq!(clock_text(eleven, true, false), "11:04 PM");
        // Not known: nothing, but in the editor.
        let unknown = HudCtx::empty(&names);
        assert_eq!(said("clock", &unknown, &[]), None);
        let preview = HudCtx {
            preview: true,
            ..unknown
        };
        assert_eq!(said("clock", &preview, &[]).unwrap().0, "15:07");
    }

    #[test]
    fn the_date_is_written_in_each_format() {
        let names = KeyNames::default();
        let cx = HudCtx {
            clock: Some(NIGHT),
            ..HudCtx::empty(&names)
        };
        let texts: Vec<String> = (0..6)
            .map(|f| said("date", &cx, &[(DATE_FORMAT, f)]).unwrap().0)
            .collect();
        assert_eq!(
            texts,
            [
                "2027-01-09",
                "2027-01-09",
                "9 January 2027",
                "January 9, 2027",
                "09/01/2027",
                "01/09/2027"
            ]
        );
        // Automatic by default, ISO where the system does not say; the weekday before it
        // (the 9th of January 2027 is a Saturday).
        assert_eq!(said("date", &cx, &[]).unwrap().0, "2027-01-09");
        assert_eq!(
            said("date", &cx, &[(DATE_FORMAT, 3), (DATE_WEEKDAY, 1)])
                .unwrap()
                .0,
            "Saturday, January 9, 2027"
        );
        let sunday = LocalTime {
            weekday: 0,
            month: 12,
            ..NIGHT
        };
        let english = ClockLocale::default();
        assert_eq!(
            date_text(sunday, 2, true, english),
            "Sunday, 9 December 2027"
        );
        // The system's order and separator, and its language's names.
        let months: [String; 12] = std::array::from_fn(|k| format!("M{}", k + 1));
        let days: [String; 7] = std::array::from_fn(|k| format!("D{k}"));
        let german = ClockLocale {
            twelve_hour: Some(false),
            date_order: Some(DateOrder::DayMonthYear),
            date_separator: Some('.'),
            months: Some(&months),
            weekdays: Some(&days),
        };
        assert_eq!(date_text(sunday, 0, false, german), "09.12.2027");
        assert_eq!(date_text(sunday, 2, true, german), "D0, 9 M12 2027");
        assert_eq!(date_text(sunday, 3, false, german), "M12 9, 2027");
        let us = ClockLocale {
            date_order: Some(DateOrder::MonthDayYear),
            ..ClockLocale::default()
        };
        assert_eq!(date_text(sunday, 0, false, us), "12/09/2027");
        let swedish = ClockLocale {
            date_order: Some(DateOrder::YearMonthDay),
            ..ClockLocale::default()
        };
        assert_eq!(date_text(sunday, 0, false, swedish), "2027-12-09");
        assert_eq!(said("date", &HudCtx::empty(&names), &[]), None);
    }

    #[test]
    fn playtime_counts_hours_minutes_and_seconds() {
        let names = KeyNames::default();
        let cx = HudCtx {
            playtime: Some(Duration::from_millis(3_909_999)),
            ..HudCtx::empty(&names)
        };
        // A whole second is shown only once it is over.
        assert_eq!(said("playtime", &cx, &[]).unwrap().0, "Playtime: 1:05:09");
        assert_eq!(
            said(
                "playtime",
                &cx,
                &[(PLAYTIME_FORMAT, 1), (PLAYTIME_LABEL, 0)]
            )
            .unwrap()
            .0,
            "1h 5m"
        );
        assert_eq!(playtime_text(Duration::from_secs(242), false), "0:04:02");
        assert_eq!(playtime_text(Duration::from_secs(242), true), "4m 2s");
        assert_eq!(playtime_text(Duration::ZERO, true), "0m 0s");
        assert_eq!(
            playtime_text(Duration::from_secs(100 * 3600), false),
            "100:00:00"
        );
        assert_eq!(said("playtime", &HudCtx::empty(&names), &[]), None);
        // All the time on this server, when asked for.
        let both = HudCtx {
            playtime_all: Some(Duration::from_secs(100 * 3600 + 120)),
            ..cx
        };
        assert_eq!(said("playtime", &both, &[]).unwrap().0, "Playtime: 1:05:09");
        assert_eq!(
            said(
                "playtime",
                &both,
                &[(PLAYTIME_COUNT, 1), (PLAYTIME_FORMAT, 1)]
            )
            .unwrap()
            .0,
            "Playtime: 100h 2m"
        );
        // Not known yet: nothing, but the stand-in in the editor.
        assert_eq!(said("playtime", &cx, &[(PLAYTIME_COUNT, 1)]), None);
        let preview = HudCtx {
            preview: true,
            ..cx
        };
        assert_eq!(
            said("playtime", &preview, &[(PLAYTIME_COUNT, 1)])
                .unwrap()
                .0,
            "Playtime: 1:05:09"
        );
    }

    #[test]
    fn their_settings_come_back_from_the_file() {
        use crate::profile::Profile;
        let mut p = Profile::default();
        for (id, set) in [
            ("server_address", [(ADDRESS_SHOW, 2), (0, 0)]),
            ("clock", [(CLOCK_HOURS, 2), (CLOCK_SECONDS, 1)]),
            ("date", [(DATE_FORMAT, 5), (DATE_WEEKDAY, 1)]),
            ("playtime", [(PLAYTIME_FORMAT, 1), (PLAYTIME_COUNT, 1)]),
        ] {
            let s = p.state_mut(by_id(id).unwrap());
            s.enabled = true;
            for (i, v) in set {
                s.values[i] = v;
            }
        }
        let text = p.to_toml();
        for line in [
            "show = \"both\"",
            "background = false",
            "hours = \"12\"\nseconds = true",
            "format = \"mm_dd_yyyy\"\nweekday = true",
            "format = \"words\"\nlabel = true\ncount = \"all\"",
            "[hud.playtime]\nenabled = true\nplace = { anchor = \"top_left\", offset = [4.0, 132.0], scale = 1.0 }",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        assert_eq!(Profile::parse(&text), Ok(p));
        // A file from before Automatic: its choices are read by name, as they were.
        let old = text.replace("hours = \"12\"", "hours = \"24\"");
        let old = Profile::parse(&old).unwrap();
        assert_eq!(old.state(by_id("clock").unwrap()).values[CLOCK_HOURS], 1);
        assert_eq!(old.state(by_id("date").unwrap()).values[DATE_FORMAT], 5);
    }

    #[test]
    fn the_server_is_named_as_the_player_asked() {
        let names = KeyNames::default();
        let listed = JoinedServer {
            name: "Siege",
            address: "mc.example.org:25570",
        };
        let cx = HudCtx {
            joined: Some(listed),
            ..HudCtx::empty(&names)
        };
        // The address as typed, port and all, on the line's ground.
        let width = 6.0 * "mc.example.org:25570".len() as f32 + 6.0;
        assert_eq!(
            said("server_address", &cx, &[]),
            Some(("mc.example.org:25570".into(), [width, 12.0]))
        );
        assert_eq!(
            said("server_address", &cx, &[(ADDRESS_SHOW, 1)]).unwrap().0,
            "Siege"
        );
        assert_eq!(
            said("server_address", &cx, &[(ADDRESS_SHOW, 2)]).unwrap().0,
            "Siege | mc.example.org:25570"
        );
        // Joined by its address alone (`--join`): the name is the address, said once.
        let bare = JoinedServer {
            name: "127.0.0.1:25650",
            address: "127.0.0.1:25650",
        };
        assert_eq!(address_text(bare, 2), "127.0.0.1:25650");
        assert_eq!(address_text(bare, 1), "127.0.0.1:25650");
        let unnamed = JoinedServer {
            name: " ",
            ..listed
        };
        assert_eq!(address_text(unnamed, 1), "mc.example.org:25570");
        // Not on a server: nothing.
        assert_eq!(said("server_address", &HudCtx::empty(&names), &[]), None);
    }

    #[test]
    fn the_server_icon_stands_before_the_address() {
        let names = KeyNames::default();
        let joined = JoinedServer {
            name: "Siege",
            address: "mc.example.org",
        };
        let icon = HudImage { texture: 42 };
        let cx = HudCtx {
            joined: Some(joined),
            server_icon: Some(icon),
            ..HudCtx::empty(&names)
        };
        let m = MODULES[by_id("server_address").unwrap()];
        let draw = |cx: &HudCtx<'_>, set: &[(usize, usize)]| {
            let mut values: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
            for &(i, v) in set {
                values[i] = v;
            }
            let mut out = HudExtras::new();
            let size = m.draw(
                cx,
                &values,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            );
            (size.unwrap(), out)
        };
        // The ground, the icon at text height, the text after it and the room.
        let text = 6.0 * "mc.example.org".len() as f32;
        let (size, out) = draw(&cx, &[]);
        assert_eq!(size, [text + 6.0 + 11.0, 12.0]);
        let quads = out.quads();
        assert_eq!(quads.len(), 2);
        assert_eq!(
            (quads[1].texture, quads[1].rect),
            (42, [3.0, 2.0, 11.0, 10.0])
        );
        assert_eq!((out.texts()[0].x, out.texts()[0].y), (14.0, 2.0));
        // Icon off, or none known: the line as it was, with no room left for one.
        let plain = said("server_address", &cx, &[(ADDRESS_ICON, 0)]).unwrap();
        assert_eq!(plain, ("mc.example.org".into(), [text + 6.0, 12.0]));
        let none = HudCtx {
            server_icon: None,
            ..cx
        };
        assert_eq!(
            said("server_address", &none, &[]).unwrap().1,
            [text + 6.0, 12.0]
        );
        // The client looks for the icon only while the module is on with it.
        let mut p = crate::profile::Profile::default();
        assert!(!server_icon_wanted(&p));
        let s = p.state_mut(by_id("server_address").unwrap());
        s.enabled = true;
        assert!(server_icon_wanted(&p));
        p.state_mut(by_id("server_address").unwrap()).values[ADDRESS_ICON] = 0;
        assert!(!server_icon_wanted(&p));
        // Without the ground, the icon alone.
        let (_, out) = draw(&cx, &[(0, 0)]);
        assert_eq!(out.quads().len(), 1);
        assert_eq!(out.quads()[0].texture, 42);
    }
}
