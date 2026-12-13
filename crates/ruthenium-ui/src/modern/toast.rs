//! The system toasts (`SystemToast`, kept by [`crate::hud::toast::ToastManager`]) as
//! glass slabs: vanilla's places and sizes in GUI units (down the right edge in slots of
//! [`TOAST_HEIGHT`], as wide as the widest line, `SystemToast.height`'s lines), so they
//! stack with the advancement toasts; Ruthenium's look, sliding in and out as the others
//! do and fading as they slide. They need nothing of the game's pictures, so they show on
//! the menus before a world's are loaded, and when they failed to load.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use super::{Rect, ShapeList, UiScale};
use crate::hud::toast::{ShownSystemToast, SystemText, TOAST_HEIGHT, TOAST_SLOTS};
use crate::text::{Fonts, GlyphAtlas, Line, TextList, TextStyle, Weight, fallback};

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
        build_shaped(fonts, text, gui).0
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

/// Wraps and shapes a system toast once for its layout and drawing.
fn build_shaped(
    fonts: &Fonts,
    text: &SystemText,
    gui: f32,
) -> (SystemToastLayout, Vec<Line>, Vec<Line>) {
    let title_style = style(TITLE_SIZE, Weight::SEMIBOLD, gui);
    let message_style = style(MESSAGE_SIZE, Weight::REGULAR, gui);
    let title = super::form::wrap_to(fonts, &text.title, title_style, WRAP * gui);
    let message = text.message.as_deref().map_or_else(Vec::new, |m| {
        super::form::wrap_to(fonts, m, message_style, WRAP * gui)
    });
    let title_shaped: Vec<Line> = title.iter().map(|l| fonts.shape(l, title_style)).collect();
    let message_shaped: Vec<Line> = message
        .iter()
        .map(|l| fonts.shape(l, message_style))
        .collect();
    let widest = title_shaped
        .iter()
        .chain(message_shaped.iter())
        .map(|l| l.width)
        .fold(0.0, f32::max)
        / gui;
    let height =
        20.0 + (title.len().max(1) - 1) as f32 * LINE + message.len().max(1) as f32 * LINE;
    let layout = SystemToastLayout {
        title,
        message,
        width: widest.max(MIN_TEXT) + 2.0 * PAD,
        height,
    };
    (layout, title_shaped, message_shaped)
}

#[derive(Debug)]
struct CachedToast {
    text: SystemText,
    gui_bits: u32,
    layout: SystemToastLayout,
    title: Vec<Line>,
    message: Vec<Line>,
}

/// System toasts laid out and shaped in a frame, kept for the next: a toast's lines are
/// wrapped and shaped when its text or GUI scale changes, not on every frame it shows. An
/// entry is forgotten once a frame goes by without it, and every entry when a fallback
/// font arrives ([`fallback::revision`]).
#[derive(Debug, Default)]
pub struct SystemToastCache {
    frames: RefCell<[Vec<Arc<CachedToast>>; 2]>,
    revision: Cell<u32>,
}

impl SystemToastCache {
    pub fn new() -> SystemToastCache {
        SystemToastCache::default()
    }

    fn get(&self, fonts: &Fonts, text: &SystemText, gui: f32) -> Arc<CachedToast> {
        let mut frames = self.frames.borrow_mut();
        let [now, last] = &mut *frames;
        let revision = fallback::revision();
        if self.revision.replace(revision) != revision {
            now.clear();
            last.clear();
        }
        let gui_bits = gui.to_bits();
        let matches = |c: &Arc<CachedToast>| c.gui_bits == gui_bits && c.text == *text;
        if let Some(found) = now.iter().find(|c| matches(c)) {
            return found.clone();
        }
        let entry = if let Some(i) = last.iter().position(matches) {
            last.swap_remove(i)
        } else {
            let (layout, title, message) = build_shaped(fonts, text, gui);
            Arc::new(CachedToast {
                text: text.clone(),
                gui_bits,
                layout,
                title,
                message,
            })
        };
        now.push(entry.clone());
        entry
    }

    /// How many slots a system toast takes, laid out at `gui` (reusing a cached layout).
    pub fn slots(&self, fonts: &Fonts, text: &SystemText, gui: f32) -> usize {
        self.get(fonts, text, gui).layout.slots()
    }

    /// The frame is over: toasts not asked for in it are forgotten.
    pub fn end_frame(&self) {
        let mut frames = self.frames.borrow_mut();
        let [now, last] = &mut *frames;
        std::mem::swap(now, last);
        now.clear();
    }

