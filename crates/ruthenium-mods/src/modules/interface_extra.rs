//! Action Bar and Titles interface modules: the server's overlay message over the hotbar,
//! and screen titles with subtitles, moved, scaled, or hidden as the player configures them.

use ruthenium_ui::hud::{ActionBarPart, HudParts, PartPlace, TitlePart};
use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, GLYPH_HEIGHT, HudCtx, HudModule, LINE_HEIGHT, Painter, Policy, SettingDef,
};
use crate::place::{Anchor, Placement};

const WHITE: u32 = 0xFFFF_FFFF;
/// `ChatFormatting.GRAY` for the preview subtitle.
const GREY: u32 = 0xFFAA_AAAA;

#[derive(Debug)]
pub(crate) struct ActionBar;

/// Its settings, in order.
const AB_BACKGROUND: usize = 0;
const AB_SHADOW: usize = 1;

/// Its Background's choices: as the game's options have it (`textWithBackdrop`: no
/// ground, or Text Background Opacity's where Text Background is Everywhere), or its own.
const AB_GROUND_CHOICES: &[(&str, &str)] = &[
    ("options", "As Options"),
    ("off", "Off"),
    ("quarter", "25%"),
    ("half", "50%"),
    ("three_quarters", "75%"),
    ("full", "100%"),
];

const AB_GROUNDS: [Option<f32>; 6] = [
    None,
    Some(0.0),
    Some(0.25),
    Some(0.5),
    Some(0.75),
    Some(1.0),
];

const AB_SAMPLE: &str = "Action Bar Message";

impl HudModule for ActionBar {
    fn id(&self) -> &'static str {
        "action_bar"
    }
    fn name(&self) -> &'static str {
        "Action Bar"
    }
    fn about(&self) -> &'static str {
        "Messages over the hotbar where you put them"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::ActionBar
    }
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    fn default_enabled(&self) -> bool {
        true
    }
    /// Matches vanilla `origin = [width / 2, height - 68]`, text at `y - 4`, height 9
    /// (bottom at `height - 63`).
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Bottom, 0.0, -64.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef::choice(
                "background",
                "Background",
                "Optional dark backdrop behind the message",
                AB_GROUND_CHOICES,
            ),
            SettingDef::switch(
                "shadow",
                "Text Shadow",
                "Drop shadow under the action bar text",
                true,
            ),
        ];
        &SETTINGS
    }
    fn interface_hide_part(&self, parts: &mut HudParts) {
        parts.off.action_bar = true;
    }
    fn place_part(
        &self,
        _cx: &HudCtx<'_>,
        values: &[usize],
        place: Option<PartPlace>,
        parts: &mut HudParts,
    ) {
        let ground = values.get(AB_BACKGROUND).copied().unwrap_or(0);
        let shadow = values.get(AB_SHADOW).is_none_or(|v| *v != 0);
        parts.action_bar = Some(ActionBarPart {
            place,
            background: AB_GROUNDS[ground.min(AB_GROUNDS.len() - 1)],
            shadow,
        });
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        if let Some(size) = cx.hud_parts.action_bar {
            return Some(size);
        }
        cx.preview.then(|| action_bar_sketch(values, p))
    }
}

fn action_bar_sketch(values: &[usize], p: &mut Painter<'_>) -> [f32; 2] {
    let ground = values.get(AB_BACKGROUND).copied().unwrap_or(0);
    let bg = AB_GROUNDS[ground.min(AB_GROUNDS.len() - 1)];
    let shadow = values.get(AB_SHADOW).is_none_or(|v| *v != 0);
    let w = p.width(AB_SAMPLE);
    if let Some(k) = bg.filter(|&k| k > 0.0) {
        let size = [w + 6.0, GLYPH_HEIGHT + 4.0];
        let colour = ((k * 255.0) as u32) << 24;
        p.fill(0.0, 0.0, size[0], size[1], colour);
        p.text(format_args!("{AB_SAMPLE}"), 3.0, 2.0, WHITE, shadow);
        size
    } else {
        p.text(format_args!("{AB_SAMPLE}"), 0.0, 0.0, WHITE, shadow);
        [w, LINE_HEIGHT]
    }
}

#[derive(Debug)]
pub(crate) struct Titles;

/// Its settings, in order.
const TITLE_SUBTITLE: usize = 0;
const TITLE_SHADOW: usize = 1;

const TITLE_SAMPLE: &str = "Title";
const SUBTITLE_SAMPLE: &str = "Subtitle";
/// Subtle box behind the preview sketch so the title area is easy to grab in the editor.
const TITLE_PREVIEW_GROUND: u32 = 0x5000_0000;

