//! A small menu of actions at the pointer, in the space design: a dark glass card with a
//! row an action, its words on the left and its key, faint, on the right; the row under
//! the pointer or the keys' focus is lit, and a row that can't be done now is faint. The
//! HUD editor's right button (or the menu key) opens one.

use super::{ButtonStates, FAINT, Key, Rect, SOFT, ShapeList, Text, UiScale, WHITE_TEXT, mix};
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

const ROW_H: f32 = 30.0;
const PAD: f32 = 6.0;
/// From a row's sides to its words.
const INSET: f32 = 12.0;
/// At least this much between an action's words and its key.
const KEY_GAP: f32 = 28.0;
const MIN_W: f32 = 170.0;
const RADIUS: f32 = 12.0;
const ROW_RADIUS: f32 = 7.0;
const LABEL_SIZE: f32 = 14.5;
const KEY_SIZE: f32 = 12.5;
/// Darker than the menus' cards: the world behind it is not veiled.
const TINT: [f32; 4] = [0.04, 0.05, 0.10, 0.62];
const LIT: [f32; 4] = [0.85, 0.88, 1.0, 0.14];

/// One action of the menu: its words, its key (empty: none) and whether it can be done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuItem<'a> {
    pub label: &'a str,
    pub key: &'a str,
    pub enabled: bool,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub scale: UiScale,
    rect: Rect,
    rows: Vec<Rect>,
    labels: Vec<Text>,
    keys: Vec<Text>,
    states: ButtonStates,
}

impl ContextMenu {
    /// A menu of `items` with its upper left corner at `at` (UI units), or its right or
    /// lower edge there where the window has no room on that side.
    pub fn new(scale: UiScale, fonts: &Fonts, at: (f32, f32), items: &[MenuItem]) -> ContextMenu {
        let labels: Vec<Text> = items
            .iter()
            .map(|i| Text::new(fonts, i.label, &scale, LABEL_SIZE, Weight::MEDIUM, 0.0))
            .collect();
        let keys: Vec<Text> = items
            .iter()
            .map(|i| Text::new(fonts, i.key, &scale, KEY_SIZE, Weight::MEDIUM, 0.0))
            .collect();
        let widest = |t: &[Text]| t.iter().map(|t| t.width(&scale)).fold(0.0, f32::max);
        let w = (widest(&labels) + KEY_GAP + widest(&keys) + 2.0 * (INSET + PAD)).max(MIN_W);
        let h = 2.0 * PAD + ROW_H * items.len() as f32;
        let place = |at: f32, size: f32, room: f32| {
            let start = if at + size > room { at - size } else { at };
            start.clamp(0.0, (room - size).max(0.0))
        };
        let rect = Rect {
            x: place(at.0, w, scale.width),
            y: place(at.1, h, scale.height),
            w,
            h,
        };
        let rows = (0..items.len())
            .map(|i| Rect {
                x: rect.x + PAD,
                y: rect.y + PAD + i as f32 * ROW_H,
                w: w - 2.0 * PAD,
                h: ROW_H,
            })
            .collect();
        let mut states = ButtonStates::new(items.len());
        for (i, item) in items.iter().enumerate() {
            states.set_enabled(i, item.enabled);
        }
        ContextMenu {
            scale,
            rect,
            rows,
            labels,
            keys,
            states,
        }
    }

    /// Where it is (UI units).
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Where row `i` is.
    pub fn row_rect(&self, i: usize) -> Rect {
        self.rows[i]
    }

