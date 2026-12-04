//! First-person overlays (low fire, lowered shields, scaled totem pop) and entity hit
//! colour (custom hurt tint, optionally applied to worn armour).
//!
//! Neither module draws on the HUD ([`HudModule::on_hud`] is `false`): the renderer reads
//! [`overlay_tweaks`] and [`hit_colour_style`] each frame. Hiding the HUD (F1) does not
//! disable them, as they change first-person and entity rendering rather than HUD chrome.

use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, Gate, HudCtx, HudModule, Kind, MODULES, Painter, Policy, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

/// Whether the module `id` acts now: on and allowed, ignoring `hud_hidden` (F1).
fn active(id: &str, profile: &Profile, gate: &Gate<'_>) -> Option<usize> {
    let i = by_id(id)?;
    let gate = Gate {
        hud_hidden: false,
        ..*gate
    };
    hidden(MODULES[i], profile.state(i).enabled, &gate)
        .is_none()
        .then_some(i)
}

/// First-person overlay settings, in order.
const OVERLAY_FIRE_HEIGHT: usize = 0;
const OVERLAY_FIRE_OPACITY: usize = 1;
const OVERLAY_SHIELD_OFFSET: usize = 2;
const OVERLAY_TOTEM_SCALE: usize = 3;

/// Vanilla entity hurt tint in `0xAARRGGBB`: red with alpha 77 (`0x4D`), so
/// `1 - 77/255 = 178/255` matches vanilla's `HURT_KEEPS`.
pub const VANILLA_HIT_COLOUR: u32 = 0x4DFF_0000;

#[derive(Debug)]
pub(crate) struct Overlays;

impl HudModule for Overlays {
    fn id(&self) -> &'static str {
        "overlays"
    }
    fn name(&self) -> &'static str {
        "First-Person Overlays"
    }
    fn about(&self) -> &'static str {
        "Lower fire and shields, and scale down totem pop animations"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Overlays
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
        const SETTINGS: [SettingDef; 4] = [
            SettingDef {
                key: "fire_height",
                label: "Fire Height",
                detail: "Lower values shift the fire overlay down",
                kind: Kind::Slider {
                    min: 0,
                    max: 100,
                    step: 5,
                    suffix: "%",
                },
                default: 20,
            },
            SettingDef {
                key: "fire_opacity",
                label: "Fire Opacity",
                detail: "Strength of the fire overlay; 0% hides it",
                kind: Kind::Slider {
                    min: 0,
                    max: 100,
                    step: 5,
                    suffix: "%",
                },
                default: 18,
            },
            SettingDef {
                key: "shield_offset",
                label: "Lower Shield",
                detail: "How far a held shield is lowered in first person",
                kind: Kind::Slider {
                    min: 0,
                    max: 50,
                    step: 5,
                    suffix: "%",
                },
                default: 0,
            },
            SettingDef {
                key: "totem_scale",
                label: "Totem Pop Scale",
                detail: "Size of the totem activation animation; 0% hides it",
                kind: Kind::Slider {
                    min: 0,
                    max: 100,
                    step: 5,
                    suffix: "%",
                },
                default: 20,
            },
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// First-person overlay adjustments while the First-Person Overlays module is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayTweaks {
    /// First-person fire height fraction (`1.0` = vanilla, `0.0` = lowest).
    pub fire_height: f32,
    /// First-person fire opacity (`0.9` = vanilla, `0.0` = hidden).
    pub fire_opacity: f32,
    /// First-person shield lowering fraction (`0.0` = vanilla, up to `0.5`).
    pub shield_offset: f32,
    /// Totem pop animation scale (`1.0` = vanilla, `0.0` = hidden).
    pub totem_scale: f32,
}

impl Default for OverlayTweaks {
    fn default() -> OverlayTweaks {
        OverlayTweaks {
            fire_height: 1.0,
            fire_opacity: 0.9,
            shield_offset: 0.0,
            totem_scale: 1.0,
        }
    }
}

/// Decodes [`Overlays`] setting values into [`OverlayTweaks`].
pub fn overlay_tweaks_from(values: &[usize]) -> OverlayTweaks {
    let settings = Overlays.settings();
    let value = |k: usize| values.get(k).copied().unwrap_or(settings[k].default);
    let pct = |k: usize, max: usize| (value(k).saturating_mul(5)).min(max) as f32 / 100.0;
    OverlayTweaks {
        fire_height: pct(OVERLAY_FIRE_HEIGHT, 100),
        fire_opacity: pct(OVERLAY_FIRE_OPACITY, 100),
        shield_offset: pct(OVERLAY_SHIELD_OFFSET, 50),
        totem_scale: pct(OVERLAY_TOTEM_SCALE, 100),
    }
}

/// Active first-person overlay tweaks; `None` when the module is off or server-disabled.
pub fn overlay_tweaks(profile: &Profile, gate: &Gate<'_>) -> Option<OverlayTweaks> {
    let i = active("overlays", profile, gate)?;
    Some(overlay_tweaks_from(&profile.state(i).values))
}

/// Hit Colour settings, in order.
const HIT_COLOUR: usize = 0;
const HIT_ARMOUR: usize = 1;

#[derive(Debug)]
pub(crate) struct HitColour;

