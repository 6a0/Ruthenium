//! The Options window (MC Options, and the title screen's Options): a glass window in
//! the middle of the screen, larger than Ruthenium Options' as it is not opened often.
//!
//! Its header has the logo and "Options", a search field in the middle and Done. Under it
//! a rail on the left lists the sections, each with its symbol (see [`Symbol`]), a
//! highlight gliding to the one that shows; the last ones (the packs, online) stand apart
//! under a line. A section's pane can be the owner's to fill (the packs' lists). The pane beside the rail shows the section:
//! its title, then its options as slabs in two columns under their headings (one column
//! in a narrow window), the rows of a [`SettingsScreen`] in its grid. Resting the pointer
//! on an option lifts its name and types the line about it out under it; a slider's
//! value can be typed into its box. Pages glide and fade into each other.
//!
//! What is typed into the search finds options in every section, by their names, the
//! lines about them and their sections' names (see [`super::search`]), the best first:
//! they show in the pane as they do in their sections, each with its section's name
//! after its name. A click on that name, or a double click on an option's words, turns
//! to its section with the option in focus. Ctrl+F goes to the field; Enter or Down goes
//! from it to the first option found; Escape clears it, then leaves it.
//!
//! Page Up and Page Down turn the sections (round from the last to the first), Up, Down
//! and Tab go through the options, Left and Right change the one in focus, Escape is
//! Done. The window keeps no settings: the events are the [`SettingsScreen`]'s, counted
//! over every section as it counts them.

use super::search::{Query, SearchField, Searched};
use super::settings::{CRIMSON, HAIRLINE, ORANGE, smooth};
use super::symbol::Symbol;
use super::{
    ButtonStates, Ease, EditKey, Key, Rect, RowWhen, SectionSpec, SettingSpec, SettingsEvent,
    SettingsScreen, ShapeList, Text, UiScale, WHITE_TEXT, mix,
};
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

const WINDOW_W: f32 = 1340.0;
const WINDOW_H: f32 = 860.0;
/// Between the window and the screen's edges, at least.
const MARGIN: f32 = 24.0;
const WINDOW_RADIUS: f32 = 24.0;
const HEADER_H: f32 = 76.0;
const PAD: f32 = 22.0;
const LOGO: f32 = 34.0;
const BUTTON_H: f32 = 40.0;
const SEARCH_W: f32 = 520.0;
const SEARCH_H: f32 = 42.0;
const SEARCH_HINT: &str = "Search options";
/// The rail: its width (at most), its items and the gap between them, its inset, the
/// symbols, and the room a line between items takes.
const RAIL_W: f32 = 250.0;
const ITEM_H: f32 = 48.0;
const ITEM_GAP: f32 = 2.0;
const RAIL_INSET: f32 = 12.0;
const RAIL_TOP: f32 = 16.0;
const ITEM_SYMBOL: f32 = 26.0;
const RAIL_LINE: f32 = 21.0;
const ITEM_RADIUS: f32 = 12.0;
/// The pane's rows: their inset from its sides and top.
const PANE_INSET: f32 = 30.0;
const PANE_TOP: f32 = 18.0;
/// The highlight's glide and fade.
const GLIDE_TAU: f32 = 0.065;
const SHOW_TAU: f32 = 0.06;
/// Two clicks on one option this close together (seconds) are a double click.
const DOUBLE_CLICK: f32 = 0.4;
/// How much of a section's symbol shows while another section shows.
const SYMBOL_OFF: f32 = 0.62;

const WINDOW_TINT: [f32; 4] = [0.05, 0.06, 0.12, 0.46];
const ITEM_HOVER: [f32; 4] = [1.0, 1.0, 1.0, 0.035];
const HIGHLIGHT: [f32; 4] = [1.0, 1.0, 1.0, 0.12];
const HIGHLIGHT_END: [f32; 4] = [1.0, 1.0, 1.0, 0.07];
const HIGHLIGHT_RING: [f32; 4] = [1.0, 1.0, 1.0, 0.12];
const ITEM_DIM: [f32; 4] = [0.92, 0.91, 0.96, 0.58];

/// What the window shows: the sections (as [`SettingsScreen`] takes them), each one's
/// symbol, and from which section on they stand apart under a line.
#[derive(Debug, Clone)]
pub struct OptionsSpec {
    pub sections: Vec<SectionSpec>,
    pub symbols: Vec<Symbol>,
    pub apart: usize,
}

/// What the search found, shown instead of the section: its own rows, and for each the
/// setting it is.
#[derive(Debug, Clone)]
struct Found {
    screen: SettingsScreen,
    settings: Vec<usize>,
    /// How many of them show, as the line beside the title says.
    matches: usize,
}

impl Found {
    /// How many of the rows show now (see [`OptionsWindow::set_conditions`]).
    fn count(&self) -> usize {
        (0..self.settings.len())
            .filter(|&k| self.screen.row_shown(k))
            .count()
    }

