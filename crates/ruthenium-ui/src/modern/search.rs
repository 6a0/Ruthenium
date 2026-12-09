//! Searching Ruthenium Options' modules: the matcher that ranks a module for what was
//! typed, and the field it is typed into.
//!
//! The matcher reads a module's name, its id, its category's name, its settings' labels
//! and the line about it, case aside. A name may be found anywhere in it (once two or
//! more letters are typed); the rest only where one of their words starts, so that a
//! letter or two in the middle of a word ("or" in "Colour") finds nothing. Spaces,
//! hyphens and underscores count for nothing where a word starts: "fullbright" finds
//! "Full Bright" and "full bright" finds "Fullbright", but "sb" does not find "Boss Bar".
//! Words typed apart may be found apart: "crosshair colour" finds Crosshair by its name
//! and its Colour setting.
//!
//! It is not tied to the window: the HUD editor's panel may share it.

use super::form::TextField;
use super::{FAINT, Rect, SOFT, ShapeList, Text, UiScale, WHITE_TEXT, draw_focus_ring, mix};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};

/// Why a module was found, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// Its name (or its id) starts with the search.
    NameStart,
    /// A word of its name starts with it.
    NameWord,
    /// Its name has it inside a word.
    NameInside,
    /// A word of its category's name starts with it.
    Category,
    /// A word of the label of its setting (counted as in its settings) starts with it.
    Setting(usize),
    /// A word of the line about it starts with it.
    About,
}

impl Rank {
    /// How good a match it is, which of the settings aside: modules found by any of
    /// their settings rank alike.
    pub fn tier(self) -> u8 {
        match self {
            Rank::NameStart => 0,
            Rank::NameWord => 1,
            Rank::NameInside => 2,
            Rank::Category => 3,
            Rank::Setting(_) => 4,
            Rank::About => 5,
        }
    }
}

/// What a module is searched by.
#[derive(Debug, Clone, Copy)]
pub struct Searched<'a> {
    pub name: &'a str,
    pub id: &'a str,
    pub category: &'a str,
    pub about: &'a str,
}

/// A search, ready to be matched: the whole of it, and its words where it has more
/// than one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    whole: Needle,
    words: Vec<Needle>,
}

/// Words to find: as typed (lower case, one space between words), and with nothing
/// between them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Needle {
    plain: String,
    joined: String,
}

impl Needle {
    fn new(words: &[&str]) -> Needle {
        let plain = words.join(" ").to_lowercase();
        let joined = plain.chars().filter(|&c| !joins(c)).collect();
        Needle { plain, joined }
    }
}

/// What counts for nothing between words.
fn joins(c: char) -> bool {
    c.is_whitespace() || c == '-' || c == '_'
}

impl Query {
    /// The search typed, or `None` when there is nothing to search for.
    pub fn new(typed: &str) -> Option<Query> {
        let words: Vec<&str> = typed.split_whitespace().collect();
        let whole = Needle::new(&words);
        if whole.joined.is_empty() {
            return None;
        }
        let words = if words.len() > 1 {
            words.iter().map(|w| Needle::new(&[w])).collect()
        } else {
            Vec::new()
        };
        Some(Query { whole, words })
    }

    /// How well a module matches, with the labels of its settings, or `None`.
    pub fn rank<'a>(
        &self,
        module: Searched<'_>,
        settings: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<Rank> {
        let whole = rank_by(&self.whole, module, settings.clone());
        if self.words.is_empty() {
            return whole;
        }
        // Each word found somewhere: as good as the worst of them.
        let mut apart = Some(Rank::NameStart);
        for word in &self.words {
            let r = rank_by(word, module, settings.clone());
            apart = apart.zip(r).map(|(a, r)| a.max(r));
        }
        match (whole, apart) {
            (Some(w), Some(a)) => Some(w.min(a)),
            (w, a) => w.or(a),
        }
    }
}

