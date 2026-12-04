//! The modules that show the player's own hits the server took (its damage events, see
//! `ruthenium_sim::hits`): how many in a row. Nothing here guesses a hit from the
//! player's clicks, or does anything: it only shows what the server said.

use ruthenium_sim::hits::COMBO_TIMEOUTS;
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, SHADOW, line};
use crate::module::{Category, HudCtx, HudModule, Kind, Painter, Policy, SettingDef};
use crate::place::{Anchor, Placement};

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
        const SETTINGS: [SettingDef; LINE_SETTINGS + 3] = [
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

#[cfg(test)]
mod tests {
    use ruthenium_sim::hits::HitLog;
    use ruthenium_ui::hud::HudExtras;

    use super::*;
    use crate::module::{Hits, KeyNames};

    /// What the Combo Counter writes with `values`, or `None` for nothing.
    fn combo_text(cx: &HudCtx<'_>, values: &[usize]) -> Option<String> {
        let mut out = HudExtras::new();
        let mut painter = Painter {
            measure: &crate::module::tests::Sixes,
            out: &mut out,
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
}
