//! Small forms in the modern style: a title, optional message lines, an optional code
//! shown large, text fields with their labels, and buttons. Used for Add Server, Edit
//! Server, Direct Connect, signing in and confirmations.
//!
//! A message taller than the window has room for (a server's long code of conduct)
//! scrolls in the room there is, so the buttons stay on screen: the wheel glides it as
//! it does the lists, the arrows step it a line, Page Up and Page Down a view, Home
//! and End to its ends, and it fades at an edge while there is more beyond it.
//!
//! Controls take focus in order, fields first. A focused field shows its ring however it
//! got focus and takes typed text; buttons show theirs only after keyboard use.

use super::list::ScrollList;
use super::{
    Action, Button, ButtonStates, FAINT, Rect, SOFT, ShapeList, Text, UiScale, WHITE_TEXT,
    draw_button, draw_focus_ring, mix,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};

const WIDTH: f32 = 440.0;
const FIELD_H: f32 = 48.0;
const FIELD_RADIUS: f32 = 14.0;
const FIELD_PAD: f32 = 16.0;
const LABEL_GAP: f32 = 24.0;
const FIELD_GAP: f32 = 20.0;
const BUTTON_H: f32 = 52.0;
const BUTTON_GAP: f32 = 12.0;
const TEXT_SIZE: f32 = 17.0;
/// A code shown large: its size and the height it takes.
const CODE_SIZE: f32 = 44.0;
const CODE_H: f32 = 72.0;
const CARET_W: f32 = 2.0;
/// Caret blink: on for this part of each second.
const BLINK_ON: f32 = 0.6;
const SELECTION: [f32; 4] = [0.45, 0.62, 1.0, 0.38];
const FIELD_TINT: [f32; 4] = [0.6, 0.66, 0.85, 0.10];
const FIELD_HOVER: [f32; 4] = [0.7, 0.76, 0.95, 0.16];
/// The least room kept round a form at the window's top and bottom.
const EDGE: f32 = 24.0;
/// A message that scrolls shows at least this many lines, however short the window.
const LEAST_LINES: f32 = 3.0;
/// The bar beside a scrolling message.
const BAR: [f32; 4] = [0.85, 0.87, 1.0, 0.35];

/// Keys that scroll a message too long for the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollKey {
    /// A line up or down (vanilla's arrows in `AbstractTextAreaWidget.keyPressed`).
    Up,
    Down,
    /// A view up or down, less a line.
    PageUp,
    PageDown,
    /// To its start or end.
    Home,
    End,
}

/// A field as a form starts with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub value: String,
    /// The most UTF-16 units it takes (Java's string length, as vanilla counts).
    pub max: usize,
    /// Shown faintly while empty.
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormButton {
    pub label: String,
    pub action: Action,
}

/// What a form shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormSpec {
    pub title: String,
    pub message: Vec<String>,
    /// A code to read off the screen (a sign-in code), large, under the message.
    pub code: Option<String>,
    pub fields: Vec<Field>,
    /// [`Action::Cycle`] buttons get a row each; the rest share the last row.
    pub buttons: Vec<FormButton>,
    /// What sits in the middle of the screen.
    pub centre: Centre,
}

/// What a form puts in the middle of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Centre {
    /// The whole form, a little above the middle.
    #[default]
    Form,
    /// The first message line (the connecting screen's stage), if there is one.
    Message,
    /// The first text field (Direct Connect's address), if there is one.
    Field,
}

/// Editable text with a caret and a selection (byte offsets at character boundaries).
///
/// Typing filters out `§` and control characters, as vanilla's edit box does
/// (`StringUtil.filterText`), and stops at the length limit. Word steps (with the
/// shortcut modifier) skip to the next space and the spaces after it, or back to the
/// start of the previous word, as vanilla's `EditBox.getWordPosition`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextField {
    value: String,
    caret: usize,
    anchor: usize,
    max: usize,
}