/// How `needle` is found among a module's words.
fn rank_by<'a>(
    needle: &Needle,
    module: Searched<'_>,
    mut settings: impl Iterator<Item = &'a str>,
) -> Option<Rank> {
    let inside = needle.joined.chars().count() >= 2;
    let name = [module.name, module.id]
        .iter()
        .filter_map(|t| find(t, needle))
        .min();
    match name {
        Some(Found::Start) => return Some(Rank::NameStart),
        Some(Found::Word) => return Some(Rank::NameWord),
        Some(Found::Inside) if inside => return Some(Rank::NameInside),
        _ => {}
    }
    let word = |t: &str| find(t, needle).is_some_and(|f| f != Found::Inside);
    if word(module.category) {
        return Some(Rank::Category);
    }
    if let Some(k) = settings.position(word) {
        return Some(Rank::Setting(k));
    }
    word(module.about).then_some(Rank::About)
}

/// Where words were found in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Found {
    /// At its start.
    Start,
    /// Where one of its words starts.
    Word,
    /// Inside a word.
    Inside,
}

/// Where `needle` is found in `text` at best, case aside: as typed anywhere, or with
/// the spaces, hyphens and underscores of both left out where a word starts.
fn find(text: &str, needle: &Needle) -> Option<Found> {
    let text = text.to_lowercase();
    // A word starts at the text's start and after anything not a letter or a digit.
    let starts = |at: usize| {
        text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    };
    let at = |i: usize| match i {
        0 => Found::Start,
        i if starts(i) => Found::Word,
        _ => Found::Inside,
    };
    let mut best = text.match_indices(&needle.plain).map(|(i, _)| at(i)).min();
    if best.is_some_and(|b| b != Found::Inside) {
        return best;
    }
    // Joined: each kept character's place in the text.
    let mut joined = String::with_capacity(text.len());
    let mut from = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices().filter(|&(_, c)| !joins(c)) {
        joined.push(c);
        from.extend(std::iter::repeat_n(i, c.len_utf8()));
    }
    for (j, _) in joined.match_indices(&needle.joined) {
        let i = from[j];
        if starts(i) {
            let f = at(i);
            best = Some(best.map_or(f, |b| b.min(f)));
        }
    }
    best
}

/// The longest search, in UTF-16 units as the text fields count.
const QUERY_MAX: usize = 48;
const RADIUS: f32 = 8.0;
const TEXT_SIZE: f32 = 15.0;
/// The magnifier, and the clear button's circle, their sides.
const GLASS: f32 = 15.0;
const CLEAR: f32 = 22.0;
const INSET: f32 = 13.0;
const CARET_W: f32 = 2.0;
/// The caret shows for this much of each second.
const BLINK_ON: f32 = 0.6;
const TINT: [f32; 4] = [0.6, 0.66, 0.85, 0.07];
const TINT_LIT: [f32; 4] = [0.7, 0.76, 0.95, 0.15];
const HINT: [f32; 4] = [0.85, 0.87, 1.0, 0.36];
const SELECTION: [f32; 4] = [0.5, 0.62, 1.0, 0.38];
const CLEAR_TINT: [f32; 4] = [0.9, 0.93, 1.0, 0.10];
const CLEAR_LIT: [f32; 4] = [0.9, 0.93, 1.0, 0.24];

/// A search field: a glass field with a magnifier drawn in shapes, its words or a hint,
/// a caret and the selection while it is edited, and a button that clears it while it
/// has words.
#[derive(Debug, Clone)]
pub struct SearchField {
    scale: UiScale,
    rect: Rect,
    field: TextField,
    hint: Text,
    mark: Text,
    /// The words shaped, and where every character boundary is (pixels from the first).
    shaped: Text,
    stops: Vec<(usize, f32)>,
    /// How far the words are pushed left (pixels) to keep the caret in sight.
    scroll: f32,
    /// The words changed since they were shaped.
    stale: bool,
    /// The left button went down in the field and is held to drag-select.
    dragging: bool,
    blink: f32,
}

