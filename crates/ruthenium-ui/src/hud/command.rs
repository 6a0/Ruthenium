//! A command block minecart's screen (`AbstractCommandBlockEditScreen`,
//! `MinecartCommandBlockEditScreen`): the command with its suggestions, the last output and
//! whether it is kept, Done and Cancel.

use std::sync::{Arc, LazyLock};
use std::time::Instant;

use ruthenium_assets::Font;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::text::nick::NickSwap;
use ruthenium_protocol::text::{Lang, StyledText};
use ruthenium_sim::command::suggest::{CommandSuggestions, Ctx, Input, Key, ListRect, Rules};
use ruthenium_sim::menu::work::edit_box::{EditBox, EditKey};

use super::book::{blink_visible, byte_at_utf16, contains, edit_key_for, translated_tag};
use super::dialog::{DialogLayers, UiEvent, UiKey, scancode, scroll_to};
use super::text::{EditLine, HudMemory, SuggestPlace, Wrap, head_by_width};
use super::{HudLayout, HudSprites, SuggestDraw, SuggestListDraw, WHITE};

/// `setMaxLength` of both boxes.
const MAX_LENGTH: usize = 32_500;
/// `getPreviousY`.
const PREVIOUS_Y: i32 = 150;
/// The labels' colour (`-6250336`), and an edit box's text, editable and not
/// (`DEFAULT_TEXT_COLOR`, `textColorUneditable`).
const LABEL: u32 = 0xFFA0_A0A0;
const TEXT: u32 = 0xFFE0_E0E0;
const TEXT_UNEDITABLE: u32 = 0xFF70_7070;
/// The suggestions' ground (`Integer.MIN_VALUE`).
const SUGGEST_GROUND: u32 = 0x8000_0000;
/// How soon a second click is a double click (`MouseHandler`).
const DOUBLE_CLICK_MS: u128 = 250;

fn literal(text: &str) -> Arc<Tag> {
    Arc::new(Tag::String(text.into()))
}

static SET_COMMAND: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("advMode.setCommand", Vec::new()));
static COMMAND: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("advMode.command", Vec::new()));
static PREVIOUS_OUTPUT: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated_tag("advMode.previousOutput", Vec::new()));
static DONE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated_tag("gui.done", Vec::new()));
static CANCEL: LazyLock<Arc<Tag>> = LazyLock::new(|| translated_tag("gui.cancel", Vec::new()));
/// `advMode.trackOutput`'s button: kept, not kept.
static TRACK: LazyLock<[Arc<Tag>; 2]> = LazyLock::new(|| [literal("O"), literal("X")]);

/// What the screen asks of its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Escape or Cancel.
    Close,
    /// A button's click sound.
    Click,
    /// Text for the clipboard.
    Copy(String),
    /// The minecart keeps its last output or not (`setTrackOutput`), from now on.
    Track(bool),
    /// `onDone`: the command goes to the server, and the screen closes.
    Done { command: String, track_output: bool },
}

/// Its widgets, in Tab's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Command,
    Previous,
    Track,
    Done,
    Cancel,
}

impl Part {
    const ALL: [Part; 5] = [
        Part::Command,
        Part::Previous,
        Part::Track,
        Part::Done,
        Part::Cancel,
    ];

    /// Where it is on a screen of this size: x, y, width, height.
    fn rect(self, [width, height]: [i32; 2]) -> [i32; 4] {
        let (middle, buttons) = (width / 2, height / 4 + 120 + 12);
        match self {
            Part::Command => [middle - 150, 50, 300, 20],
            Part::Previous => [middle - 150, PREVIOUS_Y, 276, 20],
            Part::Track => [middle + 130, PREVIOUS_Y, 20, 20],
            Part::Done => [middle - 154, buttons, 150, 20],
            Part::Cancel => [middle + 4, buttons, 150, 20],
        }
    }

