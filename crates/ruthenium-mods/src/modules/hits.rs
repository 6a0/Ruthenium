//! The modules that show the player's own hits the server took (its damage events, see
//! `ruthenium_sim::hits`): how many in a row, and a mark at the crosshair for each.
//! Neither guesses a hit from the player's clicks, and neither does anything: they only
//! show what the server said.

use crate::module::SPACE_STYLE;
use ruthenium_sim::hits::{COMBO_TIMEOUTS, HitSounds};
use ruthenium_ui::hud::{
    HIT_MARKER_MAX_GAP, HIT_MARKER_MAX_LENGTH, HIT_MARKER_MAX_THICKNESS, HitMarkerShape,
    HitMarkerStyle, hit_marker_units,
};
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, SHADOW, line};
use crate::module::{
    Category, Gate, HudCtx, HudModule, Kind, MODULES, Painter, Policy, SettingDef, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

#[derive(Debug)]
pub(crate) struct ComboCounter;

/// Its settings after the line's three, in order.
const COMBO_FORMAT: usize = LINE_SETTINGS;
const COMBO_SHOW: usize = LINE_SETTINGS + 1;
const COMBO_TIMEOUT: usize = LINE_SETTINGS + 2;

/// How few hits in a row show, by the Appears setting.
const COMBO_SHOW_FROM: [u32; 3] = [0, 1, 2];

impl HudModule for ComboCounter {
    fn id(&self) -> &'static str {
        "combo_counter"
    }
    fn category(&self) -> Category {
        Category::Status
    }
    fn symbol(&self) -> Symbol {
        Symbol::Combo
    }
    fn name(&self) -> &'static str {
        "Combo Counter"
    }
    fn about(&self) -> &'static str {
        "Your hits in a row that the server took, until you are hit or wait too long"
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 146.0)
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
                &[
                    ("count_first", "3 Combo"),
                    ("label_first", "Combo: 3"),
                    ("number", "3"),
                ],
            ),
            SettingDef::choice(
                "show",
                "Appears",
                "",
                &[
                    ("always", "Always"),
                    ("hit", "From 1 Hit"),
                    ("combo", "From 2 Hits"),
                ],
            ),
            SettingDef {
                key: "timeout",
                label: "Timeout",
                detail: "How long after your last hit the combo ends",
                kind: Kind::Choice(&[
                    ("1s", "1 s"),
                    ("2s", "2 s"),
                    ("3s", "3 s"),
                    ("5s", "5 s"),
                    ("10s", "10 s"),
                ]),
                default: 1,
            },
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let value = |i: usize| values.get(i).copied().unwrap_or(0);
        let timeout = value(COMBO_TIMEOUT).min(COMBO_TIMEOUTS.len() - 1);
        let from = COMBO_SHOW_FROM[value(COMBO_SHOW).min(COMBO_SHOW_FROM.len() - 1)];
        let live = cx
            .hits
            .map(|h| h.log.combo(timeout, h.ticks))
            .filter(|&n| n >= from);
        let n = live.or(cx.preview.then_some(3))?;
        let text = match value(COMBO_FORMAT) {
            0 => format!("{n} Combo"),
            1 => format!("Combo: {n}"),
            _ => n.to_string(),
        };
        Some(line(p, &text, values))
    }
}

#[derive(Debug)]
pub(crate) struct HitIndicator;

/// Its settings, in order.
const MARKER_SHAPE: usize = 0;
const MARKER_GAP: usize = 1;
const MARKER_LENGTH: usize = 2;
const MARKER_THICKNESS: usize = 3;
const MARKER_COLOUR: usize = 4;
const MARKER_KILLS: usize = 5;
const MARKER_KILL_COLOUR: usize = 6;
const MARKER_DURATION: usize = 7;
const MARKER_FADE: usize = 8;
const MARKER_RANGED: usize = 9;
const MARKER_SOUND: usize = 10;

/// The shapes, as the settings name them, and what each is.
const MARKER_SHAPE_NAMES: &[(&str, &str)] = &[
    ("x", "X"),
    ("plus", "Plus"),
    ("circle", "Circle"),
    ("diamond", "Diamond"),
];
const MARKER_SHAPES: [HitMarkerShape; 4] = [
    HitMarkerShape::X,
    HitMarkerShape::Plus,
    HitMarkerShape::Circle,
    HitMarkerShape::Diamond,
];

