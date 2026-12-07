//! The Language screen (vanilla's `LanguageSelectScreen`): the languages the packs in
//! use offer, as glass rows of "name (region)" in the order the game sorts them, the
//! one in use marked; a search above narrows them by name or region, and Done (or
//! Enter, or a double click) puts the one selected in use. Escape leaves it as it was.
//!
//! The screen keeps layout, shaped text, scrolling, selection and focus; the client
//! hands over the languages and applies the choice.

use super::list::ScrollList;
use super::search::SearchField;
use super::{
    Button, ButtonStates, Ease, FAINT, Key, Rect, SOFT, ShapeList, Text, UiScale, WHITE_TEXT,
    draw_button, draw_focus_ring, mix,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

const LIST_WIDTH: f32 = 460.0;
const ROW_H: f32 = 40.0;
const ROW_GAP: f32 = 6.0;
const ROW_RADIUS: f32 = 13.0;
const PAD: f32 = 14.0;
const BUTTON_W: f32 = 220.0;
const BUTTON_H: f32 = 44.0;
const FOOTER_MARGIN: f32 = 30.0;
const SEARCH_W: f32 = 340.0;
const SEARCH_H: f32 = 38.0;
const TOP: f32 = 34.0;

const ROW_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.03];
const ROW_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.08];
const ROW_SELECTED: [f32; 4] = [0.80, 0.86, 1.0, 0.14];
const BADGE: [f32; 4] = [0.62, 0.74, 1.0, 0.16];

/// The keys the screen takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageKey {
    /// Escape: leaves without a change.
    Back,
    Up,
    Down,
    /// Tab and Shift+Tab: between the search and Done.
    Next,
    Previous,
    /// Enter: Done.
    Activate,
}

/// What the client is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageEvent {
    /// Put the language selected in use (if there is one, and it is another) and go back.
    Done,
    /// Go back as it was.
    Back,
}

#[derive(Debug, Clone)]
struct Row {
    /// Its place in `all`.
    of: usize,
    text: Text,
    hover: Ease,
    selected: Ease,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct LanguageScreen {
    pub scale: UiScale,
    pub list: ScrollList,
    pub states: ButtonStates,
    /// Every language: its code and how the list names it.
    all: Vec<(String, String)>,
    /// The one in use.
    current: String,
    rows: Vec<Row>,
    search: SearchField,
    /// The search has the keys (else Done has the focus).
    searching: bool,
    done: Button,
    done_label: Text,
    title: Text,
    warning: Text,
    badge: Text,
    nothing: Text,
}

impl LanguageScreen {
    /// `languages`: each language's code and "name (region)", in the list's order;
    /// `current`: the code of the one in use (selected to begin with, in the middle).
    pub fn new(
        scale: UiScale,
        fonts: &Fonts,
        languages: Vec<(String, String)>,
        current: &str,
    ) -> LanguageScreen {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let mut screen = LanguageScreen {
            scale,
            list: ScrollList::new(ROW_H, ROW_GAP),
            states: ButtonStates::new(1),
            all: languages,
            current: current.to_owned(),
            rows: Vec::new(),
            search: SearchField::new(scale, fonts, ""),
            searching: true,
            done: Button {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                label: "Done",
                action: super::Action::Back,
            },
            done_label: blank(),
            title: blank(),
            warning: blank(),
            badge: blank(),
            nothing: blank(),
        };
        screen.layout(scale, fonts);
        screen.filter(fonts);
        let at = screen
            .rows
            .iter()
            .position(|r| screen.all[r.of].0 == current);
        screen.list.select(at);
        // (`centerScrollOn`: the one in use in the middle.)
        if let Some(i) = at {
            let middle = i as f32 * (ROW_H + ROW_GAP) + 0.5 * ROW_H - 0.5 * screen.list.area.h;
            screen.list.scroll_by(middle - screen.list.scroll_target());
            screen.list.update(f32::INFINITY);
        }
        screen
    }