    /// The next one an arrow key goes to (`nextFocusPathInDirection`, which for these
    /// places comes to this).
    fn arrow(self, code: u32) -> Option<Part> {
        Some(match (self, code) {
            (Part::Command, scancode::DOWN) => Part::Previous,
            (Part::Previous | Part::Track, scancode::UP) => Part::Command,
            (Part::Previous, scancode::DOWN) => Part::Done,
            (Part::Track, scancode::DOWN) => Part::Cancel,
            (Part::Track, scancode::LEFT) => Part::Previous,
            (Part::Done | Part::Cancel, scancode::UP) => Part::Previous,
            (Part::Done, scancode::RIGHT) => Part::Cancel,
            (Part::Cancel, scancode::LEFT) => Part::Done,
            _ => return None,
        })
    }
}

/// An `EditBox`, and where its text is scrolled to (`displayPos`, a byte offset).
#[derive(Debug)]
struct Field {
    edit: EditBox,
    display: usize,
}

impl Field {
    fn new(value: &str) -> Field {
        let mut edit = EditBox::new(MAX_LENGTH);
        edit.set_value(value);
        Field { edit, display: 0 }
    }

    /// The text, scrolled to its caret, and the caret and the selection's other end in
    /// it (bytes).
    fn shown(&mut self, inner: i32, font: &Font) -> (String, usize, usize) {
        let value = self.edit.value();
        let (caret, anchor) = self.edit.cursor();
        let caret = byte_at_utf16(&value, caret);
        self.display = scroll_to(self.display, &value, caret, font, inner);
        let anchor = byte_at_utf16(&value, anchor);
        (value, caret, anchor)
    }

    /// `findClickedPositionInText`: UTF-16 units, for a click `x` from the text's left.
    fn position(&self, x: i32, inner: i32, font: &Font) -> usize {
        let value = self.edit.value();
        let from = self.display.min(value.len());
        let upto = head_by_width(&value[from..], x.min(inner), font);
        value[..from].encode_utf16().count() + upto.encode_utf16().count()
    }
}

/// The command's box as the suggestions see it (places in characters).
struct Suggested<'a> {
    edit: &'a mut EditBox,
    ghost: &'a mut Option<String>,
}

impl Input for Suggested<'_> {
    fn value(&self) -> String {
        self.edit.value()
    }

    fn cursor(&self) -> usize {
        let value = self.edit.value();
        value[..byte_at_utf16(&value, self.edit.cursor().0)]
            .chars()
            .count()
    }

    fn set_value(&mut self, value: &str) {
        self.edit.set_value(value);
    }

    fn set_cursor(&mut self, at: usize) {
        let units = self
            .edit
            .value()
            .chars()
            .take(at)
            .map(char::len_utf16)
            .sum();
        self.edit.move_cursor_to(units, false);
    }

    fn set_suggestion(&mut self, suggestion: Option<String>) {
        *self.ghost = suggestion;
    }
}

/// What drawing the screen reads.
#[allow(missing_debug_implementations)]
pub struct CommandDrawContext<'a> {
    pub sprites: &'a HudSprites,
    pub font: &'a Font,
    pub lang: &'a dyn Lang,
    /// Active Nick Hider swap, if any.
    pub nick: Option<&'a NickSwap>,
}

/// See the module docs.
#[derive(Debug)]
pub struct CommandScreen {
    /// The minecart.
    pub entity: i32,
    command: Field,
    previous: Field,
    /// `getLastOutput` and `isTrackOutput`; the box is yet to be told (`updatePreviousOutput`).
    output: Option<Arc<Tag>>,
    track_output: bool,
    previous_stale: bool,
    suggest: CommandSuggestions,
    ghost: Option<String>,
    /// The suggestions are worked out for the command it opened with.
    ready: bool,
    /// Where their list was last drawn, and the pointer when it is over a line of it.
    list_rect: Option<ListRect>,
    hovered: Option<(i32, i32)>,
    focus: Part,
    focused_at: Instant,
    /// The left button is held on the widget focused.
    dragging: bool,
    last_click: Option<Instant>,
    pointer: (f64, f64),
    size: [i32; 2],
    memory: HudMemory,
}