    /// How many toast layouts are kept.
    pub fn len(&self) -> usize {
        self.frames.borrow().iter().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// How many slots a system toast takes, laid out at `gui`.
pub fn system_toast_slots(fonts: &Fonts, text: &SystemText, gui: f32) -> usize {
    SystemToastLayout::new(fonts, text, gui).slots()
}

/// Draws the system toasts in view at GUI scale `gui` (pixels a GUI unit), reusing cached
/// layouts and shaped lines from `cache`.
pub fn draw_system_toasts(
    toasts: &[ShownSystemToast<'_>],
    scale: &UiScale,
    gui: f32,
    (fonts, cache): (&Fonts, &SystemToastCache),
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
        let cached = cache.get(fonts, t.text, gui);
        let layout = &cached.layout;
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
        let first = if layout.message.is_empty() {
            0.5 * h + 3.0 * gui - 0.5 * (layout.title.len().max(1) - 1) as f32 * LINE * gui
        } else {
            11.0 * gui
        };
        for (i, shaped) in cached.title.iter().enumerate() {
            let by = y + first + i as f32 * LINE * gui;
            text.line(atlas, shaped, tx, by, fade(TITLE));
        }
        let under = layout.title.len() as f32 * LINE * gui;
        for (i, shaped) in cached.message.iter().enumerate() {
            let by = y + first + under - gui + i as f32 * LINE * gui;
            text.line(atlas, shaped, tx, by, fade(MESSAGE));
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

    /// Cached toast layouts survive across frames while active, share one entry between
    /// slot measurement and drawing, invalidate on text or scale change, and drop once
    /// unused for a frame.
    #[test]
    fn cache_reuses_and_forgets_system_toasts() {
        let fonts = Fonts::new(&WEIGHTS);
        let cache = SystemToastCache::new();
        let warning = text(
            "Chat messages can't be verified",
            Some(
                "Messages sent on this server may be modified and might not reflect \
                 the original message",
            ),
        );
        // Cold lookup during slot measurement, then same-frame reuse.
        assert_eq!(cache.slots(&fonts, &warning, 4.0), 2);
        let first = cache.get(&fonts, &warning, 4.0);
        assert_eq!(cache.len(), 1);
        assert!(Arc::ptr_eq(&first, &cache.get(&fonts, &warning, 4.0)));

        // Across a frame boundary, the entry is promoted from last -> now.
        cache.end_frame();
        let second = cache.get(&fonts, &warning, 4.0);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.len(), 1);

        // A different GUI scale or text gets its own entry.
        let scaled = cache.get(&fonts, &warning, 2.0);
        assert!(!Arc::ptr_eq(&first, &scaled));
        assert_eq!(cache.len(), 2);

        // Two end_frame calls without touching the cache forget everything.
        cache.end_frame();
        cache.end_frame();
        assert!(cache.is_empty());
    }

    /// Drawing a system toast through a warm cache produces the same shapes and glyphs as
    /// drawing it cold.
    #[test]
    fn cached_draw_matches_cold_draw() {
        let fonts = Fonts::new(&WEIGHTS);
        let warning = text(
            "Chat messages can't be verified",
            Some(
                "Messages sent on this server may be modified and might not reflect \
                 the original message",
            ),
        );
        let mut atlas = GlyphAtlas::new(1024);
        atlas.add_text(&fonts, Weight::SEMIBOLD, &warning.title);
        atlas.add_text(&fonts, Weight::REGULAR, warning.message.as_deref().unwrap());
        let scale = UiScale::new(1920, 1080);
        let shown = [ShownSystemToast {
            text: &warning,
            slot: 0,
            portion: 0.75,
        }];
        let cache = SystemToastCache::new();
        let (mut shapes_cold, mut text_cold) = (ShapeList::new(), TextList::new());
        draw_system_toasts(
            &shown,
            &scale,
            4.0,
            (&fonts, &cache),
            &atlas,
            &mut shapes_cold,
            &mut text_cold,
        );
        cache.end_frame();
        let (mut shapes_warm, mut text_warm) = (ShapeList::new(), TextList::new());
        draw_system_toasts(
            &shown,
            &scale,
            4.0,
            (&fonts, &cache),
            &atlas,
            &mut shapes_warm,
            &mut text_warm,
        );
        assert_eq!(shapes_cold.shapes(), shapes_warm.shapes());
        assert_eq!(text_cold.quads(), text_warm.quads());
        assert!(!shapes_cold.shapes().is_empty());
        assert!(!text_cold.quads().is_empty());
    }
}
