//! The debug options (vanilla's `DebugOptionsScreen`, F3 + F6): what the debug screen
//! shows, an entry a row under the two kinds there are, each off, with the debug screen
//! or always; a search above narrows them; the two profiles, the debug screen's scale
//! and Done are below.
//!
//! The screen keeps layout, shaped text, scrolling, selection and focus; the client
//! applies what is chosen and hands the statuses back ([`DebugOptionsScreen::set`]).

use ruthenium_sim::debug_screen::{
    DebugEntries, DebugEntry, DebugEntryStatus, DebugProfile, ENTRIES,
};

use super::list::ScrollList;
use super::search::SearchField;
use super::{
    ButtonStates, Ease, FAINT, Key, Rect, SOFT, ShapeList, Text, TextField, UiScale, WHITE_TEXT,
    draw_button, draw_focus_ring, mix,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

const LIST_WIDTH: f32 = 640.0;
const ROW_H: f32 = 36.0;
const ROW_GAP: f32 = 5.0;
const ROW_RADIUS: f32 = 12.0;
const PAD: f32 = 16.0;
const BUTTON_W: f32 = 176.0;
const BUTTON_H: f32 = 44.0;
const BUTTON_GAP: f32 = 12.0;
const FOOTER_MARGIN: f32 = 30.0;
const SEARCH_W: f32 = 340.0;
const SEARCH_H: f32 = 38.0;
const TOP: f32 = 34.0;
/// The three choices of a row, at its right.
const CHOICE_W: f32 = 92.0;
const CHOICE_INSET: f32 = 4.0;

const ROW_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.03];
const ROW_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.08];
const CHOSEN: [f32; 4] = [0.62, 0.74, 1.0, 0.22];
const LIT: [f32; 4] = [0.90, 0.93, 1.0, 0.07];

/// The buttons, in their order: the profiles, the scale, Done.
const SCALE: usize = 2;
const DONE: usize = 3;

/// The keys the screen takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugOptionsKey {
    /// Escape: leaves.
    Back,
    Up,
    Down,
    /// Tab and Shift+Tab: between the search and the buttons.
    Next,
    Previous,
    /// Enter (and Space on a button): the button in focus, or the next status of the
    /// row selected.
    Activate,
}

/// What the client is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugOptionsEvent {
    Status(&'static str, DebugEntryStatus),
    Profile(DebugProfile),
    /// The next scale of the debug screen, or the one before.
    Scale {
        back: bool,
    },
    Done,
}

#[derive(Debug, Clone)]
enum RowKind {
    Heading,
    Entry(&'static DebugEntry),
}

#[derive(Debug, Clone)]
struct Row {
    kind: RowKind,
    text: Text,
    hover: Ease,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct DebugOptionsScreen {
    pub scale: UiScale,
    pub list: ScrollList,
    pub states: ButtonStates,
    entries: DebugEntries,
    /// The server reduces the debug info: the entries it hides are faint.
    reduced: bool,
    /// How the debug screen's scale reads.
    scale_value: String,
    rows: Vec<Row>,
    search: SearchField,
    searching: bool,
    buttons: [Rect; 4],
    labels: [Text; 4],
    choices: [Text; 3],
    /// The choice the pointer is on: its row and which.
    over: Option<(usize, usize)>,
    title: Text,
    warning: Text,
    nothing: Text,
}

impl DebugOptionsScreen {
    pub fn new(
        scale: UiScale,
        fonts: &Fonts,
        entries: &DebugEntries,
        reduced: bool,
        scale_value: String,
    ) -> DebugOptionsScreen {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let none = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        let mut screen = DebugOptionsScreen {
            scale,
            list: ScrollList::new(ROW_H, ROW_GAP),
            states: ButtonStates::new(4),
            entries: entries.clone(),
            reduced,
            scale_value,
            rows: Vec::new(),
            search: SearchField::new(scale, fonts, ""),
            searching: true,
            buttons: [none; 4],
            labels: std::array::from_fn(|_| blank()),
            choices: std::array::from_fn(|_| blank()),
            over: None,
            title: blank(),
            warning: blank(),
            nothing: blank(),
        };
        screen.layout(scale, fonts);
        screen
    }