impl CommandScreen {
    pub fn new(
        entity: i32,
        command: &str,
        output: Option<Arc<Tag>>,
        track_output: bool,
    ) -> CommandScreen {
        let mut suggest = CommandSuggestions::with(Rules::COMMAND_BLOCK);
        suggest.set_allow(true);
        CommandScreen {
            entity,
            command: Field::new(command),
            previous: Field::new("-"),
            output,
            track_output,
            previous_stale: true,
            suggest,
            ghost: None,
            ready: false,
            list_rect: None,
            hovered: None,
            focus: Part::Command,
            focused_at: Instant::now(),
            dragging: false,
            last_click: None,
            pointer: (-1.0, -1.0),
            size: [0, 0],
            memory: HudMemory::default(),
        }
    }

    /// Whether typing goes in the command.
    pub fn wants_text_input(&self) -> bool {
        self.focus == Part::Command
    }

    /// The command as it is typed.
    pub fn command(&self) -> String {
        self.command.edit.value()
    }

    /// The minecart's last output, asked for as it is shown again.
    pub fn set_output(&mut self, output: Option<Arc<Tag>>) {
        self.output = output;
        self.previous_stale = true;
    }

    /// The screen's size. A new one makes the widgets anew (`resize`), with the command
    /// typed kept.
    pub fn layout(&mut self, size: [i32; 2]) {
        if self.size == size {
            return;
        }
        if self.size != [0, 0] {
            self.command = Field::new(&self.command.edit.value());
            self.suggest = CommandSuggestions::with(Rules::COMMAND_BLOCK);
            self.suggest.set_allow(true);
            self.ghost = None;
            self.ready = false;
            self.previous_stale = true;
            self.list_rect = None;
            self.dragging = false;
            self.set_focus(Part::Command);
        }
        self.size = size;
    }

    fn suggest_parts(&mut self) -> (&mut CommandSuggestions, Suggested<'_>) {
        (
            &mut self.suggest,
            Suggested {
                edit: &mut self.command.edit,
                ghost: &mut self.ghost,
            },
        )
    }

    /// `onEdited`.
    fn edited(&mut self, ctx: Option<&mut Ctx<'_>>) {
        if let Some(ctx) = ctx {
            let (s, mut e) = self.suggest_parts();
            s.update(&mut e, ctx);
        }
    }

    /// The frame's part of the suggestions, before its events: those of the command it
    /// opened with, and the line under a pointer that moved selected.
    pub fn suggest_frame(&mut self, ctx: &mut Ctx<'_>) {
        if !std::mem::replace(&mut self.ready, true) {
            self.edited(Some(ctx));
        }
        let (at, rect) = (self.pointer_units(), self.list_rect);
        let (s, mut e) = self.suggest_parts();
        let over = s.hover(at, rect, &mut e);
        self.hovered = over.then_some(at);
    }

    /// The server's answer to the question waiting (already matched by its id).
    pub fn suggest_answered(
        &mut self,
        start: usize,
        length: usize,
        entries: Vec<(String, Option<Tag>)>,
        ctx: &mut Ctx<'_>,
    ) {
        let (s, mut e) = self.suggest_parts();
        s.answered(start, length, entries, &mut e, ctx);
    }

    pub fn pointer(&mut self, x: f64, y: f64) {
        self.pointer = (x, y);
    }

    fn pointer_units(&self) -> (i32, i32) {
        (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32)
    }

    fn part_at(&self, (x, y): (f64, f64)) -> Option<Part> {
        (Part::ALL.into_iter()).find(|p| contains(p.rect(self.size), x, y))
    }

    fn set_focus(&mut self, part: Part) {
        self.focus = part;
        self.focused_at = Instant::now();
    }

    /// The box of a widget that is one, and the room its text has (`getInnerWidth`).
    fn field(&mut self, part: Part) -> Option<(&mut Field, i32)> {
        let inner = part.rect(self.size)[2] - 8;
        match part {
            Part::Command => Some((&mut self.command, inner)),
            Part::Previous => Some((&mut self.previous, inner)),
            _ => None,
        }
    }

