//! Saturation: the player's saturation on the food row, as AppleSkin shows it (report
//! 05 §10: data the server sends in `set_health` that the game does not show), what
//! eating the food in hand would fill, and a readout that can be placed. Server-dependent,
//! on until a server says otherwise.
//!
//! The marks on the row are the game's HUD's to draw (`ruthenium_ui::hud`'s food row,
//! read from [`saturation_style`] each frame); the readout is this module's own part.
//! Both hide where the game does not draw the row: out of survival and adventure, and
//! riding something alive (its hearts take the row's place).

use crate::module::SPACE_STYLE;
use ruthenium_ui::hud::SaturationStyle;
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, SHADOW, line, lines};
use crate::module::{
    Category, Gate, HudCtx, HudModule, Nourishment, Painter, Policy, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

/// Its settings, in order.
const SATURATION_RIM: usize = 0;
const SATURATION_HELD_FOOD: usize = 1;
const SATURATION_COLOUR: usize = 2;
const SATURATION_READOUT: usize = 3;
/// The readout's ground, shadow and colour, as every line's.
const SATURATION_LINE: usize = 4;

/// The rim's colour until it is set: the game's gold (`ChatFormatting.GOLD`).
const SATURATION_GOLD: u32 = 0xFFFF_AA00;

/// What the readout says.
const SATURATION_READOUTS: &[(&str, &str)] = &[
    ("off", "Off"),
    ("saturation", "Saturation"),
    ("both", "With Food"),
];

#[derive(Debug)]
pub(crate) struct Saturation;

impl HudModule for Saturation {
    fn id(&self) -> &'static str {
        "saturation"
    }
    fn name(&self) -> &'static str {
        "Saturation"
    }
    fn about(&self) -> &'static str {
        "Your saturation on the food bar, and what the food in your hand would fill"
    }
    fn category(&self) -> Category {
        Category::Status
    }
    fn symbol(&self) -> Symbol {
        Symbol::Saturation
    }
    fn policy(&self) -> Policy {
        Policy::ServerDependent { default_on: true }
    }
    fn default_placement(&self) -> Placement {
        // Right of the food row, level with it (the row ends 91 units right of the
        // middle; a line of 150 units would clear it, the readout is half that): out of
        // the way of the held item's name and the action bar above the row.
        Placement::new(Anchor::Bottom, 170.0, -28.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; SATURATION_LINE + 3 + 1] = [
            SettingDef::switch(
                "rim",
                "On the Food Bar",
                "A rim over the food icons, as full as your saturation",
                true,
            ),
            SettingDef::switch(
                "held_food",
                "Held Food",
                "What eating the food in your hand would fill flashes on the bar",
                true,
            ),
            SettingDef::colour("rim_color", "Rim Colour", "", SATURATION_GOLD),
            SettingDef {
                default: 1,
                ..SettingDef::choice(
                    "readout",
                    "Readout",
                    "A line of numbers",
                    SATURATION_READOUTS,
                )
            },
            BACKGROUND,
            SHADOW,
            COLOUR,
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let readout = values.get(SATURATION_READOUT).copied().unwrap_or(0);
        if readout == 0 {
            return None;
        }
        let n = cx.nourishment.or(cx.preview.then_some(Nourishment {
            food: 17,
            saturation: 7.2,
        }))?;
        let saturation = format!("Saturation {:.1}", n.saturation);
        let look = [BACKGROUND, SHADOW, COLOUR];
        let look: [usize; 3] = std::array::from_fn(|k| {
            values
                .get(SATURATION_LINE + k)
                .copied()
                .unwrap_or(look[k].default)
        });
        if readout == 1 {
            return Some(line(p, &saturation, &look));
        }
        // The food over it, not beside it: no wider than the saturation alone, so it
        // stays clear of the food row wherever that does (a narrow GUI, as 1920 by 1080
        // at a GUI scale of 4, put one line of both over the row).
        Some(lines(p, &[format!("Food {}", n.food), saturation], &look))
    }
}

/// How the food row is marked while the module is on and allowed; `None`: the game's
/// row as it is (or the module draws nothing on it).
pub fn saturation_style(profile: &Profile, gate: &Gate<'_>) -> Option<SaturationStyle> {
    let i = by_id(Saturation.id())?;
    let state = profile.state(i);
    if hidden(&Saturation, state.enabled, gate).is_some() {
        return None;
    }
    saturation_style_from(&state.values)
}

