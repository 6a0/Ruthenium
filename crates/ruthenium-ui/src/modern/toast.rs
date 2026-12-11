//! The system toasts (`SystemToast`, kept by [`crate::hud::toast::ToastManager`]) as
//! glass slabs: vanilla's places and sizes in GUI units (down the right edge in slots of
//! [`TOAST_HEIGHT`], as wide as the widest line, `SystemToast.height`'s lines), so they
//! stack with the advancement toasts; Ruthenium's look, sliding in and out as the others
//! do and fading as they slide. They need nothing of the game's pictures, so they show on
//! the menus before a world's are loaded, and when they failed to load.

use super::{Rect, ShapeList, UiScale};
use crate::hud::toast::{ShownSystemToast, SystemText, TOAST_HEIGHT, TOAST_SLOTS};
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};

/// Sizes in GUI units: the title's and the message's text, the width the lines wrap at
/// (`SystemToast.MAX_LINE_SIZE`), the pitch of the lines (`LINE_SPACING`), the least
/// width of the text (vanilla's 160), the padding either side of it.
const TITLE_SIZE: f32 = 9.0;
const MESSAGE_SIZE: f32 = 8.5;
const WRAP: f32 = 200.0;
const LINE: f32 = 12.0;
const MIN_TEXT: f32 = 160.0;
const PAD: f32 = 10.0;
/// The slab's gap from the screen's right edge and inside its slots, and its corners.
const EDGE: f32 = 3.0;
const INSET: f32 = 2.0;
const RADIUS: f32 = 5.0;

const GLASS: [f32; 4] = [0.06, 0.07, 0.12, 0.78];
const TITLE: [f32; 4] = [1.0, 1.0, 1.0, 0.95];
const MESSAGE: [f32; 4] = [0.85, 0.87, 1.0, 0.8];

fn style(size: f32, weight: Weight, gui: f32) -> TextStyle {
    TextStyle {
        size: size * gui,
        weight,
        tracking: 0.0,
    }
}

/// A system toast laid out at a GUI scale: its lines, and its size in GUI units.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemToastLayout {
    pub title: Vec<String>,
    pub message: Vec<String>,
    pub width: f32,
    pub height: f32,
}

impl SystemToastLayout {
    /// `SystemToast.update` and `recalculateWidth`: the lines wrapped at 200 units, the
    /// width the widest (at least 160) and the padding, the height `height()`'s.
    pub fn new(fonts: &Fonts, text: &SystemText, gui: f32) -> SystemToastLayout {
        let title_style = style(TITLE_SIZE, Weight::SEMIBOLD, gui);
        let message_style = style(MESSAGE_SIZE, Weight::REGULAR, gui);
        let title = super::form::wrap_to(fonts, &text.title, title_style, WRAP * gui);
        let message = text.message.as_deref().map_or_else(Vec::new, |m| {
            super::form::wrap_to(fonts, m, message_style, WRAP * gui)
        });
        let widest = title
            .iter()
            .map(|l| fonts.shape(l, title_style).width)
            .chain(message.iter().map(|l| fonts.shape(l, message_style).width))
            .fold(0.0, f32::max)
            / gui;
        let height =
            20.0 + (title.len().max(1) - 1) as f32 * LINE + message.len().max(1) as f32 * LINE;
        SystemToastLayout {
            title,
            message,
            width: widest.max(MIN_TEXT) + 2.0 * PAD,
            height,
        }
    }

    /// `occcupiedSlotCount`: the slots its height takes.
    pub fn slots(&self) -> usize {
        ((self.height / TOAST_HEIGHT as f32).ceil() as usize).clamp(1, TOAST_SLOTS)
    }

    /// The slab on a screen `screen_px` pixels wide, `portion` of it in view, its top
    /// slot at `slot`: in pixels.
    pub fn slab(&self, gui: f32, screen_px: f32, slot: usize, portion: f32) -> [f32; 4] {
        let top = slot as f32 * TOAST_HEIGHT as f32 + INSET;
        [
            screen_px - (self.width + EDGE) * gui * portion,
            top * gui,
            self.width * gui,
            (self.height - 2.0 * INSET) * gui,
        ]
    }
}

/// How many slots a system toast takes, laid out at `gui`.
pub fn system_toast_slots(fonts: &Fonts, text: &SystemText, gui: f32) -> usize {
    SystemToastLayout::new(fonts, text, gui).slots()
}