impl SearchField {
    pub fn new(scale: UiScale, fonts: &Fonts, hint: &str) -> SearchField {
        let mut f = SearchField {
            scale,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            field: TextField::new("", QUERY_MAX),
            hint: Text::new(fonts, "", &scale, TEXT_SIZE, Weight::REGULAR, 0.0),
            mark: Text::new(fonts, "", &scale, TEXT_SIZE, Weight::REGULAR, 0.0),
            shaped: Text::new(fonts, "", &scale, TEXT_SIZE, Weight::REGULAR, 0.0),
            stops: vec![(0, 0.0)],
            scroll: 0.0,
            stale: false,
            dragging: false,
            blink: 0.0,
        };
        f.layout(scale, fonts, f.rect, hint);
        f
    }

    /// Lays it out over `rect` (UI units) for `scale`, keeping its words.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts, rect: Rect, hint: &str) {
        self.scale = scale;
        self.rect = rect;
        self.hint = Text::new(fonts, hint, &scale, TEXT_SIZE, Weight::REGULAR, 0.0);
        self.mark =
            Text::new(fonts, "\u{00d7}", &scale, 17.0, Weight::SEMIBOLD, 0.0).ink_centred(fonts);
        self.stale = true;
        self.prepare(fonts);
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// The words typed.
    pub fn value(&self) -> &str {
        self.field.value()
    }

    /// The underlying text field (its caret and selection).
    pub fn field(&self) -> &TextField {
        &self.field
    }

    /// Whether a pointer drag-selection is under way.
    pub fn dragging(&self) -> bool {
        self.dragging
    }

    /// Where the words show: after the magnifier, and before the clear button while
    /// there are words (the hint has its room too).
    fn words_rect(&self) -> Rect {
        let left = INSET + GLASS + 10.0;
        let clear = if self.field.value().is_empty() {
            0.0
        } else {
            CLEAR + 6.0
        };
        Rect {
            x: self.rect.x + left,
            w: (self.rect.w - left - INSET - clear).max(1.0),
            ..self.rect
        }
    }

    /// The button that clears it (it shows while there are words).
    pub fn clear_rect(&self) -> Rect {
        Rect {
            x: self.rect.x + self.rect.w - INSET - CLEAR + 4.0,
            y: self.rect.y + 0.5 * (self.rect.h - CLEAR),
            w: CLEAR,
            h: CLEAR,
        }
    }

    /// Whether the hint fits where it shows (with no words, so no clear button).
    pub fn hint_fits(&self) -> bool {
        let room = self.rect.w - (INSET + GLASS + 10.0) - INSET;
        self.hint.width(&self.scale) <= room
    }

    /// Edits the words with `edit`: whether they changed.
    pub fn edit(&mut self, edit: impl FnOnce(&mut TextField)) -> bool {
        let before = self.field.value().to_owned();
        edit(&mut self.field);
        self.blink = 0.0;
        self.stale = true;
        self.field.value() != before
    }

    /// The caret is at the start (or the end), nothing selected.
    pub fn at_edge(&self, end: bool) -> bool {
        let at = if end { self.field.value().len() } else { 0 };
        self.field.selection().is_empty() && self.field.caret() == at
    }

    /// The caret to the character boundary nearest `x` (UI units).
    pub fn place_caret(&mut self, x: f32, select: bool) {
        let px = (x - self.words_rect().x) * self.scale.px + self.scroll;
        let at = self
            .stops
            .iter()
            .min_by(|a, b| (a.1 - px).abs().total_cmp(&(b.1 - px).abs()))
            .map_or(0, |s| s.0);
        self.field.move_to(at, select);
        self.blink = 0.0;
        self.keep_caret_in_sight();
    }

    /// The left button went down in the field at `x` (UI units): places the caret
    /// (`select` extends the selection) and begins a drag-selection.
    pub fn pointer_down(&mut self, x: f32, select: bool) {
        self.place_caret(x, select);
        self.dragging = true;
    }