/// The marks the module's `values` ask for; `None` when they ask for none.
fn saturation_style_from(values: &[usize]) -> Option<SaturationStyle> {
    let settings = Saturation.settings();
    let value = |k: usize| values.get(k).copied().unwrap_or(settings[k].default);
    let style = SaturationStyle {
        rim: value(SATURATION_RIM) != 0,
        held_food: value(SATURATION_HELD_FOOD) != 0,
        colour: u32::try_from(value(SATURATION_COLOUR)).unwrap_or(SATURATION_GOLD),
    };
    (style.rim || style.held_food).then_some(style)
}

#[cfg(test)]
mod tests {
    use ruthenium_ui::hud::HudExtras;

    use super::*;
    use crate::module::tests::Sixes;
    use crate::module::{KeyNames, ServerPolicy};

    fn defaults() -> Vec<usize> {
        Saturation.settings().iter().map(|s| s.default).collect()
    }

    /// What the module writes, and how large it says it is.
    fn drawn(cx: &HudCtx<'_>, values: &[usize]) -> (Option<[f32; 2]>, Vec<String>) {
        let mut out = HudExtras::new();
        let size = Saturation.draw(
            cx,
            values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        (size, out.texts().iter().map(|t| t.text.clone()).collect())
    }

    #[test]
    fn the_readout_writes_the_saturation_and_the_food_when_asked() {
        let names = KeyNames::default();
        let fed = HudCtx {
            nourishment: Some(Nourishment {
                food: 14,
                saturation: 3.25,
            }),
            ..HudCtx::empty(&names)
        };
        // The saturation alone at first; none when off (the marks on the bar stay).
        let mut values = defaults();
        let (size, texts) = drawn(&fed, &values);
        assert_eq!(texts, ["Saturation 3.2"]);
        assert_eq!(size, Some([6.0 * 14.0 + 6.0, 12.0]));
        values[SATURATION_READOUT] = 2;
        // With the food over it, no wider.
        assert_eq!(
            drawn(&fed, &values),
            (
                Some([6.0 * 14.0 + 6.0, 21.0]),
                vec!["Food 14".to_owned(), "Saturation 3.2".to_owned()]
            )
        );
        values[SATURATION_READOUT] = 0;
        assert_eq!(drawn(&fed, &values), (None, vec![]));
        values[SATURATION_READOUT] = 2;
        // Nothing where the game draws no food row; the editor shows what it could.
        let none = HudCtx::empty(&names);
        assert_eq!(drawn(&none, &values), (None, vec![]));
        let editing = HudCtx {
            preview: true,
            ..none
        };
        assert_eq!(drawn(&editing, &values).1, ["Food 17", "Saturation 7.2"]);
    }

    #[test]
    fn the_bar_is_marked_while_the_module_is_on_and_the_server_allows_it() {
        let mut profile = Profile::default();
        let i = by_id("saturation").unwrap();
        let open = ServerPolicy::default();
        let gate = |server| Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server,
        };
        assert_eq!(
            saturation_style(&profile, &gate(&open)),
            None,
            "off at first"
        );
        profile.state_mut(i).enabled = true;
        let gold = SaturationStyle {
            rim: true,
            held_food: true,
            colour: SATURATION_GOLD,
        };
        assert_eq!(saturation_style(&profile, &gate(&open)), Some(gold));
        // Less debug information does not hide it: the server sends the saturation to
        // be shown or not, and only its policy says not.
        let reduced = Gate {
            reduced_debug_info: true,
            ..gate(&open)
        };
        assert_eq!(saturation_style(&profile, &reduced), Some(gold));
        let strict = ServerPolicy::disabling(&["saturation"]);
        assert_eq!(saturation_style(&profile, &gate(&strict)), None);
        // Both marks off: nothing on the bar, the readout alone.
        let values = &mut profile.state_mut(i).values;
        values[SATURATION_RIM] = 0;
        values[SATURATION_COLOUR] = 0xFF00_FF00;
        assert_eq!(
            saturation_style(&profile, &gate(&open)),
            Some(SaturationStyle {
                rim: false,
                colour: 0xFF00_FF00,
                ..gold
            })
        );
        profile.state_mut(i).values[SATURATION_HELD_FOOD] = 0;
        assert_eq!(saturation_style(&profile, &gate(&open)), None);
    }
}
