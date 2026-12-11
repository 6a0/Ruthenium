//! Names over heads drawn the player's way (Nametags), and the player's own name shown as
//! another (Nick Hider).
//!
//! Neither draws on the HUD ([`HudModule::on_hud`] is false): the client reads
//! [`nametag_style`] and [`nick_hider`] every frame and hands them to the renderer and
//! the session, which change only what is drawn. Names are seen from as far as the game
//! shows them and through walls only where the game shows them so; what the player types
//! and sends, and what a message's signature is checked against, stay as they are. Both
//! are always allowed, and the HUD hidden (F1) does not stop them.

use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, Gate, HudCtx, HudModule, Kind, MODULES, Painter, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

/// The module's place in [`MODULES`] while it acts: on (and allowed), whether or not
/// the HUD is hidden.
fn nametag_active(module: &dyn HudModule, profile: &Profile, gate: &Gate<'_>) -> Option<usize> {
    let i = by_id(module.id())?;
    let gate = Gate {
        hud_hidden: false,
        ..*gate
    };
    hidden(MODULES[i], profile.state(i).enabled, &gate)
        .is_none()
        .then_some(i)
}

/// Setting `i` of `module` in `values`, or its default.
fn nametag_value(module: &dyn HudModule, values: &[usize], i: usize) -> usize {
    let def = module.settings()[i];
    values
        .get(i)
        .copied()
        .filter(|&v| v < def.kind.values())
        .unwrap_or(def.default)
}

/// A slider's value in its own units.
fn nametag_slider(def: &SettingDef, value: usize) -> i32 {
    match def.kind {
        Kind::Slider { min, step, .. } => min + value as i32 * step.max(1),
        _ => 0,
    }
}

const NAMETAG_OWN: usize = 0;
const NAMETAG_BACKGROUND: usize = 1;
const NAMETAG_SHADOW: usize = 2;
const NAMETAG_SIZE: usize = 3;

#[derive(Debug)]
pub(crate) struct Nametags;

impl HudModule for Nametags {
    fn id(&self) -> &'static str {
        "nametags"
    }
    fn name(&self) -> &'static str {
        "Nametags"
    }
    fn about(&self) -> &'static str {
        "Background, shadow and size of names over heads"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Nametag
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 4] = [
            SettingDef::switch(
                "own",
                "Own Nametag",
                "Your name over your head in third person (F5)",
                true,
            ),
            SettingDef {
                key: "background",
                label: "Background",
                detail: "Behind names; the game's is 25%",
                kind: Kind::Slider {
                    min: 0,
                    max: 100,
                    step: 5,
                    suffix: "%",
                },
                default: 5,
            },
            SettingDef::switch(
                "shadow",
                "Text Shadow",
                "Names cast a shadow, as words on the HUD do",
                false,
            ),
            SettingDef {
                key: "size",
                label: "Size",
                detail: "Names drawn larger or smaller",
                kind: Kind::Slider {
                    min: 50,
                    max: 100,
                    step: 10,
                    suffix: "%",
                },
                default: 5,
            },
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// How the Nametags module has names over heads drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NametagStyle {
    /// The player's own name over its head while the camera is not in its eyes.
    pub own: bool,
    /// How much the box behind a name covers, 0 to 1 (the game's: 0.25).
    pub background: f32,
    pub shadow: bool,
    /// How large names are drawn (1: the game's size).
    pub scale: f32,
}

/// What the Nametags module's `values` ask for.
pub fn nametag_style_from(values: &[usize]) -> NametagStyle {
    let settings = Nametags.settings();
    let value = |i| nametag_value(&Nametags, values, i);
    let slider = |i| nametag_slider(&settings[i], value(i)) as f32 / 100.0;
    NametagStyle {
        own: value(NAMETAG_OWN) != 0,
        background: slider(NAMETAG_BACKGROUND),
        shadow: value(NAMETAG_SHADOW) != 0,
        scale: slider(NAMETAG_SIZE),
    }
}

/// How names over heads are drawn while the Nametags module is on; `None` while it is
/// off (the game's names).
pub fn nametag_style(profile: &Profile, gate: &Gate<'_>) -> Option<NametagStyle> {
    let i = nametag_active(&Nametags, profile, gate)?;
    Some(nametag_style_from(&profile.state(i).values))
}

const NICK_NAME: usize = 0;
const NICK_SKIN: usize = 1;
/// The longest name shown in the player's place.
const NICK_MAX: usize = 32;

#[derive(Debug)]
pub(crate) struct NickHider;

impl HudModule for NickHider {
    fn id(&self) -> &'static str {
        "nick_hider"
    }
    fn name(&self) -> &'static str {
        "Nick Hider"
    }
    fn about(&self) -> &'static str {
        "Your name shown as another, to you alone"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::NickHider
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef::text(
                "name",
                "Shown Name",
                "Shown where your name is; what you type and send is not changed",
                "You",
                NICK_MAX,
            ),
            SettingDef::switch(
                "default_skin",
                "Default Skin",
                "Your skin shows as the game's default one for your account",
                false,
            ),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// What Nick Hider shows in the player's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NickHide<'a> {
    /// The name shown where the player's own is.
    pub name: &'a str,
    /// The player's own skin shows as the default skin for its id.
    pub default_skin: bool,
}