    /// The pointer moved to `x` (UI units): while dragging, extends the selection to `x`.
    /// Returns whether a drag-selection is under way.
    pub fn pointer_move(&mut self, x: f32) -> bool {
        if !self.dragging {
            return false;
        }
        self.place_caret(x, true);
        true
    }

    /// The left button went up: ends any drag-selection, returning whether one was under way.
    pub fn pointer_up(&mut self) -> bool {
        std::mem::take(&mut self.dragging)
    }

    /// Drops any drag-selection (the window lost focus, or another view took over).
    pub fn cancel(&mut self) {
        self.dragging = false;
    }

    /// Shapes the words again if they changed.
    pub fn prepare(&mut self, fonts: &Fonts) {
        if !self.stale {
            return;
        }
        self.stale = false;
        let s = &self.scale;
        let value = self.field.value();
        self.shaped = Text::new(fonts, value, s, TEXT_SIZE, Weight::MEDIUM, 0.0);
        let style = TextStyle {
            size: TEXT_SIZE * s.px,
            weight: Weight::MEDIUM,
            tracking: 0.0,
        };
        self.stops.clear();
        for (i, _) in value.char_indices().skip(1) {
            self.stops.push((i, fonts.shape(&value[..i], style).width));
        }
        self.stops.insert(0, (0, 0.0));
        if !value.is_empty() {
            self.stops.push((value.len(), self.shaped.line.width));
        }
        self.keep_caret_in_sight();
    }

    fn keep_caret_in_sight(&mut self) {
        let room = self.words_rect().w * self.scale.px;
        let x = self.caret_x();
        let total = self.stops.last().map_or(0.0, |s| s.1);
        if x - self.scroll > room {
            self.scroll = x - room;
        }
        if x < self.scroll {
            self.scroll = x;
        }
        self.scroll = self.scroll.min((total - room).max(0.0)).max(0.0);
    }

    /// The caret's place (pixels from the words' start).
    fn caret_x(&self) -> f32 {
        let caret = self.field.caret();
        self.stops
            .iter()
            .find(|s| s.0 == caret)
            .map_or_else(|| self.stops.last().map_or(0.0, |s| s.1), |s| s.1)
    }

    /// Advances the caret's blink.
    pub fn update(&mut self, dt: f32) {
        self.blink = (self.blink + dt.max(0.0)) % 1.0;
    }