    /// Handles what the player did; what the screen asks for comes back.
    pub fn event(
        &mut self,
        event: UiEvent,
        font: &Font,
        ctx: Option<&mut Ctx<'_>>,
    ) -> Vec<CommandOutcome> {
        let mut out = Vec::new();
        match event {
            UiEvent::Press {
                x,
                y,
                button,
                shift,
            } => {
                self.pointer = (x, y);
                self.press_at(button, shift, font, ctx, &mut out);
            }
            UiEvent::Release { x, y, button } => {
                self.pointer = (x, y);
                if button == 1 {
                    self.dragging = false;
                }
            }
            UiEvent::Moved { x, y } => {
                self.pointer = (x, y);
                if self.dragging {
                    self.seek(self.focus, true, font);
                }
            }
            UiEvent::Scroll { x, y, amount } => {
                self.pointer = (x, y);
                let (at, rect) = (self.pointer_units(), self.list_rect);
                if self.suggest.wheel(amount, at, rect) {
                    return out;
                }
                // `CycleButton.mouseScrolled`: of two values, either way is the other.
                if amount != 0.0 && self.part_at((x, y)) == Some(Part::Track) {
                    self.toggle(&mut out);
                }
            }
            UiEvent::Char(c) => {
                if self.focus == Part::Command
                    && ruthenium_sim::chat::allowed_character(c)
                    && self.command.edit.insert_text(&c.to_string()).is_some()
                {
                    self.edited(ctx);
                }
            }
            UiEvent::Key(k) => self.key(&k, ctx, &mut out),
        }
        out
    }

    fn press_at(
        &mut self,
        button: u8,
        shift: bool,
        font: &Font,
        ctx: Option<&mut Ctx<'_>>,
        out: &mut Vec<CommandOutcome>,
    ) {
        // The suggestions' list takes any button.
        if let Some(ctx) = ctx {
            let (at, rect) = (self.pointer_units(), self.list_rect);
            let (s, mut e) = self.suggest_parts();
            if s.click(at, rect, &mut e, ctx).0 {
                return;
            }
        }
        if button != 1 {
            return;
        }
        let now = Instant::now();
        let double = self
            .last_click
            .replace(now)
            .is_some_and(|t| now.saturating_duration_since(t).as_millis() < DOUBLE_CLICK_MS);
        let Some(part) = self.part_at(self.pointer) else {
            return;
        };
        self.set_focus(part);
        self.dragging = true;
        match part {
            Part::Command | Part::Previous => {
                let at = self.seek(part, shift, font);
                if double && let Some((f, _)) = self.field(part) {
                    f.edit.select_word(at);
                }
            }
            _ => self.press(part, out),
        }
    }

    /// A text box's caret to the pointer. Where that is (UTF-16 units).
    fn seek(&mut self, part: Part, select: bool, font: &Font) -> usize {
        let x = self.pointer_units().0 - (part.rect(self.size)[0] + 4);
        let Some((f, inner)) = self.field(part) else {
            return 0;
        };
        let at = f.position(x, inner, font);
        f.edit.move_cursor_to(at, select);
        at
    }

    /// A button's `onPress`, with its click.
    fn press(&mut self, part: Part, out: &mut Vec<CommandOutcome>) {
        out.push(CommandOutcome::Click);
        match part {
            Part::Track => self.toggle(out),
            Part::Done => out.push(self.done()),
            Part::Cancel => out.push(CommandOutcome::Close),
            Part::Command | Part::Previous => {}
        }
    }

    fn toggle(&mut self, out: &mut Vec<CommandOutcome>) {
        self.track_output = !self.track_output;
        self.previous_stale = true;
        out.push(CommandOutcome::Track(self.track_output));
    }

    fn done(&self) -> CommandOutcome {
        CommandOutcome::Done {
            command: self.command.edit.value(),
            track_output: self.track_output,
        }
    }