/// What Nick Hider shows while it is on; `None` while it is off (the player's own name
/// and skin).
pub fn nick_hider<'a>(profile: &'a Profile, gate: &Gate<'_>) -> Option<NickHide<'a>> {
    let i = nametag_active(&NickHider, profile, gate)?;
    let state = profile.state(i);
    let name = match state.text(NICK_NAME) {
        "" => match NickHider.settings()[NICK_NAME].kind {
            Kind::Text { default, .. } => default,
            _ => "",
        },
        name => name,
    };
    Some(NickHide {
        name,
        default_skin: nametag_value(&NickHider, &state.values, NICK_SKIN) != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Hidden, KeyNames, Policy, ServerPolicy};
    use ruthenium_ui::hud::HudExtras;

    fn gate(server: &ServerPolicy) -> Gate<'_> {
        Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server,
        }
    }

    #[test]
    fn both_are_always_allowed_off_at_first_and_draw_nothing_on_the_hud() {
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        // Even a server that turns them off, the HUD hidden or less debug information:
        // they are the player's own.
        let strict = ServerPolicy::disabling(&["nametags", "nick_hider"]);
        for m in [&Nametags as &dyn HudModule, &NickHider] {
            assert_eq!(m.policy(), Policy::Safe);
            assert!(!m.on_hud() && !m.default_enabled());
            let mut out = HudExtras::new();
            let mut p = Painter {
                measure: &crate::module::tests::Sixes,
                out: &mut out,
                space: false,
            };
            let defaults: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
            assert_eq!(m.draw(&preview, &defaults, &mut p), None);
            assert!(out.is_empty());
            for (k, s) in m.settings().iter().enumerate() {
                assert!(s.default < s.kind.values(), "{}.{}", m.id(), s.key);
                assert!(m.settings()[..k].iter().all(|o| o.key != s.key));
            }
            let all = Gate {
                hud_hidden: true,
                reduced_debug_info: true,
                server: &strict,
            };
            assert_eq!(hidden(m, true, &all), Some(Hidden::HudHidden));
            let i = by_id(m.id()).unwrap();
            let mut p = Profile::default();
            assert!(!p.state(i).enabled);
            assert_eq!(nametag_active(m, &p, &all), None);
            p.state_mut(i).enabled = true;
            assert_eq!(nametag_active(m, &p, &all), Some(i));
        }
        assert_eq!(
            (Nametags.category(), NickHider.category()),
            (Category::View, Category::Interface)
        );
        assert_eq!(
            (Nametags.symbol(), NickHider.symbol()),
            (Symbol::Nametag, Symbol::NickHider)
        );
    }

    #[test]
    fn nametags_start_as_the_games_but_for_the_own_name() {
        let open = ServerPolicy::default();
        let mut p = Profile::default();
        assert_eq!(nametag_style(&p, &gate(&open)), None);
        let i = by_id("nametags").unwrap();
        p.state_mut(i).enabled = true;
        let style = nametag_style(&p, &gate(&open)).unwrap();
        assert_eq!(
            style,
            NametagStyle {
                own: true,
                background: 0.25,
                shadow: false,
                scale: 1.0,
            }
        );
        // Each setting reaches the style; what is out of range is its default.
        p.state_mut(i).values = vec![0, 0, 1, 4];
        assert_eq!(
            nametag_style(&p, &gate(&open)).unwrap(),
            NametagStyle {
                own: false,
                background: 0.0,
                shadow: true,
                scale: 0.9,
            }
        );
        assert_eq!(nametag_style_from(&[1, 20, 0, 0]).background, 1.0);
        assert_eq!(nametag_style_from(&[1, 21, 0, 16]), nametag_style_from(&[]));
        assert_eq!(nametag_style_from(&[1, 3, 0, 0]).scale, 0.5);
        // At most the game's size: a larger one (from before) is the default.
        assert_eq!(nametag_style_from(&[1, 3, 0, 6]).scale, 1.0);
        assert_eq!(nametag_style_from(&[1, 3, 0, 0]).background, 0.15);
    }

    #[test]
    fn nick_hider_shows_the_name_set_and_comes_back_from_the_file() {
        let open = ServerPolicy::default();
        let mut p = Profile::default();
        assert_eq!(nick_hider(&p, &gate(&open)), None);
        let i = by_id("nick_hider").unwrap();
        p.state_mut(i).enabled = true;
        assert_eq!(
            nick_hider(&p, &gate(&open)),
            Some(NickHide {
                name: "You",
                default_skin: false
            })
        );
        p.state_mut(i).texts[NICK_NAME] = "Steve the 2nd".into();
        p.state_mut(i).values[NICK_SKIN] = 1;
        let text = p.to_toml();
        assert!(
            text.contains("name = \"Steve the 2nd\"\ndefault_skin = true\n"),
            "{text}"
        );
        let back = Profile::parse(&text).unwrap();
        assert_eq!(back, p);
        assert_eq!(
            nick_hider(&back, &gate(&open)),
            Some(NickHide {
                name: "Steve the 2nd",
                default_skin: true
            })
        );
        // Nothing (or nothing but spaces and section signs) is the name it starts with;
        // a long one is cut; a section sign and what cannot be typed go.
        for (written, read) in [
            ("\"\"", "You"),
            ("\"  \u{a7}  \"", "You"),
            ("3", "You"),
            ("\"  Nick \"", "Nick"),
            ("\"a\u{a7}cb\\tc\"", "acbc"),
            (
                "\"0123456789012345678901234567890123456789\"",
                "01234567890123456789012345678901",
            ),
        ] {
            let p = Profile::parse(&format!(
                "[hud.nick_hider]\nenabled = true\nname = {written}\n"
            ))
            .unwrap();
            assert_eq!(
                nick_hider(&p, &gate(&open)).unwrap().name,
                read,
                "{written}"
            );
        }
        // A profile whose words were taken away shows the name it starts with.
        p.state_mut(i).texts[NICK_NAME].clear();
        assert_eq!(nick_hider(&p, &gate(&open)).unwrap().name, "You");
    }
}
