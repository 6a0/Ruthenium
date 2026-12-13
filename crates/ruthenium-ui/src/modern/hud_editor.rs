//! The HUD editor's card: two glass pills (Reset All, Done) over three lines saying what
//! the pointer and the keys do, in the middle of the window, where modules are least
//! likely to stand (beside the editor's panel, [`super::HudPanel`], when the middle is
//! under it). The modules, their outlines, the guides and the grid are drawn with the
//! HUD, which stays as sharp as in the world.

use super::{ButtonStates, Rect, SOFT, ShapeList, Text, UiScale, draw_button};
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

const BUTTON_W: f32 = 150.0;
const BUTTON_H: f32 = 40.0;
const GAP: f32 = 12.0;
const PAD: f32 = 18.0;
const RADIUS: f32 = 20.0;
const LABEL_SIZE: f32 = 16.0;
const HINT_SIZE: f32 = 13.0;
/// From one line of the hints to the next.
const LINE: f32 = 20.0;
/// Darker than the menus' cards: the world behind it is not veiled.
const TINT: [f32; 4] = [0.04, 0.05, 0.10, 0.5];

const HINTS: [&str; 3] = [
    "Drag to move    Drag on empty space or Shift+click to select more",
    "Scroll or drag the corner to resize    Right-click for more    Arrows nudge",
    "Tab selects    Enter settings    G grid    H panel    Ctrl+Z undoes    Esc is done",
];

/// The card's pills, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudEditorButton {
    /// Every module back where it stands by default.
    ResetAll,
    Done,
}

const BUTTONS: [(&str, HudEditorButton); 2] = [
    ("Reset All", HudEditorButton::ResetAll),
    ("Done", HudEditorButton::Done),
];

/// See the module docs.
#[derive(Debug, Clone)]
pub struct HudEditorBar {
    pub scale: UiScale,
    pub states: ButtonStates,
    card: Rect,
    buttons: [Rect; 2],
    labels: Vec<Text>,
    hints: Vec<Text>,
    /// What the card keeps clear of, if it can: the panel.
    avoid: Option<Rect>,
}

impl HudEditorBar {
    pub fn new(scale: UiScale, fonts: &Fonts) -> HudEditorBar {
        let mut bar = HudEditorBar {
            scale,
            states: ButtonStates::new(BUTTONS.len()),
            card: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            buttons: [Rect {
                x: 0.0,
                y: 0.0,
                w: BUTTON_W,
                h: BUTTON_H,
            }; 2],
            labels: Vec::new(),
            hints: Vec::new(),
            avoid: None,
        };
        bar.layout(scale, fonts);
        bar
    }