    /// Says beside the title how many show.
    fn title(&mut self, fonts: &Fonts) {
        self.matches = self.count();
        let sub = match self.matches {
            0 => String::new(),
            1 => "1 match".to_owned(),
            n => format!("{n} matches"),
        };
        self.screen.set_title("Search", &sub, fonts);
    }
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct OptionsWindow {
    pub scale: UiScale,
    symbols: Vec<Symbol>,
    apart: usize,
    window: Rect,
    logo: Rect,
    brand: Text,
    done: Rect,
    done_label: Text,
    items: Vec<Rect>,
    names: Vec<Text>,
    line: Option<Rect>,
    pane: Rect,
    /// The rail's items, Done, the search field and its clear button.
    states: ButtonStates,
    search: SearchField,
    /// The search field has the keys.
    searching: bool,
    screen: SettingsScreen,
    /// When settings show: see [`Self::set_conditions`].
    conditions: Vec<RowWhen>,
    found: Option<Found>,
    /// Where the highlight is (its top) and how much of it shows.
    glide: Ease,
    lit: Ease,
    /// The last click on a found option's words: which, and when (`clock`).
    last_click: Option<(usize, f32)>,
    /// The section whose pane the window's owner fills (see [`Self::embedded_area`]).
    embedded: Option<usize>,
    clock: f32,
    still: bool,
}

impl OptionsWindow {
    pub fn new(scale: UiScale, fonts: &Fonts, spec: OptionsSpec) -> OptionsWindow {
        let n = spec.sections.len();
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let none = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        let mut screen = SettingsScreen::framed_paged(scale, fonts, none, spec.sections);
        screen.set_grid(true, fonts);
        screen.set_typed_values(true);
        // (A section without options is the owner's pane: it says nothing.)
        screen.set_nothing("", fonts);
        let mut w = OptionsWindow {
            scale,
            symbols: spec.symbols,
            apart: spec.apart,
            window: none,
            logo: none,
            brand: blank(),
            done: none,
            done_label: blank(),
            items: vec![none; n],
            names: Vec::new(),
            line: None,
            pane: none,
            states: ButtonStates::new(n + 3),
            search: SearchField::new(scale, fonts, SEARCH_HINT),
            searching: false,
            screen,
            conditions: Vec::new(),
            found: None,
            glide: Ease::default(),
            lit: Ease { value: 1.0 },
            last_click: None,
            embedded: None,
            clock: 0.0,
            still: false,
        };
        w.layout(scale, fonts);
        w.glide.value = w.items.first().map_or(0.0, |r| r.y);
        w
    }

    fn done_control(&self) -> usize {
        self.items.len()
    }

    fn search_control(&self) -> usize {
        self.items.len() + 1
    }

    fn clear_control(&self) -> usize {
        self.items.len() + 2
    }

    /// Lays the window out for `scale`, keeping the section, values, focus, scrolling
    /// and the search.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let s = &scale;
        let w = WINDOW_W.min(scale.width - 2.0 * MARGIN).max(1.0);
        let h = WINDOW_H
            .min(scale.height - 2.0 * MARGIN)
            .max(HEADER_H + 1.0);
        let window = Rect {
            x: 0.5 * (scale.width - w),
            y: 0.5 * (scale.height - h),
            w,
            h,
        };
        self.window = window;
        let rail_w = RAIL_W.min(0.3 * w);
        self.logo = Rect {
            x: window.x + PAD,
            y: window.y + 0.5 * (HEADER_H - LOGO),
            w: LOGO,
            h: LOGO,
        };
        let title = crate::lang::tr("options.title", "Options");
        self.brand = Text::new(fonts, &title, s, 19.0, Weight::EXTRABOLD, 0.01);
        self.done_label = Text::new(
            fonts,
            &crate::lang::label("Done"),
            s,
            15.0,
            Weight::SEMIBOLD,
            0.01,
        );
        let done_w = (self.done_label.width(s) + 52.0).max(96.0);
        self.done = Rect {
            x: window.x + w - PAD - done_w,
            y: window.y + 0.5 * (HEADER_H - BUTTON_H),
            w: done_w,
            h: BUTTON_H,
        };
        // The field, in the middle of the header beside the rail.
        let left = window.x + rail_w + 20.0;
        let right = self.done.x - 20.0;
        let field_w = SEARCH_W.min(right - left).max(120.0);
        let field = Rect {
            x: left + 0.5 * (right - left - field_w),
            y: window.y + 0.5 * (HEADER_H - SEARCH_H),
            w: field_w,
            h: SEARCH_H,
        };
        self.search.layout(scale, fonts, field, SEARCH_HINT);
        let body_y = window.y + HEADER_H;
        let mut y = body_y + RAIL_TOP;
        self.line = None;
        for (i, item) in self.items.iter_mut().enumerate() {
            if i == self.apart && i > 0 {
                self.line = Some(Rect {
                    x: window.x + RAIL_INSET + 8.0,
                    y: y + 0.5 * RAIL_LINE - 0.5,
                    w: rail_w - 2.0 * RAIL_INSET - 16.0,
                    h: 1.0,
                });
                y += RAIL_LINE;
            }
            *item = Rect {
                x: window.x + RAIL_INSET,
                y,
                w: rail_w - 2.0 * RAIL_INSET,
                h: ITEM_H,
            };
            y += ITEM_H + ITEM_GAP;
        }
        let sections = &self.screen.sections;
        self.names = sections
            .iter()
            .map(|t| Text::new(fonts, &t.title, s, 15.5, Weight::SEMIBOLD, 0.0))
            .collect();
        self.pane = Rect {
            x: window.x + rail_w,
            y: body_y,
            w: (w - rail_w).max(1.0),
            h: (h - HEADER_H).max(1.0),
        };
        let frame = self.frame();
        self.screen.set_frame(frame);
        self.screen.layout(scale, fonts);
        if let Some(f) = &mut self.found {
            f.screen.set_frame(frame);
            f.screen.layout(scale, fonts);
        }
        self.glide.value = self.items.get(self.screen.page()).map_or(0.0, |r| r.y);
    }

