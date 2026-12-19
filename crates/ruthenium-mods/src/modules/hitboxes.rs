//! Enhanced F3+B entity hitboxes module.
//!
//! Draws depth-tested bounding boxes, eye height rings and facing vectors for entities in
//! the world. Like vanilla's F3+B debug hitboxes, it is hidden whenever the server enables
//! `reducedDebugInfo` ([`DataReq::WORLD_POSITION`]).

use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, DataReq, Gate, HudCtx, HudModule, Kind, Painter, SettingDef, by_id, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

#[derive(Debug)]
pub(crate) struct Hitboxes;

/// Its settings, in order.
const HITBOX_COLOUR: usize = 0;
const HITBOX_WIDTH: usize = 1;
const HITBOX_EYE_LINE: usize = 2;
const HITBOX_LOOK_VECTOR: usize = 3;
const HITBOX_CATEGORY_COLOURS: usize = 4;
const HITBOX_PLAYER_COLOUR: usize = 5;
const HITBOX_PROJECTILE_COLOUR: usize = 6;
const HITBOX_CRYSTAL_COLOUR: usize = 7;
const HITBOX_ITEM_COLOUR: usize = 8;

/// Line width, in hundredths of the game's base line width (50% to 300% in 25% steps).
const HITBOX_WIDTHS: Kind = Kind::Slider {
    min: 50,
    max: 300,
    step: 25,
    suffix: "%",
};

/// The look vector beside the box, instead of it and of the eye height, or not at all.
/// (A switch until 2026-12-19: `true` and `false` in a profile are its first and last.)
const LOOK_VECTORS: &[(&str, &str)] =
    &[("on", "On"), ("vector_only", "Vector Only"), ("off", "Off")];
const VECTOR_ONLY: usize = 1;
const VECTOR_OFF: usize = 2;

impl HudModule for Hitboxes {
    fn id(&self) -> &'static str {
        "hitboxes"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Hitboxes
    }
    fn name(&self) -> &'static str {
        "Hitboxes"
    }
    fn about(&self) -> &'static str {
        "Entity bounding boxes, eye height and look direction"
    }
    fn requires(&self) -> DataReq {
        DataReq::WORLD_POSITION
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 9] = [
            SettingDef::colour("color", "Box Colour", "", 0xFFFF_FFFF),
            SettingDef {
                key: "width",
                label: "Width",
                detail: "As wide as the game's lines, or wider or narrower",
                kind: HITBOX_WIDTHS,
                default: 2,
            },
            SettingDef::switch(
                "eye_line",
                "Eye Height",
                "Red ring at each living entity's eye level",
                true,
            ),
            SettingDef::choice(
                "look_vector",
                "Look Vector",
                "Blue line showing which way each entity looks, with its box or alone",
                LOOK_VECTORS,
            ),
            SettingDef::switch(
                "category_colors",
                "Category Colours",
                "Distinct colours for players, projectiles, crystals and items",
                false,
            ),
            SettingDef::colour("player_color", "Player Colour", "", 0xFF55_FF55),
            SettingDef::colour("projectile_color", "Projectile Colour", "", 0xFFFF_AA00),
            SettingDef::colour("crystal_color", "Crystal Colour", "", 0xFFFF_55FF),
            SettingDef::colour("item_color", "Item Colour", "", 0xFF55_FFFF),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// How entity hitboxes are drawn while the Hitboxes module is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitboxStyle {
    /// The default bounding box colour (`0xAARRGGBB`).
    pub colour: u32,
    /// The line width as a share of the game's base line width.
    pub width: f32,
    /// The bounding boxes.
    pub boxes: bool,
    /// Red ring at each living entity's eye level.
    pub eye_line: bool,
    /// Blue line showing which way each living entity looks.
    pub look_vector: bool,
    /// Distinct colours for players, projectiles, crystals and items.
    pub category_colours: bool,
    /// Colour for players when [`Self::category_colours`] is on (`0xAARRGGBB`).
    pub player_colour: u32,
    /// Colour for projectiles when [`Self::category_colours`] is on (`0xAARRGGBB`).
    pub projectile_colour: u32,
    /// Colour for end crystals when [`Self::category_colours`] is on (`0xAARRGGBB`).
    pub crystal_colour: u32,
    /// Colour for dropped items when [`Self::category_colours`] is on (`0xAARRGGBB`).
    pub item_colour: u32,
}