impl HudModule for Titles {
    fn id(&self) -> &'static str {
        "titles"
    }
    fn name(&self) -> &'static str {
        "Titles"
    }
    fn about(&self) -> &'static str {
        "Screen titles and subtitles where you put them, scaled down or hidden"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::Titles
    }
    fn policy(&self) -> Policy {
        Policy::Safe
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Centre, 0.0, 0.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 2] = [
            SettingDef::switch(
                "subtitle",
                "Subtitle",
                "Show the subtitle under the main title",
                true,
            ),
            SettingDef::switch(
                "shadow",
                "Text Shadow",
                "Drop shadow under title text",
                true,
            ),
        ];
        &SETTINGS
    }
    fn interface_hide_part(&self, parts: &mut HudParts) {
        parts.off.title = true;
    }
    fn place_part(
        &self,
        _cx: &HudCtx<'_>,
        values: &[usize],
        place: Option<PartPlace>,
        parts: &mut HudParts,
    ) {
        let subtitle = values.get(TITLE_SUBTITLE).is_none_or(|v| *v != 0);
        let shadow = values.get(TITLE_SHADOW).is_none_or(|v| *v != 0);
        parts.title = Some(TitlePart {
            place,
            subtitle,
            shadow,
        });
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        if let Some(size) = cx.hud_parts.title {
            return Some(size);
        }
        cx.preview.then(|| titles_sketch(values, p))
    }
}

