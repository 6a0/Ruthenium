//! How the world about the player is drawn: lit beyond the game's brightest
//! (Fullbright), at a time of day of the player's choosing (Time Changer), and under a
//! weather of the player's choosing (Weather Changer).
//!
//! None of them draws on the HUD ([`HudModule::on_hud`] is `false`): the client reads
//! [`world_look`] every frame and hands it to the renderer, which changes only what it
//! draws: the light map, the sky, its sun, moon and stars, the fog, the clouds' colour
//! and the rain and snow. The level keeps the server's time and weather, so does the
//! simulation (rain starts a riptide), and nothing of this is sent. The HUD hidden (F1)
//! does not stop them. A server may turn each of them off (`ruthenium:policy`).

use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, Gate, HudCtx, HudModule, Kind, MODULES, Painter, Policy, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

/// Whether the module `id` acts now: on and allowed, whether or not the HUD is hidden.
fn world_active(id: &str, profile: &Profile, gate: &Gate<'_>) -> Option<usize> {
    let i = by_id(id)?;
    let gate = Gate {
        hud_hidden: false,
        ..*gate
    };
    hidden(MODULES[i], profile.state(i).enabled, &gate)
        .is_none()
        .then_some(i)
}

/// A setting's value in `values`, or its default.
fn world_value(module: &dyn HudModule, values: &[usize], i: usize) -> usize {
    let def = module.settings()[i];
    values
        .get(i)
        .copied()
        .filter(|&v| v < def.kind.values())
        .unwrap_or(def.default)
}

/// Fullbright's strength: the light map's brightness factor as a percentage of the
/// Brightness option's "Bright" (vanilla's gamma, at most 100%).
const FULLBRIGHT_MIN: i32 = 150;
const FULLBRIGHT_MAX: i32 = 1500;
const FULLBRIGHT_STEP: i32 = 50;

#[derive(Debug)]
pub(crate) struct Fullbright;

impl HudModule for Fullbright {
    fn id(&self) -> &'static str {
        "fullbright"
    }
    fn name(&self) -> &'static str {
        "Fullbright"
    }
    fn about(&self) -> &'static str {
        "Lights the world beyond the game's brightest setting"
    }
    fn category(&self) -> Category {
        Category::World
    }
    fn symbol(&self) -> Symbol {
        Symbol::Fullbright
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 1] = [SettingDef {
            key: "strength",
            label: "Strength",
            detail: "How far past the game's Bright (100%)",
            kind: Kind::Slider {
                min: FULLBRIGHT_MIN,
                max: FULLBRIGHT_MAX,
                step: FULLBRIGHT_STEP,
                suffix: "%",
            },
            // 1000%: everything that has any light at all is lit as by day.
            default: ((1000 - FULLBRIGHT_MIN) / FULLBRIGHT_STEP) as usize,
        }];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// The light map's brightness factor that Fullbright's `values` ask for (1.0 is the
/// Brightness option's Bright).
pub fn fullbright_strength(values: &[usize]) -> f32 {
    let steps = world_value(&Fullbright, values, 0) as i32;
    (FULLBRIGHT_MIN + steps * FULLBRIGHT_STEP) as f32 / 100.0
}