    /// The statuses and the scale as they are now.
    pub fn set(&mut self, fonts: &Fonts, entries: &DebugEntries, scale_value: String) {
        self.entries = entries.clone();
        self.scale_value = scale_value;
        self.label(fonts);
    }

    /// Lays the screen out for `scale`, keeping the search, selection and scrolling.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let cx = 0.5 * scale.width;
        let w = LIST_WIDTH.min(scale.width - 64.0).max(420.0);
        let search_w = SEARCH_W.min(w);
        let search = Rect {
            x: cx - 0.5 * search_w,
            y: TOP + 72.0,
            w: search_w,
            h: SEARCH_H,
        };
        let hint = crate::lang::tr("debug.options.search", "Search...");
        self.search.layout(scale, fonts, search, &hint);
        let y0 = scale.height - FOOTER_MARGIN - BUTTON_H;
        let top = search.y + search.h + 18.0;
        self.list.set_area(Rect {
            x: cx - 0.5 * w,
            y: top,
            w,
            h: (y0 - 20.0 - top).max(ROW_H),
        });
        let button_w = BUTTON_W.min((scale.width - 32.0 - 3.0 * BUTTON_GAP) / 4.0);
        let x0 = cx - 2.0 * button_w - 1.5 * BUTTON_GAP;
        self.buttons = std::array::from_fn(|i| Rect {
            x: x0 + i as f32 * (button_w + BUTTON_GAP),
            y: y0,
            w: button_w,
            h: BUTTON_H,
        });
        let s = &scale;
        let title = crate::lang::tr("debug.options.title", "Debug Options");
        self.title = Text::new(fonts, &title, s, 28.0, Weight::SEMIBOLD, 0.01);
        let warning = crate::lang::tr(
            "debug.options.warning",
            "These options are for testing purposes only. They may slow down your computer, \
             crash the game, or eat your pet rock.",
        );
        self.warning = Text::new(fonts, &warning, s, 14.0, Weight::REGULAR, 0.0);
        self.nothing = Text::new(fonts, "No entry matches", s, 17.0, Weight::SEMIBOLD, 0.0);
        let choices = [
            crate::lang::tr("options.off", "OFF"),
            crate::lang::tr("debug.entry.overlay", "In Overlay"),
            crate::lang::tr("debug.entry.always", "Always"),
        ];
        self.choices = choices.map(|c| Text::new(fonts, &c, s, 14.0, Weight::SEMIBOLD, 0.0));
        self.label(fonts);
        self.filter(fonts);
    }

    fn label(&mut self, fonts: &Fonts) {
        let scale = crate::lang::tr("options.guiScale", "GUI Scale");
        let labels = [
            crate::lang::tr("debug.options.profile.default", "Default profile").into_owned(),
            crate::lang::tr("debug.options.profile.performance", "Performance profile")
                .into_owned(),
            format!("{scale}: {}", self.scale_value),
            crate::lang::label("Done").into_owned(),
        ];
        self.labels =
            labels.map(|l| Text::new(fonts, &l, &self.scale, 15.0, Weight::SEMIBOLD, 0.01));
        for (i, p) in DebugProfile::ALL.into_iter().enumerate() {
            self.states
                .set_enabled(i, self.entries.profile() != Some(p));
        }
    }