    /// Lays the card out for `scale`, keeping the pills' state.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        self.labels = BUTTONS
            .iter()
            .map(|(label, _)| Text::new(fonts, label, &scale, LABEL_SIZE, Weight::SEMIBOLD, 0.01))
            .collect();
        self.hints = HINTS
            .iter()
            .map(|line| Text::new(fonts, line, &scale, HINT_SIZE, Weight::MEDIUM, 0.0))
            .collect();
        let pills = 2.0 * BUTTON_W + GAP;
        let widest = self
            .hints
            .iter()
            .map(|h| h.width(&scale))
            .fold(pills, f32::max);
        let (w, h) = (
            widest + 2.0 * PAD,
            PAD + BUTTON_H + GAP + LINE * HINTS.len() as f32 + PAD - 6.0,
        );
        let y = (0.5 * scale.height - PAD - 0.5 * BUTTON_H)
            .min(scale.height - h)
            .max(0.0);
        self.card = Rect {
            x: 0.5 * (scale.width - w),
            y,
            w,
            h,
        };
        // Over the panel, it stands in the middle of the room beside it instead.
        if let Some(a) = self.avoid
            && self.card.x < a.x + a.w
            && a.x < self.card.x + w
        {
            let (left, right) = if a.x + 0.5 * a.w < 0.5 * scale.width {
                (a.x + a.w, scale.width)
            } else {
                (0.0, a.x)
            };
            self.card.x = (0.5 * (left + right - w)).clamp(0.0, (scale.width - w).max(0.0));
        }
        let left = self.card.x + 0.5 * (w - pills);
        for (i, r) in self.buttons.iter_mut().enumerate() {
            r.x = left + i as f32 * (BUTTON_W + GAP);
            r.y = self.card.y + PAD;
        }
    }

    /// Keeps the card clear of `avoid` (the panel; `None`: hidden), if the window has
    /// room beside it.
    pub fn avoid(&mut self, avoid: Option<Rect>, fonts: &Fonts) {
        if self.avoid != avoid {
            self.avoid = avoid;
            self.layout(self.scale, fonts);
        }
    }

    /// The pill at `(x, y)` (UI units).
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|r| r.contains(x, y))
    }

    /// Whether `(x, y)` is on the card: a press there is not a module's.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        self.card.contains(x, y)
    }

    /// Where pill `i` is (UI units).
    pub fn button_rect(&self, i: usize) -> Rect {
        self.buttons[i]
    }

    pub fn button(&self, i: usize) -> Option<HudEditorButton> {
        BUTTONS.get(i).map(|b| b.1)
    }

    /// Adds the card's shapes and, once the glyphs are on the GPU (`atlas`), its words.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        shapes.glass_rect(s, self.card, RADIUS, TINT, 0.55);
        for (i, (r, label)) in self.buttons.iter().zip(&self.labels).enumerate() {
            let (look, enabled) = (self.states.look(i), self.states.enabled(i));
            draw_button(shapes, text, atlas, s, *r, label, look, enabled);
        }
        let Some(atlas) = atlas else { return };
        let top = self.card.y + PAD + BUTTON_H + GAP;
        for (i, hint) in self.hints.iter().enumerate() {
            let line = Rect {
                x: self.card.x,
                y: top + i as f32 * LINE,
                w: self.card.w,
                h: LINE,
            };
            hint.centred(text, atlas, s, line, SOFT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::WEIGHTS;
    use super::*;

    #[test]
    fn the_card_stands_in_the_middle_with_its_pills_side_by_side() {
        let fonts = Fonts::new(&WEIGHTS);
        let scale = UiScale::new(1920, 1080);
        let mut bar = HudEditorBar::new(scale, &fonts);
        let c = bar.card;
        let [reset, done] = bar.buttons;
        assert!((c.x + 0.5 * c.w - 0.5 * scale.width).abs() < 1e-3, "{c:?}");
        assert!(
            (0.5 * (reset.x + reset.w + done.x) - 0.5 * scale.width).abs() < 1e-3,
            "{reset:?} {done:?}"
        );
        assert!(
            (reset.y + 0.5 * reset.h - 0.5 * scale.height).abs() < 1e-3,
            "{reset:?}"
        );
        // The hints fit on it, and it on the window.
        for h in &bar.hints {
            assert!(h.width(&scale) + 2.0 * PAD <= c.w + 1e-3);
        }
        assert!(c.w < scale.width && c.h < scale.height);
        assert!(reset.x + reset.w < done.x && reset.y == done.y);
        assert!(c.contains(reset.x, reset.y) && c.contains(done.x + done.w - 1.0, done.y));
        assert_eq!(bar.hit(reset.x + 1.0, reset.y + 1.0), Some(0));
        assert_eq!(bar.hit(done.x + 1.0, done.y + 1.0), Some(1));
        assert_eq!(bar.hit(c.x + 1.0, c.y + c.h - 1.0), None);
        assert!(bar.covers(c.x + 1.0, c.y + c.h - 1.0) && !bar.covers(c.x - 1.0, c.y));
        assert_eq!(bar.button(0), Some(HudEditorButton::ResetAll));
        assert_eq!(bar.button(1), Some(HudEditorButton::Done));
        assert_eq!(bar.button(2), None);
        // A panel under the middle: the card stands in the room beside it, pills and all.
        let panel = Rect {
            x: scale.width - 16.0 - 400.0,
            y: 16.0,
            w: 400.0,
            h: scale.height - 32.0,
        };
        let wide = UiScale::new(1280, 1024);
        bar.layout(wide, &fonts);
        let panel = Rect {
            x: wide.width - 16.0 - 400.0,
            ..panel
        };
        bar.avoid(Some(panel), &fonts);
        let c = bar.card;
        assert!(c.x + c.w <= panel.x + 1e-3, "{c:?} {panel:?}");
        assert!(c.contains(bar.buttons[0].x, bar.buttons[0].y));
        assert!(c.contains(bar.buttons[1].x + bar.buttons[1].w - 1.0, bar.buttons[1].y));
        // On the left, it goes right; on a wide window it stays in the middle.
        bar.avoid(Some(Rect { x: 16.0, ..panel }), &fonts);
        assert!(bar.card.x >= 416.0 - 1e-3, "{:?}", bar.card);
        bar.layout(scale, &fonts);
        assert!((bar.card.x + 0.5 * bar.card.w - 0.5 * scale.width).abs() < 1e-3);
        bar.avoid(None, &fonts);
        // A window lower than the card: it starts at the top.
        bar.layout(UiScale::new(1280, 64), &fonts);
        assert_eq!(bar.card.y, 0.0);
    }
}
