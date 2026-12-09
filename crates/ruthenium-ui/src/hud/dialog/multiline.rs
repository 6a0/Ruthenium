//! `MultilineTextField` as a dialog's `MultiLineEditBox` runs it: the text in lines no
//! wider than the box (broken at spaces, and at each line feed), the caret and the
//! selection, typing under a character limit (in UTF-16 units) and a line limit,
//! deleting, and moving by character, word, line and to a point.

use ruthenium_assets::Font;

/// One line of the text: where it begins and ends (byte offsets; the end before the
/// space or line feed it was broken at).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineView {
    pub begin: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MultiField {
    value: String,
    cursor: usize,
    anchor: usize,
    width: i32,
    char_limit: usize,
    line_limit: Option<usize>,
    lines: Vec<LineView>,
}

fn advance(font: &Font, c: char) -> f32 {
    font.glyph(c).advance(false)
}

/// `StringSplitter.splitLines` over plain text, keeping where each line is.
fn split_lines(value: &str, width: i32, font: &Font) -> Vec<LineView> {
    let max = width.max(1) as f32;
    let mut out = Vec::new();
    let mut start = 0;
    loop {
        let rest = &value[start..];
        let (mut taken, mut wide, mut space) = (0.0f32, false, None);
        let mut cut = None;
        for (i, c) in rest.char_indices() {
            if c == '\n' {
                cut = Some((start + i, start + i + 1));
                break;
            }
            if c == ' ' {
                space = Some(i);
            }
            let a = advance(font, c);
            taken += a;
            if wide && taken > max {
                let at = space.unwrap_or(i);
                let skip = usize::from(space.is_some());
                cut = Some((start + at, start + at + skip));
                break;
            }
            wide |= a != 0.0;
        }
        match cut {
            Some((end, next)) => {
                out.push(LineView { begin: start, end });
                start = next;
            }
            None => {
                out.push(LineView {
                    begin: start,
                    end: value.len(),
                });
                return out;
            }
        }
    }
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

impl MultiField {
    pub fn new(width: i32, char_limit: usize, line_limit: Option<usize>) -> MultiField {
        MultiField {
            value: String::new(),
            cursor: 0,
            anchor: 0,
            width,
            char_limit,
            line_limit,
            lines: vec![LineView { begin: 0, end: 0 }],
        }
    }

    fn relayout(&mut self, font: &Font) {
        self.lines = split_lines(&self.value, self.width, font);
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn lines(&self) -> &[LineView] {
        &self.lines
    }

    /// The selection, from its first byte to past its last.
    pub fn selected(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    /// `getLineAtCursor`.
    pub fn line_at_cursor(&self) -> usize {
        self.lines
            .iter()
            .position(|l| self.cursor >= l.begin && self.cursor <= l.end)
            .unwrap_or(self.lines.len().saturating_sub(1))
    }

    /// `setValue` (the dialog's initial text, cut to the character limit and not to the
    /// line limit's, as `allowOverflowLineLimit` false would only refuse it).
    pub fn set_value(&mut self, value: &str, font: &Font) {
        let mut v = String::new();
        for c in value.chars() {
            if units(&v) + c.len_utf16() > self.char_limit {
                break;
            }
            v.push(c);
        }
        let old = std::mem::replace(&mut self.value, v);
        self.relayout(font);
        if self.line_limit.is_some_and(|n| self.lines.len() > n) {
            self.value = old;
            self.relayout(font);
        }
        self.cursor = self.value.len();
        self.anchor = self.cursor;
    }

    /// `setValue(value, true)`: sets the text up to `char_limit` without refusing text
    /// that wraps past `line_limit` (`BookEditScreen.updatePageContent`).
    pub fn set_value_allow_overflow(&mut self, value: &str, font: &Font) {
        let mut v = String::new();
        for c in value.chars() {
            if units(&v) + c.len_utf16() > self.char_limit {
                break;
            }
            v.push(c);
        }
        self.value = v;
        self.relayout(font);
        self.cursor = self.value.len();
        self.anchor = self.cursor;
    }

    /// `insertText`: over the selection, as much as the character limit leaves room
    /// for, if the lines stay within their limit.
    pub fn insert(&mut self, text: &str, font: &Font) {
        let filtered: String = text
            .chars()
            .filter(|&c| c == '\n' || (c != '\u{a7}' && c >= ' ' && c != '\u{7f}'))
            .collect();
        let (a, b) = self.selected();
        let room = self
            .char_limit
            .saturating_sub(units(&self.value) - units(&self.value[a..b]));
        let mut take = String::new();
        for c in filtered.chars() {
            if units(&take) + c.len_utf16() > room {
                break;
            }
            take.push(c);
        }
        let mut next = self.value.clone();
        next.replace_range(a..b, &take);
        let lines = split_lines(&next, self.width, font);
        if self.line_limit.is_some_and(|n| lines.len() > n) {
            return;
        }
        self.value = next;
        self.lines = lines;
        self.cursor = a + take.len();
        self.anchor = self.cursor;
    }

    fn prev_char(&self, at: usize) -> usize {
        self.value[..at]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next_char(&self, at: usize) -> usize {
        self.value[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }

    /// `getWordPosition`-like: to the start of the word before, or past the word after.
    fn word(&self, at: usize, forward: bool) -> usize {
        let v = &self.value;
        if forward {
            let mut i = at;
            while i < v.len() && v[i..].starts_with(' ') {
                i += 1;
            }
            while i < v.len() && !v[i..].starts_with(' ') {
                i = self.next_char(i);
            }
            i
        } else {
            let mut i = at;
            while i > 0 && v[..i].ends_with(' ') {
                i -= 1;
            }
            while i > 0 && !v[..i].ends_with(' ') {
                i = self.prev_char(i);
            }
            i
        }
    }

    fn move_to(&mut self, at: usize, select: bool) {
        self.cursor = at.min(self.value.len());
        if !select {
            self.anchor = self.cursor;
        }
    }

    /// The caret to the line `dy` away, as near the same width in as it can be.
    fn move_line(&mut self, dy: i32, select: bool, font: &Font) {
        let line = self.line_at_cursor() as i32;
        let target = line + dy;
        if target < 0 || target >= self.lines.len() as i32 {
            return;
        }
        let here = self.lines[line as usize];
        let x: f32 = self.value[here.begin..self.cursor]
            .chars()
            .map(|c| advance(font, c))
            .sum();
        let to = self.at_x(self.lines[target as usize], x, font);
        self.move_to(to, select);
    }

    fn at_x(&self, line: LineView, x: f32, font: &Font) -> usize {
        let mut used = 0.0;
        for (i, c) in self.value[line.begin..line.end].char_indices() {
            used += advance(font, c);
            if used > x {
                return line.begin + i;
            }
        }
        line.end
    }

    /// `seekCursorToPoint`: the caret to the character at `(x, y)` from the text's top
    /// left.
    pub fn seek(&mut self, x: f64, y: f64, select: bool, font: &Font) {
        let line = ((y / 9.0).floor().max(0.0) as usize).min(self.lines.len().saturating_sub(1));
        let to = self.at_x(self.lines[line], x as f32, font);
        self.move_to(to, select);
    }

    /// A key (`MultilineTextField.keyPressed`): whether it was taken, and what to put on
    /// the clipboard.
    pub fn key(
        &mut self,
        key: Key,
        shift: bool,
        ctrl: bool,
        clipboard: &str,
        font: &Font,
    ) -> (bool, Option<String>) {
        let (a, b) = self.selected();
        match key {
            Key::SelectAll => {
                self.anchor = 0;
                self.cursor = self.value.len();
            }
            Key::Copy => return (true, Some(self.value[a..b].to_owned())),
            Key::Cut => {
                let cut = self.value[a..b].to_owned();
                self.insert("", font);
                return (true, Some(cut));
            }
            Key::Paste => self.insert(clipboard, font),
            Key::Enter => self.insert("\n", font),
            Key::Backspace | Key::Delete => {
                if !self.has_selection() {
                    let forward = key == Key::Delete;
                    let to = match (ctrl, forward) {
                        (true, f) => self.word(self.cursor, f),
                        (false, true) => self.next_char(self.cursor),
                        (false, false) => self.prev_char(self.cursor),
                    };
                    self.anchor = to;
                }
                self.insert("", font);
            }
            Key::Left | Key::Right => {
                let forward = key == Key::Right;
                let to = if ctrl {
                    self.word(self.cursor, forward)
                } else if self.has_selection() && !shift {
                    if forward { b } else { a }
                } else if forward {
                    self.next_char(self.cursor)
                } else {
                    self.prev_char(self.cursor)
                };
                self.move_to(to, shift);
            }
            Key::Up => self.move_line(-1, shift, font),
            Key::Down => self.move_line(1, shift, font),
            Key::Home => {
                let to = if ctrl {
                    0
                } else {
                    self.lines[self.line_at_cursor()].begin
                };
                self.move_to(to, shift);
            }
            Key::End => {
                let to = if ctrl {
                    self.value.len()
                } else {
                    self.lines[self.line_at_cursor()].end
                };
                self.move_to(to, shift);
            }
            Key::Other => return (false, None),
        }
        (true, None)
    }
}

/// The keys the field reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    SelectAll,
    Copy,
    Cut,
    Paste,
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Other,
}