    /// Where the pane's rows scroll.
    fn frame(&self) -> Rect {
        Rect {
            x: self.pane.x + PANE_INSET,
            y: self.pane.y + PANE_TOP,
            w: (self.pane.w - 2.0 * PANE_INSET).max(1.0),
            h: (self.pane.h - PANE_TOP - 6.0).max(1.0),
        }
    }

    /// Section `page`'s pane is filled by the window's owner, not with options (the
    /// Resource Packs' lists): see [`Self::embedded_area`].
    pub fn set_embedded(&mut self, page: Option<usize>) {
        self.embedded = page;
    }

    /// Where the owner draws that section, under its title, while it shows (not while
    /// the search's matches do). Its input goes there too: see [`Self::leave_field`].
    pub fn embedded_area(&self) -> Option<Rect> {
        (self.found.is_none() && self.embedded == Some(self.page())).then(|| self.frame())
    }

    /// The search field lets go of the keys (a click went to the owner's pane).
    pub fn leave_field(&mut self) {
        self.searching = false;
    }

    /// Every option whose words do not fit its row (development checks).
    pub fn cut_off(&self) -> Vec<&str> {
        self.screen.cut_off()
    }

    pub fn sections(&self) -> &[SectionSpec] {
        &self.screen.sections
    }

    /// How many settings it has (counted over every section).
    pub fn len(&self) -> usize {
        self.screen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.screen.is_empty()
    }

    /// Settings that show only while others have some values (see
    /// [`SettingsScreen::set_conditions`]), in their section and where a search finds
    /// them.
    pub fn set_conditions(&mut self, conditions: Vec<RowWhen>) {
        self.conditions = conditions.clone();
        self.screen.set_conditions(conditions);
    }

    /// The rows that show: the search's, or the section's.
    fn shown(&self) -> &SettingsScreen {
        self.found.as_ref().map_or(&self.screen, |f| &f.screen)
    }

    fn shown_mut(&mut self) -> &mut SettingsScreen {
        match &mut self.found {
            Some(f) => &mut f.screen,
            None => &mut self.screen,
        }
    }

    /// A found row's event as the section's rows count them; a value changed there shows
    /// in the section too.
    fn found_event(&mut self, e: SettingsEvent) -> SettingsEvent {
        let Some(f) = &self.found else { return e };
        let at = |k: usize| f.settings.get(k).copied().unwrap_or(k);
        match e {
            SettingsEvent::Changed { setting, value } => {
                let setting = at(setting);
                self.screen.set_value(setting, value);
                SettingsEvent::Changed { setting, value }
            }
            SettingsEvent::Pressed { setting } => SettingsEvent::Pressed {
                setting: at(setting),
            },
            SettingsEvent::Reset { setting } => SettingsEvent::Reset {
                setting: at(setting),
            },
            SettingsEvent::Done => SettingsEvent::Done,
        }
    }

    /// The found rows that are setting `i`.
    fn found_rows(&self, i: usize) -> Vec<usize> {
        self.found.as_ref().map_or(Vec::new(), |f| {
            (0..f.settings.len())
                .filter(|&k| f.settings[k] == i)
                .collect()
        })
    }

    /// The section that shows (its page).
    pub fn page(&self) -> usize {
        self.screen.page()
    }

    /// Turns to section `to`, leaving the search.
    pub fn turn_to(&mut self, to: usize) {
        self.leave_search();
        self.screen.turn_to(to);
    }

    /// Turns `by` sections on, round from the last to the first and back.
    pub fn turn(&mut self, by: isize) {
        let n = self.screen.pages() as isize;
        if n == 0 {
            return;
        }
        let to = (self.page() as isize + by).rem_euclid(n) as usize;
        self.turn_to(to);
    }

    /// Ends the search (its words cleared): the section shows again.
    fn leave_search(&mut self) {
        self.searching = false;
        if self.found.take().is_some() {
            self.screen.fade_in();
        }
        if !self.search.value().is_empty() {
            self.search.edit(|f| {
                f.select_all();
                f.insert("");
            });
        }
    }

    /// The setting with the focus.
    pub fn focused(&self) -> Option<usize> {
        match &self.found {
            Some(f) => f.screen.focused().and_then(|k| f.settings.get(k).copied()),
            None => self.screen.focused(),
        }
    }

    /// Focuses setting `i` (or nothing), turning to its section.
    pub fn focus(&mut self, i: Option<usize>) {
        if i.is_some() {
            self.leave_search();
        }
        self.screen.focus(i);
    }

    /// Shows a value changed elsewhere.
    pub fn set_value(&mut self, i: usize, value: usize) {
        self.screen.set_value(i, value);
        for k in self.found_rows(i) {
            if let Some(f) = &mut self.found {
                f.screen.set_value(k, value);
            }
        }
    }

    /// Setting `i`'s value.
    pub fn value(&self, i: usize) -> Option<usize> {
        self.screen.value(i)
    }

    /// Shows setting `i` as `spec` says now.
    pub fn set_spec(&mut self, i: usize, spec: &SettingSpec, fonts: &Fonts) {
        self.screen.set_spec(i, spec, fonts);
        for k in self.found_rows(i) {
            if let Some(f) = &mut self.found {
                f.screen.set_spec(k, spec, fonts);
            }
        }
    }

    /// Shows key binding row `i` awaiting a key (or none).
    pub fn set_capturing(&mut self, i: Option<usize>) {
        self.screen.set_capturing(i);
        let k = i.and_then(|i| self.found_rows(i).first().copied());
        if let Some(f) = &mut self.found {
            f.screen.set_capturing(k);
        }
    }

