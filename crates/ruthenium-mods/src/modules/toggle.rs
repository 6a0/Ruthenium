//! Toggle Status module: shows when Sprint or Sneak is toggled or held, or when flying.

use crate::module::SPACE_STYLE;
use ruthenium_ui::modern::Symbol;

use super::{BACKGROUND, COLOUR, LINE_SETTINGS, SHADOW, line};
use crate::module::{Category, HudCtx, HudModule, Painter, Policy, SettingDef, ToggleState};
use crate::place::{Anchor, Placement};

#[derive(Debug)]
pub(crate) struct ToggleStatus;

/// Its settings past the first three (`BACKGROUND`, `SHADOW`, `COLOUR`), in order.
const TOGGLE_STYLE: usize = LINE_SETTINGS;
const TOGGLE_SPRINT: usize = LINE_SETTINGS + 1;
const TOGGLE_SNEAK: usize = LINE_SETTINGS + 2;
const TOGGLE_HELD: usize = LINE_SETTINGS + 3;
const TOGGLE_FLYING: usize = LINE_SETTINGS + 4;

/// Stand-in shown in the HUD editor when no movement state is active.
const PREVIEW: ToggleState = ToggleState {
    sprint_toggle: true,
    sneak_toggle: false,
    sprint_active: true,
    sneak_active: false,
    sprinting: true,
    sneaking: false,
    flying: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveStatus {
    Flying,
    Sneaking { toggled: bool },
    Sprinting { toggled: bool },
}

fn pick_status(t: ToggleState, values: &[usize]) -> Option<ActiveStatus> {
    let on = |k: usize| values.get(k).is_none_or(|v| *v != 0);
    let show_sprint = on(TOGGLE_SPRINT);
    let show_sneak = on(TOGGLE_SNEAK);
    let show_held = on(TOGGLE_HELD);
    let show_flying = on(TOGGLE_FLYING);

    if show_flying && t.flying {
        return Some(ActiveStatus::Flying);
    }
    if show_sneak && (t.sneaking || t.sneak_active) && (t.sneak_toggle || show_held) {
        return Some(ActiveStatus::Sneaking {
            toggled: t.sneak_toggle,
        });
    }
    if show_sprint && (t.sprinting || t.sprint_active) && (t.sprint_toggle || show_held) {
        return Some(ActiveStatus::Sprinting {
            toggled: t.sprint_toggle,
        });
    }
    None
}

fn format_status(status: ActiveStatus, style: usize) -> &'static str {
    match (status, style) {
        (ActiveStatus::Flying, 0) => "[Flying]",
        (ActiveStatus::Flying, _) => "Flying",
        (ActiveStatus::Sneaking { toggled: true }, 0) => "[Sneaking (Toggled)]",
        (ActiveStatus::Sneaking { toggled: true }, 1) => "Sneaking (Toggled)",
        (ActiveStatus::Sneaking { toggled: false }, 0) => "[Sneaking (Key Held)]",
        (ActiveStatus::Sneaking { toggled: false }, 1) => "Sneaking (Key Held)",
        (ActiveStatus::Sneaking { .. }, _) => "Sneak",
        (ActiveStatus::Sprinting { toggled: true }, 0) => "[Sprinting (Toggled)]",
        (ActiveStatus::Sprinting { toggled: true }, 1) => "Sprinting (Toggled)",
        (ActiveStatus::Sprinting { toggled: false }, 0) => "[Sprinting (Key Held)]",
        (ActiveStatus::Sprinting { toggled: false }, 1) => "Sprinting (Key Held)",
        (ActiveStatus::Sprinting { .. }, _) => "Sprint",
    }
}