    /// The rows again: the entries whose name holds the search's words, under their
    /// kind's heading (`OptionList.updateSearch`).
    fn filter(&mut self, fonts: &Fonts) {
        let words = self.search.value().to_lowercase();
        let selected = self.selected().map(|e| e.id);
        let s = &self.scale;
        let mut rows = Vec::new();
        for (renderer, key, english) in [
            (false, "debug.options.category.text", "Debug Screen Text"),
            (true, "debug.options.category.renderer", "Debug Renderers"),
        ] {
            let of_kind = ENTRIES
                .iter()
                .filter(|e| e.renderer == renderer && e.id.contains(&words));
            for (i, e) in of_kind.enumerate() {
                if i == 0 {
                    let name = crate::lang::tr(key, english);
                    rows.push(Row {
                        kind: RowKind::Heading,
                        text: Text::new(fonts, &name, s, 15.0, Weight::EXTRABOLD, 0.03),
                        hover: Ease::default(),
                    });
                }
                rows.push(Row {
                    kind: RowKind::Entry(e),
                    text: Text::new(fonts, e.id, s, 16.0, Weight::MEDIUM, 0.0),
                    hover: Ease::default(),
                });
            }
        }
        self.rows = rows;
        self.over = None;
        self.list.set_len(self.rows.len());
        let at = selected.and_then(|id| {
            self.rows
                .iter()
                .position(|r| matches!(r.kind, RowKind::Entry(e) if e.id == id))
        });
        self.list.select(at);
    }

    /// The entry selected with the keys.
    fn selected(&self) -> Option<&'static DebugEntry> {
        match self.rows.get(self.list.selected()?)?.kind {
            RowKind::Entry(e) => Some(e),
            RowKind::Heading => None,
        }
    }

    /// Whether the keys go to the search (it takes typed text).
    pub fn searching(&self) -> bool {
        self.searching
    }

    /// Typed text, for the search.
    pub fn text_input(&mut self, typed: &str, fonts: &Fonts) {
        self.edit_search(fonts, |f| f.insert(typed));
    }

    /// Edits the search while it has the keys.
    pub fn edit_search(&mut self, fonts: &Fonts, edit: impl FnOnce(&mut TextField)) {
        if !self.searching {
            return;
        }
        let changed = self.search.edit(edit);
        self.search.prepare(fonts);
        if changed {
            self.filter(fonts);
        }
    }

    pub fn wheel(&mut self, notches: f32) {
        self.list.wheel(notches);
    }

    fn choice_rect(row: Rect, i: usize) -> Rect {
        Rect {
            x: row.x + row.w - CHOICE_INSET - (3 - i) as f32 * CHOICE_W,
            y: row.y + CHOICE_INSET,
            w: CHOICE_W,
            h: row.h - 2.0 * CHOICE_INSET,
        }
    }