    /// Lays the screen out for `scale`, keeping the search, selection and scrolling.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let cx = 0.5 * scale.width;
        let w = LIST_WIDTH.min(scale.width - 64.0).max(280.0);
        let search_w = SEARCH_W.min(w);
        let search = Rect {
            x: cx - 0.5 * search_w,
            y: TOP + 46.0,
            w: search_w,
            h: SEARCH_H,
        };
        let hint = crate::lang::tr("gui.language.search", "Search...");
        self.search.layout(scale, fonts, search, &hint);
        let y0 = scale.height - FOOTER_MARGIN - BUTTON_H;
        let top = search.y + search.h + 18.0;
        let bottom = y0 - 40.0;
        self.list.set_area(Rect {
            x: cx - 0.5 * w,
            y: top,
            w,
            h: (bottom - top).max(ROW_H),
        });
        self.done.rect = Rect {
            x: cx - 0.5 * BUTTON_W,
            y: y0,
            w: BUTTON_W,
            h: BUTTON_H,
        };
        let s = &scale;
        self.done_label = Text::new(
            fonts,
            &crate::lang::label("Done"),
            s,
            16.0,
            Weight::SEMIBOLD,
            0.01,
        );
        let title = crate::lang::tr("options.language.title", "Language");
        self.title = Text::new(fonts, &title, s, 28.0, Weight::SEMIBOLD, 0.01);
        // (`%%` is how the file writes a percent sign.)
        let warning = crate::lang::tr(
            "options.languageAccuracyWarning",
            "(Language translations may not be 100%% accurate)",
        )
        .replace("%%", "%");
        self.warning = Text::new(fonts, &warning, s, 14.0, Weight::REGULAR, 0.0);
        self.badge = Text::new(fonts, "IN USE", s, 11.0, Weight::EXTRABOLD, 0.08);
        self.nothing = Text::new(fonts, "No language matches", s, 17.0, Weight::SEMIBOLD, 0.0);
        for r in &mut self.rows {
            r.text = Text::new(fonts, &self.all[r.of].1, s, 17.0, Weight::MEDIUM, 0.0);
        }
    }

