//! The modules that change how the game marks what the player looks at: the crosshair
//! and the outline of the block it is on. Neither draws a part of the HUD of its own:
//! the client reads their settings ([`crosshair_style`], [`block_overlay_style`]) and
//! the game's own crosshair and outline are drawn so, where and when the game draws them.

use ruthenium_ui::hud::{
    CROSSHAIR_MAX_GAP, CROSSHAIR_MAX_LENGTH, CROSSHAIR_MAX_THICKNESS, CrosshairShape,
    CrosshairStyle, IndicatorStyle, crosshair_units,
};
use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, Gate, HudCtx, HudModule, Kind, MODULES, Painter, SettingDef, hidden,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

#[derive(Debug)]
pub(crate) struct Crosshair;

/// Its settings, in order.
const CROSSHAIR_SHAPE: usize = 0;
const CROSSHAIR_GAP: usize = 1;
const CROSSHAIR_LENGTH: usize = 2;
const CROSSHAIR_THICKNESS: usize = 3;
const CROSSHAIR_COLOUR: usize = 4;
const CROSSHAIR_INVERT: usize = 5;
const CROSSHAIR_OUTLINE: usize = 6;
const CROSSHAIR_OUTLINE_COLOUR: usize = 7;
const CROSSHAIR_INDICATOR: usize = 8;

/// The shapes, as the settings name them, and what each is.
const CROSSHAIR_SHAPE_NAMES: &[(&str, &str)] = &[
    ("cross", "Cross"),
    ("dot", "Dot"),
    ("circle", "Circle"),
    ("cross_dot", "Cross and Dot"),
    ("t", "T"),
    ("vanilla", "Vanilla"),
];
const CROSSHAIR_SHAPES: [CrosshairShape; 6] = [
    CrosshairShape::Cross,
    CrosshairShape::Dot,
    CrosshairShape::Circle,
    CrosshairShape::CrossDot,
    CrosshairShape::T,
    CrosshairShape::Sprite,
];

/// A whole number of GUI units from `min` to `max`.
const fn units(min: i32, max: i32) -> Kind {
    Kind::Slider {
        min,
        max,
        step: 1,
        suffix: "",
    }
}