    /// The choice at a point: its row and which.
    fn choice_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let row = self.list.hit_row(x, y)?;
        matches!(self.rows.get(row)?.kind, RowKind::Entry(_)).then_some(())?;
        let r = self.list.row_rect(row);
        let i = (0..3).find(|&i| Self::choice_rect(r, i).contains(x, y))?;
        Some((row, i))
    }

    fn button_at(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|b| b.contains(x, y))
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`).
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        self.list.pointer(at);
        self.states
            .hover(at.and_then(|(x, y)| self.button_at(x, y)));
        self.over = at.and_then(|(x, y)| self.choice_at(x, y));
    }

    fn pressed(&self, button: usize, back: bool) -> DebugOptionsEvent {
        match button {
            DONE => DebugOptionsEvent::Done,
            SCALE => DebugOptionsEvent::Scale { back },
            i => DebugOptionsEvent::Profile(DebugProfile::ALL[i]),
        }
    }

    /// The left button went down or up at `(x, y)`; Shift takes the scale before.
    pub fn mouse(
        &mut self,
        down: bool,
        x: f32,
        y: f32,
        shift: bool,
        fonts: &Fonts,
    ) -> Option<DebugOptionsEvent> {
        let button = self.button_at(x, y);
        if !down {
            let b = self.states.mouse_up(button)?;
            return Some(self.pressed(b, shift));
        }
        self.states.mouse_down(button);
        if button.is_some() {
            return None;
        }
        if self.search.rect().contains(x, y) {
            self.searching = true;
            if self.search.clear_rect().contains(x, y) && !self.search.value().is_empty() {
                self.edit_search(fonts, |f| {
                    f.select_all();
                    f.insert("");
                });
            } else {
                self.search.place_caret(x, false);
            }
            return None;
        }
        let (row, choice) = self.choice_at(x, y)?;
        let RowKind::Entry(e) = self.rows[row].kind else {
            return None;
        };
        let status = DebugEntryStatus::ALL[choice];
        (self.entries.status(e.id) != status).then_some(DebugOptionsEvent::Status(e.id, status))
    }

    /// A key went down or up.
    pub fn key(&mut self, key: DebugOptionsKey, down: bool) -> Option<DebugOptionsEvent> {
        match key {
            DebugOptionsKey::Back => down.then_some(DebugOptionsEvent::Done),
            DebugOptionsKey::Activate if self.searching => {
                let e = self.selected().filter(|_| down)?;
                let at = DebugEntryStatus::ALL
                    .iter()
                    .position(|s| *s == self.entries.status(e.id))?;
                let next = DebugEntryStatus::ALL[(at + 1) % 3];
                Some(DebugOptionsEvent::Status(e.id, next))
            }
            DebugOptionsKey::Activate => {
                let b = self.states.key(Key::Activate, down)?;
                Some(self.pressed(b, false))
            }
            DebugOptionsKey::Up | DebugOptionsKey::Down if down => {
                let by = if key == DebugOptionsKey::Up { -1 } else { 1 };
                let before = self.list.selected();
                self.list.move_selection(by);
                // (Over the headings.)
                if self.selected().is_none() {
                    self.list.move_selection(by);
                }
                if self.selected().is_none() {
                    self.list.select(before);
                }
                None
            }
            DebugOptionsKey::Next | DebugOptionsKey::Previous if down => {
                self.tab(key == DebugOptionsKey::Previous);
                None
            }
            _ => None,
        }
    }

    /// The focus goes on: the search, then the buttons that can be pressed, and round.
    fn tab(&mut self, back: bool) {
        let mut stops = vec![None];
        stops.extend((0..4).filter(|&i| self.states.enabled(i)).map(Some));
        let now = if self.searching {
            None
        } else {
            self.states.focused()
        };
        let at = stops.iter().position(|s| *s == now).unwrap_or(0);
        let n = stops.len();
        let to = stops[(at + if back { n - 1 } else { 1 }) % n];
        self.searching = to.is_none();
        self.states.set_focus(to, true);
    }

    /// Advances scrolling, the rows' motion and the caret by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        self.list.update(dt);
        self.search.update(dt);
        for (i, r) in self.rows.iter_mut().enumerate() {
            let lit = f32::from(u8::from(self.list.hovered() == Some(i)));
            r.hover.step(lit, dt, 0.06, 0.15);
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
                .centred(text, atlas, s, line(TOP + 40.0, 24.0), SOFT);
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
                self.draw_row(shapes, text, atlas, i, row, r);
            }
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
        for (i, (rect, label)) in self.buttons.iter().zip(&self.labels).enumerate() {
            let (look, enabled) = (self.states.look(i), self.states.enabled(i));
            draw_button(shapes, text, atlas, s, *rect, label, look, enabled);
        }
    }

    fn draw_row(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        i: usize,
        row: &Row,
        r: Rect,
    ) {
        let s = &self.scale;
        let name = Rect {
            x: r.x + PAD,
            w: r.w - PAD,
            ..r
        };
        let RowKind::Entry(e) = row.kind else {
            if let Some(atlas) = atlas {
                row.text.left_in(text, atlas, s, name, SOFT);
            }
            return;
        };
        let tint = mix(ROW_TINT, ROW_HOVER, row.hover.value);
        shapes.glass_rect(s, r, ROW_RADIUS, tint, 0.55 + 0.3 * row.hover.value);
        let selected = f32::from(u8::from(self.list.selected() == Some(i)));
        draw_focus_ring(shapes, s, r, ROW_RADIUS, selected);
        let status = self.entries.status(e.id);
        for (c, of) in DebugEntryStatus::ALL.into_iter().enumerate() {
            let rect = Self::choice_rect(r, c);
            let radius = ROW_RADIUS - CHOICE_INSET;
            if status == of {
                shapes.rounded(s, rect, radius, CHOSEN);
            } else if self.over == Some((i, c)) {
                shapes.rounded(s, rect, radius, LIT);
            }
            if let Some(atlas) = atlas {
                let colour = if status == of { WHITE_TEXT } else { FAINT };
                self.choices[c].centred(text, atlas, s, rect, colour);
            }
        }
        if let Some(atlas) = atlas {
            let allowed = !self.reduced || e.reduced;
            let colour = if allowed { WHITE_TEXT } else { FAINT };
            row.text.left_in(text, atlas, s, name, colour);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::WEIGHTS;

    fn screen(fonts: &Fonts) -> DebugOptionsScreen {
        let entries = DebugEntries::default();
        DebugOptionsScreen::new(
            UiScale::new(1280, 720),
            fonts,
            &entries,
            false,
            "Auto".into(),
        )
    }

    #[test]
    fn the_entries_are_under_their_kinds_and_the_search_narrows_them() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut s = screen(&fonts);
        assert_eq!(s.rows.len(), ENTRIES.len() + 2);
        assert!(matches!(s.rows[0].kind, RowKind::Heading));
        s.text_input("HITBOX", &fonts);
        assert_eq!(s.rows.len(), 2);
        // Down goes past the heading; Enter goes through the statuses.
        s.key(DebugOptionsKey::Down, true);
        assert_eq!(s.selected().map(|e| e.id), Some("entity_hitboxes"));
        s.key(DebugOptionsKey::Up, true);
        assert_eq!(s.selected().map(|e| e.id), Some("entity_hitboxes"));
        assert_eq!(
            s.key(DebugOptionsKey::Activate, true),
            Some(DebugOptionsEvent::Status(
                "entity_hitboxes",
                DebugEntryStatus::InOverlay
            ))
        );
        s.text_input("zz", &fonts);
        assert!(s.rows.is_empty());
    }

    #[test]
    fn a_choice_is_clicked_and_the_profile_in_use_is_not_a_button() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut s = screen(&fonts);
        s.list.update(f32::INFINITY);
        let r = DebugOptionsScreen::choice_rect(s.list.row_rect(1), 2);
        let (x, y) = (r.x + 5.0, r.y + 5.0);
        let event = s.mouse(true, x, y, false, &fonts);
        assert_eq!(
            event,
            Some(DebugOptionsEvent::Status(
                "biome",
                DebugEntryStatus::AlwaysOn
            ))
        );
        assert!(!s.states.enabled(0) && s.states.enabled(1));
        let mut entries = DebugEntries::default();
        entries.set_status("biome", DebugEntryStatus::AlwaysOn);
        s.set(&fonts, &entries, "2".into());
        assert!(s.states.enabled(0));
        assert_eq!(s.mouse(true, x, y, false, &fonts), None, "it is that");
        let b = s.buttons[SCALE];
        s.mouse(true, b.x + 5.0, b.y + 5.0, true, &fonts);
        assert_eq!(
            s.mouse(false, b.x + 5.0, b.y + 5.0, true, &fonts),
            Some(DebugOptionsEvent::Scale { back: true })
        );
    }

    #[test]
    fn tab_goes_round_the_search_and_the_buttons() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut s = screen(&fonts);
        let mut at = Vec::new();
        for _ in 0..4 {
            s.key(DebugOptionsKey::Next, true);
            at.push(s.states.focused().filter(|_| !s.searching()));
        }
        assert_eq!(at, [Some(1), Some(SCALE), Some(DONE), None]);
        s.key(DebugOptionsKey::Previous, true);
        s.key(DebugOptionsKey::Activate, true);
        assert_eq!(
            s.key(DebugOptionsKey::Activate, false),
            Some(DebugOptionsEvent::Done)
        );
    }
}