/// The times of day the sky can be drawn at, every half hour of a clock from
/// midnight: a day's tick 0 is 06:00 (`/time set 0`), and vanilla's time markers
/// (`timeline/day.json`: day 1000, noon 6000, night 13000, midnight 18000) and the
/// middles of its sunrise and sunset glows (`sunrise_sunset_color`) are named.
const TIMES: &[(&str, &str)] = &[
    ("00:00", "00:00 Midnight"),
    ("00:30", "00:30"),
    ("01:00", "01:00"),
    ("01:30", "01:30"),
    ("02:00", "02:00"),
    ("02:30", "02:30"),
    ("03:00", "03:00"),
    ("03:30", "03:30"),
    ("04:00", "04:00"),
    ("04:30", "04:30"),
    ("05:00", "05:00"),
    ("05:30", "05:30 Sunrise"),
    ("06:00", "06:00"),
    ("06:30", "06:30"),
    ("07:00", "07:00 Day"),
    ("07:30", "07:30"),
    ("08:00", "08:00"),
    ("08:30", "08:30"),
    ("09:00", "09:00"),
    ("09:30", "09:30"),
    ("10:00", "10:00"),
    ("10:30", "10:30"),
    ("11:00", "11:00"),
    ("11:30", "11:30"),
    ("12:00", "12:00 Noon"),
    ("12:30", "12:30"),
    ("13:00", "13:00"),
    ("13:30", "13:30"),
    ("14:00", "14:00"),
    ("14:30", "14:30"),
    ("15:00", "15:00"),
    ("15:30", "15:30"),
    ("16:00", "16:00"),
    ("16:30", "16:30"),
    ("17:00", "17:00"),
    ("17:30", "17:30"),
    ("18:00", "18:00"),
    ("18:30", "18:30 Sunset"),
    ("19:00", "19:00 Night"),
    ("19:30", "19:30"),
    ("20:00", "20:00"),
    ("20:30", "20:30"),
    ("21:00", "21:00"),
    ("21:30", "21:30"),
    ("22:00", "22:00"),
    ("22:30", "22:30"),
    ("23:00", "23:00"),
    ("23:30", "23:30"),
];

#[derive(Debug)]
pub(crate) struct TimeChanger;

impl HudModule for TimeChanger {
    fn id(&self) -> &'static str {
        "time_changer"
    }
    fn name(&self) -> &'static str {
        "Time Changer"
    }
    fn about(&self) -> &'static str {
        "Shows the sky at a time of day of your choosing; the server's time is kept"
    }
    fn category(&self) -> Category {
        Category::World
    }
    fn symbol(&self) -> Symbol {
        Symbol::TimeOfDay
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef {
                key: "time",
                label: "Time of Day",
                detail: "The sky and the daylight are drawn at this time",
                kind: Kind::Choice(TIMES),
                // Noon.
                default: 24,
            },
            SettingDef::choice(
                "mode",
                "Clock",
                "Running: from that time on as fast as the server's day",
                &[("still", "Still"), ("running", "Running")],
            ),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// The time of day the Time Changer's `values` ask for, in ticks of the day (0 to
/// 23999; 6000 is noon).
pub fn time_of_day(values: &[usize]) -> i64 {
    let half_hours = world_value(&TimeChanger, values, 0) as i64;
    // Half an hour is 500 ticks, and the day's tick 0 is six in the morning.
    (half_hours * 500 - 6000).rem_euclid(24_000)
}

/// Whether the Time Changer's time runs on (with the server's clock) or stands still.
pub fn time_runs(values: &[usize]) -> bool {
    world_value(&TimeChanger, values, 1) == 1
}

/// The weather the Weather Changer draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldWeather {
    Clear,
    /// Rain, or snow where the biome is cold enough (the game's own choice).
    Rain,
    Thunder,
}

impl WorldWeather {
    /// The level's rain and thunder levels for it (`Level.rainLevel`, `thunderLevel`).
    pub fn levels(self) -> [f32; 2] {
        match self {
            WorldWeather::Clear => [0.0, 0.0],
            WorldWeather::Rain => [1.0, 0.0],
            WorldWeather::Thunder => [1.0, 1.0],
        }
    }
}

#[derive(Debug)]
pub(crate) struct WeatherChanger;