impl HudModule for Crosshair {
    fn id(&self) -> &'static str {
        "crosshair"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Crosshair
    }
    fn name(&self) -> &'static str {
        "Crosshair"
    }
    fn about(&self) -> &'static str {
        "The crosshair in a shape and colour of your own"
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 9] = [
            SettingDef::choice("shape", "Shape", "", CROSSHAIR_SHAPE_NAMES),
            SettingDef {
                key: "gap",
                label: "Gap",
                detail: "Units between the middle and each arm",
                kind: units(0, CROSSHAIR_MAX_GAP),
                default: 0,
            },
            SettingDef {
                key: "length",
                label: "Length",
                detail: "How long each arm is, and the circle's radius",
                kind: units(1, CROSSHAIR_MAX_LENGTH),
                default: 3,
            },
            SettingDef {
                key: "thickness",
                label: "Thickness",
                detail: "How thick the arms and the ring are",
                kind: units(1, CROSSHAIR_MAX_THICKNESS),
                default: 0,
            },
            SettingDef::colour("color", "Colour", "", 0xFFFF_FFFF),
            SettingDef::switch(
                "invert",
                "Invert",
                "Turn what is behind it to its opposite, as the game's crosshair does",
                true,
            ),
            SettingDef::switch(
                "outline",
                "Outline",
                "An edge around it (not around the Vanilla shape)",
                false,
            ),
            SettingDef::colour("outline_color", "Outline Colour", "", 0xFF00_0000),
            SettingDef::choice(
                "attack_indicator",
                "Attack Indicator",
                "Under the crosshair, if the game shows it there",
                &[
                    ("vanilla", "Vanilla"),
                    ("tinted", "In Its Colour"),
                    ("hidden", "Hidden"),
                ],
            ),
        ];
        &SETTINGS
    }
    fn pictures(&self, setting: usize, values: &[usize]) -> Option<Vec<Vec<[i32; 2]>>> {
        (setting == CROSSHAIR_SHAPE).then(|| {
            let style = crosshair_style_of(values);
            CROSSHAIR_SHAPES
                .iter()
                .map(|&shape| crosshair_units(&CrosshairStyle { shape, ..style }))
                .collect()
        })
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// A module's values in `profile` while it shows (`gate` and the player let it).
fn shown<'a>(module: &dyn HudModule, profile: &'a Profile, gate: &Gate<'_>) -> Option<&'a [usize]> {
    let i = MODULES.iter().position(|m| m.id() == module.id())?;
    let state = profile.state(i);
    hidden(module, state.enabled, gate)
        .is_none()
        .then_some(state.values.as_slice())
}

/// How the crosshair is drawn while the Crosshair module is on; `None`: as the game draws
/// it.
pub fn crosshair_style(profile: &Profile, gate: &Gate<'_>) -> Option<CrosshairStyle> {
    shown(&Crosshair, profile, gate).map(crosshair_style_of)
}

/// The crosshair the Crosshair module's `values` make.
fn crosshair_style_of(values: &[usize]) -> CrosshairStyle {
    let value = |i: usize| values.get(i).copied().unwrap_or(0);
    let at = |i: usize, min: i32| min + i32::try_from(value(i)).unwrap_or(0);
    let colour = |i: usize| u32::try_from(value(i)).unwrap_or(u32::MAX);
    CrosshairStyle {
        shape: CROSSHAIR_SHAPES[value(CROSSHAIR_SHAPE).min(CROSSHAIR_SHAPES.len() - 1)],
        gap: at(CROSSHAIR_GAP, 0),
        length: at(CROSSHAIR_LENGTH, 1),
        thickness: at(CROSSHAIR_THICKNESS, 1),
        colour: colour(CROSSHAIR_COLOUR),
        outline: (value(CROSSHAIR_OUTLINE) != 0).then(|| colour(CROSSHAIR_OUTLINE_COLOUR)),
        invert: value(CROSSHAIR_INVERT) != 0,
        indicator: match value(CROSSHAIR_INDICATOR) {
            0 => IndicatorStyle::Vanilla,
            1 => IndicatorStyle::Tinted,
            _ => IndicatorStyle::Hidden,
        },
    }
}

#[derive(Debug)]
pub(crate) struct BlockOverlay;

/// Its settings, in order.
const OVERLAY_OUTLINE: usize = 0;
const OVERLAY_OUTLINE_COLOUR: usize = 1;
const OVERLAY_WIDTH: usize = 2;
const OVERLAY_FILL: usize = 3;
const OVERLAY_FILL_COLOUR: usize = 4;
const OVERLAY_THROUGH: usize = 5;

/// The outline's width, in hundredths of the game's.
const OVERLAY_WIDTHS: Kind = Kind::Slider {
    min: 50,
    max: 400,
    step: 25,
    suffix: "%",
};

impl HudModule for BlockOverlay {
    fn id(&self) -> &'static str {
        "block_overlay"
    }
    fn category(&self) -> Category {
        Category::View
    }
    fn symbol(&self) -> Symbol {
        Symbol::Outline
    }
    fn name(&self) -> &'static str {
        "Block Overlay"
    }
    fn about(&self) -> &'static str {
        "The outline of the block you look at, in a colour and width of your own, filled"
    }
    fn on_hud(&self) -> bool {
        false
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 6] = [
            SettingDef::switch("outline", "Outline", "The edges of the block's shape", true),
            // The game's: black, two fifths opaque (LevelRenderer.java:1077).
            SettingDef::colour("outline_color", "Outline Colour", "", 0x6600_0000),
            SettingDef {
                key: "width",
                label: "Width",
                detail: "As wide as the game's outline, or wider or narrower",
                kind: OVERLAY_WIDTHS,
                default: 2,
            },
            SettingDef::switch("fill", "Fill", "The block's faces, tinted", true),
            SettingDef::colour("fill_color", "Fill Colour", "", 0x33FF_FFFF),
            SettingDef::switch(
                "through",
                "Through Blocks",
                "Its edges and faces show where other blocks are in front of them",
                false,
            ),
        ];
        &SETTINGS
    }
    fn draw(&self, _: &HudCtx<'_>, _: &[usize], _: &mut Painter<'_>) -> Option<[f32; 2]> {
        None
    }
}