/// Decodes a [`HitboxStyle`] from the module's setting values.
pub fn hitbox_style_from(values: &[usize]) -> HitboxStyle {
    let settings = Hitboxes.settings();
    let value = |i: usize| values.get(i).copied().unwrap_or(settings[i].default);
    let colour = |i: usize| u32::try_from(value(i)).unwrap_or(u32::MAX);
    let Kind::Slider { min, max, step, .. } = HITBOX_WIDTHS else {
        unreachable!("a slider")
    };
    let steps = i32::try_from(value(HITBOX_WIDTH)).unwrap_or(0);
    let percent = (min + step.saturating_mul(steps)).clamp(min, max);
    let vector = value(HITBOX_LOOK_VECTOR);
    HitboxStyle {
        colour: colour(HITBOX_COLOUR),
        width: percent as f32 / 100.0,
        boxes: vector != VECTOR_ONLY,
        eye_line: value(HITBOX_EYE_LINE) != 0 && vector != VECTOR_ONLY,
        look_vector: vector != VECTOR_OFF,
        category_colours: value(HITBOX_CATEGORY_COLOURS) != 0,
        player_colour: colour(HITBOX_PLAYER_COLOUR),
        projectile_colour: colour(HITBOX_PROJECTILE_COLOUR),
        crystal_colour: colour(HITBOX_CRYSTAL_COLOUR),
        item_colour: colour(HITBOX_ITEM_COLOUR),
    }
}