    /// Adds its shapes and text: `editing`, it has the keys (lit, ringed, with its caret);
    /// `hover` and `clear_hover` (0 to 1) light it and its clear button.
    pub fn draw(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        editing: bool,
        hover: f32,
        clear_hover: f32,
    ) {
        let s = &self.scale;
        let r = self.rect;
        let lit = if editing { 1.0 } else { 0.6 * hover };
        shapes.glass_rect(s, r, RADIUS, mix(TINT, TINT_LIT, lit), 0.45 + 0.3 * lit);
        if editing {
            draw_focus_ring(shapes, s, r, RADIUS, 1.0);
        }
        let ink = mix(FAINT, SOFT, lit);
        self.draw_magnifier(shapes, ink);
        let words = self.words_rect();
        let has_words = !self.field.value().is_empty();
        if has_words {
            let c = self.clear_rect();
            shapes.rounded(s, c, 0.5 * CLEAR, mix(CLEAR_TINT, CLEAR_LIT, clear_hover));
        }
        let px = s.px;
        let clip = Clip::rect([
            (words.x - 2.0) * px,
            r.y * px,
            (words.x + words.w + 2.0) * px,
            (r.y + r.h) * px,
        ]);
        let x0 = words.x * px - self.scroll;
        let cy = (r.y + 0.5 * r.h) * px;
        if editing {
            shapes.set_clip(clip);
            let sel = self.field.selection();
            let pos = |at: usize| {
                self.stops
                    .iter()
                    .find(|st| st.0 == at)
                    .map_or(0.0, |st| st.1)
            };
            if !sel.is_empty() {
                let (a, b) = (x0 + pos(sel.start), x0 + pos(sel.end));
                let h = 22.0;
                shapes.rounded(
                    s,
                    Rect {
                        x: a / px,
                        y: cy / px - 0.5 * h,
                        w: (b - a) / px,
                        h,
                    },
                    3.0,
                    SELECTION,
                );
            }
            if self.blink < BLINK_ON {
                let h = 20.0;
                shapes.rounded(
                    s,
                    Rect {
                        x: (x0 + self.caret_x()) / px - 0.5 * CARET_W,
                        y: cy / px - 0.5 * h,
                        w: CARET_W,
                        h,
                    },
                    1.0,
                    WHITE_TEXT,
                );
            }
            shapes.set_clip(Clip::NONE);
        }
        let Some(atlas) = atlas else { return };
        if has_words {
            self.mark.centred(
                text,
                atlas,
                s,
                self.clear_rect(),
                mix(SOFT, WHITE_TEXT, clear_hover),
            );
            text.set_clip(clip);
            text.line(
                atlas,
                &self.shaped.line,
                x0,
                cy + 0.5 * self.shaped.cap,
                WHITE_TEXT,
            );
            text.set_clip(Clip::NONE);
        } else {
            self.hint.left_in(text, atlas, s, words, HINT);
        }
    }