/// Draws the system toasts in view at GUI scale `gui` (pixels a GUI unit).
pub fn draw_system_toasts(
    toasts: &[ShownSystemToast<'_>],
    scale: &UiScale,
    gui: f32,
    fonts: &Fonts,
    atlas: &GlyphAtlas,
    shapes: &mut ShapeList,
    text: &mut TextList,
) {
    let screen_px = scale.width * scale.px;
    for t in toasts {
        let portion = t.portion.clamp(0.0, 1.0);
        if portion <= 0.0 {
            continue;
        }
        let layout = SystemToastLayout::new(fonts, t.text, gui);
        let [x, y, w, h] = layout.slab(gui, screen_px, t.slot, portion);
        let fade = |c: [f32; 4]| [c[0], c[1], c[2], c[3] * portion];
        let r = Rect {
            x: x / scale.px,
            y: y / scale.px,
            w: w / scale.px,
            h: h / scale.px,
        };
        shapes.rounded(scale, r, RADIUS * gui / scale.px, fade(GLASS));
        // Baselines from the slab's top: the title's first, the message's under it; a
        // title alone in the middle (`SystemToast.extractRenderState`).
        let tx = x + PAD * gui;
        let title_style = style(TITLE_SIZE, Weight::SEMIBOLD, gui);
        let message_style = style(MESSAGE_SIZE, Weight::REGULAR, gui);
        let first = if layout.message.is_empty() {
            0.5 * h + 3.0 * gui - 0.5 * (layout.title.len().max(1) - 1) as f32 * LINE * gui
        } else {
            11.0 * gui
        };
        for (i, line) in layout.title.iter().enumerate() {
            let shaped = fonts.shape(line, title_style);
            let by = y + first + i as f32 * LINE * gui;
            text.line(atlas, &shaped, tx, by, fade(TITLE));
        }
        let under = layout.title.len() as f32 * LINE * gui;
        for (i, line) in layout.message.iter().enumerate() {
            let shaped = fonts.shape(line, message_style);
            let by = y + first + under - gui + i as f32 * LINE * gui;
            text.line(atlas, &shaped, tx, by, fade(MESSAGE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::WEIGHTS;
    use super::*;

    fn text(title: &str, message: Option<&str>) -> SystemText {
        SystemText {
            title: title.into(),
            message: message.map(Into::into),
        }
    }

    /// Vanilla's sizes: a title and a line, one slot, at least 160 units of text; the
    /// unverified chat warning's message wraps to two lines and takes two slots; lines
    /// wrap at 200 units whatever the scale.
    #[test]
    fn sizes_and_slots_are_vanillas() {
        let fonts = Fonts::new(&WEIGHTS);
        for gui in [1.0, 2.0, 3.0, 4.0] {
            let short = SystemToastLayout::new(&fonts, &text("Failed", Some("x")), gui);
            assert_eq!((short.height, short.slots()), (32.0, 1), "{gui}");
            assert_eq!(short.width, MIN_TEXT + 2.0 * PAD);
            let alone = SystemToastLayout::new(&fonts, &text("Resource reload failed", None), gui);
            assert_eq!((alone.height, alone.slots()), (32.0, 1));
            let warning = SystemToastLayout::new(
                &fonts,
                &text(
                    "Chat messages can't be verified",
                    Some(
                        "Messages sent on this server may be modified and might not reflect \
                         the original message",
                    ),
                ),
                gui,
            );
            assert_eq!(warning.message.len(), 2, "{gui}: {:?}", warning.message);
            assert_eq!((warning.height, warning.slots()), (44.0, 2));
            assert!(
                warning.width <= WRAP + 2.0 * PAD + 0.01,
                "{}",
                warning.width
            );
        }
        // A hostile title is cut into lines and still fits the slots.
        let long = "word ".repeat(400);
        let huge = SystemToastLayout::new(&fonts, &text(&long, Some(&long)), 2.0);
        assert_eq!(huge.slots(), TOAST_SLOTS);
    }

    /// The slab slides in from beyond the right edge to a little inside it, in its slot.
    #[test]
    fn the_slab_slides_from_the_right_edge() {
        let fonts = Fonts::new(&WEIGHTS);
        let l = SystemToastLayout::new(&fonts, &text("Title", Some("Message")), 2.0);
        let [x0, ..] = l.slab(2.0, 1000.0, 0, 0.0);
        assert_eq!(x0, 1000.0);
        let [x, y, w, h] = l.slab(2.0, 1000.0, 1, 1.0);
        assert_eq!(x + w, 1000.0 - EDGE * 2.0);
        assert_eq!((y, h), ((32.0 + INSET) * 2.0, (32.0 - 2.0 * INSET) * 2.0));
    }
}