impl HudModule for WeatherChanger {
    fn id(&self) -> &'static str {
        "weather_changer"
    }
    fn name(&self) -> &'static str {
        "Weather Changer"
    }
    fn about(&self) -> &'static str {
        "Shows clear skies, rain or a storm whatever the weather; the server's is kept"
    }
    fn category(&self) -> Category {
        Category::World
    }
    fn symbol(&self) -> Symbol {
        Symbol::Weather
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef::choice(
                "weather",
                "Weather",
                "Rain is snow where it is cold",
                &[("clear", "Clear"), ("rain", "Rain"), ("thunder", "Thunder")],
            ),
            SettingDef::switch(
                "lightning",
                "Lightning",
                "A storm shown over a clear sky flashes and thunders on its own",
                true,
            ),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// The weather the Weather Changer's `values` ask for.
pub fn world_weather(values: &[usize]) -> WorldWeather {
    match world_value(&WeatherChanger, values, 0) {
        1 => WorldWeather::Rain,
        2 => WorldWeather::Thunder,
        _ => WorldWeather::Clear,
    }
}

/// Whether the storm the Weather Changer's `values` draw where the server has none
/// strikes by itself: the sky's flash, the thunder and the bolt are the client's alone.
pub fn weather_strikes(values: &[usize]) -> bool {
    world_value(&WeatherChanger, values, 1) == 1
}

/// What the world modules change about the world drawn; `None` for each that is off
/// or not allowed (and then the game's own picture).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldLook {
    /// The light map's brightness factor ([`fullbright_strength`]).
    pub fullbright: Option<f32>,
    /// The time of day drawn, in ticks of the day ([`time_of_day`]).
    pub time_of_day: Option<i64>,
    /// The time drawn runs on from there as the server's does ([`time_runs`]).
    pub time_runs: bool,
    pub weather: Option<WorldWeather>,
    /// A storm drawn where the server has none strikes by itself ([`weather_strikes`]).
    pub weather_strikes: bool,
}