    fn key(&mut self, k: &UiKey, ctx: Option<&mut Ctx<'_>>, out: &mut Vec<CommandOutcome>) {
        let code = k.scancode;
        let mut ctx = ctx;
        if let Some(ctx) = ctx.as_deref_mut() {
            let key = match code {
                scancode::UP => Key::Up,
                scancode::DOWN => Key::Down,
                scancode::TAB => Key::Tab,
                scancode::ESCAPE => Key::Escape,
                _ => Key::Other,
            };
            let (s, mut e) = self.suggest_parts();
            if s.key(key, k.shift, &mut e, ctx).0 {
                return;
            }
        }
        if code == scancode::ESCAPE {
            out.push(CommandOutcome::Close);
            return;
        }
        let enter = matches!(code, scancode::RETURN | scancode::KP_ENTER);
        let part = self.focus;
        match part {
            Part::Command | Part::Previous => {
                let field = if part == Part::Command {
                    &mut self.command
                } else {
                    &mut self.previous
                };
                field.edit.editable = part == Part::Command;
                let key = edit_key_for(k);
                if matches!(key, EditKey::Copy | EditKey::Cut) {
                    out.push(CommandOutcome::Copy(field.edit.highlighted()));
                }
                let clipboard = k.clipboard.as_deref().unwrap_or("");
                let (taken, changed) = field.edit.key(key, k.shift, k.ctrl, clipboard);
                if changed.is_some() {
                    self.edited(ctx);
                }
                if taken {
                    return;
                }
            }
            _ => {
                if enter || code == scancode::SPACE {
                    self.press(part, out);
                    return;
                }
            }
        }
        if code == scancode::TAB {
            let n = Part::ALL.len();
            let at = Part::ALL.iter().position(|&p| p == part).unwrap_or(0);
            let step = if k.shift { n - 1 } else { 1 };
            self.set_focus(Part::ALL[(at + step) % n]);
        } else if let Some(next) = part.arrow(code) {
            self.set_focus(next);
        } else if enter {
            out.push(self.done());
        }
    }

    /// `updatePreviousOutput`: the last output's words, or a dash while it isn't kept.
    fn update_previous(&mut self, cx: &CommandDrawContext<'_>) {
        if !std::mem::take(&mut self.previous_stale) {
            return;
        }
        let text = match &self.output {
            _ if !self.track_output => "-".to_owned(),
            Some(t) => {
                let text = StyledText::from_nbt_in(t, cx.lang).plain();
                cx.nick.map_or(text.clone(), |n| n.apply_str(&text))
            }
            None => String::new(),
        };
        self.previous.edit.set_value(&text);
    }