    /// Whether `(x, y)` is on it.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        self.rect.contains(x, y)
    }

    /// The row at `(x, y)`.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().position(|r| r.contains(x, y))
    }

    /// The row that has the keys' focus.
    pub fn focused(&self) -> Option<usize> {
        self.states.focused()
    }

    /// Opened by a key: the first row that can be done has the focus, its ring showing.
    pub fn focus_first(&mut self) {
        self.states.set_focus(None, true);
        self.states.key(Key::Next, true);
    }

    /// The pointer is at `at` (UI units; `None`: off the window).
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        self.states.hover(at.and_then(|(x, y)| self.hit(x, y)));
    }

    /// The left button went down at `(x, y)`.
    pub fn mouse_down(&mut self, x: f32, y: f32) {
        self.states.mouse_down(self.hit(x, y));
    }

    /// The left button went up at `(x, y)`: the row it chose, if any.
    pub fn mouse_up(&mut self, x: f32, y: f32) -> Option<usize> {
        self.states.mouse_up(self.hit(x, y))
    }

    /// Up, Down, Tab (`Next`, `Previous`) or Enter (`Activate`): the row chosen, if
    /// any.
    pub fn key(&mut self, key: Key, down: bool) -> Option<usize> {
        self.states.key(key, down)
    }

    pub fn set_reduce_motion(&mut self, on: bool) {
        self.states.set_reduce_motion(on);
    }

    pub fn update(&mut self, dt: f32) {
        self.states.update(dt);
    }

    /// Adds its shapes and, once the glyphs are on the GPU (`atlas`), its words.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        shapes.glass_rect(s, self.rect, RADIUS, TINT, 0.55);
        for (i, r) in self.rows.iter().enumerate() {
            let look = self.states.look(i);
            let lit = look.hover.max(look.focus);
            if lit > 0.0 {
                let mut c = LIT;
                c[3] *= lit;
                c[3] += 0.06 * look.press;
                shapes.rounded(s, *r, ROW_RADIUS, c);
            }
            let Some(atlas) = atlas else { continue };
            let enabled = self.states.enabled(i);
            let colour = if enabled {
                mix(SOFT, WHITE_TEXT, lit)
            } else {
                FAINT
            };
            let words = Rect {
                x: r.x + INSET,
                w: r.w - 2.0 * INSET,
                ..*r
            };
            self.labels[i].left_in(text, atlas, s, words, colour);
            let key = &self.keys[i];
            let kw = key.width(s);
            let at = Rect {
                x: r.x + r.w - INSET - kw,
                w: kw,
                ..*r
            };
            let mut faint = FAINT;
            if !enabled {
                faint[3] *= 0.6;
            }
            key.left_in(text, atlas, s, at, faint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::WEIGHTS;
    use super::*;

    fn items() -> [MenuItem<'static>; 3] {
        [
            MenuItem {
                label: "Hide",
                key: "Space",
                enabled: true,
            },
            MenuItem {
                label: "Settings",
                key: "Enter",
                enabled: false,
            },
            MenuItem {
                label: "Reset",
                key: "R",
                enabled: true,
            },
        ]
    }

    #[test]
    fn the_menu_stands_at_the_pointer_inside_the_window_and_chooses_its_rows() {
        let fonts = Fonts::new(&WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut menu = ContextMenu::new(scale, &fonts, (100.0, 120.0), &items());
        let r = menu.rect();
        assert_eq!((r.x, r.y), (100.0, 120.0));
        assert_eq!(r.h, 2.0 * PAD + 3.0 * ROW_H);
        assert!(r.w >= MIN_W);
        // The words and the keys fit with room between them.
        for (l, k) in menu.labels.iter().zip(&menu.keys) {
            assert!(l.width(&scale) + KEY_GAP + k.width(&scale) + 2.0 * INSET <= r.w - 2.0 * PAD);
        }
        // Near the lower right corner it opens up and to the left of the pointer.
        let corner = ContextMenu::new(
            scale,
            &fonts,
            (scale.width - 5.0, scale.height - 5.0),
            &items(),
        );
        let c = corner.rect();
        assert_eq!(
            (c.x + c.w, c.y + c.h),
            (scale.width - 5.0, scale.height - 5.0)
        );
        // A click on a row chooses it; on the faint one, nothing.
        let rows: Vec<Rect> = (0..3).map(|i| menu.row_rect(i)).collect();
        let row = |i: usize| rows[i];
        let (x, y) = (row(2).x + 4.0, row(2).y + 4.0);
        assert!(menu.covers(x, y) && !menu.covers(r.x - 1.0, y));
        menu.mouse_down(x, y);
        assert_eq!(menu.mouse_up(x, y), Some(2));
        let (x, y) = (row(1).x + 4.0, row(1).y + 4.0);
        menu.mouse_down(x, y);
        assert_eq!(menu.mouse_up(x, y), None);
        // Keys: the first row first, the faint one skipped, Enter chooses.
        menu.focus_first();
        assert_eq!(menu.focused(), Some(0));
        menu.key(Key::Next, true);
        assert_eq!(menu.focused(), Some(2));
        menu.key(Key::Activate, true);
        assert_eq!(menu.key(Key::Activate, false), Some(2));
        // Drawn: the card, and the lit row.
        menu.pointer(Some((row(0).x + 4.0, row(0).y + 4.0)));
        menu.update(1.0);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        menu.draw(&mut shapes, &mut text, None);
        assert!(shapes.shapes()[0].glass);
        assert!(shapes.shapes().len() >= 2);
    }
}