/// The world modules' look this frame.
pub fn world_look(profile: &Profile, gate: &Gate<'_>) -> WorldLook {
    let values = |i: usize| profile.state(i).values.as_slice();
    WorldLook {
        fullbright: world_active("fullbright", profile, gate)
            .map(|i| fullbright_strength(values(i))),
        time_of_day: world_active("time_changer", profile, gate).map(|i| time_of_day(values(i))),
        time_runs: world_active("time_changer", profile, gate)
            .is_some_and(|i| time_runs(values(i))),
        weather: world_active("weather_changer", profile, gate).map(|i| world_weather(values(i))),
        weather_strikes: world_active("weather_changer", profile, gate)
            .is_some_and(|i| weather_strikes(values(i))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Hidden, KeyNames, ServerPolicy};
    use ruthenium_ui::hud::HudExtras;

    const WORLD: [&dyn HudModule; 3] = [&Fullbright, &TimeChanger, &WeatherChanger];

    fn open() -> ServerPolicy {
        ServerPolicy::default()
    }

    fn gate(server: &ServerPolicy) -> Gate<'_> {
        Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server,
        }
    }

    #[test]
    fn the_world_modules_are_the_servers_to_turn_off_and_on_until_then() {
        for m in WORLD {
            assert_eq!(m.category(), Category::World);
            assert_eq!(m.policy(), Policy::ServerDependent { default_on: true });
            assert!(!m.on_hud());
            assert!(by_id(m.id()).is_some(), "{} is in MODULES", m.id());
        }
        // Off until the player turns them on; then everything they change.
        let mut profile = Profile::default();
        let server = open();
        assert_eq!(world_look(&profile, &gate(&server)), WorldLook::default());
        for m in WORLD {
            profile.state_mut(by_id(m.id()).unwrap()).enabled = true;
        }
        let all = WorldLook {
            fullbright: Some(10.0),
            time_of_day: Some(6000),
            time_runs: false,
            weather: Some(WorldWeather::Clear),
            weather_strikes: true,
        };
        assert_eq!(world_look(&profile, &gate(&server)), all);
        // The HUD hidden, or the debug information reduced, change nothing.
        let f1 = Gate {
            hud_hidden: true,
            reduced_debug_info: true,
            ..gate(&server)
        };
        assert_eq!(world_look(&profile, &f1), all);
        // A server turns each off by its id, or all of them by "*".
        let no_time = ServerPolicy::disabling(&["time_changer"]);
        assert_eq!(
            world_look(&profile, &gate(&no_time)),
            WorldLook {
                time_of_day: None,
                ..all
            }
        );
        let strict = ServerPolicy::read(br#"{"version":1,"disable":["*"]}"#).unwrap();
        assert_eq!(world_look(&profile, &gate(&strict)), WorldLook::default());
        assert_eq!(
            hidden(&Fullbright, true, &gate(&strict)),
            Some(Hidden::Server)
        );
        let only = ServerPolicy::disabling(&["fullbright", "weather_changer"]);
        assert_eq!(
            world_look(&profile, &gate(&only)),
            WorldLook {
                time_of_day: Some(6000),
                ..WorldLook::default()
            }
        );
    }

    #[test]
    fn their_settings_say_how_bright_what_time_and_what_weather() {
        // Fullbright: 150% to 1500% in steps of 50; 1000% at first.
        assert_eq!(fullbright_strength(&[]), 10.0);
        assert_eq!(fullbright_strength(&[0]), 1.5);
        assert_eq!(fullbright_strength(&[27]), 15.0);
        assert_eq!(fullbright_strength(&[28]), 10.0);
        // The clock's half hours from midnight, as ticks of the day.
        assert_eq!(TIMES.len(), 48);
        let tick = |label: &str| {
            let i = TIMES.iter().position(|t| t.1 == label).expect(label);
            time_of_day(&[i])
        };
        assert_eq!(tick("00:00 Midnight"), 18_000);
        assert_eq!(tick("05:30 Sunrise"), 23_500);
        assert_eq!(tick("06:00"), 0);
        assert_eq!(tick("07:00 Day"), 1000);
        assert_eq!(tick("12:00 Noon"), 6000);
        assert_eq!(tick("18:30 Sunset"), 12_500);
        assert_eq!(tick("19:00 Night"), 13_000);
        assert_eq!(tick("23:30"), 17_500);
        assert_eq!(time_of_day(&[]), 6000);
        assert_eq!(time_of_day(&[48]), 6000);
        // Still at first; running as asked.
        assert!(!time_runs(&[24]));
        assert!(time_runs(&[24, 1]));
        assert!(!time_runs(&[24, 2]));
        for (i, (key, label)) in TIMES.iter().enumerate() {
            assert!(label.starts_with(key), "{label}");
            assert!(TIMES[..i].iter().all(|t| t.0 != *key), "{key} once");
        }
        // Weather: clear at first.
        assert_eq!(world_weather(&[]), WorldWeather::Clear);
        assert_eq!(world_weather(&[1]), WorldWeather::Rain);
        assert_eq!(world_weather(&[2]), WorldWeather::Thunder);
        assert_eq!(WorldWeather::Rain.levels(), [1.0, 0.0]);
        assert_eq!(WorldWeather::Thunder.levels(), [1.0, 1.0]);
        assert_eq!(WorldWeather::Clear.levels(), [0.0, 0.0]);
        // Its storm strikes by itself unless told not to.
        assert!(weather_strikes(&[]) && weather_strikes(&[2]) && weather_strikes(&[2, 1]));
        assert!(!weather_strikes(&[2, 0]));
    }

    #[test]
    fn their_settings_come_back_from_the_file() {
        let mut p = Profile::default();
        let (f, t, w) = (
            by_id("fullbright").unwrap(),
            by_id("time_changer").unwrap(),
            by_id("weather_changer").unwrap(),
        );
        p.state_mut(f).enabled = true;
        p.state_mut(f).values = vec![3];
        p.state_mut(t).enabled = true;
        p.state_mut(t).values = vec![37, 1];
        p.state_mut(w).enabled = true;
        p.state_mut(w).values = vec![2, 0];
        let text = p.to_toml();
        assert!(text.contains("strength = 300\n"), "{text}");
        assert!(text.contains("time = \"18:30\"\n"), "{text}");
        assert!(text.contains("mode = \"running\"\n"), "{text}");
        assert!(text.contains("weather = \"thunder\"\n"), "{text}");
        assert!(text.contains("lightning = false\n"), "{text}");
        assert_eq!(Profile::parse(&text), Ok(p));
    }

    #[test]
    fn none_of_them_draws_on_the_hud() {
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        for m in WORLD {
            let mut out = HudExtras::new();
            let mut painter = Painter {
                measure: &crate::module::tests::Sixes,
                out: &mut out,
                space: false,
            };
            let values: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
            assert_eq!(m.draw(&preview, &values, &mut painter), None);
            assert!(out.is_empty());
        }
    }
}