    /// The rows again, of the languages whose name or region holds the search's words
    /// (`filterEntries`, any case); the selection stays where its language is shown.
    fn filter(&mut self, fonts: &Fonts) {
        let words = self.search.value().to_lowercase();
        let selected = self.selected().map(str::to_owned);
        let old = std::mem::take(&mut self.rows);
        let s = &self.scale;
        self.rows = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, (_, label))| words.is_empty() || label.to_lowercase().contains(&words))
            .map(|(of, (_, label))| {
                let was = old.iter().find(|r| r.of == of);
                Row {
                    of,
                    text: was.map_or_else(
                        || Text::new(fonts, label, s, 17.0, Weight::MEDIUM, 0.0),
                        |r| r.text.clone(),
                    ),
                    hover: was.map_or_else(Ease::default, |r| r.hover),
                    selected: was.map_or_else(Ease::default, |r| r.selected),
                }
            })
            .collect();
        self.list.set_len(self.rows.len());
        let at = selected.and_then(|c| self.rows.iter().position(|r| self.all[r.of].0 == c));
        self.list.select(at);
        self.list.scroll_by(f32::NEG_INFINITY);
        if let Some(i) = at {
            self.list.select(Some(i));
        }
    }

    /// The code of the language selected, if one is.
    pub fn selected(&self) -> Option<&str> {
        let r = self.rows.get(self.list.selected()?)?;
        Some(&self.all[r.of].0)
    }

    /// Whether the keys go to the search (it takes typed text).
    pub fn searching(&self) -> bool {
        self.searching
    }

    /// Typed text, for the search.
    pub fn text_input(&mut self, typed: &str, fonts: &Fonts) {
        if self.searching && self.search.edit(|f| f.insert(typed)) {
            self.search.prepare(fonts);
            self.filter(fonts);
        }
    }

    /// Edits the search (Backspace and the like) while it has the keys.
    pub fn edit_search(&mut self, fonts: &Fonts, edit: impl FnOnce(&mut super::TextField)) {
        if !self.searching {
            return;
        }
        let changed = self.search.edit(edit);
        self.search.prepare(fonts);
        if changed {
            self.filter(fonts);
        }
    }

    /// The wheel turned `notches`.
    pub fn wheel(&mut self, notches: f32) {
        self.list.wheel(notches);
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`).
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        self.list.pointer(at);
        self.states
            .hover(at.and_then(|(x, y)| self.done.rect.contains(x, y).then_some(0)));
    }

    /// The left button went down or up at `(x, y)`, at `time` seconds: a row is
    /// selected, and Done (or a double click on a row) is done.
    pub fn mouse(
        &mut self,
        down: bool,
        x: f32,
        y: f32,
        time: f64,
        fonts: &Fonts,
    ) -> Option<LanguageEvent> {
        let on_done = self.done.rect.contains(x, y).then_some(0);
        if !down {
            return self.states.mouse_up(on_done).map(|_| LanguageEvent::Done);
        }
        self.states.mouse_down(on_done);
        if on_done.is_some() {
            return None;
        }
        if self.search.rect().contains(x, y) {
            self.searching = true;
            if self.search.clear_rect().contains(x, y) && !self.search.value().is_empty() {
                self.search.edit(|f| {
                    f.select_all();
                    f.insert("");
                });
                self.search.prepare(fonts);
                self.filter(fonts);
                return None;
            }
            self.search.place_caret(x, false);
            return None;
        }
        self.list
            .click_row(x, y, time)
            .then_some(LanguageEvent::Done)
    }

    /// A key went down or up.
    pub fn key(&mut self, key: LanguageKey, down: bool) -> Option<LanguageEvent> {
        match key {
            LanguageKey::Back => down.then_some(LanguageEvent::Back),
            LanguageKey::Activate if self.searching => down.then_some(LanguageEvent::Done),
            LanguageKey::Activate => self
                .states
                .key(Key::Activate, down)
                .map(|_| LanguageEvent::Done),
            LanguageKey::Up | LanguageKey::Down if down => {
                self.list
                    .move_selection(if key == LanguageKey::Up { -1 } else { 1 });
                None
            }
            LanguageKey::Next | LanguageKey::Previous if down => {
                self.searching = !self.searching;
                self.states.set_focus((!self.searching).then_some(0), true);
                None
            }
            _ => None,
        }
    }

    /// Advances scrolling, the rows' motion and the caret by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        self.list.update(dt);
        self.search.update(dt);
        for (i, r) in self.rows.iter_mut().enumerate() {
            let lit = f32::from(u8::from(self.list.hovered() == Some(i)));
            r.hover.step(lit, dt, 0.06, 0.15);
            let sel = f32::from(u8::from(self.list.selected() == Some(i)));
            r.selected.step(sel, dt, 0.05, 0.12);
        }
        self.states.update(dt);
    }

    /// Adds the screen's shapes and text.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        let line = |y: f32, h: f32| Rect {
            x: 0.0,
            y,
            w: s.width,
            h,
        };
        if let Some(atlas) = atlas {
            self.title
                .centred(text, atlas, s, line(TOP, 40.0), WHITE_TEXT);
            self.warning
                .centred(text, atlas, s, line(self.done.rect.y - 34.0, 24.0), FAINT);
            if self.rows.is_empty() {
                let mid = self.list.area.y + 0.5 * self.list.area.h;
                self.nothing
                    .centred(text, atlas, s, line(mid - 15.0, 30.0), SOFT);
            }
        }
        self.search
            .draw(shapes, text, atlas, self.searching, 0.0, 0.0);
        let clip = self.list.clip(s, 8.0);
        shapes.set_clip(clip);
        text.set_clip(clip);
        for (i, row) in self.rows.iter().enumerate() {
            let r = self.list.row_rect(i);
            if self.list.shows(r, 8.0) {
                self.draw_row(shapes, text, atlas, row, r);
            }
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
        draw_button(
            shapes,
            text,
            atlas,
            s,
            self.done.rect,
            &self.done_label,
            self.states.look(0),
            self.states.enabled(0),
        );
    }

    fn draw_row(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        row: &Row,
        r: Rect,
    ) {
        let s = &self.scale;
        let tint = mix(
            mix(ROW_TINT, ROW_HOVER, row.hover.value),
            ROW_SELECTED,
            row.selected.value,
        );
        shapes.glass_rect(
            s,
            r,
            ROW_RADIUS,
            tint,
            0.55 + 0.3 * row.hover.value.max(row.selected.value),
        );
        draw_focus_ring(shapes, s, r, ROW_RADIUS, row.selected.value);
        let badge = (self.all[row.of].0 == self.current).then(|| {
            let w = self.badge.width(s) + 18.0;
            Rect {
                x: r.x + r.w - PAD - w,
                y: r.y + 0.5 * (r.h - 22.0),
                w,
                h: 22.0,
            }
        });
        if let Some(b) = badge {
            shapes.rounded(s, b, 11.0, BADGE);
        }
        let Some(atlas) = atlas else { return };
        if let Some(b) = badge {
            self.badge.centred(text, atlas, s, b, [0.86, 0.9, 1.0, 0.9]);
        }
        row.text.centred(text, atlas, s, r, WHITE_TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::WEIGHTS;

    fn languages() -> Vec<(String, String)> {
        [
            ("de_de", "Deutsch (Deutschland)"),
            ("en_gb", "English (United Kingdom)"),
            ("en_us", "English (US)"),
            ("fr_fr", "Fran\u{e7}ais (France)"),
            ("ja_jp", "\u{65e5}\u{672c}\u{8a9e} (\u{65e5}\u{672c})"),
        ]
        .map(|(c, l)| (c.to_owned(), l.to_owned()))
        .to_vec()
    }

    #[test]
    fn the_one_in_use_is_selected_and_the_search_narrows_the_list() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = LanguageScreen::new(UiScale::new(1280, 720), &fonts, languages(), "en_us");
        assert_eq!(screen.selected(), Some("en_us"));
        assert!(screen.searching());
        // By name or region, in any case.
        screen.text_input("ENGLISH", &fonts);
        assert_eq!(screen.list.len(), 2);
        assert_eq!(screen.selected(), Some("en_us"));
        screen.edit_search(&fonts, |f| {
            f.select_all();
            f.insert("france");
        });
        assert_eq!(screen.list.len(), 1);
        assert_eq!(screen.selected(), None);
        screen.key(LanguageKey::Down, true);
        assert_eq!(screen.selected(), Some("fr_fr"));
        assert_eq!(
            screen.key(LanguageKey::Activate, true),
            Some(LanguageEvent::Done)
        );
        assert_eq!(
            screen.key(LanguageKey::Back, true),
            Some(LanguageEvent::Back)
        );
    }

    #[test]
    fn a_double_click_on_a_row_is_done() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = LanguageScreen::new(UiScale::new(1280, 720), &fonts, languages(), "de_de");
        screen.list.update(f32::INFINITY);
        let r = screen.list.row_rect(4);
        let (x, y) = (r.x + 10.0, r.y + 10.0);
        assert_eq!(screen.mouse(true, x, y, 1.0, &fonts), None);
        assert_eq!(screen.selected(), Some("ja_jp"));
        assert_eq!(
            screen.mouse(true, x, y, 1.1, &fonts),
            Some(LanguageEvent::Done)
        );
        // Done itself.
        let d = screen.done.rect;
        screen.mouse(true, d.x + 2.0, d.y + 2.0, 5.0, &fonts);
        assert_eq!(
            screen.mouse(false, d.x + 2.0, d.y + 2.0, 5.0, &fonts),
            Some(LanguageEvent::Done)
        );
    }
}