/// How long it shows, in milliseconds (a tick is 50).
const MARKER_DURATIONS: Kind = Kind::Slider {
    min: 100,
    max: 1000,
    step: 50,
    suffix: " ms",
};

/// A whole number of GUI units from `min` to `max`.
const fn marker_units(min: i32, max: i32) -> Kind {
    Kind::Slider {
        min,
        max,
        step: 1,
        suffix: "",
    }
}

impl HudModule for HitIndicator {
    fn id(&self) -> &'static str {
        "hit_indicator"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::HitMarker
    }
    fn name(&self) -> &'static str {
        "Hit Indicator"
    }
    fn about(&self) -> &'static str {
        "A mark at the crosshair when the server took your hit"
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
        const SETTINGS: [SettingDef; 11] = [
            SettingDef::choice("shape", "Shape", "", MARKER_SHAPE_NAMES),
            SettingDef {
                key: "gap",
                label: "Gap",
                detail: "Units between the middle and each stroke",
                kind: marker_units(0, HIT_MARKER_MAX_GAP),
                default: 2,
            },
            SettingDef {
                key: "length",
                label: "Length",
                detail: "How long each stroke is, and how far a ring reaches",
                kind: marker_units(1, HIT_MARKER_MAX_LENGTH),
                default: 3,
            },
            SettingDef {
                key: "thickness",
                label: "Thickness",
                detail: "",
                kind: marker_units(1, HIT_MARKER_MAX_THICKNESS),
                default: 0,
            },
            SettingDef::colour("color", "Colour", "", 0xFFFF_FFFF),
            SettingDef::switch(
                "kills",
                "Mark Kills",
                "In another colour when the server says the target died of the hit",
                true,
            ),
            SettingDef::colour("kill_color", "Kill Colour", "", 0xFFFF_3B3B),
            SettingDef {
                key: "duration",
                label: "Duration",
                detail: "How long it shows",
                kind: MARKER_DURATIONS,
                default: 4,
            },
            SettingDef::switch(
                "fade",
                "Fade",
                "It fades out rather than going at once",
                true,
            ),
            SettingDef::switch(
                "ranged",
                "Ranged Hits",
                "Your arrows', tridents' and explosions' hits too, not only your attacks",
                true,
            ),
            SettingDef::choice(
                "sound",
                "Sound",
                "The game's own: an arrow's ding, an orb for a kill",
                &[
                    ("off", "Off"),
                    ("hits", "Hits"),
                    ("kills", "Kills"),
                    ("both", "Both"),
                ],
            ),
        ];
        &SETTINGS
    }
    fn pictures(&self, setting: usize, values: &[usize]) -> Option<Vec<Vec<[i32; 2]>>> {
        (setting == MARKER_SHAPE).then(|| {
            let style = hit_marker_style_of(values);
            MARKER_SHAPES
                .iter()
                .map(|&shape| hit_marker_units(&HitMarkerStyle { shape, ..style }))
                .collect()
        })
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// How the Hit Indicator marks hits while it is on; `None`: it is off (or hidden).
pub fn hit_marker_style(profile: &Profile, gate: &Gate<'_>) -> Option<HitMarkerStyle> {
    let i = MODULES.iter().position(|m| m.id() == HitIndicator.id())?;
    let state = profile.state(i);
    if hidden(&HitIndicator, state.enabled, gate).is_some() {
        return None;
    }
    Some(hit_marker_style_of(&state.values))
}

/// The mark the Hit Indicator's `values` make.
fn hit_marker_style_of(values: &[usize]) -> HitMarkerStyle {
    let value = |i: usize| values.get(i).copied().unwrap_or(0);
    let at = |i: usize, min: i32| min + i32::try_from(value(i)).unwrap_or(0);
    let colour = |i: usize| u32::try_from(value(i)).unwrap_or(u32::MAX);
    let Kind::Slider { min, step, .. } = MARKER_DURATIONS else {
        unreachable!("a slider")
    };
    let millis = min + step * i32::try_from(value(MARKER_DURATION)).unwrap_or(0);
    HitMarkerStyle {
        shape: MARKER_SHAPES[value(MARKER_SHAPE).min(MARKER_SHAPES.len() - 1)],
        gap: at(MARKER_GAP, 0),
        length: at(MARKER_LENGTH, 1),
        thickness: at(MARKER_THICKNESS, 1),
        colour: colour(MARKER_COLOUR),
        kill_colour: (value(MARKER_KILLS) != 0).then(|| colour(MARKER_KILL_COLOUR)),
        duration: millis as f32 / 50.0,
        fade: value(MARKER_FADE) != 0,
        melee_only: value(MARKER_RANGED) == 0,
    }
}

/// Which hits the Hit Indicator sounds while it is on (none while it is off or the
/// server turns it off); the HUD hidden does not quiet it.
pub fn hit_sounds(profile: &Profile, gate: &Gate<'_>) -> HitSounds {
    let Some(i) = MODULES.iter().position(|m| m.id() == HitIndicator.id()) else {
        return HitSounds::default();
    };
    let state = profile.state(i);
    let shown = Gate {
        hud_hidden: false,
        ..*gate
    };
    if hidden(&HitIndicator, state.enabled, &shown).is_some() {
        return HitSounds::default();
    }
    let value = |i: usize| state.values.get(i).copied().unwrap_or(0);
    let sound = value(MARKER_SOUND);
    HitSounds {
        hits: sound == 1 || sound == 3,
        kills: sound == 2 || sound == 3,
        ranged: value(MARKER_RANGED) != 0,
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_sim::hits::HitLog;
    use ruthenium_ui::hud::HudExtras;

    use super::*;
    use crate::module::{Hits, KeyNames, ServerPolicy, by_id};

    /// What the Combo Counter writes with `values`, or `None` for nothing.
    fn combo_text(cx: &HudCtx<'_>, values: &[usize]) -> Option<String> {
        let mut out = HudExtras::new();
        let mut painter = Painter {
            measure: &crate::module::tests::Sixes,
            out: &mut out,
            space: false,
        };
        ComboCounter.draw(cx, values, &mut painter)?;
        Some(out.texts().iter().map(|t| t.text.as_str()).collect())
    }

    fn defaults(m: &dyn HudModule) -> Vec<usize> {
        m.settings().iter().map(|s| s.default).collect()
    }

    #[test]
    fn the_combo_counter_writes_the_hits_in_a_row_as_set() {
        let names = KeyNames::default();
        let mut log = HitLog::default();
        // Three hits by the player, 10 ticks apart, the last at tick 120.
        for tick in [100, 110, 120] {
            log.damage_event(1, tick, 2, 1, 1, false);
        }
        let at = |ticks| HudCtx {
            hits: Some(Hits { log, ticks }),
            ..HudCtx::empty(&names)
        };
        let mut values = defaults(&ComboCounter);
        assert_eq!(combo_text(&at(120), &values).as_deref(), Some("3 Combo"));
        values[COMBO_FORMAT] = 1;
        assert_eq!(combo_text(&at(130), &values).as_deref(), Some("Combo: 3"));
        values[COMBO_FORMAT] = 2;
        assert_eq!(combo_text(&at(130), &values).as_deref(), Some("3"));
        // Two seconds on (the default timeout) it has ended; with 3 s it has not.
        values[COMBO_FORMAT] = 0;
        assert_eq!(combo_text(&at(161), &values).as_deref(), Some("0 Combo"));
        values[COMBO_TIMEOUT] = 2;
        assert_eq!(combo_text(&at(161), &values).as_deref(), Some("3 Combo"));
        // Shown only from a hit, or from two: not at 0.
        values[COMBO_SHOW] = 1;
        assert_eq!(combo_text(&at(200), &values), None);
        let mut one = HitLog::default();
        one.damage_event(1, 300, 2, 1, 1, false);
        let first = HudCtx {
            hits: Some(Hits {
                log: one,
                ticks: 300,
            }),
            ..HudCtx::empty(&names)
        };
        assert_eq!(combo_text(&first, &values).as_deref(), Some("1 Combo"));
        values[COMBO_SHOW] = 2;
        assert_eq!(combo_text(&first, &values), None);
        // Out of a world: nothing, but in the editor something to place.
        assert_eq!(combo_text(&HudCtx::empty(&names), &values), None);
        let preview = HudCtx {
            preview: true,
            ..first
        };
        assert_eq!(combo_text(&preview, &values).as_deref(), Some("3 Combo"));
    }

    #[test]
    fn the_hit_indicator_starts_as_its_style_does_and_takes_its_settings() {
        let open = ServerPolicy::default();
        let gate = |server| Gate {
            hud_hidden: false,
            reduced_debug_info: true,
            server,
        };
        let mut p = Profile::default();
        assert_eq!(hit_marker_style(&p, &gate(&open)), None);
        let i = by_id("hit_indicator").unwrap();
        p.state_mut(i).enabled = true;
        assert_eq!(
            hit_marker_style(&p, &gate(&open)),
            Some(HitMarkerStyle::default())
        );
        p.state_mut(i).values = vec![3, 10, 9, 2, 0x8011_2233, 0, 0xFF00_FF00, 18, 0, 0];
        assert_eq!(
            hit_marker_style(&p, &gate(&open)),
            Some(HitMarkerStyle {
                shape: HitMarkerShape::Diamond,
                gap: HIT_MARKER_MAX_GAP,
                length: HIT_MARKER_MAX_LENGTH,
                thickness: HIT_MARKER_MAX_THICKNESS,
                colour: 0x8011_2233,
                kill_colour: None,
                duration: 20.0,
                fade: false,
                melee_only: true,
            })
        );
        // A server may turn it off, and the Combo Counter; the HUD hidden hides it.
        let strict = ServerPolicy::disabling(&["hit_indicator", "combo_counter"]);
        assert_eq!(hit_marker_style(&p, &gate(&strict)), None);
        let c = by_id("combo_counter").unwrap();
        assert_eq!(
            hidden(MODULES[c], true, &gate(&strict)),
            Some(crate::module::Hidden::Server)
        );
        assert_eq!(hidden(MODULES[c], true, &gate(&open)), None);
        let f1 = Gate {
            hud_hidden: true,
            ..gate(&open)
        };
        assert_eq!(hit_marker_style(&p, &f1), None);
        // Its sounds: none by default; as set, with its Ranged Hits; the HUD hidden
        // keeps them, the server's no does not.
        p.state_mut(i).values = defaults(&HitIndicator);
        assert_eq!(
            hit_sounds(&p, &gate(&open)),
            HitSounds {
                ranged: true,
                ..HitSounds::default()
            }
        );
        p.state_mut(i).values[MARKER_SOUND] = 3;
        p.state_mut(i).values[MARKER_RANGED] = 0;
        let both = HitSounds {
            hits: true,
            kills: true,
            ranged: false,
        };
        assert_eq!(hit_sounds(&p, &f1), both);
        p.state_mut(i).values[MARKER_SOUND] = 2;
        let kills = hit_sounds(&p, &gate(&open));
        assert!(kills.kills && !kills.hits);
        assert_eq!(hit_sounds(&p, &gate(&strict)), HitSounds::default());
        p.state_mut(i).enabled = false;
        assert_eq!(hit_sounds(&p, &gate(&open)), HitSounds::default());
    }

    /// Its Shape is pictured: each shape as it would be drawn with the gap, length and
    /// thickness set now; no other setting is.
    #[test]
    fn the_hit_indicators_shapes_are_pictured_as_set() {
        let mut values = defaults(&HitIndicator);
        let pictures = HitIndicator.pictures(MARKER_SHAPE, &values).unwrap();
        assert_eq!(pictures.len(), MARKER_SHAPE_NAMES.len());
        let style = HitMarkerStyle::default();
        assert_eq!(pictures[0], hit_marker_units(&style));
        values[MARKER_GAP] = 0;
        let near = HitIndicator.pictures(MARKER_SHAPE, &values).unwrap();
        let reach = |units: &Vec<[i32; 2]>| units.iter().map(|[x, y]| x.abs().max(y.abs())).max();
        assert_eq!(reach(&near[2]), Some(reach(&pictures[2]).unwrap() - 2));
        assert!(HitIndicator.pictures(MARKER_GAP, &values).is_none());
    }

    #[test]
    fn the_hit_indicator_draws_no_part_of_the_hud() {
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        assert!(!HitIndicator.on_hud());
        let mut out = HudExtras::new();
        let mut painter = Painter {
            measure: &crate::module::tests::Sixes,
            out: &mut out,
            space: false,
        };
        let values = defaults(&HitIndicator);
        assert_eq!(HitIndicator.draw(&preview, &values, &mut painter), None);
        assert!(out.is_empty());
    }
}