impl HudModule for HitColour {
    fn id(&self) -> &'static str {
        "hit_colour"
    }
    fn name(&self) -> &'static str {
        "Hit Colour"
    }
    fn about(&self) -> &'static str {
        "Colour entities flash when hurt, optionally tinting armour"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::HitColour
    }
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef::colour(
                "color",
                "Colour",
                "Tint applied when an entity is hurt",
                VANILLA_HIT_COLOUR,
            ),
            SettingDef::switch(
                "armour",
                "Tint Armour",
                "Also flash worn armour when an entity is hurt",
                false,
            ),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// Entity hurt tint configuration while the Hit Colour module is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitColourStyle {
    /// Hurt overlay tint in `0xAARRGGBB`.
    pub colour: u32,
    /// Whether worn armour flashes along with the hurt entity.
    pub armour: bool,
}

impl Default for HitColourStyle {
    fn default() -> HitColourStyle {
        HitColourStyle {
            colour: VANILLA_HIT_COLOUR,
            armour: false,
        }
    }
}

/// Decodes [`HitColour`] setting values into [`HitColourStyle`].
pub fn hit_colour_from(values: &[usize]) -> HitColourStyle {
    let settings = HitColour.settings();
    let value = |k: usize| values.get(k).copied().unwrap_or(settings[k].default);
    HitColourStyle {
        colour: u32::try_from(value(HIT_COLOUR)).unwrap_or(VANILLA_HIT_COLOUR),
        armour: value(HIT_ARMOUR) != 0,
    }
}

/// Active entity hit colour style; `None` when the module is off.
pub fn hit_colour_style(profile: &Profile, gate: &Gate<'_>) -> Option<HitColourStyle> {
    let i = active("hit_colour", profile, gate)?;
    Some(hit_colour_from(&profile.state(i).values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Hidden, KeyNames, ServerPolicy};
    use ruthenium_ui::hud::HudExtras;

    #[test]
    fn overlays_metadata_and_defaults_match_vanilla() {
        assert_eq!(Overlays.id(), "overlays");
        assert_eq!(Overlays.name(), "First-Person Overlays");
        assert_eq!(Overlays.category(), Category::View);
        assert_eq!(Overlays.symbol(), Symbol::Overlays);
        assert_eq!(
            Overlays.policy(),
            Policy::ServerDependent { default_on: true }
        );
        assert!(!Overlays.on_hud());

        let defaults: Vec<usize> = Overlays.settings().iter().map(|s| s.default).collect();
        for s in Overlays.settings() {
            assert!(s.default < s.kind.values(), "{}", s.key);
        }
        assert_eq!(overlay_tweaks_from(&defaults), OverlayTweaks::default());
        assert_eq!(overlay_tweaks_from(&[]), OverlayTweaks::default());

        // Custom values and upper clamping.
        assert_eq!(
            overlay_tweaks_from(&[6, 10, 8, 12]),
            OverlayTweaks {
                fire_height: 0.30,
                fire_opacity: 0.50,
                shield_offset: 0.40,
                totem_scale: 0.60,
            }
        );
        assert_eq!(
            overlay_tweaks_from(&[0, 0, 99, 0]),
            OverlayTweaks {
                fire_height: 0.0,
                fire_opacity: 0.0,
                shield_offset: 0.5,
                totem_scale: 0.0,
            }
        );

        // Server policy can disable Overlays.
        let strict = ServerPolicy {
            disabled: vec!["overlays".into()],
        };
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: true,
            server: &strict,
        };
        assert_eq!(hidden(&Overlays, true, &gate), Some(Hidden::Server));
    }

    #[test]
    fn hit_colour_metadata_and_decoding_match_vanilla() {
        assert_eq!(HitColour.id(), "hit_colour");
        assert_eq!(HitColour.name(), "Hit Colour");
        assert_eq!(HitColour.category(), Category::View);
        assert_eq!(HitColour.symbol(), Symbol::HitColour);
        assert_eq!(HitColour.policy(), Policy::Safe);
        assert!(!HitColour.on_hud());

        let defaults: Vec<usize> = HitColour.settings().iter().map(|s| s.default).collect();
        for s in HitColour.settings() {
            assert!(s.default < s.kind.values(), "{}", s.key);
        }
        assert_eq!(hit_colour_from(&defaults), HitColourStyle::default());
        assert_eq!(hit_colour_from(&[]), HitColourStyle::default());
        assert_eq!(
            hit_colour_from(&[0x8000_FF88, 1]),
            HitColourStyle {
                colour: 0x8000_FF88,
                armour: true,
            }
        );

        // Safe policy cannot be disabled by a server.
        let strict = ServerPolicy {
            disabled: vec!["hit_colour".into()],
        };
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: true,
            server: &strict,
        };
        assert_eq!(hidden(&HitColour, true, &gate), None);
    }

    #[test]
    fn neither_module_draws_on_the_hud() {
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        for m in [&Overlays as &dyn HudModule, &HitColour] {
            let mut out = HudExtras::new();
            let mut painter = Painter {
                measure: &crate::module::tests::Sixes,
                out: &mut out,
            };
            let values: Vec<usize> = m.settings().iter().map(|s| s.default).collect();
            assert_eq!(m.draw(&preview, &values, &mut painter), None);
            assert!(out.is_empty());
        }
    }
}