impl TextField {
    pub fn new(value: &str, max: usize) -> TextField {
        let mut f = TextField {
            value: String::new(),
            caret: 0,
            anchor: 0,
            max,
        };
        f.insert(value);
        f
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selected range, start first (empty when nothing is selected).
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected_text(&self) -> &str {
        &self.value[self.selection()]
    }

    /// Replaces the selection with `text`, filtered and cut to fit.
    pub fn insert(&mut self, text: &str) {
        let sel = self.selection();
        let room = self.max.saturating_sub(
            self.value.encode_utf16().count() - self.value[sel.clone()].encode_utf16().count(),
        );
        let mut used = 0;
        let filtered: String = text
            .chars()
            .filter(|&c| c != '§' && c >= ' ' && c != '\u{7F}')
            .take_while(|c| {
                used += c.len_utf16();
                used <= room
            })
            .collect();
        self.value.replace_range(sel.clone(), &filtered);
        self.caret = sel.start + filtered.len();
        self.anchor = self.caret;
    }

    /// Backspace (`word`: back to the previous word's start). A selection is deleted.
    pub fn backspace(&mut self, word: bool) {
        if self.caret == self.anchor {
            self.anchor = if word {
                self.word_left(self.caret)
            } else {
                self.char_left(self.caret)
            };
        }
        self.insert("");
    }

    /// Delete (`word`: to the next word). A selection is deleted.
    pub fn delete(&mut self, word: bool) {
        if self.caret == self.anchor {
            self.anchor = if word {
                self.word_right(self.caret)
            } else {
                self.char_right(self.caret)
            };
        }
        self.insert("");
    }

    /// Moves the caret left or right by a character or word; `select` extends the
    /// selection, otherwise a selection collapses to its edge.
    pub fn step(&mut self, right: bool, word: bool, select: bool) {
        let to = match (right, word) {
            _ if !select && self.caret != self.anchor && !word => {
                let sel = self.selection();
                if right { sel.end } else { sel.start }
            }
            (true, true) => self.word_right(self.caret),
            (true, false) => self.char_right(self.caret),
            (false, true) => self.word_left(self.caret),
            (false, false) => self.char_left(self.caret),
        };
        self.move_to(to, select);
    }

    /// Moves the caret to `at` (a byte offset, snapped to a character boundary).
    pub fn move_to(&mut self, at: usize, select: bool) {
        let mut at = at.min(self.value.len());
        while !self.value.is_char_boundary(at) {
            at -= 1;
        }
        self.caret = at;
        if !select {
            self.anchor = at;
        }
    }

    pub fn home(&mut self, select: bool) {
        self.move_to(0, select);
    }

    pub fn end(&mut self, select: bool) {
        self.move_to(self.value.len(), select);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.value.len();
    }

    fn char_left(&self, at: usize) -> usize {
        self.value[..at]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn char_right(&self, at: usize) -> usize {
        self.value[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }

    /// The word around `at` selected (`EditBox.selectWord`, a double click): from its
    /// start to the start of the next, the caret there.
    pub fn chat_click_select_word(&mut self, at: usize) {
        let mut at = at.min(self.value.len());
        while !self.value.is_char_boundary(at) {
            at -= 1;
        }
        let (start, end) = (self.word_left(at), self.word_right(at));
        self.move_to(start, false);
        self.move_to(end, true);
    }

    fn word_left(&self, at: usize) -> usize {
        let b = self.value.as_bytes();
        let mut i = at;
        while i > 0 && b[i - 1] == b' ' {
            i -= 1;
        }
        while i > 0 && b[i - 1] != b' ' {
            i -= 1;
        }
        i
    }

    fn word_right(&self, at: usize) -> usize {
        let b = self.value.as_bytes();
        match self.value[at..].find(' ') {
            None => b.len(),
            Some(off) => {
                let mut i = at + off;
                while i < b.len() && b[i] == b' ' {
                    i += 1;
                }
                i
            }
        }
    }
}

#[derive(Debug, Clone)]
struct FieldView {
    rect: Rect,
    label: Text,
    hint: Text,
    field: TextField,
    /// The value shaped, and the pen position (pixels) of every character boundary.
    shaped: Text,
    stops: Vec<(usize, f32)>,
    /// Horizontal scroll in pixels, keeping the caret in view.
    scroll: f32,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct FormScreen {
    pub scale: UiScale,
    pub spec: FormSpec,
    pub buttons: Vec<Button>,
    pub states: ButtonStates,
    title: Text,
    message: Vec<(Text, Rect)>,
    code: Option<(Text, Rect)>,
    title_rect: Rect,
    fields: Vec<FieldView>,
    labels: Vec<Text>,
    blink: f32,
    /// At most this many message lines show at once, the rest scrolled to
    /// ([`FormScreen::set_message_window`]); the first line shown.
    window: Option<usize>,
    scroll: usize,
    /// Where the shown lines are, while they are windowed.
    message_view: Option<Rect>,
    /// A message taller than the window has room for: its lines scroll in this view.
    flow: ScrollList,
    flowing: bool,
}

/// The message lines' size.
const MESSAGE_SIZE: f32 = 17.0;
/// From a message line to the next.
const MESSAGE_LINE_H: f32 = 26.0;
const MESSAGE_STYLE: TextStyle = TextStyle {
    size: MESSAGE_SIZE,
    weight: Weight::REGULAR,
    tracking: 0.0,
};

impl TextStyle {
    /// At `px` pixels per UI unit.
    fn with_px(self, px: f32) -> TextStyle {
        TextStyle {
            size: self.size * px,
            ..self
        }
    }
}

/// `text` in lines no wider than `max` pixels, broken after spaces where it can be and
/// between characters where a word is wider than a line (text without spaces, as Chinese
/// and Japanese are written).
pub(super) fn wrap_to(fonts: &Fonts, text: &str, style: TextStyle, max: f32) -> Vec<String> {
    // (Kept: a screen wraps the same words again each time it is laid out, and every
    // word of a line is measured with the line before it.)
    wrap_by(text, max, |s| fonts.shape_kept(s, style).width)
}

/// [`wrap_to`] with `width` measuring a string. A word wider than a line is cut where a
/// search from the line's start finds the longest piece that fits: doubling its length
/// until a piece doesn't, then halving between the two, so each line costs a few
/// measurements no longer than about twice the line, however long the word (hostile text
/// can't make it quadratic), and at most one closing punctuation mark hangs over.
fn wrap_by(text: &str, max: f32, width: impl Fn(&str) -> f32) -> Vec<String> {
    if width(text) <= max {
        return vec![text.to_owned()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        let combined = format!("{line}{word}");
        if width(combined.trim_end()) <= max {
            line.push_str(word);
            continue;
        }
        if !line.is_empty() {
            lines.push(line.trim_end().to_owned());
            line.clear();
        }
        let stops: Vec<usize> = word
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(word.len()))
            .collect();
        let last = stops.len() - 1;
        let mut start = 0;
        while start < last {
            let from = stops[start];
            let fits = |k: usize| width(word[from..stops[k]].trim_end()) <= max;
            // At least one character goes on a line.
            let (mut lo, mut lo_fits, mut hi) = (start + 1, false, last);
            let mut step = 2;
            while start + step < last {
                if fits(start + step) {
                    (lo, lo_fits) = (start + step, true);
                    step *= 2;
                } else {
                    hi = start + step - 1;
                    break;
                }
            }
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if fits(mid) {
                    (lo, lo_fits) = (mid, true);
                } else {
                    hi = mid - 1;
                }
            }
            if lo == last && (lo_fits || fits(last)) {
                // The rest fits: the next words may join it.
                line.push_str(&word[from..]);
                break;
            }
            if lo < last
                && let Some(next_char) = word[stops[lo]..].chars().next()
                && closing(next_char)
            {
                lo += 1;
            }
            lines.push(word[from..stops[lo]].trim_end().to_owned());
            start = lo;
        }
    }
    if !line.trim_end().is_empty() {
        lines.push(line.trim_end().to_owned());
    }
    lines
}

/// Punctuation that closes what comes before it (a line doesn't start with it).
fn closing(c: char) -> bool {
    "、。，．！？：；）」』】〉》〕”’…ー.,!?:;)]}".contains(c)
}

fn shape_value(fonts: &Fonts, scale: &UiScale, value: &str) -> (Text, Vec<(usize, f32)>) {
    let style = TextStyle {
        size: TEXT_SIZE * scale.px,
        weight: Weight::REGULAR,
        tracking: 0.0,
    };
    let stops = value
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(value.len()))
        .map(|i| {
            (
                i,
                if i == 0 {
                    0.0
                } else {
                    fonts.shape(&value[..i], style).width
                },
            )
        })
        .collect();
    (
        Text::new(fonts, value, scale, TEXT_SIZE, Weight::REGULAR, 0.0),
        stops,
    )
}

impl FormScreen {
    pub fn new(scale: UiScale, fonts: &Fonts, spec: FormSpec) -> FormScreen {
        let n = spec.fields.len() + spec.buttons.len();
        let fields = spec
            .fields
            .iter()
            .map(|f| {
                let field = TextField::new(&f.value, f.max);
                let (shaped, stops) = shape_value(fonts, &scale, field.value());
                FieldView {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    },
                    label: Text::new(
                        fonts,
                        &crate::lang::label(&f.label),
                        &scale,
                        14.0,
                        Weight::MEDIUM,
                        0.01,
                    ),
                    hint: Text::new(fonts, &f.hint, &scale, TEXT_SIZE, Weight::REGULAR, 0.0),
                    field,
                    shaped,
                    stops,
                    scroll: 0.0,
                }
            })
            .collect();
        let mut form = FormScreen {
            scale,
            buttons: spec
                .buttons
                .iter()
                .map(|b| Button {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    },
                    label: "",
                    action: b.action,
                })
                .collect(),
            states: ButtonStates::new(n),
            title: Text::new(fonts, &spec.title, &scale, 26.0, Weight::SEMIBOLD, 0.01),
            message: Vec::new(),
            code: None,
            title_rect: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            fields,
            labels: Vec::new(),
            blink: 0.0,
            window: None,
            scroll: 0,
            message_view: None,
            flow: ScrollList::new(MESSAGE_LINE_H, 0.0),
            flowing: false,
            spec,
        };
        if !form.fields.is_empty() {
            form.states.set_focus(Some(0), false);
        }
        form.layout(scale, fonts);
        form
    }