/// How entity hitboxes are drawn while the Hitboxes module is on; `None` while off or
/// hidden by `reducedDebugInfo`.
///
/// Like other in-world view modules, hiding the HUD (F1) does not hide entity hitboxes,
/// while `reducedDebugInfo` strictly hides them via [`DataReq::WORLD_POSITION`].
pub fn hitbox_style(profile: &Profile, gate: &Gate<'_>) -> Option<HitboxStyle> {
    let i = by_id(Hitboxes.id())?;
    let state = profile.state(i);
    let world_gate = Gate {
        hud_hidden: false,
        ..*gate
    };
    hidden(&Hitboxes, state.enabled, &world_gate)
        .is_none()
        .then(|| hitbox_style_from(&state.values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{Hidden, KeyNames, Policy, ServerPolicy};
    use ruthenium_ui::hud::HudExtras;

    fn defaults() -> Vec<usize> {
        Hitboxes.settings().iter().map(|s| s.default).collect()
    }

    #[test]
    fn hitboxes_metadata_and_settings_are_valid() {
        assert_eq!(Hitboxes.id(), "hitboxes");
        assert_eq!(Hitboxes.name(), "Hitboxes");
        assert_eq!(Hitboxes.category(), Category::View);
        assert_eq!(Hitboxes.symbol(), Symbol::Hitboxes);
        assert_eq!(Hitboxes.policy(), Policy::Safe);
        assert_eq!(Hitboxes.requires(), DataReq::WORLD_POSITION);
        assert!(!Hitboxes.on_hud());
        assert!(!Hitboxes.default_enabled());
        assert_eq!(
            Hitboxes.default_placement(),
            Placement::new(Anchor::Centre, 0.0, 0.0)
        );
        assert_eq!(
            Hitboxes.about(),
            "Entity bounding boxes, eye height and look direction"
        );

        let settings = Hitboxes.settings();
        assert_eq!(settings.len(), 9);
        assert_eq!(settings[HITBOX_WIDTH].kind.values(), 11);
        for (i, s) in settings.iter().enumerate() {
            assert!(s.default < s.kind.values(), "{}.{}", Hitboxes.id(), s.key);
            assert!(
                !["enabled", "place"].contains(&s.key)
                    && settings[..i].iter().all(|o| o.key != s.key),
                "duplicate or reserved key {}",
                s.key
            );
        }

        // Draws nothing on the HUD, even in preview mode.
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        let mut out = HudExtras::new();
        let mut painter = Painter {
            measure: &crate::module::tests::Sixes,
            out: &mut out,
            space: false,
        };
        assert_eq!(Hitboxes.draw(&preview, &defaults(), &mut painter), None);
        assert!(out.is_empty());
    }

    #[test]
    fn hitbox_style_from_reads_defaults_custom_values_and_clamps_width() {
        let default_style = HitboxStyle {
            colour: 0xFFFF_FFFF,
            width: 1.0,
            boxes: true,
            eye_line: true,
            look_vector: true,
            category_colours: false,
            player_colour: 0xFF55_FF55,
            projectile_colour: 0xFFFF_AA00,
            crystal_colour: 0xFFFF_55FF,
            item_colour: 0xFF55_FFFF,
        };
        assert_eq!(hitbox_style_from(&defaults()), default_style);
        assert_eq!(hitbox_style_from(&[]), default_style);

        // Min width (step 0 -> 50%) and all toggles flipped with custom colours.
        let custom = hitbox_style_from(&[
            0xFF11_2233,
            0,
            0,
            VECTOR_OFF,
            1,
            0xFFAA_BBCC,
            0xFF12_3456,
            0xFF65_4321,
            0xFF99_8877,
        ]);
        assert_eq!(
            custom,
            HitboxStyle {
                colour: 0xFF11_2233,
                width: 0.5,
                boxes: true,
                eye_line: false,
                look_vector: false,
                category_colours: true,
                player_colour: 0xFFAA_BBCC,
                projectile_colour: 0xFF12_3456,
                crystal_colour: 0xFF65_4321,
                item_colour: 0xFF99_8877,
            }
        );

        // The vector alone: no box, and no eye height though that is on.
        assert_eq!(
            hitbox_style_from(&[0xFFFF_FFFF, 2, 1, VECTOR_ONLY]),
            HitboxStyle {
                boxes: false,
                eye_line: false,
                ..default_style
            }
        );

        // Max width (step 10 -> 300%) and out-of-range step clamped to 300%.
        assert_eq!(hitbox_style_from(&[0xFFFF_FFFF, 10]).width, 3.0);
        assert_eq!(hitbox_style_from(&[0xFFFF_FFFF, 99]).width, 3.0);
    }

    /// Profiles from when the look vector was a switch keep what they said.
    #[test]
    fn a_switchs_look_vector_is_read_as_on_or_off() {
        let i = by_id("hitboxes").unwrap();
        let read = |value: &str| {
            let file = format!("[hud.hitboxes]\nenabled = true\nlook_vector = {value}\n");
            let profile = Profile::parse(&file).unwrap();
            let again = Profile::parse(&profile.to_toml()).unwrap();
            assert_eq!(again.state(i), profile.state(i));
            assert!(profile.state(i).enabled);
            profile.state(i).values[HITBOX_LOOK_VECTOR]
        };
        assert_eq!(read("true"), 0);
        assert_eq!(read("false"), VECTOR_OFF);
        assert_eq!(read("\"vector_only\""), VECTOR_ONLY);
        assert_eq!(read("\"sideways\""), 0);
    }

    #[test]
    fn hitboxes_respects_reduced_debug_info_and_ignores_hud_hidden() {
        let server = ServerPolicy::disabling(&["hitboxes"]);
        let open = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &server,
        };
        // Safe policy: server disabled list cannot turn it off.
        assert_eq!(hidden(&Hitboxes, false, &open), Some(Hidden::Off));
        assert_eq!(hidden(&Hitboxes, true, &open), None);

        // Reduced debug info strictly hides it via DataReq::WORLD_POSITION.
        let reduced = Gate {
            reduced_debug_info: true,
            ..open
        };
        assert_eq!(
            hidden(&Hitboxes, true, &reduced),
            Some(Hidden::ReducedDebugInfo)
        );

        // If registered in MODULES, verify hitbox_style end-to-end including F1 (hud_hidden).
        if let Some(i) = by_id("hitboxes") {
            let mut profile = Profile::default();
            assert_eq!(hitbox_style(&profile, &open), None);
            profile.state_mut(i).enabled = true;
            assert!(hitbox_style(&profile, &open).is_some());
            let f1 = Gate {
                hud_hidden: true,
                ..open
            };
            assert!(hitbox_style(&profile, &f1).is_some());
            assert_eq!(hitbox_style(&profile, &reduced), None);
        }
    }
}