fn titles_sketch(values: &[usize], p: &mut Painter<'_>) -> [f32; 2] {
    let show_subtitle = values.get(TITLE_SUBTITLE).is_none_or(|v| *v != 0);
    let shadow = values.get(TITLE_SHADOW).is_none_or(|v| *v != 0);
    let title_w = p.width(TITLE_SAMPLE);
    let sub_w = if show_subtitle {
        p.width(SUBTITLE_SAMPLE)
    } else {
        0.0
    };
    let (pad_x, pad_y, gap) = (12.0, 6.0, 3.0);
    let w = title_w.max(sub_w) + 2.0 * pad_x;
    let h = if show_subtitle {
        pad_y + LINE_HEIGHT + gap + GLYPH_HEIGHT + pad_y
    } else {
        pad_y + GLYPH_HEIGHT + pad_y
    };
    p.fill(0.0, 0.0, w, h, TITLE_PREVIEW_GROUND);
    let tx = (0.5 * (w - title_w)).floor();
    p.text(format_args!("{TITLE_SAMPLE}"), tx, pad_y, WHITE, shadow);
    if show_subtitle {
        let sx = (0.5 * (w - sub_w)).floor();
        p.text(
            format_args!("{SUBTITLE_SAMPLE}"),
            sx,
            pad_y + LINE_HEIGHT + gap,
            GREY,
            shadow,
        );
    }
    [w, h]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::KeyNames;
    use crate::module::tests::Sixes;
    use ruthenium_ui::hud::{HudExtras, PartsShown};

    fn defaults(m: &dyn HudModule) -> Vec<usize> {
        m.settings().iter().map(|s| s.default).collect()
    }

    #[test]
    fn action_bar_defaults_hide_place_and_preview() {
        assert_eq!(ActionBar.id(), "action_bar");
        assert_eq!(ActionBar.category(), Category::Interface);
        assert_eq!(ActionBar.policy(), Policy::Safe);
        assert_eq!(ActionBar.symbol(), Symbol::ActionBar);
        assert!(ActionBar.default_enabled());
        assert_eq!(
            ActionBar.default_placement(),
            Placement::new(Anchor::Bottom, 0.0, -64.0)
        );
        let defs = defaults(&ActionBar);
        assert_eq!(defs, [0, 1]);

        let names = KeyNames::default();
        let cx = HudCtx::empty(&names);

        // Hide sets off.action_bar.
        let mut parts = HudParts::default();
        ActionBar.interface_hide_part(&mut parts);
        assert!(parts.off.action_bar);
        assert!(!parts.off.title);

        // place_part with defaults matches vanilla (no background, shadow on).
        let mut parts = HudParts::default();
        ActionBar.place_part(&cx, &defs, None, &mut parts);
        assert_eq!(
            parts.action_bar,
            Some(ActionBarPart {
                place: None,
                background: None,
                shadow: true,
            })
        );

        // place_part with custom placement, 50% background, and no shadow.
        let place = PartPlace {
            unit: [0.5, 0.0],
            offset: [0.0, 12.0],
            scale: 1.5,
        };
        ActionBar.place_part(&cx, &[3, 0], Some(place), &mut parts);
        assert_eq!(
            parts.action_bar,
            Some(ActionBarPart {
                place: Some(place),
                background: Some(0.5),
                shadow: false,
            })
        );

        // Off is no ground even where Text Background is Everywhere; As Options (the
        // default) is the game's.
        ActionBar.place_part(&cx, &[1, 1], None, &mut parts);
        assert_eq!(parts.action_bar.map(|p| p.background), Some(Some(0.0)));
        assert_eq!(AB_GROUND_CHOICES[defs[0]].1, "As Options");

        // Outside preview with no active part: returns None and draws nothing.
        let mut out = HudExtras::new();
        assert_eq!(
            ActionBar.draw(
                &cx,
                &defs,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            ),
            None
        );
        assert!(out.quads().is_empty() && out.texts().is_empty());

        // When HUD reported a shown action bar size, returns it directly without drawing a sketch.
        let live = HudCtx {
            hud_parts: PartsShown {
                action_bar: Some([84.0, 9.0]),
                ..PartsShown::default()
            },
            ..cx
        };
        let mut out = HudExtras::new();
        assert_eq!(
            ActionBar.draw(
                &live,
                &defs,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            ),
            Some([84.0, 9.0])
        );
        assert!(out.quads().is_empty() && out.texts().is_empty());

        // Preview sketch with default settings (no background, shadow on).
        let preview = HudCtx {
            preview: true,
            ..cx
        };
        let mut out = HudExtras::new();
        let size = ActionBar.draw(
            &preview,
            &defs,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        let expected_w = 6.0 * AB_SAMPLE.len() as f32;
        assert_eq!(size, Some([expected_w, LINE_HEIGHT]));
        assert!(out.quads().is_empty());
        assert_eq!(out.texts().len(), 1);
        assert_eq!(out.texts()[0].text, AB_SAMPLE);
        assert!(out.texts()[0].shadow);

        // Preview sketch with 50% background and no shadow.
        let mut out = HudExtras::new();
        let size = ActionBar.draw(
            &preview,
            &[3, 0],
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        assert_eq!(size, Some([expected_w + 6.0, 12.0]));
        assert_eq!(out.quads().len(), 1);
        assert_eq!(out.quads()[0].color, 127 << 24);
        assert_eq!(out.texts().len(), 1);
        assert!(!out.texts()[0].shadow);
    }

    #[test]
    fn titles_defaults_hide_place_and_preview() {
        assert_eq!(Titles.id(), "titles");
        assert_eq!(Titles.category(), Category::Interface);
        assert_eq!(Titles.policy(), Policy::Safe);
        assert_eq!(Titles.symbol(), Symbol::Titles);
        assert!(Titles.default_enabled());
        assert_eq!(
            Titles.default_placement(),
            Placement::new(Anchor::Centre, 0.0, 0.0)
        );
        let defs = defaults(&Titles);
        assert_eq!(defs, [1, 1]);

        let names = KeyNames::default();
        let cx = HudCtx::empty(&names);

        // Hide sets off.title.
        let mut parts = HudParts::default();
        Titles.interface_hide_part(&mut parts);
        assert!(parts.off.title);
        assert!(!parts.off.action_bar);

        // place_part with defaults.
        let mut parts = HudParts::default();
        Titles.place_part(&cx, &defs, None, &mut parts);
        assert_eq!(
            parts.title,
            Some(TitlePart {
                place: None,
                subtitle: true,
                shadow: true,
            })
        );

        // place_part with custom placement, subtitle off, shadow off.
        let place = PartPlace {
            unit: [0.5, 0.5],
            offset: [0.0, -20.0],
            scale: 0.75,
        };
        Titles.place_part(&cx, &[0, 0], Some(place), &mut parts);
        assert_eq!(
            parts.title,
            Some(TitlePart {
                place: Some(place),
                subtitle: false,
                shadow: false,
            })
        );

        // Outside preview with no active title: returns None.
        let mut out = HudExtras::new();
        assert_eq!(
            Titles.draw(
                &cx,
                &defs,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            ),
            None
        );
        assert!(out.quads().is_empty() && out.texts().is_empty());

        // Live title size is returned directly.
        let live = HudCtx {
            hud_parts: PartsShown {
                title: Some([120.0, 68.0]),
                ..PartsShown::default()
            },
            ..cx
        };
        let mut out = HudExtras::new();
        assert_eq!(
            Titles.draw(
                &live,
                &defs,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            ),
            Some([120.0, 68.0])
        );
        assert!(out.quads().is_empty() && out.texts().is_empty());

        // Preview sketch with subtitle on.
        let preview = HudCtx {
            preview: true,
            ..cx
        };
        let mut out = HudExtras::new();
        let size_with_sub = Titles.draw(
            &preview,
            &defs,
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        assert!(size_with_sub.is_some());
        assert_eq!(out.quads().len(), 1);
        let texts: Vec<&str> = out.texts().iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, [TITLE_SAMPLE, SUBTITLE_SAMPLE]);
        assert!(out.texts().iter().all(|t| t.shadow));

        // Preview sketch with subtitle off and shadow off.
        let mut out = HudExtras::new();
        let size_no_sub = Titles.draw(
            &preview,
            &[0, 0],
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        assert!(size_no_sub.unwrap()[1] < size_with_sub.unwrap()[1]);
        assert_eq!(out.texts().len(), 1);
        assert_eq!(out.texts()[0].text, TITLE_SAMPLE);
        assert!(!out.texts()[0].shadow);
    }
}