    /// The magnifier: a ring and its handle, leaning down to the right.
    fn draw_magnifier(&self, shapes: &mut ShapeList, ink: [f32; 4]) {
        let s = &self.scale;
        let (x, cy) = (self.rect.x + INSET, self.rect.y + 0.5 * self.rect.h);
        let d = 0.72 * GLASS;
        let ring = Rect {
            x,
            y: cy - 0.5 * GLASS,
            w: d,
            h: d,
        };
        shapes.ring(s, ring, 0.5 * d, 1.8, ink);
        // The handle: round dots along the diagonal, overlapping into a stroke.
        let (cx, cy) = (ring.x + 0.5 * d, ring.y + 0.5 * d);
        let dot = 2.4;
        let (from, to) = (0.5 * d - 0.2, 0.5 * d + 0.42 * GLASS);
        let steps = 6;
        for k in 0..=steps {
            let t = from + (to - from) * k as f32 / steps as f32;
            let along = t * std::f32::consts::FRAC_1_SQRT_2;
            let r = Rect {
                x: cx + along - 0.5 * dot,
                y: cy + along - 0.5 * dot,
                w: dot,
                h: dot,
            };
            shapes.rounded(s, r, 0.5 * dot, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(typed: &str, name: &str, settings: &[&str]) -> Option<Rank> {
        let module = Searched {
            name,
            id: &name.to_lowercase().replace(' ', "_"),
            category: "Performance",
            about: "Shows how many frames a second the game draws",
        };
        Query::new(typed)?.rank(module, settings.iter().copied())
    }

    #[test]
    fn names_come_first_then_categories_settings_and_the_line_about_it() {
        assert_eq!(rank("fps", "FPS", &[]), Some(Rank::NameStart));
        assert_eq!(rank("Ping", "Precise Ping", &[]), Some(Rank::NameWord));
        assert_eq!(rank("ing", "Precise Ping", &[]), Some(Rank::NameInside));
        assert_eq!(rank("perf", "FPS", &[]), Some(Rank::Category));
        let settings = ["Background", "Dot Colour", "Text Colour"];
        assert_eq!(rank("colour", "FPS", &settings), Some(Rank::Setting(1)));
        assert_eq!(rank("dot col", "FPS", &settings), Some(Rank::Setting(1)));
        assert_eq!(rank("frames", "FPS", &settings), Some(Rank::About));
        assert!(Rank::NameStart < Rank::NameWord && Rank::NameInside < Rank::Category);
        assert!(Rank::Category < Rank::Setting(0) && Rank::Setting(9) < Rank::About);
        assert!(Rank::Setting(0).tier() == Rank::Setting(5).tier());
        assert!(Rank::NameInside.tier() < Rank::Category.tier());
        // Its id counts as its name.
        assert_eq!(
            rank("precise_p", "Precise Ping", &[]),
            Some(Rank::NameStart)
        );
        // Nothing, or blanks: no search.
        assert!(Query::new("  ").is_none() && Query::new("").is_none());
        assert_eq!(rank("zzz", "FPS", &settings), None);
    }

    #[test]
    fn no_match_inside_a_word_but_the_name_and_none_from_one_letter() {
        let settings = ["Dot Colour"];
        // "or" is inside "Colour" and "Performance": not a match there.
        assert_eq!(rank("or", "FPS", &settings), None);
        // One letter finds a name's start or a word's start, not its inside.
        assert_eq!(rank("p", "Precise Ping", &[]), Some(Rank::NameStart));
        assert_eq!(rank("i", "Precise Ping", &[]), None);
        assert_eq!(rank("ss", "Boss Bar", &[]), Some(Rank::NameInside));
    }

    #[test]
    fn spaces_and_hyphens_count_for_nothing_where_a_word_starts() {
        assert_eq!(
            rank("fullbright", "Full Bright", &[]),
            Some(Rank::NameStart)
        );
        assert_eq!(
            rank("full bright", "Fullbright", &[]),
            Some(Rank::NameStart)
        );
        assert_eq!(
            rank("full-bright", "Fullbright", &[]),
            Some(Rank::NameStart)
        );
        assert_eq!(rank("bossbar", "Boss Bar", &[]), Some(Rank::NameStart));
        assert_eq!(
            rank("pingp", "Precise Ping Plus", &[]),
            Some(Rank::NameWord)
        );
        // Not from inside a word across the gap.
        assert_eq!(rank("sb", "Boss Bar", &[]), None);
        assert_eq!(
            rank("dotcolour", "FPS", &["Dot Colour"]),
            Some(Rank::Setting(0))
        );
    }

    #[test]
    fn words_typed_apart_are_found_apart_as_well_as_the_worst_of_them() {
        let settings = ["Gap", "Colour"];
        assert_eq!(
            rank("crosshair colour", "Crosshair", &settings),
            Some(Rank::Setting(1))
        );
        assert_eq!(
            rank("colour crosshair", "Crosshair", &settings),
            Some(Rank::Setting(1))
        );
        // Every word must be found.
        assert_eq!(rank("crosshair zebra", "Crosshair", &settings), None);
        // Together they may do better than apart.
        assert_eq!(rank("boss bar", "Boss Bar", &[]), Some(Rank::NameStart));
    }

    #[test]
    fn the_field_edits_shapes_and_keeps_its_caret_in_sight() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut f = SearchField::new(scale, &fonts, "Search modules");
        let rect = Rect {
            x: 100.0,
            y: 20.0,
            w: 160.0,
            h: 40.0,
        };
        f.layout(scale, &fonts, rect, "Search modules");
        assert!(f.hint_fits());
        f.layout(scale, &fonts, Rect { w: 100.0, ..rect }, "Search modules");
        assert!(!f.hint_fits());
        f.layout(scale, &fonts, rect, "Search modules");
        assert!(f.edit(|t| t.insert("dot colour and a long tail of words")));
        assert!(!f.edit(|t| t.end(false)));
        f.prepare(&fonts);
        // The caret is at the end and in sight: the words are pushed left.
        assert!(f.scroll > 0.0 && f.at_edge(true) && !f.at_edge(false));
        let room = f.words_rect().w * scale.px;
        assert!((f.caret_x() - f.scroll - room).abs() < 0.01);
        // A click at the words' left edge puts the caret where the words show there.
        f.place_caret(f.words_rect().x, false);
        assert!(f.field.caret() > 0);
        f.edit(|t| t.home(false));
        f.prepare(&fonts);
        assert_eq!((f.scroll, f.at_edge(false)), (0.0, true));
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        f.draw(&mut shapes, &mut text, None, true, 0.0, 0.0);
        // The glass, its ring, the magnifier's ring and handle, the clear button and the
        // caret.
        assert_eq!(shapes.shapes().len(), 1 + 1 + 1 + 7 + 1 + 1);
        assert!(shapes.shapes()[0].glass);
    }

    #[test]
    fn pointer_click_and_drag_select_in_the_search_field() {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let mut f = SearchField::new(scale, &fonts, "Search modules");
        let rect = Rect {
            x: 100.0,
            y: 20.0,
            w: 220.0,
            h: 40.0,
        };
        f.layout(scale, &fonts, rect, "Search modules");
        f.edit(|t| t.insert("fullbright"));
        f.prepare(&fonts);
        let x_of = |f: &SearchField, byte: usize| {
            let px = f.stops.iter().find(|s| s.0 == byte).unwrap().1;
            f.words_rect().x + (px - f.scroll) / f.scale.px
        };

        // Drag left-to-right selects "bright".
        let x_start = x_of(&f, 4);
        let x_end = x_of(&f, 10);
        f.pointer_down(x_start, false);
        assert!(f.dragging() && f.field().selection().is_empty() && f.field().caret() == 4);
        assert!(f.pointer_move(x_end));
        assert_eq!(f.field().selected_text(), "bright");
        assert!(f.pointer_up());
        assert!(!f.dragging());
        assert_eq!(f.field().selected_text(), "bright");
        // Moving after mouse_up does nothing.
        assert!(!f.pointer_move(x_of(&f, 0)));
        assert_eq!(f.field().selected_text(), "bright");

        // Click without drag places the caret and clears the selection.
        let x_mid = x_of(&f, 6);
        f.pointer_down(x_mid, false);
        assert!(f.pointer_up());
        assert_eq!(f.field().caret(), 6);
        assert!(f.field().selection().is_empty());

        // Drag right-to-left selects "llbr".
        f.pointer_down(x_of(&f, 6), false);
        assert!(f.pointer_move(x_of(&f, 2)));
        assert!(f.pointer_up());
        assert_eq!(f.field().selected_text(), "llbr");
        assert_eq!(f.field().caret(), 2);

        // Shift+click extends selection from the existing anchor (6 -> 0).
        f.pointer_down(x_of(&f, 0), true);
        assert!(f.pointer_up());
        assert_eq!(f.field().selected_text(), "fullbr");

        // Dragging past the left and right edges clamps to start and end.
        f.pointer_down(x_of(&f, 4), false);
        f.pointer_move(rect.x - 100.0);
        assert_eq!(f.field().selected_text(), "full");
        assert_eq!(f.field().caret(), 0);
        f.pointer_move(rect.x + rect.w + 200.0);
        assert_eq!(f.field().selected_text(), "bright");
        assert_eq!(f.field().caret(), 10);
        assert!(f.pointer_up());

        // Typing replaces the dragged selection.
        assert!(f.edit(|t| t.insert(" screen")));
        f.prepare(&fonts);
        assert_eq!(f.value(), "full screen");
        assert!(f.field().selection().is_empty());

        // Dragging and deleting removes the selected range.
        f.pointer_down(x_of(&f, 4), false);
        f.pointer_move(rect.x + rect.w + 200.0);
        f.pointer_up();
        assert_eq!(f.field().selected_text(), " screen");
        assert!(f.edit(|t| t.backspace(false)));
        f.prepare(&fonts);
        assert_eq!(f.value(), "full");

        // Cancel stops a drag.
        f.pointer_down(x_of(&f, 1), false);
        assert!(f.dragging());
        f.cancel();
        assert!(!f.dragging());
    }
}