impl HudModule for ToggleStatus {
    fn id(&self) -> &'static str {
        "toggle_status"
    }
    fn name(&self) -> &'static str {
        "Toggle Status"
    }
    fn about(&self) -> &'static str {
        "Shows when Sprint or Sneak is toggled or held"
    }
    fn category(&self) -> Category {
        Category::Input
    }
    fn symbol(&self) -> Symbol {
        Symbol::Toggle
    }
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::TopLeft, 4.0, 32.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; LINE_SETTINGS + 5 + 1] = [
            BACKGROUND,
            SHADOW,
            COLOUR,
            SettingDef::choice(
                "style",
                "Style",
                "[Sprinting (Toggled)], Sprinting (Toggled), or Sprint",
                &[
                    ("brackets", "Brackets"),
                    ("plain", "Plain"),
                    ("short", "Compact"),
                ],
            ),
            SettingDef::switch("show_sprint", "Sprint", "Show when sprinting", true),
            SettingDef::switch("show_sneak", "Sneak", "Show when sneaking", true),
            SettingDef::switch(
                "show_held",
                "When Held",
                "Also show while the key is held (not only when toggled)",
                true,
            ),
            SettingDef::switch("show_flying", "Flying", "Show when flying", true),
            SPACE_STYLE,
        ];
        &SETTINGS
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let style = values.get(TOGGLE_STYLE).copied().unwrap_or(0);
        let status = cx
            .toggles
            .and_then(|t| pick_status(t, values))
            .or_else(|| {
                cx.preview.then(|| {
                    pick_status(PREVIEW, values)
                        .unwrap_or(ActiveStatus::Sprinting { toggled: true })
                })
            })?;
        Some(line(p, format_status(status, style), values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::KeyNames;
    use crate::module::tests::Sixes;
    use ruthenium_ui::hud::HudExtras;

    fn defaults() -> Vec<usize> {
        ToggleStatus.settings().iter().map(|s| s.default).collect()
    }

    fn draw_text(cx: &HudCtx<'_>, values: &[usize]) -> Option<String> {
        let mut out = HudExtras::new();
        let size = ToggleStatus.draw(
            cx,
            values,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        size.map(|_| out.texts()[0].text.clone())
    }

    #[test]
    fn metadata_and_defaults() {
        assert_eq!(ToggleStatus.id(), "toggle_status");
        assert_eq!(ToggleStatus.name(), "Toggle Status");
        assert_eq!(ToggleStatus.category(), Category::Input);
        assert_eq!(ToggleStatus.policy(), Policy::Safe);
        assert_eq!(ToggleStatus.symbol(), Symbol::Toggle);
        assert!(!ToggleStatus.default_enabled());
        assert_eq!(
            ToggleStatus.default_placement(),
            Placement::new(Anchor::TopLeft, 4.0, 32.0)
        );
        let defs = defaults();
        assert_eq!(defs, [1, 1, 0xFFFF_FFFF, 0, 1, 1, 1, 1, 1]);
    }

    #[test]
    fn hidden_when_inactive_outside_preview_and_shown_in_preview() {
        let names = KeyNames::default();
        let defs = defaults();
        // No world state, not previewing -> None.
        assert_eq!(draw_text(&HudCtx::empty(&names), &defs), None);
        // Idle world state, not previewing -> None.
        let idle = HudCtx {
            toggles: Some(ToggleState::default()),
            ..HudCtx::empty(&names)
        };
        assert_eq!(draw_text(&idle, &defs), None);
        // Preview without world state -> toggled sprint stand-in.
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        assert_eq!(
            draw_text(&preview, &defs),
            Some("[Sprinting (Toggled)]".into())
        );
        // Preview with idle live state still shows stand-in so the editor box stays draggable.
        let preview_idle = HudCtx {
            preview: true,
            ..idle
        };
        assert_eq!(
            draw_text(&preview_idle, &defs),
            Some("[Sprinting (Toggled)]".into())
        );
    }

    #[test]
    fn priority_flying_over_sneaking_over_sprinting() {
        let names = KeyNames::default();
        let defs = defaults();
        let all = ToggleState {
            sprint_toggle: true,
            sneak_toggle: true,
            sprint_active: true,
            sneak_active: true,
            sprinting: true,
            sneaking: true,
            flying: true,
        };
        let cx = HudCtx {
            toggles: Some(all),
            ..HudCtx::empty(&names)
        };
        assert_eq!(draw_text(&cx, &defs), Some("[Flying]".into()));

        // Disabling Flying falls through to Sneaking.
        let mut no_fly = defs.clone();
        no_fly[TOGGLE_FLYING] = 0;
        assert_eq!(draw_text(&cx, &no_fly), Some("[Sneaking (Toggled)]".into()));

        // Disabling Sneak as well falls through to Sprinting.
        let mut only_sprint = no_fly;
        only_sprint[TOGGLE_SNEAK] = 0;
        assert_eq!(
            draw_text(&cx, &only_sprint),
            Some("[Sprinting (Toggled)]".into())
        );

        // Disabling Sprint too hides it.
        let mut none = only_sprint;
        none[TOGGLE_SPRINT] = 0;
        assert_eq!(draw_text(&cx, &none), None);
    }

    #[test]
    fn styles_and_toggled_vs_held() {
        let names = KeyNames::default();
        let mut v = defaults();

        // Held sprint (not toggle mode).
        let held_sprint = HudCtx {
            toggles: Some(ToggleState {
                sprint_toggle: false,
                sprint_active: true,
                sprinting: true,
                ..ToggleState::default()
            }),
            ..HudCtx::empty(&names)
        };
        v[TOGGLE_STYLE] = 0;
        assert_eq!(
            draw_text(&held_sprint, &v),
            Some("[Sprinting (Key Held)]".into())
        );
        v[TOGGLE_STYLE] = 1;
        assert_eq!(
            draw_text(&held_sprint, &v),
            Some("Sprinting (Key Held)".into())
        );
        v[TOGGLE_STYLE] = 2;
        assert_eq!(draw_text(&held_sprint, &v), Some("Sprint".into()));

        // Turning off show_held hides held sprint, but keeps toggled sprint.
        v[TOGGLE_STYLE] = 0;
        v[TOGGLE_HELD] = 0;
        assert_eq!(draw_text(&held_sprint, &v), None);
        let toggled_sprint = HudCtx {
            toggles: Some(ToggleState {
                sprint_toggle: true,
                sprint_active: true,
                sprinting: false,
                ..ToggleState::default()
            }),
            ..HudCtx::empty(&names)
        };
        assert_eq!(
            draw_text(&toggled_sprint, &v),
            Some("[Sprinting (Toggled)]".into())
        );

        // Held sneak across all 3 styles.
        let held_sneak = HudCtx {
            toggles: Some(ToggleState {
                sneak_toggle: false,
                sneak_active: true,
                sneaking: false,
                ..ToggleState::default()
            }),
            ..HudCtx::empty(&names)
        };
        v[TOGGLE_HELD] = 1;
        v[TOGGLE_STYLE] = 0;
        assert_eq!(
            draw_text(&held_sneak, &v),
            Some("[Sneaking (Key Held)]".into())
        );
        v[TOGGLE_STYLE] = 1;
        assert_eq!(
            draw_text(&held_sneak, &v),
            Some("Sneaking (Key Held)".into())
        );
        v[TOGGLE_STYLE] = 2;
        assert_eq!(draw_text(&held_sneak, &v), Some("Sneak".into()));

        // Flying in plain & short styles.
        let flying = HudCtx {
            toggles: Some(ToggleState {
                flying: true,
                ..ToggleState::default()
            }),
            ..HudCtx::empty(&names)
        };
        v[TOGGLE_STYLE] = 1;
        assert_eq!(draw_text(&flying, &v), Some("Flying".into()));
        v[TOGGLE_STYLE] = 2;
        assert_eq!(draw_text(&flying, &v), Some("Flying".into()));
    }

    #[test]
    fn background_shadow_and_colour_settings_apply() {
        let names = KeyNames::default();
        let cx = HudCtx {
            toggles: Some(ToggleState {
                sprint_toggle: true,
                sprint_active: true,
                sprinting: true,
                ..ToggleState::default()
            }),
            ..HudCtx::empty(&names)
        };
        let mut v = defaults();
        v[0] = 0; // no background
        v[1] = 0; // no shadow
        v[2] = 0xFF55_FF55; // green
        v[TOGGLE_STYLE] = 2; // "Sprint"
        let mut out = HudExtras::new();
        let size = ToggleStatus.draw(
            &cx,
            &v,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        assert_eq!(size, Some([6.0 * 6.0 + 6.0, 12.0]));
        assert!(out.quads().is_empty());
        assert_eq!(out.texts().len(), 1);
        assert_eq!(out.texts()[0].text, "Sprint");
        assert_eq!(out.texts()[0].color, 0xFF55_FF55);
        assert!(!out.texts()[0].shadow);
    }
}