    /// Lays the screen out into `layers` for this frame.
    pub fn draw(&mut self, layers: &mut DialogLayers, cx: &CommandDrawContext<'_>) {
        self.update_previous(cx);
        self.memory.nick_set(cx.nick);
        self.memory.begin();
        layers.begin();
        layers.size = self.size;
        layers.shown = true;
        let [width, height] = self.size;
        let layout = layers.layer(None);
        // `Screen.extractTransparentBackground` (`isInGameUi`).
        layout.gradient(0, 0, width, height, 0xC010_1010, 0xD010_1010);
        for (part, label) in [
            (Part::Track, &TRACK[usize::from(!self.track_output)]),
            (Part::Done, &*DONE),
            (Part::Cancel, &*CANCEL),
        ] {
            let rect = part.rect(self.size);
            let lit = self.focus == part || contains(rect, self.pointer.0, self.pointer.1);
            let memory = &mut self.memory;
            layout.book_button(cx.sprites, cx.font, cx.lang, memory, rect, label, true, lit);
        }
        let mut label = |text: &Arc<Tag>, x: i32, y: i32, colour: u32, centred: bool| {
            let line = self.memory.lines(text, Wrap::Single, cx.font, cx.lang)[0].clone();
            let x = if centred { x - line.width / 2 } else { x };
            layout.styled(&line, [0, 0], 1, x, y, colour, true);
        };
        label(&SET_COMMAND, width / 2, 20, WHITE, true);
        label(&COMMAND, width / 2 - 149, 40, LABEL, false);
        let output = !self.previous.edit.value().is_empty();
        if output {
            label(
                &PREVIOUS_OUTPUT,
                width / 2 - 149,
                PREVIOUS_Y - 10,
                LABEL,
                false,
            );
        }
        self.draw_field(layout, Part::Command, cx);
        if output {
            self.draw_field(layout, Part::Previous, cx);
        }
        // Over all of it.
        let layout = layers.layer(None);
        let [x, _, w, _] = Part::Command.rect(self.size);
        let place = SuggestPlace {
            x,
            inner: w - 8,
            bordered: true,
            lines: self.suggest.rules().lines,
            ground: SUGGEST_GROUND,
            bottom: None,
        };
        let value = self.command.edit.value();
        let draw = suggest_draw(&self.suggest, &value, self.hovered);
        let words = (cx.font, cx.lang, &mut self.memory);
        let list = layout.suggestions(words, &place, &value, &draw);
        self.list_rect = list.map(|[x, y, width, height]| ListRect {
            x,
            y,
            width,
            height,
        });
        if let Some((tip, mx, my)) = draw.list.and_then(|l| l.tooltip) {
            let line = self.memory.lines(&tip, Wrap::Single, cx.font, cx.lang)[0].clone();
            let layout = layers.layer(None);
            layout.suggest_tooltip(cx.sprites, &line, (mx, my), (width, height));
        }
    }

    fn draw_field(&mut self, layout: &mut HudLayout, part: Part, cx: &CommandDrawContext<'_>) {
        let [x, y, w, h] = part.rect(self.size);
        let focused = self.focus == part;
        let sprite = &cx.sprites.dialog.text_field[usize::from(focused)];
        (layout.under).blit(sprite, cx.sprites.texture, x, y, w, h, WHITE);
        let caret_on = focused && blink_visible(self.focused_at);
        let command = part == Part::Command;
        let Some((field, inner)) = self.field(part) else {
            return;
        };
        let (value, caret, anchor) = field.shown(inner, cx.font);
        let display = field.display;
        let colours = self.suggest.colours().filter(|_| command).map(|c| {
            c.into_iter()
                .map(|(a, b, colour)| (byte_at(&value, a), byte_at(&value, b), colour))
                .collect::<Vec<_>>()
        });
        let line = EditLine {
            value: &value,
            display,
            caret,
            anchor,
            caret_on,
            full: value.encode_utf16().count() >= MAX_LENGTH,
            draft: false,
            colours: colours.as_deref(),
            suggestion: self.ghost.as_deref().filter(|_| command),
            colour: if command { TEXT } else { TEXT_UNEDITABLE },
            at: [x + 4, y + (h - 8) / 2],
            inner,
            width: w,
            right: x + w,
        };
        layout.edit_line(cx.font, &line);
    }
}

/// A character place in `s` as a byte offset.
fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

/// What is drawn of the suggestions for `value`, the pointer over a line at `hovered`.
pub fn suggest_draw(
    suggest: &CommandSuggestions,
    value: &str,
    hovered: Option<(i32, i32)>,
) -> SuggestDraw {
    if let Some(l) = suggest.list() {
        return SuggestDraw {
            list: Some(SuggestListDraw {
                texts: l.list.iter().map(|s| s.text.clone()).collect(),
                offset: l.offset,
                current: l.current,
                range_start: byte_at(value, l.range_start),
                tooltip: hovered.and_then(|(x, y)| Some((Arc::new(l.tooltip()?.clone()), x, y))),
            }),
            ..SuggestDraw::default()
        };
    }
    let (usage, at) = suggest.usage();
    SuggestDraw {
        list: None,
        usage: usage.iter().map(|u| Arc::new(u.tag())).collect(),
        usage_at: at.map(|a| byte_at(value, a)),
    }
}

#[cfg(test)]
mod tests;