/// How the outline of the block looked at is drawn while the Block Overlay module is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayStyle {
    /// The edges' colour (`0xAARRGGBB`), if they are drawn.
    pub outline: Option<u32>,
    /// The edges' width as a share of the game's.
    pub width: f32,
    /// The faces' colour, if they are drawn.
    pub fill: Option<u32>,
    /// Drawn over what is in front of it.
    pub through: bool,
}

/// How the outline is drawn while the Block Overlay module is on; `None`: as the game
/// draws it.
pub fn block_overlay_style(profile: &Profile, gate: &Gate<'_>) -> Option<OverlayStyle> {
    let values = shown(&BlockOverlay, profile, gate)?;
    let value = |i: usize| values.get(i).copied().unwrap_or(0);
    let colour =
        |on: usize, i: usize| (value(on) != 0).then(|| u32::try_from(value(i)).unwrap_or(u32::MAX));
    let Kind::Slider { min, step, .. } = OVERLAY_WIDTHS else {
        unreachable!("a slider")
    };
    let percent = min + step * i32::try_from(value(OVERLAY_WIDTH)).unwrap_or(0);
    Some(OverlayStyle {
        outline: colour(OVERLAY_OUTLINE, OVERLAY_OUTLINE_COLOUR),
        width: percent as f32 / 100.0,
        fill: colour(OVERLAY_FILL, OVERLAY_FILL_COLOUR),
        through: value(OVERLAY_THROUGH) != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{KeyNames, ServerPolicy, by_id};
    use ruthenium_ui::hud::HudExtras;

    fn gate(server: &ServerPolicy) -> Gate<'_> {
        Gate {
            hud_hidden: false,
            reduced_debug_info: true,
            server,
        }
    }

    #[test]
    fn the_crosshair_starts_as_the_games_and_takes_its_settings() {
        let server = ServerPolicy::disabling(&["crosshair"]);
        let mut p = Profile::default();
        // Off: the game's own.
        assert_eq!(crosshair_style(&p, &gate(&server)), None);
        let i = by_id("crosshair").unwrap();
        p.state_mut(i).enabled = true;
        // On, as it starts: the game's picture's shape, white, inverting; no server
        // turns it off and less debug information does not hide it.
        assert_eq!(
            crosshair_style(&p, &gate(&server)),
            Some(CrosshairStyle::default())
        );
        p.state_mut(i).values = vec![3, 10, 14, 4, 0x80CF_2846, 0, 1, 0xFF11_2233, 1];
        assert_eq!(
            crosshair_style(&p, &gate(&server)),
            Some(CrosshairStyle {
                shape: CrosshairShape::CrossDot,
                gap: CROSSHAIR_MAX_GAP,
                length: CROSSHAIR_MAX_LENGTH,
                thickness: CROSSHAIR_MAX_THICKNESS,
                colour: 0x80CF_2846,
                outline: Some(0xFF11_2233),
                invert: false,
                indicator: IndicatorStyle::Tinted,
            })
        );
        p.state_mut(i).values[CROSSHAIR_SHAPE] = 5;
        p.state_mut(i).values[CROSSHAIR_INDICATOR] = 2;
        let style = crosshair_style(&p, &gate(&server)).unwrap();
        assert_eq!(
            (style.shape, style.indicator),
            (CrosshairShape::Sprite, IndicatorStyle::Hidden)
        );
        // Hidden with the HUD.
        let f1 = Gate {
            hud_hidden: true,
            ..gate(&server)
        };
        assert_eq!(crosshair_style(&p, &f1), None);
    }

    /// Its Shape is pictured, the game's own as the default arms; nothing else is.
    #[test]
    fn the_crosshairs_shapes_are_pictured_as_set() {
        let values: Vec<usize> = Crosshair.settings().iter().map(|s| s.default).collect();
        let pictures = Crosshair.pictures(CROSSHAIR_SHAPE, &values).unwrap();
        assert_eq!(pictures.len(), CROSSHAIR_SHAPE_NAMES.len());
        assert_eq!(pictures[0], crosshair_units(&CrosshairStyle::default()));
        assert_eq!(pictures[5], pictures[0], "the game's picture's shape");
        assert_eq!(pictures[1].len(), 1, "the dot");
        assert!(Crosshair.pictures(CROSSHAIR_GAP, &values).is_none());
    }

    #[test]
    fn the_overlay_starts_as_the_games_outline_with_its_faces_tinted() {
        let server = ServerPolicy::disabling(&["block_overlay"]);
        let mut p = Profile::default();
        assert_eq!(block_overlay_style(&p, &gate(&server)), None);
        let i = by_id("block_overlay").unwrap();
        p.state_mut(i).enabled = true;
        assert_eq!(
            block_overlay_style(&p, &gate(&server)),
            Some(OverlayStyle {
                outline: Some(0x6600_0000),
                width: 1.0,
                fill: Some(0x33FF_FFFF),
                through: false,
            })
        );
        p.state_mut(i).values = vec![0, 0xFFFF_0000, 14, 0, 0x8000_FF00, 1];
        assert_eq!(
            block_overlay_style(&p, &gate(&server)),
            Some(OverlayStyle {
                outline: None,
                width: 4.0,
                fill: None,
                through: true,
            })
        );
        p.state_mut(i).values = vec![1, 0xFFFF_0000, 0, 1, 0x8000_FF00, 0];
        let style = block_overlay_style(&p, &gate(&server)).unwrap();
        assert_eq!(
            (style.outline, style.width, style.fill),
            (Some(0xFFFF_0000), 0.5, Some(0x8000_FF00))
        );
    }

    #[test]
    fn their_settings_come_back_from_the_file() {
        let mut p = Profile::default();
        let (c, o) = (by_id("crosshair").unwrap(), by_id("block_overlay").unwrap());
        p.state_mut(c).enabled = true;
        p.state_mut(c).values = vec![2, 3, 7, 2, 0x80CF_2846, 0, 1, 0xFF00_0000, 1];
        p.state_mut(o).enabled = true;
        p.state_mut(o).values = vec![1, 0xFFFF_A05A, 6, 1, 0x4000_0000, 1];
        let text = p.to_toml();
        assert_eq!(Profile::parse(&text), Ok(p), "{text}");
        assert!(
            text.contains(
                "shape = \"circle\"\ngap = 3\nlength = 8\nthickness = 3\ncolor = \"#80CF2846\"\n\
                 invert = false\noutline = true\noutline_color = \"#000000\"\n\
                 attack_indicator = \"tinted\"\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "outline = true\noutline_color = \"#FFA05A\"\nwidth = 200\nfill = true\n\
                 fill_color = \"#40000000\"\nthrough = true\n"
            ),
            "{text}"
        );
        // A width that is no step of the slider's is taken down to one; one beyond it,
        // and a colour that is none, take their defaults. (A colour's old name, such as
        // "white", is a colour: see profile.rs.)
        let p = Profile::parse(
            "[hud.block_overlay]\nwidth = 130\nfill_color = \"pale\"\n\
             [hud.crosshair]\ngap = 11\n",
        )
        .unwrap();
        assert_eq!(p.state(o).values[OVERLAY_WIDTH], 3);
        assert_eq!(p.state(o).values[OVERLAY_FILL_COLOUR], 0x33FF_FFFF);
        assert_eq!(p.state(c).values[CROSSHAIR_GAP], 0);
    }

    #[test]
    fn neither_draws_a_part_of_the_hud() {
        let names = KeyNames::default();
        let preview = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        for m in [&Crosshair as &dyn HudModule, &BlockOverlay] {
            assert!(!m.on_hud(), "{}", m.id());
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