    /// The key binding row awaiting a key.
    pub fn capturing(&self) -> Option<usize> {
        self.screen.capturing()
    }

    /// Whether a slider is being dragged.
    pub fn dragging(&self) -> bool {
        self.shown().dragging()
    }

    /// Reduced motion: the highlight and pages jump.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.still = on;
        self.states.set_reduce_motion(on);
        self.screen.set_reduce_motion(on);
        if let Some(f) = &mut self.found {
            f.screen.set_reduce_motion(on);
        }
    }

    /// Drops a press or a drag (the window lost focus).
    pub fn cancel(&mut self) {
        self.states.cancel();
        self.search.cancel();
        self.screen.cancel();
        if let Some(f) = &mut self.found {
            f.screen.cancel();
        }
    }

    /// The wheel turned `notches` over the pane.
    pub fn wheel(&mut self, notches: f32) {
        self.shown_mut().wheel(notches);
    }

    /// The control of the window's own at `(x, y)`.
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if let Some(i) = self.items.iter().position(|r| r.contains(x, y)) {
            return Some(i);
        }
        if self.done.contains(x, y) {
            return Some(self.done_control());
        }
        if !self.search.value().is_empty() && self.search.clear_rect().contains(x, y) {
            return Some(self.clear_control());
        }
        self.search
            .rect()
            .contains(x, y)
            .then(|| self.search_control())
    }

    /// The pointer moved to `(x, y)` (UI units), or left.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> Option<SettingsEvent> {
        self.states.hover(at.and_then(|(x, y)| self.hit(x, y)));
        if let Some((x, _)) = at
            && self.search.pointer_move(x)
        {
            return None;
        }
        let e = self.shown_mut().pointer(at)?;
        Some(self.found_event(e))
    }

    /// The left button went down at `(x, y)`.
    pub fn mouse_down(&mut self, x: f32, y: f32, shift: bool) -> Option<SettingsEvent> {
        let hit = self.hit(x, y);
        self.states.mouse_down(hit);
        if hit == Some(self.search_control()) {
            self.searching = true;
            self.search.pointer_down(x, shift);
            return None;
        }
        if hit.is_some() {
            return None;
        }
        self.searching = false;
        let e = self.shown_mut().mouse_down(x, y)?;
        Some(self.found_event(e))
    }

    /// The left button went up at `(x, y)`: a section, Done, the search's clear, or
    /// the rows'.
    pub fn mouse_up(&mut self, x: f32, y: f32, fonts: &Fonts) -> Option<SettingsEvent> {
        let hit = self.hit(x, y);
        let released = self.states.mouse_up(hit);
        if self.search.pointer_up() {
            return None;
        }
        match released {
            Some(i) if i < self.items.len() => {
                self.turn_to(i);
                return None;
            }
            Some(i) if i == self.done_control() => return Some(SettingsEvent::Done),
            Some(i) if i == self.clear_control() => {
                self.search_edit(fonts, |f| {
                    f.select_all();
                    f.insert("");
                });
                self.searching = true;
                return None;
            }
            Some(_) => return None,
            None => {}
        }
        if let Some(f) = &self.found {
            // Its section's name, or a double click on its words: to the option.
            let tagged = f.screen.tag_hit(x, y);
            let words = f.screen.words_hit(x, y);
            if let Some(k) = tagged {
                let i = f.settings[k];
                self.go_to(i);
                return None;
            }
            if let Some(k) = words {
                let double = self
                    .last_click
                    .is_some_and(|(at, t)| at == k && self.clock - t < DOUBLE_CLICK);
                self.last_click = Some((k, self.clock));
                if double {
                    let i = f.settings[k];
                    self.go_to(i);
                    return None;
                }
            }
        }
        let e = self.shown_mut().mouse_up(x, y)?;
        Some(self.found_event(e))
    }

    /// Ends the search and turns to setting `i`'s section, the setting in focus.
    fn go_to(&mut self, i: usize) {
        self.last_click = None;
        self.leave_search();
        if let Some(page) = self.screen.row_page(i) {
            self.screen.turn_to(page);
        }
        self.screen.focus(Some(i));
    }

    /// A key went down or up on the rows: moves the focus, or acts on the focused
    /// option.
    pub fn key(&mut self, key: Key, down: bool) -> Option<SettingsEvent> {
        let e = self.shown_mut().key(key, down)?;
        Some(self.found_event(e))
    }

    /// Left (-1) or Right (+1) on the focused option.
    pub fn adjust(&mut self, delta: isize) -> Option<SettingsEvent> {
        let e = self.shown_mut().adjust(delta)?;
        Some(self.found_event(e))
    }

    /// Delete or Backspace: the focused key binding back to its default.
    pub fn reset_focused(&mut self) -> Option<SettingsEvent> {
        let e = self.shown_mut().reset_focused()?;
        Some(self.found_event(e))
    }

    /// Ctrl+F: the search field has the keys, its words selected.
    pub fn find(&mut self, fonts: &Fonts) {
        self.searching = true;
        self.search.edit(super::form::TextField::select_all);
        self.search.prepare(fonts);
    }

    /// Whether the search field has the keys.
    pub fn searching(&self) -> bool {
        self.searching
    }

    /// The search's words.
    pub fn query(&self) -> &str {
        self.search.value()
    }

    /// Whether a value's box is being typed into.
    pub fn editing(&self) -> bool {
        self.shown().editing()
    }

    /// Whether it wants typed text (the search, or a value's box).
    pub fn wants_text(&self) -> bool {
        self.searching || self.editing()
    }

    /// Typed text: into the search, or a value's box.
    pub fn text_input(&mut self, text: &str, fonts: &Fonts) {
        if self.searching {
            self.search_edit(fonts, |f| f.insert(text));
        } else if self.editing() {
            self.shown_mut().type_text(text, fonts);
        }
    }

    /// A key for the search field or a value's box (`word`: by words; `shift`: the
    /// selection grows): whatever it set.
    pub fn edit_key(
        &mut self,
        key: EditKey,
        (word, shift): (bool, bool),
        fonts: &Fonts,
    ) -> Option<SettingsEvent> {
        if !self.searching {
            let e = self.shown_mut().edit_key(key, word, fonts)?;
            return Some(self.found_event(e));
        }
        match key {
            EditKey::Erase => self.search_edit(fonts, |f| f.backspace(word)),
            EditKey::Delete => self.search_edit(fonts, |f| f.delete(word)),
            EditKey::Left => self.search_edit(fonts, |f| f.step(false, word, shift)),
            EditKey::Right => self.search_edit(fonts, |f| f.step(true, word, shift)),
            EditKey::Home => self.search_edit(fonts, |f| f.home(shift)),
            EditKey::End => self.search_edit(fonts, |f| f.end(shift)),
            EditKey::SelectAll => self.search_edit(fonts, |f| f.select_all()),
            // Enter: to the first option found.
            EditKey::Commit => self.into_rows(),
            // Escape: the words first, then the field.
            EditKey::Cancel if !self.search.value().is_empty() => {
                self.search_edit(fonts, |f| {
                    f.select_all();
                    f.insert("");
                });
            }
            EditKey::Cancel => self.searching = false,
        }
        None
    }

    /// From the search field to the first option that shows.
    pub fn into_rows(&mut self) {
        self.searching = false;
        let first = self.shown().edge_row(true);
        self.shown_mut().focus(first);
    }

    /// Edits the search's words, and finds again if they changed.
    fn search_edit(&mut self, fonts: &Fonts, edit: impl FnOnce(&mut super::form::TextField)) {
        let changed = self.search.edit(edit);
        self.search.prepare(fonts);
        if changed {
            self.find_again(fonts);
        }
    }

    /// Finds the options the search's words name, the best first, and shows them (or
    /// the section again, with no words).
    fn find_again(&mut self, fonts: &Fonts) {
        let Some(query) = Query::new(self.search.value()) else {
            if self.found.take().is_some() {
                self.screen.fade_in();
            }
            return;
        };
        let mut hits: Vec<(u8, usize, SettingSpec, String)> = Vec::new();
        let mut i = 0;
        for section in &self.screen.sections {
            for spec in &section.settings {
                let heading = matches!(spec.control, super::ControlSpec::Heading);
                let searched = Searched {
                    name: &spec.label,
                    id: "",
                    category: &section.title,
                    about: &spec.detail,
                };
                if let (false, Some(rank)) = (heading, query.rank(searched, std::iter::empty())) {
                    let mut spec = spec.clone();
                    spec.value = self.screen.value(i).unwrap_or(spec.value);
                    hits.push((rank.tier(), i, spec, section.title.clone()));
                }
                i += 1;
            }
        }
        // (An option in two sections is found once, in the first.)
        let mut seen: Vec<(String, std::mem::Discriminant<super::ControlSpec>)> = Vec::new();
        hits.retain(|(_, _, spec, _)| {
            let key = (spec.label.clone(), std::mem::discriminant(&spec.control));
            let new = !seen.contains(&key);
            seen.push(key);
            new
        });
        // (One that does not show now is found only beside the option it waits for, and
        // comes and goes with that one's value there too.)
        let found: Vec<usize> = hits.iter().map(|h| h.1).collect();
        hits.retain(|h| {
            self.screen.row_shown(h.1)
                || self
                    .conditions
                    .iter()
                    .any(|c| c.row == h.1 && found.contains(&c.on))
        });
        hits.sort_by_key(|h| (h.0, h.1));
        let settings: Vec<usize> = hits.iter().map(|h| h.1).collect();
        let tags: Vec<Option<String>> = hits.iter().map(|h| Some(h.3.clone())).collect();
        let section = SectionSpec {
            title: String::new(),
            settings: hits.into_iter().map(|h| h.2).collect(),
        };
        let mut screen = SettingsScreen::framed(self.scale, fonts, self.frame(), vec![section]);
        screen.set_grid(true, fonts);
        screen.set_typed_values(true);
        screen.set_switch_on_row(false);
        screen.set_reduce_motion(self.still);
        screen.set_tags(tags, fonts);
        let at = |i: usize| settings.iter().position(|&s| s == i);
        let conditions = self.conditions.iter().filter_map(|c| {
            Some(RowWhen {
                row: at(c.row)?,
                on: at(c.on)?,
                values: c.values.clone(),
            })
        });
        screen.set_conditions(conditions.collect());
        let words = format!(
            "No options match \u{201c}{}\u{201d}",
            self.search.value().trim()
        );
        screen.set_nothing(&words, fonts);
        if let Some(c) = self.screen.capturing()
            && let Some(k) = settings.iter().position(|&s| s == c)
        {
            screen.set_capturing(Some(k));
        }
        // (It fades in where nothing was found before; a search typed on keeps it.)
        if self.found.is_none() {
            screen.fade_in();
        }
        let mut found = Found {
            screen,
            settings,
            matches: 0,
        };
        found.title(fonts);
        self.found = Some(found);
    }

    /// Advances the motion by `dt` seconds.
    pub fn update(&mut self, dt: f32, fonts: &Fonts) {
        let dt = dt.max(0.0);
        self.clock += dt;
        self.states.update(dt);
        self.search.update(dt);
        self.search.prepare(fonts);
        let to = self.items.get(self.page()).map_or(0.0, |r| r.y);
        let shown = if self.found.is_some() { 0.0 } else { 1.0 };
        if self.still {
            (self.glide.value, self.lit.value) = (to, shown);
        } else {
            self.glide.step(to, dt, GLIDE_TAU, GLIDE_TAU);
            self.lit.step(shown, dt, SHOW_TAU, SHOW_TAU);
        }
        self.screen.prepare(fonts);
        self.screen.update(dt);
        if let Some(f) = &mut self.found {
            if f.count() != f.matches {
                f.title(fonts);
            }
            f.screen.prepare(fonts);
            f.screen.update(dt);
        }
    }

    /// Adds the window's shapes and text, the logo and the sections' symbols (a
    /// [`super::SymbolSheet`]): texture indices.
    pub fn draw(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        logo: Option<u32>,
        symbols: Option<u32>,
    ) {
        let s = &self.scale;
        shapes.glass_rect(s, self.window, WINDOW_RADIUS, WINDOW_TINT, 0.6);
        if let Some(logo) = logo {
            shapes.image(s, self.logo, logo);
        }
        if let Some(atlas) = atlas {
            let r = Rect {
                x: self.logo.x + LOGO + 12.0,
                ..self.logo
            };
            self.brand.left_in(text, atlas, s, r, WHITE_TEXT);
        }
        let (field, clear) = (
            self.states.look(self.search_control()),
            self.states.look(self.clear_control()),
        );
        self.search.draw(
            shapes,
            text,
            atlas,
            self.searching,
            field.hover,
            clear.hover,
        );
        let done = self.done_control();
        super::hub::draw_slab_button(
            shapes,
            text,
            atlas,
            s,
            self.done,
            &self.done_label,
            self.states.look(done),
            true,
        );
        let header = Rect {
            x: self.window.x,
            y: self.window.y + HEADER_H - 1.0,
            w: self.window.w,
            h: 1.0,
        };
        shapes.rounded(s, header, 0.0, HAIRLINE);
        let side = Rect {
            x: self.pane.x,
            y: self.pane.y,
            w: 1.0,
            h: self.pane.h - WINDOW_RADIUS,
        };
        shapes.rounded(s, side, 0.0, HAIRLINE);
        self.draw_rail(shapes, text, atlas, symbols);
        self.shown().draw(shapes, text, atlas);
    }

    /// The rail: the highlight gliding under the section that shows (away while a search
    /// shows), each section's symbol, name and count, and the line before those apart.
    fn draw_rail(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        symbols: Option<u32>,
    ) {
        let s = &self.scale;
        if let Some(line) = self.line {
            shapes.rounded(s, line, 0.0, HAIRLINE);
        }
        let shown = smooth(self.lit.value);
        if shown > 0.0 && !self.items.is_empty() {
            let r = Rect {
                y: self.glide.value,
                ..self.items[0]
            };
            let (mut a, mut b, mut ring) = (HIGHLIGHT, HIGHLIGHT_END, HIGHLIGHT_RING);
            for c in [&mut a, &mut b, &mut ring] {
                c[3] *= shown;
            }
            shapes.gradient(s, r, ITEM_RADIUS, a, b, false);
            shapes.ring(s, r, ITEM_RADIUS, 1.0, ring);
            let bar = Rect {
                x: r.x - 1.0,
                y: r.y + 12.0,
                w: 3.0,
                h: r.h - 24.0,
            };
            let (mut c, mut o) = (CRIMSON, ORANGE);
            (c[3], o[3]) = (shown, shown);
            shapes.gradient(s, bar, 1.5, c, o, true);
        }
        let page = self.page();
        for (i, r) in self.items.iter().enumerate() {
            let look = self.states.look(i);
            let on = i == page && self.found.is_none();
            if look.hover > 0.0 && !on {
                let mut c = ITEM_HOVER;
                c[3] *= look.hover;
                shapes.rounded(s, *r, ITEM_RADIUS, c);
            }
            super::draw_focus_ring(shapes, s, *r, ITEM_RADIUS, look.focus);
            let lit = if on { 1.0 } else { look.hover };
            if let (Some(sheet), Some(symbol)) = (symbols, self.symbols.get(i)) {
                let at = Rect {
                    x: r.x + 12.0,
                    y: r.y + 0.5 * (r.h - ITEM_SYMBOL),
                    w: ITEM_SYMBOL,
                    h: ITEM_SYMBOL,
                };
                let opacity = SYMBOL_OFF + (1.0 - SYMBOL_OFF) * lit;
                shapes.image_part(s, at, sheet, symbol.uv(), opacity);
            }
            if let (Some(atlas), Some(name)) = (atlas, self.names.get(i)) {
                let at = Rect {
                    x: r.x + 12.0 + ITEM_SYMBOL + 12.0,
                    ..*r
                };
                name.left_in(text, atlas, s, at, mix(ITEM_DIM, WHITE_TEXT, lit));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::{ControlSpec, WEIGHTS};

    fn setting(label: &str, detail: &str, control: ControlSpec, value: usize) -> SettingSpec {
        SettingSpec {
            label: label.into(),
            detail: detail.into(),
            control,
            value,
            tooltip: None,
        }
    }

    fn heading(label: &str) -> SettingSpec {
        setting(label, "", ControlSpec::Heading, 0)
    }

    fn steps(n: usize) -> ControlSpec {
        ControlSpec::Slider((0..n).map(|i| format!("{i}%")).collect())
    }

    /// Video (a heading, a switch, a slider, a choice), Sound (one slider), and Online
    /// apart.
    fn spec() -> OptionsSpec {
        let video = SectionSpec {
            title: "Video".into(),
            settings: vec![
                heading("Display"),
                setting("VSync", "Waits for the display", ControlSpec::Switch, 1),
                setting("Brightness", "How bright dark places are", steps(101), 50),
                setting(
                    "Clouds",
                    "",
                    ControlSpec::Choice(vec!["Off".into(), "Fast".into(), "Fancy".into()]),
                    2,
                ),
            ],
        };
        let sound = SectionSpec {
            title: "Sound".into(),
            settings: vec![setting("Master Volume", "Everything", steps(101), 100)],
        };
        let online = SectionSpec {
            title: "Online".into(),
            settings: vec![setting("Allow Server Listings", "", ControlSpec::Switch, 1)],
        };
        OptionsSpec {
            sections: vec![video, sound, online],
            symbols: vec![Symbol::Display, Symbol::Sound, Symbol::Globe],
            apart: 2,
        }
    }

    fn window() -> (OptionsWindow, Fonts) {
        let fonts = Fonts::new(&WEIGHTS);
        let w = OptionsWindow::new(UiScale::new(1920, 1080), &fonts, spec());
        (w, fonts)
    }

    /// The middle of setting `i`'s row as it shows.
    fn centre(w: &OptionsWindow, i: usize) -> (f32, f32) {
        let r = w.shown().row_rect(i);
        (r.x + 0.3 * r.w, r.y + 0.5 * r.h)
    }

    #[test]
    fn the_window_is_larger_than_ruthenium_options_with_a_rail_beside_the_pane() {
        let (w, _) = window();
        assert!(w.window.w > 1000.0 && w.window.h > 700.0, "{:?}", w.window);
        // The rail's items, one under another, and a line before the ones apart.
        assert!(w.items[0].y < w.items[1].y);
        let line = w.line.expect("a line before Online");
        assert!(line.y > w.items[1].y + w.items[1].h && line.y < w.items[2].y);
        assert!(w.pane.x >= w.items[0].x + w.items[0].w);
        // Two columns: VSync and Brightness side by side under the heading.
        let (a, b) = (w.screen.row_rect(1), w.screen.row_rect(2));
        assert_eq!(a.y, b.y);
        assert!(b.x > a.x + a.w);
        assert!(w.screen.row_rect(0).y < a.y, "the heading is over them");
    }

    #[test]
    fn an_option_that_waits_for_another_comes_and_goes_with_it_in_a_search_too() {
        let (mut w, fonts) = window();
        // Brightness shows while VSync (a switch) is on.
        let when = |row, on, values: &[usize]| RowWhen {
            row,
            on,
            values: values.to_vec(),
        };
        w.set_conditions(vec![when(2, 1, &[1])]);
        assert!(w.screen.row_shown(2));
        w.set_value(1, 0);
        assert!(!w.screen.row_shown(2) && w.screen.row_shown(3));
        // A search for it alone finds nothing; with VSync on again it is found.
        w.search_edit(&fonts, |f| f.insert("brightness"));
        assert!(w.found.as_ref().unwrap().settings.is_empty());
        w.set_value(1, 1);
        w.search_edit(&fonts, |f| {
            f.select_all();
            f.insert("brightness");
        });
        w.find_again(&fonts);
        assert_eq!(w.found.as_ref().unwrap().settings, [2]);
        // Found beside the one it waits for (both are Video's), it follows that one.
        w.search_edit(&fonts, |f| {
            f.select_all();
            f.insert("video");
        });
        let found = w.found.as_ref().unwrap();
        let at = |i: usize| found.settings.iter().position(|&s| s == i).unwrap();
        let (on, row) = (at(1), at(2));
        assert!(found.screen.row_shown(row));
        let before = found.matches;
        w.set_value(1, 0);
        w.update(0.02, &fonts);
        let found = w.found.as_ref().unwrap();
        assert!(!found.screen.row_shown(row) && found.screen.row_shown(on));
        assert_eq!(found.matches, before - 1);
    }

    #[test]
    fn resting_on_an_option_types_the_line_about_it_under_its_name() {
        let (mut w, fonts) = window();
        let at = centre(&w, 1);
        let r = w.screen.row_rect(1);
        let name = w.screen.label_at(1, r);
        w.pointer(Some(at));
        w.update(0.03, &fonts);
        assert_eq!(
            w.screen.open_state(1).0,
            0.0,
            "not before the pointer has rested"
        );
        // The line types out a glyph at a time; the name stays where it was.
        let mut partway = false;
        for _ in 0..60 {
            w.update(0.005, &fonts);
            let (_, typed, total) = w.screen.open_state(1);
            partway |= typed > 0.0 && typed < total as f32;
            assert_eq!(w.screen.label_at(1, r), name);
        }
        assert!(partway);
        assert_eq!(w.screen.open_state(1).0, 1.0);
        for _ in 0..30 {
            w.update(0.03, &fonts);
        }
        assert_eq!(w.screen.open_state(1).1, w.screen.open_state(1).2 as f32);
        // A row without a line about it does not open; the other one closes.
        w.pointer(Some(centre(&w, 3)));
        for _ in 0..20 {
            w.update(0.03, &fonts);
        }
        assert_eq!(w.screen.open_state(3).0, 0.0);
        assert_eq!(w.screen.open_state(1), (0.0, 0.0, w.screen.open_state(1).2));
    }

    #[test]
    fn an_embedded_section_s_pane_is_the_owner_s_while_it_shows() {
        let (mut w, fonts) = window();
        w.set_embedded(Some(1));
        assert_eq!(w.embedded_area(), None);
        w.turn_to(1);
        let area = w.embedded_area().expect("the Sound pane");
        assert!(area.x >= w.pane.x && area.x + area.w <= w.pane.x + w.pane.w);
        // Not while the search's matches show.
        w.find(&fonts);
        w.text_input("vsync", &fonts);
        assert_eq!(w.embedded_area(), None);
        w.edit_key(EditKey::Cancel, (false, false), &fonts);
        assert_eq!(w.embedded_area(), Some(area));
        // A click there takes the keys from the field.
        w.find(&fonts);
        w.leave_field();
        assert!(!w.wants_text());
    }

    #[test]
    fn reduced_motion_shows_the_line_at_once() {
        let (mut w, fonts) = window();
        w.set_reduce_motion(true);
        w.pointer(Some(centre(&w, 2)));
        w.update(0.016, &fonts);
        let (ink, typed, total) = w.screen.open_state(2);
        assert_eq!((ink, typed), (1.0, total as f32));
    }

    #[test]
    fn the_rail_turns_the_sections_and_page_keys_go_round() {
        let (mut w, fonts) = window();
        let r = w.items[1];
        let (x, y) = (r.x + 20.0, r.y + 10.0);
        w.pointer(Some((x, y)));
        w.mouse_down(x, y, false);
        assert_eq!(w.mouse_up(x, y, &fonts), None);
        assert_eq!(w.page(), 1);
        w.turn(1);
        assert_eq!(w.page(), 2);
        w.turn(1);
        assert_eq!(w.page(), 0, "round to the first");
        w.turn(-1);
        assert_eq!(w.page(), 2);
        // Done.
        let d = w.done;
        let (x, y) = (d.x + 5.0, d.y + 5.0);
        w.pointer(Some((x, y)));
        w.mouse_down(x, y, false);
        assert_eq!(w.mouse_up(x, y, &fonts), Some(SettingsEvent::Done));
    }

    #[test]
    fn the_search_finds_options_in_every_section_and_counts_them_as_theirs() {
        let (mut w, fonts) = window();
        w.find(&fonts);
        assert!(w.wants_text());
        w.text_input("vol", &fonts);
        let found = w.found.as_ref().expect("found");
        assert_eq!(found.settings, vec![4], "Master Volume, on Sound");
        // Its switch changes the setting as Sound counts it, and Sound shows it.
        w.text_input("\u{8}", &fonts);
        w.edit_key(EditKey::SelectAll, (false, false), &fonts);
        w.text_input("listing", &fonts);
        let found = w.found.as_ref().expect("found");
        assert_eq!(found.settings, vec![5]);
        let sw = {
            let s = &found.screen;
            let r = s.row_rect(0);
            (r.x + r.w - 30.0, r.y + 0.5 * r.h)
        };
        w.searching = false;
        w.pointer(Some(sw));
        w.mouse_down(sw.0, sw.1, false);
        assert_eq!(
            w.mouse_up(sw.0, sw.1, &fonts),
            Some(SettingsEvent::Changed {
                setting: 5,
                value: 0
            })
        );
        assert_eq!(w.value(5), Some(0));
        // A click on its section's name turns there, the option in focus.
        let tag = {
            let s = &w.found.as_ref().unwrap().screen;
            let r = s.row_rect(0);
            let (x, base) = s.label_at(0, r);
            (x + 150.0 + 20.0, base - 4.0)
        };
        let k = w.found.as_ref().unwrap().screen.tag_hit(tag.0, tag.1);
        if k.is_some() {
            w.pointer(Some(tag));
            w.mouse_down(tag.0, tag.1, false);
            w.mouse_up(tag.0, tag.1, &fonts);
            assert!(w.found.is_none());
            assert_eq!(w.page(), 2);
            assert_eq!(w.focused(), Some(5));
        }
        // Nothing found: the pane says so.
        w.find(&fonts);
        w.text_input("zzzz", &fonts);
        assert_eq!(w.found.as_ref().map(|f| f.settings.len()), Some(0));
        // Escape clears the words, then leaves the field.
        w.edit_key(EditKey::Cancel, (false, false), &fonts);
        assert!(w.found.is_none() && w.searching());
        w.edit_key(EditKey::Cancel, (false, false), &fonts);
        assert!(!w.searching());
    }

    #[test]
    fn a_value_can_be_typed_into_its_box() {
        let (mut w, fonts) = window();
        let b = {
            let r = w.screen.row_rect(2);
            (r.x + r.w - 40.0, r.y + 0.5 * r.h)
        };
        w.pointer(Some(b));
        assert_eq!(w.mouse_down(b.0, b.1, false), None);
        w.mouse_up(b.0, b.1, &fonts);
        assert!(w.editing() && w.wants_text());
        w.text_input("73", &fonts);
        assert_eq!(
            w.edit_key(EditKey::Commit, (false, false), &fonts),
            Some(SettingsEvent::Changed {
                setting: 2,
                value: 73
            })
        );
        assert!(!w.editing());
        // Escape leaves it as it was.
        w.mouse_down(b.0, b.1, false);
        w.text_input("10", &fonts);
        assert_eq!(w.edit_key(EditKey::Cancel, (false, false), &fonts), None);
        assert_eq!(w.value(2), Some(73));
    }
}