    /// Updates a prompt form's title, message lines, buttons and scroll window in-place,
    /// laying out once and preserving `ButtonStates` when the button count is unchanged.
    pub fn update_prompt(
        &mut self,
        title: String,
        message: Vec<String>,
        buttons: Vec<FormButton>,
        window: usize,
        fonts: &Fonts,
    ) {
        let same_buttons = self.spec.buttons.len() == buttons.len() && self.fields.is_empty();
        self.spec.title = title;
        self.spec.message = message;
        self.spec.buttons = buttons;
        if same_buttons {
            for (b, s) in self.buttons.iter_mut().zip(&self.spec.buttons) {
                b.action = s.action;
            }
        } else {
            let n = self.fields.len() + self.spec.buttons.len();
            self.buttons = self
                .spec
                .buttons
                .iter()
                .map(|b| Button {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    },
                    label: "",
                    action: b.action,
                })
                .collect();
            self.states = ButtonStates::new(n);
        }
        self.window = Some(window.max(1));
        self.layout(self.scale, fonts);
    }

    /// Lays the form out for `scale`, keeping what was typed.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let cycles = self
            .spec
            .buttons
            .iter()
            .filter(|b| b.action == Action::Cycle)
            .count();
        let last_row = !self.spec.buttons.is_empty() && cycles < self.spec.buttons.len();
        let rows = cycles + usize::from(last_row);
        let lines: Vec<String> = self
            .spec
            .message
            .iter()
            .flat_map(|m| wrap_to(fonts, m, MESSAGE_STYLE.with_px(scale.px), WIDTH * scale.px))
            .collect();
        let shown = self.window.map_or(lines.len(), |w| lines.len().min(w));
        self.scroll = self.scroll.min(lines.len() - shown);
        let mut msg_h = shown as f32 * MESSAGE_LINE_H;
        let code_h = if self.spec.code.is_some() {
            CODE_H
        } else {
            0.0
        };
        let mut height = 44.0
            + if msg_h > 0.0 { 18.0 + msg_h } else { 0.0 }
            + code_h
            + 30.0
            + self.fields.len() as f32 * (LABEL_GAP + FIELD_H + FIELD_GAP)
            + 10.0
            + rows as f32 * (BUTTON_H + BUTTON_GAP);
        // A message the window has no room for scrolls in the room there is, the rest of
        // the form on screen (vanilla's `WarningScreen` sets it in a
        // `FittingMultiLineTextWidget` at most the screen's height less 100, which
        // scrolls what it can't show).
        let cut = if self.window.is_none() {
            let over = height - (scale.height - 2.0 * EDGE);
            over.min(msg_h - LEAST_LINES * MESSAGE_LINE_H).max(0.0)
        } else {
            0.0
        };
        self.flowing = cut > 0.0;
        msg_h -= cut;
        height -= cut;
        let x = 0.5 * scale.width - 0.5 * WIDTH;
        // (How far down the form the middle of what it centres is.)
        let anchor = match self.spec.centre {
            Centre::Message if msg_h > 0.0 && !self.flowing => {
                Some(44.0 + 18.0 + 0.5 * MESSAGE_LINE_H)
            }
            Centre::Field if !self.fields.is_empty() => Some(
                44.0 + if msg_h > 0.0 { 18.0 + msg_h } else { 0.0 }
                    + code_h
                    + 30.0
                    + LABEL_GAP
                    + 0.5 * FIELD_H,
            ),
            _ => None,
        };
        let mut y = match anchor {
            Some(a) => 0.5 * scale.height - a,
            None => (scale.height - height) * 0.42,
        }
        .max(24.0);
        self.title = Text::new(
            fonts,
            &self.spec.title,
            &scale,
            26.0,
            Weight::SEMIBOLD,
            0.01,
        );
        self.title_rect = Rect {
            x,
            y,
            w: WIDTH,
            h: 44.0,
        };
        y += 44.0;
        if msg_h > 0.0 {
            y += 18.0;
        }
        self.message_view = (shown < lines.len()).then_some(Rect {
            x,
            y,
            w: WIDTH,
            h: msg_h,
        });
        self.flow
            .set_len(if self.flowing { lines.len() } else { 0 });
        self.flow.set_area(Rect {
            x,
            y,
            w: WIDTH,
            h: msg_h,
        });
        let message_end = y + msg_h;
        self.message = lines
            .iter()
            .map(|m| {
                let t = Text::new(fonts, m, &scale, MESSAGE_SIZE, Weight::REGULAR, 0.0);
                let r = Rect {
                    x,
                    y,
                    w: WIDTH,
                    h: MESSAGE_LINE_H,
                };
                y += MESSAGE_LINE_H;
                (t, r)
            })
            .collect();
        y = message_end;
        self.code = self.spec.code.as_ref().map(|c| {
            let t = Text::new(fonts, c, &scale, CODE_SIZE, Weight::EXTRABOLD, 0.14);
            let r = Rect {
                x,
                y: y + 8.0,
                w: WIDTH,
                h: CODE_H - 8.0,
            };
            y += CODE_H;
            (t, r)
        });
        y += 30.0;
        for (f, spec) in self.fields.iter_mut().zip(&self.spec.fields) {
            f.label = Text::new(
                fonts,
                &crate::lang::label(&spec.label),
                &scale,
                14.0,
                Weight::MEDIUM,
                0.01,
            );
            f.hint = Text::new(fonts, &spec.hint, &scale, TEXT_SIZE, Weight::REGULAR, 0.0);
            (f.shaped, f.stops) = shape_value(fonts, &scale, f.field.value());
            f.rect = Rect {
                x,
                y: y + LABEL_GAP,
                w: WIDTH,
                h: FIELD_H,
            };
            y += LABEL_GAP + FIELD_H + FIELD_GAP;
        }
        y += 10.0;
        let shared: Vec<usize> = (0..self.buttons.len())
            .filter(|&i| self.buttons[i].action != Action::Cycle)
            .collect();
        for i in 0..self.buttons.len() {
            if self.buttons[i].action == Action::Cycle {
                self.buttons[i].rect = Rect {
                    x,
                    y,
                    w: WIDTH,
                    h: BUTTON_H,
                };
                y += BUTTON_H + BUTTON_GAP;
            }
        }
        let n = shared.len().max(1) as f32;
        let w = (WIDTH - (n - 1.0) * BUTTON_GAP) / n;
        for (k, &i) in shared.iter().enumerate() {
            self.buttons[i].rect = Rect {
                x: x + k as f32 * (w + BUTTON_GAP),
                y,
                w,
                h: BUTTON_H,
            };
        }
        self.labels = self
            .spec
            .buttons
            .iter()
            .map(|b| {
                Text::new(
                    fonts,
                    &crate::lang::label(&b.label),
                    &scale,
                    18.0,
                    Weight::SEMIBOLD,
                    0.01,
                )
            })
            .collect();
        for i in 0..self.fields.len() {
            self.keep_caret_visible(i);
        }
    }

    pub fn field(&self, i: usize) -> &TextField {
        &self.fields[i].field
    }

    /// Shows at most `lines` lines of the message at once; the wheel scrolls the rest
    /// ([`FormScreen::wheel`]).
    pub fn set_message_window(&mut self, lines: usize, fonts: &Fonts) {
        self.window = Some(lines.max(1));
        self.layout(self.scale, fonts);
    }

    /// The wheel turned `notches` (positive: up) over the form: a windowed message
    /// scrolls a line a notch, one too long for the window glides as a list does.
    pub fn wheel(&mut self, notches: f32) {
        if self.flowing {
            self.flow.wheel(notches);
            return;
        }
        let Some(shown) = self.window else { return };
        let most = self.message.len().saturating_sub(shown);
        let by = notches.round() as i64;
        self.scroll = (self.scroll as i64 - by).clamp(0, most as i64) as usize;
    }

    /// The first message line shown, and how many there are.
    pub fn message_scroll(&self) -> (usize, usize) {
        (self.scroll, self.message.len())
    }

    /// Whether the message is too long for the window and scrolls.
    pub fn message_scrolls(&self) -> bool {
        self.flowing
    }

    /// How far a message too long for the window is scrolled to (UI units), and
    /// how far it can be.
    pub fn message_offset(&self) -> (f32, f32) {
        (self.flow.scroll_target(), self.flow.max_scroll())
    }

    /// Where a message too long for the window shows (UI units).
    pub fn message_area(&self) -> Option<Rect> {
        self.flowing.then_some(self.flow.area)
    }

    /// A key that scrolls a message too long for the window: true if it scrolled. At
    /// the end it is going to, it doesn't (an arrow then moves the focus, as vanilla's
    /// `AbstractTextAreaWidget.keyPressed` passes on a key that didn't scroll).
    pub fn scroll_key(&mut self, key: ScrollKey) -> bool {
        if !self.flowing {
            return false;
        }
        let before = self.flow.scroll_target();
        let page = (self.flow.area.h - MESSAGE_LINE_H).max(MESSAGE_LINE_H);
        self.flow.scroll_by(match key {
            ScrollKey::Up => -MESSAGE_LINE_H,
            ScrollKey::Down => MESSAGE_LINE_H,
            ScrollKey::PageUp => -page,
            ScrollKey::PageDown => page,
            ScrollKey::Home => f32::NEG_INFINITY,
            ScrollKey::End => f32::INFINITY,
        });
        self.flow.scroll_target() != before
    }

    /// Reduced motion: buttons keep their size, a long message jumps where it scrolls.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.states.set_reduce_motion(on);
        self.flow.set_reduce_motion(on);
    }

    pub fn field_count(&self) -> usize {
        self.fields.len()
    }

    /// Enables or disables button `i` (counted among the buttons only).
    pub fn set_button_enabled(&mut self, i: usize, on: bool) {
        self.states.set_enabled(self.fields.len() + i, on);
    }

    pub fn button_enabled(&self, i: usize) -> bool {
        self.states.enabled(self.fields.len() + i)
    }

    /// Relabels button `i` (a choice button showing its new value).
    pub fn set_button_label(&mut self, i: usize, fonts: &Fonts, label: &str) {
        self.spec.buttons[i].label = label.to_owned();
        self.labels[i] = Text::new(fonts, label, &self.scale, 18.0, Weight::SEMIBOLD, 0.01);
    }

    /// The focused field, if focus is on one.
    pub fn focused_field(&self) -> Option<usize> {
        self.states.focused().filter(|&i| i < self.fields.len())
    }

    /// The control (fields, then buttons) at `(x, y)` (UI units).
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.fields
            .iter()
            .position(|f| f.rect.contains(x, y))
            .or_else(|| {
                self.buttons
                    .iter()
                    .position(|b| b.rect.contains(x, y))
                    .map(|i| i + self.fields.len())
            })
    }

    /// The left button went down at `(x, y)`; a click in a field places the caret
    /// (`select` with Shift extends the selection).
    pub fn mouse_down(&mut self, x: f32, y: f32, select: bool) {
        let hit = self.hit(x, y);
        self.states.mouse_down(hit);
        if let Some(i) = hit.filter(|&i| i < self.fields.len()) {
            let f = &mut self.fields[i];
            let px = (x - f.rect.x - FIELD_PAD) * self.scale.px + f.scroll;
            let at = f
                .stops
                .iter()
                .min_by(|a, b| (a.1 - px).abs().total_cmp(&(b.1 - px).abs()))
                .map_or(0, |s| s.0);
            f.field.move_to(at, select);
            self.blink = 0.0;
        }
    }

    /// The left button went up at `(x, y)`: the action of the button released over.
    pub fn mouse_up(&mut self, x: f32, y: f32) -> Option<Action> {
        let i = self.states.mouse_up(self.hit(x, y))?;
        let b = i.checked_sub(self.fields.len())?;
        Some(self.buttons[b].action)
    }

    /// Edits the focused field with `edit`, then shapes it again.
    pub fn edit(&mut self, fonts: &Fonts, edit: impl FnOnce(&mut TextField)) {
        let Some(i) = self.focused_field() else {
            return;
        };
        edit(&mut self.fields[i].field);
        let f = &mut self.fields[i];
        (f.shaped, f.stops) = shape_value(fonts, &self.scale, f.field.value());
        self.blink = 0.0;
        self.keep_caret_visible(i);
    }

    fn keep_caret_visible(&mut self, i: usize) {
        let s = self.scale;
        let f = &mut self.fields[i];
        let inner = (f.rect.w - 2.0 * FIELD_PAD) * s.px;
        let caret = f
            .stops
            .iter()
            .find(|st| st.0 == f.field.caret())
            .map_or(0.0, |st| st.1);
        let total = f.stops.last().map_or(0.0, |st| st.1);
        if caret - f.scroll > inner {
            f.scroll = caret - inner;
        }
        if caret < f.scroll {
            f.scroll = caret;
        }
        f.scroll = f.scroll.min((total - inner).max(0.0)).max(0.0);
    }

    /// Advances the caret's blink and the buttons' motion.
    pub fn update(&mut self, dt: f32) {
        self.blink = (self.blink + dt.max(0.0)) % 1.0;
        self.states.update(dt);
        self.flow.update(dt);
    }

    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        let nf = self.fields.len();
        if let Some(atlas) = atlas {
            self.title
                .centred(text, atlas, s, self.title_rect, WHITE_TEXT);
            match self.message_view {
                // The lines where they have scrolled to, fading at an edge while there is
                // more beyond it (a little room at the sides for overhanging glyphs).
                _ if self.flowing => {
                    let mut clip = self.flow.clip(s, 0.0);
                    clip.rect[0] -= 8.0 * s.px;
                    clip.rect[2] += 8.0 * s.px;
                    text.set_clip(clip);
                    for (i, (t, _)) in self.message.iter().enumerate() {
                        let r = self.flow.row_rect(i);
                        if self.flow.shows(r, 0.0) {
                            t.centred(text, atlas, s, r, SOFT);
                        }
                    }
                    text.set_clip(Clip::NONE);
                }
                None => {
                    // Always clip the message area so tall combining marks or overhanging
                    // glyphs cannot paint over the title or buttons.
                    if let (Some((_, first)), Some((_, last))) =
                        (self.message.first(), self.message.last())
                    {
                        let box_rect = Rect {
                            x: first.x,
                            y: first.y,
                            w: first.w,
                            h: (last.y + last.h - first.y).max(0.0),
                        };
                        text.set_clip(Clip::rect(super::px_rect(s, box_rect)));
                        for (t, r) in &self.message {
                            t.centred(text, atlas, s, *r, SOFT);
                        }
                        text.set_clip(Clip::NONE);
                    }
                }
                Some(view) => {
                    // The lines scrolled to, in the message's place.
                    text.set_clip(Clip::rect(super::px_rect(s, view)));
                    let up = self.scroll as f32 * MESSAGE_LINE_H;
                    for (t, r) in &self.message {
                        let r = Rect { y: r.y - up, ..*r };
                        if r.y + r.h > view.y && r.y < view.y + view.h {
                            t.centred(text, atlas, s, r, SOFT);
                        }
                    }
                    text.set_clip(Clip::NONE);
                }
            }
            if let Some((t, r)) = &self.code {
                t.centred(text, atlas, s, *r, WHITE_TEXT);
            }
        }
        // Where a scrolled message is: a thin bar beside it.
        if let Some(view) = self.message_view {
            let total = self.message.len().max(1) as f32;
            let shown = view.h / MESSAGE_LINE_H;
            let bar = Rect {
                x: view.x + view.w + 8.0,
                y: view.y + view.h * self.scroll as f32 / total,
                w: 3.0,
                h: (view.h * shown / total).max(8.0),
            };
            shapes.rounded(s, bar, 1.5, BAR);
        }
        if self.flowing {
            let view = self.flow.area;
            let most = self.flow.max_scroll();
            let h = (view.h * view.h / (view.h + most)).max(8.0);
            let at = if most > 0.0 {
                self.flow.offset() / most
            } else {
                0.0
            };
            let bar = Rect {
                x: view.x + view.w + 8.0,
                y: view.y + (view.h - h) * at,
                w: 3.0,
                h,
            };
            shapes.rounded(s, bar, 1.5, BAR);
        }
        for (i, f) in self.fields.iter().enumerate() {
            let focused = self.states.focused() == Some(i);
            let look = self.states.look(i);
            let tint = mix(
                FIELD_TINT,
                FIELD_HOVER,
                look.hover.max(f32::from(u8::from(focused))),
            );
            shapes.glass_rect(s, f.rect, FIELD_RADIUS, tint, 0.6);
            draw_focus_ring(
                shapes,
                s,
                f.rect,
                FIELD_RADIUS,
                if focused { 1.0 } else { look.focus },
            );
            let inner = Rect {
                x: f.rect.x + FIELD_PAD - 2.0,
                y: f.rect.y,
                w: f.rect.w - 2.0 * FIELD_PAD + 4.0,
                h: f.rect.h,
            };
            let clip = Clip::rect(super::px_rect(s, inner));
            let x0 = (f.rect.x + FIELD_PAD) * s.px - f.scroll;
            let cy = (f.rect.y + 0.5 * f.rect.h) * s.px;
            let pos = |at: usize| f.stops.iter().find(|st| st.0 == at).map_or(0.0, |st| st.1);
            shapes.set_clip(clip);
            let sel = f.field.selection();
            if focused && !sel.is_empty() {
                let (a, b) = (x0 + pos(sel.start), x0 + pos(sel.end));
                let h = 24.0 * s.px;
                shapes.rounded(
                    s,
                    Rect {
                        x: a / s.px,
                        y: (cy - 0.5 * h) / s.px,
                        w: (b - a) / s.px,
                        h: h / s.px,
                    },
                    3.0,
                    SELECTION,
                );
            }
            if focused && self.blink < BLINK_ON {
                let x = x0 + pos(f.field.caret());
                let h = 22.0 * s.px;
                shapes.rounded(
                    s,
                    Rect {
                        x: x / s.px - 0.5 * CARET_W,
                        y: (cy - 0.5 * h) / s.px,
                        w: CARET_W,
                        h: h / s.px,
                    },
                    1.0,
                    WHITE_TEXT,
                );
            }
            shapes.set_clip(Clip::NONE);
            let Some(atlas) = atlas else { continue };
            f.label
                .draw_at(text, atlas, s, f.rect.x + 4.0, f.rect.y - 9.0, FAINT);
            text.set_clip(clip);
            if f.field.value().is_empty() {
                f.hint.left_in(
                    text,
                    atlas,
                    s,
                    Rect {
                        x: f.rect.x + FIELD_PAD,
                        ..f.rect
                    },
                    [0.85, 0.87, 1.0, 0.3],
                );
            } else {
                text.line(
                    atlas,
                    &f.shaped.line,
                    x0,
                    cy + 0.5 * f.shaped.cap,
                    WHITE_TEXT,
                );
            }
            text.set_clip(Clip::NONE);
        }
        for (i, (b, label)) in self.buttons.iter().zip(&self.labels).enumerate() {
            let c = nf + i;
            draw_button(
                shapes,
                text,
                atlas,
                s,
                b.rect,
                label,
                self.states.look(c),
                self.states.enabled(c),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::WEIGHTS;

    #[test]
    fn typing_filters_and_stops_at_the_limit() {
        let mut f = TextField::new("", 5);
        f.insert("a§b\tc");
        assert_eq!(f.value(), "abc");
        f.insert("defgh");
        assert_eq!(f.value(), "abcde");
        // A clef is two UTF-16 units and does not fit in one.
        let mut f = TextField::new("abcd", 5);
        f.insert("𝄞");
        assert_eq!(f.value(), "abcd");
    }

    #[test]
    fn caret_moves_and_selection_edits() {
        let mut f = TextField::new("play.example.org", 128);
        assert_eq!(f.caret(), 16);
        f.step(false, false, true);
        f.step(false, false, true);
        assert_eq!(f.selected_text(), "rg");
        f.insert("net");
        assert_eq!(f.value(), "play.example.onet");
        f.select_all();
        f.backspace(false);
        assert_eq!(f.value(), "");
        let mut f = TextField::new("héllo wörld  again", 128);
        f.home(false);
        f.step(true, true, false);
        assert_eq!(f.caret(), "héllo ".len());
        f.step(true, true, false);
        assert_eq!(f.caret(), "héllo wörld  ".len());
        f.backspace(true);
        assert_eq!(f.value(), "héllo again");
        f.step(false, false, false);
        f.delete(false);
        assert_eq!(f.value(), "hélloagain");
        f.home(false);
        f.step(true, false, false);
        f.step(true, false, false);
        assert_eq!(f.caret(), "hé".len());
    }

    #[test]
    fn form_lays_out_and_focuses_the_first_field() {
        let fonts = Fonts::new(&WEIGHTS);
        let spec = FormSpec {
            title: "Add Server".into(),
            message: vec![],
            centre: Default::default(),
            code: None,
            fields: vec![
                Field {
                    label: "Server Name".into(),
                    value: "".into(),
                    max: 32,
                    hint: "Minecraft Server".into(),
                },
                Field {
                    label: "Server Address".into(),
                    value: "".into(),
                    max: 128,
                    hint: "".into(),
                },
            ],
            buttons: vec![
                FormButton {
                    label: "Resource Packs: Prompt".into(),
                    action: Action::Cycle,
                },
                FormButton {
                    label: "Done".into(),
                    action: Action::Confirm,
                },
                FormButton {
                    label: "Cancel".into(),
                    action: Action::Cancel,
                },
            ],
        };
        let mut form = FormScreen::new(UiScale::new(1600, 900), &fonts, spec);
        assert_eq!(form.focused_field(), Some(0));
        form.edit(&fonts, |f| f.insert("My server"));
        assert_eq!(form.field(0).value(), "My server");
        // The cycle button spans the column; Done and Cancel share a row below it.
        let [cycle, done, cancel] = [0, 1, 2].map(|i| form.buttons[i].rect);
        assert_eq!(cycle.w, WIDTH);
        assert!(done.y > cycle.y && done.y == cancel.y && cancel.x > done.x);
        // Clicking the address field focuses it; releasing on Done acts.
        let addr = form.fields[1].rect;
        form.mouse_down(addr.x + 5.0, addr.y + 5.0, false);
        assert_eq!(form.focused_field(), Some(1));
        form.mouse_down(done.x + 5.0, done.y + 5.0, false);
        assert_eq!(
            form.mouse_up(done.x + 5.0, done.y + 5.0),
            Some(Action::Confirm)
        );
        form.set_button_enabled(1, false);
        form.mouse_down(done.x + 5.0, done.y + 5.0, false);
        assert_eq!(form.mouse_up(done.x + 5.0, done.y + 5.0), None);
    }

    #[test]
    fn a_form_centres_its_field_or_its_message() {
        let fonts = Fonts::new(&WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let middle = 0.5 * scale.height;
        let button = |label: &str, action| FormButton {
            label: label.into(),
            action,
        };
        let direct = |centre| FormSpec {
            title: "Direct Connect".into(),
            message: vec![],
            centre,
            code: None,
            fields: vec![Field {
                label: "Server Address".into(),
                value: "".into(),
                max: 128,
                hint: "".into(),
            }],
            buttons: vec![
                button("Join Server", Action::Confirm),
                button("Cancel", Action::Cancel),
            ],
        };
        let form = FormScreen::new(scale, &fonts, direct(Centre::Field));
        let r = form.fields[0].rect;
        assert!((r.y + 0.5 * r.h - middle).abs() < 0.01, "{r:?}");
        // The whole form sits higher, the field above the middle.
        let form = FormScreen::new(scale, &fonts, direct(Centre::Form));
        assert!(form.fields[0].rect.y + 0.5 * FIELD_H < middle - 1.0);

        let connecting = |centre| FormSpec {
            title: "doss".into(),
            message: vec!["Encrypting...".into()],
            centre,
            code: None,
            fields: vec![],
            buttons: vec![button("Cancel", Action::Cancel)],
        };
        let form = FormScreen::new(scale, &fonts, connecting(Centre::Message));
        let r = form.message[0].1;
        assert!((r.y + 0.5 * r.h - middle).abs() < 0.01, "{r:?}");
        let form = FormScreen::new(scale, &fonts, connecting(Centre::Form));
        assert!((form.message[0].1.y + 0.5 * MESSAGE_LINE_H - middle).abs() > 1.0);
        // A form without the part named centres as a whole.
        let plain = FormScreen::new(scale, &fonts, connecting(Centre::Field));
        assert_eq!(plain.title_rect, form.title_rect);
    }

    #[test]
    fn messages_wrap_to_the_form_by_width() {
        let fonts = Fonts::new(&WEIGHTS);
        let style = MESSAGE_STYLE.with_px(1.0);
        let w = |s: &str| fonts.shape(s, style).width;
        assert_eq!(wrap_to(&fonts, "Short.", style, 440.0), ["Short."]);
        let long = "You were kicked from the server because the server is restarting now";
        let lines = wrap_to(&fonts, long, style, 300.0);
        assert!(
            lines.len() > 1 && lines.iter().all(|l| w(l) <= 300.0),
            "{lines:?}"
        );
        assert_eq!(lines.join(" "), long);
        // Text without spaces breaks between characters.
        let cjk = "服务器正在重新启动请稍后再试服务器正在重新启动请稍后再试服务器正在重新启动";
        let lines = wrap_to(&fonts, cjk, style, 200.0);
        assert!(
            lines.len() > 1 && lines.iter().all(|l| w(l) <= 200.0),
            "{lines:?}"
        );
        assert_eq!(lines.concat(), cjk);
        assert!(
            lines.iter().skip(1).all(|l| !l.starts_with('。')),
            "{lines:?}"
        );
        let lines = wrap_to(&fonts, "一二三四五。六", style, w("一二三四五"));
        assert_eq!(lines, ["一二三四五。", "六"]);
    }

    fn conduct(lines: usize) -> FormSpec {
        FormSpec {
            title: "Code of Conduct".into(),
            message: (0..lines).map(|i| format!("Rule {i}: be kind.")).collect(),
            code: None,
            fields: vec![],
            buttons: ["Don't Ask Again", "Accept", "Decline"]
                .into_iter()
                .zip([Action::Cycle, Action::Confirm, Action::Cancel])
                .map(|(label, action)| FormButton {
                    label: label.into(),
                    action,
                })
                .collect(),
            centre: Centre::Form,
        }
    }

    /// The message lines' clips, as drawn.
    fn message_clips(form: &FormScreen, fonts: &Fonts) -> Vec<Clip> {
        let mut atlas = GlyphAtlas::new(1024);
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        form.draw(&mut shapes, &mut text, Some(&atlas));
        atlas.add_many(fonts, &text.take_missing());
        text.clear();
        form.draw(&mut shapes, &mut text, Some(&atlas));
        let area = form.message_area().unwrap();
        let s = form.scale;
        text.quads()
            .iter()
            .filter(|q| {
                q.rect[1] / s.px > area.y - 20.0 && q.rect[3] / s.px < area.y + area.h + 20.0
            })
            .map(|q| q.clip)
            .collect()
    }

    /// A message taller than the window has room for scrolls in the room there is, the
    /// buttons on screen: the wheel glides it, the keys step it within its ends, and it
    /// fades at an edge only while there is more beyond it. One that fits doesn't.
    #[test]
    fn a_message_too_long_for_the_window_scrolls_and_the_buttons_stay() {
        let fonts = Fonts::new(&WEIGHTS);
        let s = UiScale::new(1280, 720);
        let mut long = FormScreen::new(s, &fonts, conduct(80));
        assert!(long.message_scrolls());
        for b in &long.buttons {
            assert!(b.rect.y >= EDGE && b.rect.y + b.rect.h <= s.height - EDGE + 0.01);
        }
        let area = long.message_area().unwrap();
        assert!(area.y > long.title_rect.y && area.h >= LEAST_LINES * MESSAGE_LINE_H);
        let most = 80.0 * MESSAGE_LINE_H - area.h;
        assert_eq!(long.message_offset(), (0.0, most));
        assert!(!long.scroll_key(ScrollKey::Up), "at the start already");
        assert!(long.scroll_key(ScrollKey::Down));
        assert_eq!(long.message_offset().0, MESSAGE_LINE_H);
        assert!(long.scroll_key(ScrollKey::PageDown));
        assert_eq!(long.message_offset().0, area.h);
        assert!(long.scroll_key(ScrollKey::End));
        assert_eq!(long.message_offset().0, most);
        assert!(!long.scroll_key(ScrollKey::Down) && !long.scroll_key(ScrollKey::End));
        assert!(long.scroll_key(ScrollKey::PageUp));
        assert_eq!(long.message_offset().0, most - area.h + MESSAGE_LINE_H);
        assert!(long.scroll_key(ScrollKey::Home));
        long.update(1.0);
        assert_eq!(long.message_offset().0, 0.0);
        // At the start only the lower edge fades.
        let clips = message_clips(&long, &fonts);
        assert!(!clips.is_empty());
        assert!(
            clips
                .iter()
                .all(|c| c.fade_top == 0.0 && c.fade_bottom > 0.0)
        );
        // The wheel glides, as the lists do.
        long.wheel(-1.0);
        let target = long.message_offset().0;
        assert!(target > 0.0);
        long.update(0.02);
        assert!(long.flow.offset() > 0.0 && long.flow.offset() < target);
        long.update(1.0);
        assert_eq!(long.flow.offset(), target);
        // At the end only the upper edge does.
        long.scroll_key(ScrollKey::End);
        long.update(1.0);
        let clips = message_clips(&long, &fonts);
        assert!(
            clips
                .iter()
                .all(|c| c.fade_top > 0.0 && c.fade_bottom == 0.0)
        );
        // Larger menus (less room) keep the place.
        long.layout(UiScale::sized(1280, 720, 1.3), &fonts);
        let (at, most) = long.message_offset();
        assert!(
            at == 80.0 * MESSAGE_LINE_H - area.h && most > at,
            "{at} {most}"
        );
        assert!(long.message_area().unwrap().h < area.h);
        // Reduced motion: it jumps.
        long.set_reduce_motion(true);
        long.scroll_key(ScrollKey::Home);
        long.update(0.001);
        assert_eq!(long.flow.offset(), 0.0);
        // A message that fits shows as it did, all of it.
        let short = FormScreen::new(s, &fonts, conduct(4));
        assert!(!short.message_scrolls() && short.message_area().is_none());
        assert_eq!(short.message.len(), 4);
        let mut short = short;
        assert!(!short.scroll_key(ScrollKey::End));
    }

    /// A long message shows a window of its lines, scrolled by the wheel, within its
    /// ends; the form's height follows the window, not the message.
    #[test]
    fn a_windowed_message_scrolls_within_its_lines() {
        let fonts = Fonts::new(&WEIGHTS);
        let spec = |lines: usize| FormSpec {
            title: "Prompt".into(),
            message: (0..lines).map(|i| format!("line {i}")).collect(),
            centre: Default::default(),
            code: None,
            fields: Vec::new(),
            buttons: vec![FormButton {
                label: "Yes".into(),
                action: Action::Confirm,
            }],
        };
        let scale = UiScale::new(1600, 900);
        let mut long = FormScreen::new(scale, &fonts, spec(40));
        long.set_message_window(5, &fonts);
        let mut short = FormScreen::new(scale, &fonts, spec(5));
        short.set_message_window(5, &fonts);
        assert_eq!(long.buttons[0].rect.y, short.buttons[0].rect.y);
        assert_eq!(long.message_scroll(), (0, 40));
        long.wheel(-3.0);
        assert_eq!(long.message_scroll(), (3, 40));
        long.wheel(-100.0);
        assert_eq!(long.message_scroll(), (35, 40));
        long.wheel(1000.0);
        assert_eq!(long.message_scroll(), (0, 40));
        // A message that fits doesn't scroll.
        short.wheel(-3.0);
        assert_eq!(short.message_scroll(), (0, 5));
    }

    #[test]
    fn wrap_to_breaks_long_closing_punctuation_runs_fast() {
        let fonts = Fonts::new(&WEIGHTS);
        let style = MESSAGE_STYLE.with_px(1.0);
        let run = "。".repeat(2000);
        let lines = wrap_to(&fonts, &run, style, 200.0);
        assert!(
            lines.len() > 20,
            "expected wrapped lines, got {}",
            lines.len()
        );
        assert_eq!(lines.concat(), run);
    }

    /// A long word costs a few short measurements a line, not the whole rest each time:
    /// counted in characters measured, with every character one unit wide.
    #[test]
    fn wrapping_a_long_word_measures_little_of_it() {
        let measured = std::cell::Cell::new(0usize);
        let width = |s: &str| {
            let n = s.chars().count();
            measured.set(measured.get() + n);
            n as f32
        };
        for text in ["字".repeat(2000), "。".repeat(2000), "a".repeat(2000)] {
            measured.set(0);
            let lines = wrap_by(&text, 25.0, width);
            assert_eq!(lines.concat(), text);
            assert!(lines.iter().all(|l| l.chars().count() <= 26), "{lines:?}");
            assert!(lines.len() >= 2000 / 26);
            // About 2000 for the whole text at first, then under 20 measurements of
            // under 50 characters for each of 80 lines.
            assert!(
                measured.get() < 2000 * 2 + 80 * 20 * 50,
                "{}",
                measured.get()
            );
        }
        // Spaces still break first, and a fitting rest takes the next word.
        let measured_words = wrap_by("aaaaaaaaaa bb cc", 5.0, |s: &str| s.chars().count() as f32);
        assert_eq!(measured_words, ["aaaaa", "aaaaa", "bb cc"]);
    }
}
