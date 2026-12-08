//! The chat screen (`ChatScreen`, its `EditBox`, and `ChatComponent`'s scrolling and
//! history): opened by the Chat key empty or by the Command key with a slash, it takes
//! typed text (`§` and control characters left out, at most 256 characters), moves the
//! caret and the selection as the edit box does, steps through the messages sent
//! (Up and Down), scrolls the chat (the wheel, seven lines a notch or one with Shift;
//! Page Up and Down, a page less a line), sends on Enter and closes, and closes on
//! Escape. It is drawn by the HUD, in vanilla's look ([`ChatInput`]).
//!
//! The messages sent are kept for the session's run (`recentChat`, the last 100);
//! commands are kept in `command_history.txt` too (the last 50), and come back from it.
//!
//! Drafts ([`Drafts`], `ChatComponent.latestDraft`): what is typed is kept when the screen
//! is closed by something else (another screen, the death screen, the level loading,
//! leaving the server), and on Escape only with Save Unsent Chats on; Enter, or nothing
//! but whitespace typed, drops it. The Chat key brings any draft back, the Command key
//! only a command's; it shows grey and slanted until it is edited, and Backspace then
//! clears it all. It is kept in memory for the client's run, from server to server, as
//! vanilla's chat keeps it. A chat screen open when a level starts loading (a respawn into
//! another dimension) comes back as it was once the level has loaded.
//!
//! The bed screen (`InBedChatScreen`) is a chat screen too, opened with any draft while
//! the player lies in bed: Enter sends and empties it, and it stays; Escape and its Leave
//! Bed button ask the server to wake the player, and it stays until the player is up.
//! It then becomes the plain chat screen with what was typed, unless that is nothing or
//! the draft still as it was brought back, which closes it ([`ChatScreen::woke_up`]).
//!
//! Commands are parsed as they are typed and their suggestions offered
//! (`CommandSuggestions`, [`ruthenium_sim::command::suggest`]): the list over the edit box,
//! taking Tab, Shift+Tab, Up, Down, Escape, the wheel and the mouse before the screen
//! does; the usage or the error above the box when there is none; the command's
//! colours and the grey rest of the selected suggestion in the box. Plain chat
//! completes names on Tab.
//!
//! The mouse ([`super::chat_click`]): a click on the chat's text runs its click event (a
//! link asks first, as Web Links and Prompt on Links say), Shift+click puts its insertion
//! in the edit box; a click in the edit box moves the caret (Shift: the selection), a
//! double click selects a word, dragging selects; the text under the pointer shows its
//! hover event's tooltip.
//!
//! The Chat option's restrictions (`ChatAbilities`): the suggestions say in red what
//! isn't allowed and Enter keeps it typed; the restricted line above the chat opens
//! `RestrictionsScreen` ([`super::chat_click`]).
//!
//! Not yet: the pointing hand over text that can be clicked.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ruthenium_protocol::text::Active;
use ruthenium_sim::command::suggest::{CommandSuggestions, Ctx, Input, Key, ListRect};
use ruthenium_sim::hud_text::ChatMessage;
use ruthenium_ui::hud::{
    ChatFind, ChatHits, ChatHover, ChatInput, ChatShown, ChatTooltip, EditShown, SuggestDraw,
    SuggestListDraw,
};
use ruthenium_ui::modern::TextField;

use super::{
    Clipboard, SCANCODE_A, SCANCODE_BACKSPACE, SCANCODE_C, SCANCODE_DELETE, SCANCODE_DOWN,
    SCANCODE_END, SCANCODE_ESCAPE, SCANCODE_HOME, SCANCODE_KP_ENTER, SCANCODE_LEFT,
    SCANCODE_PAGE_DOWN, SCANCODE_PAGE_UP, SCANCODE_RETURN, SCANCODE_RIGHT, SCANCODE_UP, SCANCODE_V,
    SCANCODE_X,
};

/// Tab (`KeyEvent.isCycleFocus`).
pub const SCANCODE_TAB: u32 = 43;

/// The longest message, in UTF-16 units (`setMaxLength(256)`).
const MAX_LENGTH: usize = 256;
/// Messages kept for Up and Down (`ChatComponent.recentChat`).
const RECENT: usize = 100;
/// Commands kept in the file (`CommandHistory.MAX_PERSISTED_COMMAND_HISTORY`).
const PERSISTED: usize = 50;
/// Lines a notch of the wheel scrolls (`ChatScreen.MOUSE_SCROLL_SPEED`).
const SCROLL_SPEED: i32 = 7;
/// The edit box's height (`new EditBox(..., 4, height - 12, width - 4, 12, ...)`).
const EDIT_HEIGHT: i32 = 12;
/// Lines the chat shows while it is typed in.
const LINES_PER_PAGE: i32 = 20;
/// How long the caret is on and then off (`TextCursorUtils`).
const BLINK_MS: u128 = 300;

/// The messages sent, for Up and Down.
#[derive(Debug, Default)]
pub struct ChatHistory {
    recent: VecDeque<String>,
    commands: VecDeque<String>,
    path: Option<PathBuf>,
}

impl ChatHistory {
    /// The history with the commands `path` keeps (`CommandHistory`), which come back
    /// first.
    pub fn load(path: Option<PathBuf>) -> ChatHistory {
        let mut commands = VecDeque::new();
        if let Some(text) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                if commands.len() == PERSISTED {
                    commands.pop_front();
                }
                commands.push_back(line.to_owned());
            }
        }
        ChatHistory {
            recent: commands.clone(),
            commands,
            path,
        }
    }

    pub fn len(&self) -> usize {
        self.recent.len()
    }

    pub fn get(&self, i: usize) -> Option<&str> {
        self.recent.get(i).map(String::as_str)
    }

    /// `addRecentChat`: kept unless it is the last again; a command is written to the
    /// file as well.
    pub fn add(&mut self, message: &str) {
        if self.recent.back().map(String::as_str) != Some(message) {
            if self.recent.len() >= RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back(message.to_owned());
        }
        if message.starts_with('/') && self.commands.back().map(String::as_str) != Some(message) {
            if self.commands.len() >= PERSISTED {
                self.commands.pop_front();
            }
            self.commands.push_back(message.to_owned());
            if let Some(path) = &self.path {
                let mut text = String::new();
                for c in &self.commands {
                    text.push_str(c);
                    text.push('\n');
                }
                if let Err(e) = std::fs::write(path, text) {
                    eprintln!(
                        "[ruthenium] couldn't write {}, the commands sent will be missing: {e}",
                        path.display()
                    );
                }
            }
        }
    }
}

/// Which key opened the chat screen (`ChatComponent.ChatMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatMethod {
    /// The Chat key: empty, or any draft.
    Message,
    /// The Command key: a slash, or a command's draft.
    Command,
}

impl ChatMethod {
    fn prefix(self) -> &'static str {
        match self {
            ChatMethod::Message => "",
            ChatMethod::Command => "/",
        }
    }

    /// `isDraftRestorable`.
    fn restores(self, draft: &Draft) -> bool {
        self == ChatMethod::Message || draft.method == self
    }
}

/// What was typed when the chat screen last closed (`ChatComponent.Draft`): a command's
/// if it starts with a slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub method: ChatMethod,
}

/// Why the chat screen closed (`ChatScreen.ExitReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    /// Escape.
    Intentional,
    /// Something else took its place.
    Interrupted,
    /// Enter: it was sent.
    Done,
}

/// The draft, and a chat screen put away while a level loads (`ChatComponent`'s
/// `latestDraft` and `preservedScreen`).
#[derive(Debug, Default)]
pub struct Drafts {
    latest: Option<Draft>,
    preserved: Option<Box<ChatScreen>>,
}

impl Drafts {
    /// `createScreen`: the draft if `method` brings it back, shown as one; else empty
    /// or a slash.
    pub fn open(&self, method: ChatMethod, history: &ChatHistory) -> ChatScreen {
        match &self.latest {
            Some(d) if method.restores(d) => ChatScreen::with(&d.text, true, history),
            _ => ChatScreen::new(method.prefix(), history),
        }
    }

    /// The bed screen (`openScreen(MESSAGE, InBedChatScreen::new)`): any draft, or empty.
    pub fn open_in_bed(&self, history: &ChatHistory) -> ChatScreen {
        ChatScreen {
            bed: true,
            ..self.open(ChatMethod::Message, history)
        }
    }

    /// `ChatScreen.removed`: the chat scrolls back down, and the draft goes if the screen
    /// was closed on purpose (Enter, or Escape without `save_drafts`) or nothing but
    /// whitespace is typed; else what is typed becomes the draft, unless it is the draft
    /// still as it was brought back.
    pub fn removed(&mut self, screen: &mut ChatScreen, reason: ExitReason, save_drafts: bool) {
        screen.reset_scroll();
        let text = screen.field.value();
        let discard = match reason {
            ExitReason::Interrupted => false,
            ExitReason::Intentional => !save_drafts,
            ExitReason::Done => true,
        };
        if discard || ruthenium_sim::chat::is_blank(text) {
            self.latest = None;
        } else if !screen.draft {
            let method = if text.starts_with('/') {
                ChatMethod::Command
            } else {
                ChatMethod::Message
            };
            self.latest = Some(Draft {
                text: text.to_owned(),
                method,
            });
        }
    }

    /// `preserveCurrentChatScreen`: `screen` (already removed) comes back after the
    /// level's loading.
    pub fn preserve(&mut self, screen: Box<ChatScreen>) {
        self.preserved = Some(screen);
    }

    /// `restoreChatScreen`: the screen put away, if there is one, opened again (`init`).
    pub fn restore(&mut self, history: &ChatHistory) -> Option<Box<ChatScreen>> {
        let mut screen = self.preserved.take()?;
        screen.init(history);
        Some(screen)
    }

    #[cfg(test)]
    pub fn latest(&self) -> Option<&Draft> {
        self.latest.as_ref()
    }
}

/// What a key did on the chat screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatOutcome {
    /// Nothing to do outside it.
    Stay,
    /// Escape: it closes.
    Close,
    /// Enter: this goes to the server (made tidy, maybe empty), and the screen closes.
    Send(String),
}

/// See the module docs.
#[derive(Debug)]
pub struct ChatScreen {
    field: TextField,
    /// Where Up and Down are in the history; at its length, the text being typed, kept
    /// in `buffer` while the history shows.
    history_pos: usize,
    buffer: String,
    /// When the edit box took the focus (the caret blinks from then).
    focused: Instant,
    scroll: i32,
    newest: Option<Arc<ChatMessage>>,
    new_since_scroll: bool,
    /// The chat's lines when it was last drawn.
    lines: usize,
    /// It shows the draft brought back, not yet edited (`isDraft`).
    draft: bool,
    /// It is the bed screen (`InBedChatScreen`).
    bed: bool,
    /// The command suggestions, the grey rest of the selected one in the box, whether
    /// they have been set up (`init`), where the HUD last drew their list, and the
    /// pointer over one of its lines.
    suggest: CommandSuggestions,
    ghost: Option<String>,
    suggest_ready: bool,
    list_rect: Option<ListRect>,
    hovered: Option<(i32, i32)>,
    /// The chat and the edit box as the HUD last drew them, for the pointer; the last
    /// click the screen took (for a double click), and whether the edit box is dragged.
    hits: ChatHits,
    edit: EditShown,
    last_click: Option<Instant>,
    dragging: bool,
    /// The pointer, and what shows over it (the menu works it out each frame).
    pointer: Option<(i32, i32)>,
    tooltip: Option<ChatTooltip>,
}

/// How soon a second click is a double click (`MouseHandler`).
const DOUBLE_CLICK_MS: u128 = 250;

/// The edit box as the suggestions see it (places in characters).
struct Edit<'a> {
    field: &'a mut TextField,
    ghost: &'a mut Option<String>,
}

impl Input for Edit<'_> {
    fn value(&self) -> String {
        self.field.value().to_owned()
    }

    fn cursor(&self) -> usize {
        self.field.value()[..self.field.caret()].chars().count()
    }

    fn set_value(&mut self, value: &str) {
        *self.field = TextField::new(value, MAX_LENGTH);
    }

    fn set_cursor(&mut self, at: usize) {
        let byte = self
            .field
            .value()
            .char_indices()
            .nth(at)
            .map_or(self.field.value().len(), |(i, _)| i);
        self.field.move_to(byte, false);
    }

    fn set_suggestion(&mut self, suggestion: Option<String>) {
        *self.ghost = suggestion;
    }
}

/// A character place in `s` as a byte offset.
fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

impl ChatScreen {
    pub fn new(initial: &str, history: &ChatHistory) -> ChatScreen {
        ChatScreen::with(initial, false, history)
    }

    fn with(initial: &str, draft: bool, history: &ChatHistory) -> ChatScreen {
        ChatScreen {
            field: TextField::new(initial, MAX_LENGTH),
            history_pos: history.len(),
            buffer: String::new(),
            focused: Instant::now(),
            scroll: 0,
            newest: None,
            new_since_scroll: false,
            lines: 0,
            draft,
            bed: false,
            suggest: CommandSuggestions::new(),
            ghost: None,
            suggest_ready: false,
            list_rect: None,
            hovered: None,
            hits: ChatHits::default(),
            edit: EditShown::default(),
            last_click: None,
            dragging: false,
            pointer: None,
            tooltip: None,
        }
    }

    fn edit_parts(&mut self) -> (&mut CommandSuggestions, Edit<'_>) {
        (
            &mut self.suggest,
            Edit {
                field: &mut self.field,
                ghost: &mut self.ghost,
            },
        )
    }

    /// `setRestrictions`: what the Chat option lets be sent (the suggestions say what
    /// isn't, and Enter doesn't send it).
    pub fn suggest_set_restrictions(&mut self, messages: bool, commands: bool) {
        self.suggest.set_restrictions(messages, commands);
    }

    /// The screen shows again (after the restrictions, or Chat Settings over it): `init`
    /// runs again on the next frame, the suggestions worked out anew.
    pub fn init_again(&mut self) {
        self.suggest_ready = false;
    }

    /// `init`'s part: suggestions not allowed until the text is edited, and the command
    /// as it is worked out (`updateCommandInfo`).
    fn suggest_init(&mut self, ctx: &mut Ctx<'_>) {
        if std::mem::replace(&mut self.suggest_ready, true) {
            return;
        }
        let (s, mut e) = self.edit_parts();
        s.set_allow(false);
        s.update(&mut e, ctx);
    }

    /// `onEdited`: the edit box told its responder.
    fn suggest_edited(&mut self, ctx: Option<&mut Ctx<'_>>) {
        if let Some(ctx) = ctx {
            self.suggest_init(ctx);
            let (s, mut e) = self.edit_parts();
            s.edited(&mut e, ctx);
        }
    }

    /// The frame's part: the suggestions set up (as `init` would have), the list where
    /// the HUD last drew it, and the line under a pointer that moved selected.
    pub fn suggest_frame(
        &mut self,
        rect: Option<[i32; 4]>,
        pointer: Option<(i32, i32)>,
        ctx: &mut Ctx<'_>,
    ) {
        self.suggest_init(ctx);
        self.list_rect = rect.map(|[x, y, width, height]| ListRect {
            x,
            y,
            width,
            height,
        });
        let rect = self.list_rect;
        let (s, mut e) = self.edit_parts();
        let over = pointer.is_some_and(|p| s.hover(p, rect, &mut e));
        self.hovered = if over { pointer } else { None };
    }

    /// The server's answer to the question waiting (already matched by its id).
    pub fn suggest_answered(
        &mut self,
        start: usize,
        length: usize,
        entries: Vec<(String, Option<ruthenium_protocol::nbt::Tag>)>,
        ctx: &mut Ctx<'_>,
    ) {
        self.suggest_init(ctx);
        let (s, mut e) = self.edit_parts();
        s.answered(start, length, entries, &mut e, ctx);
    }

    /// A click (`mouseClicked`): the suggestions' list takes it first. Whether it did.
    pub fn click(&mut self, pointer: (i32, i32), ctx: Option<&mut Ctx<'_>>) -> bool {
        let Some(ctx) = ctx else { return false };
        self.suggest_init(ctx);
        let rect = self.list_rect;
        let (s, mut e) = self.edit_parts();
        let (taken, edited) = s.click(pointer, rect, &mut e, ctx);
        if edited {
            self.draft = false;
            self.focused = Instant::now();
        }
        taken
    }

    /// `init` again, when it comes back: at the end of the history, the caret at the
    /// end of the text.
    fn init(&mut self, history: &ChatHistory) {
        self.history_pos = history.len();
        self.field = TextField::new(self.field.value(), MAX_LENGTH);
        self.focused = Instant::now();
    }

    /// `resetChatScroll`.
    fn reset_scroll(&mut self) {
        self.scroll = 0;
        self.new_since_scroll = false;
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        self.field.value()
    }

    #[cfg(test)]
    pub fn is_draft(&self) -> bool {
        self.draft
    }

    /// Whether it is the bed screen.
    pub fn in_bed(&self) -> bool {
        self.bed
    }

    /// Enter on the bed screen, once the text has gone (`closeOnSubmit` off): it stays,
    /// emptied (`setValue("")`, which tells the responder) and scrolled down; Up and Down
    /// go on from where they were.
    pub fn sent_in_bed(&mut self, ctx: Option<&mut Ctx<'_>>) {
        self.field = TextField::new("", MAX_LENGTH);
        self.draft = false;
        self.focused = Instant::now();
        self.reset_scroll();
        self.suggest_edited(ctx);
    }

    /// `InBedChatScreen.onPlayerWokeUp`: the text that goes on in a plain chat screen,
    /// if any (typed, so not the draft as it was brought back, and not empty); else the
    /// screen just closes.
    pub fn woke_up(&self) -> Option<String> {
        self.wakes_to_chat().then(|| self.field.value().to_owned())
    }

    /// Whether waking goes on in a plain chat screen ([`ChatScreen::woke_up`]).
    pub fn wakes_to_chat(&self) -> bool {
        !self.draft && !self.field.value().is_empty()
    }

    /// Whether inserting into the edit box now tells its responder (`insertText`: when
    /// there is room, even for nothing), which ends a draft (`onEdited`).
    fn insert_edits(&self) -> bool {
        let selected = self.field.selected_text().encode_utf16().count();
        self.field.value().encode_utf16().count() - selected < MAX_LENGTH
    }

    /// Typed text (`charTyped`): what the chat allows of it.
    pub fn type_text(&mut self, text: &str, ctx: Option<&mut Ctx<'_>>) {
        let edits = self.insert_edits() && text.chars().any(ruthenium_sim::chat::allowed_character);
        if edits {
            self.draft = false;
        }
        self.field.insert(text);
        if edits {
            self.suggest_edited(ctx);
        }
    }

    /// A key went down (or repeated): `ChatScreen.keyPressed`, the edit box's keys first.
    pub fn key(
        &mut self,
        scancode: u32,
        shift: bool,
        shortcut: bool,
        history: &ChatHistory,
        clipboard: &dyn Clipboard,
        mut ctx: Option<&mut Ctx<'_>>,
    ) -> ChatOutcome {
        // The suggestions' keys first (`CommandSuggestions.keyPressed`).
        if let Some(ctx) = ctx.as_deref_mut() {
            self.suggest_init(ctx);
            let key = match scancode {
                SCANCODE_UP => Key::Up,
                SCANCODE_DOWN => Key::Down,
                SCANCODE_TAB => Key::Tab,
                SCANCODE_ESCAPE => Key::Escape,
                _ => Key::Other,
            };
            let (s, mut e) = self.edit_parts();
            let (taken, edited) = s.key(key, shift, &mut e, ctx);
            if edited {
                self.draft = false;
            }
            if taken {
                self.focused = Instant::now();
                return ChatOutcome::Stay;
            }
        }
        // Backspace on a draft as it was brought back clears it all.
        if self.draft && scancode == SCANCODE_BACKSPACE {
            self.field = TextField::new("", MAX_LENGTH);
            self.draft = false;
            self.focused = Instant::now();
            self.suggest_edited(ctx);
            return ChatOutcome::Stay;
        }
        let before = self.field.value().len();
        let inserts = self.insert_edits();
        let f = &mut self.field;
        let edited = match scancode {
            SCANCODE_ESCAPE => return ChatOutcome::Close,
            // (Deleting tells the responder only when something went.)
            SCANCODE_BACKSPACE => {
                f.backspace(shortcut);
                f.value().len() != before
            }
            SCANCODE_DELETE => {
                f.delete(shortcut);
                f.value().len() != before
            }
            SCANCODE_HOME => {
                f.home(shift);
                false
            }
            SCANCODE_END => {
                f.end(shift);
                false
            }
            SCANCODE_RIGHT => {
                f.step(true, shortcut, shift);
                false
            }
            SCANCODE_LEFT => {
                f.step(false, shortcut, shift);
                false
            }
            SCANCODE_A if shortcut => {
                f.select_all();
                false
            }
            SCANCODE_C if shortcut => {
                clipboard.set(f.selected_text());
                false
            }
            SCANCODE_X if shortcut => {
                clipboard.set(f.selected_text());
                f.insert("");
                inserts
            }
            SCANCODE_V if shortcut => {
                if let Some(text) = clipboard.get() {
                    f.insert(&text);
                }
                inserts
            }
            SCANCODE_RETURN | SCANCODE_KP_ENTER => {
                // (What the Chat option doesn't allow stays typed: `hasAllowedInput`.)
                if !self.suggest.has_allowed_input() {
                    return ChatOutcome::Stay;
                }
                return ChatOutcome::Send(self.field.value().to_owned());
            }
            SCANCODE_PAGE_UP => {
                self.scroll_chat(LINES_PER_PAGE - 1);
                false
            }
            SCANCODE_PAGE_DOWN => {
                self.scroll_chat(-LINES_PER_PAGE + 1);
                false
            }
            SCANCODE_UP | SCANCODE_DOWN => {
                let moved =
                    self.move_in_history(if scancode == SCANCODE_UP { -1 } else { 1 }, history);
                self.history_edited(moved, ctx.as_deref_mut());
                self.focused = Instant::now();
                return ChatOutcome::Stay;
            }
            _ => return ChatOutcome::Stay,
        };
        if edited {
            self.draft = false;
            self.suggest_edited(ctx);
        }
        // (Anything that edits or moves the caret shows it at once.)
        if !matches!(scancode, SCANCODE_PAGE_UP | SCANCODE_PAGE_DOWN) {
            self.focused = Instant::now();
        }
        ChatOutcome::Stay
    }

    /// After `moveInHistory`: the text set tells the responder; a message from the
    /// history then allows no suggestions until it is edited, the text being typed does.
    fn history_edited(&mut self, moved: Option<bool>, ctx: Option<&mut Ctx<'_>>) {
        let Some(from_history) = moved else { return };
        self.draft = false;
        self.focused = Instant::now();
        self.suggest_edited(ctx);
        if from_history {
            self.suggest.set_allow(false);
        }
    }

    /// `moveInHistory`: back (-1) or on (1) through the messages sent; past the last,
    /// the text that was being typed. Whether it moved (and so set the text), and to a
    /// message of the history.
    fn move_in_history(&mut self, dir: i32, history: &ChatHistory) -> Option<bool> {
        let max = history.len();
        let pos = (self.history_pos as i64 + i64::from(dir)).clamp(0, max as i64) as usize;
        if pos == self.history_pos {
            return None;
        }
        if pos == max {
            self.history_pos = max;
            self.field = TextField::new(&self.buffer, MAX_LENGTH);
            Some(false)
        } else {
            if self.history_pos == max {
                self.buffer = self.field.value().to_owned();
            }
            self.field = TextField::new(history.get(pos).unwrap_or(""), MAX_LENGTH);
            self.history_pos = pos;
            Some(true)
        }
    }

    /// `ChatComponent.scrollChat`, in range of the lines last drawn.
    fn scroll_chat(&mut self, lines: i32) {
        self.scroll += lines;
        let max = self.lines as i32 - LINES_PER_PAGE;
        if self.scroll > max {
            self.scroll = max;
        }
        if self.scroll <= 0 {
            self.scroll = 0;
            self.new_since_scroll = false;
        }
    }

    /// The wheel (`mouseScrolled`): over the suggestions' list, it scrolls; else the chat,
    /// a notch at a time, seven lines unless Shift is held.
    pub fn wheel(&mut self, notches: f32, shift: bool, pointer: Option<(i32, i32)>) {
        let n = notches.clamp(-1.0, 1.0);
        if let Some(p) = pointer
            && self.suggest.wheel(f64::from(n), p, self.list_rect)
        {
            return;
        }
        let n = if shift { n } else { n * SCROLL_SPEED as f32 };
        self.scroll_chat(n as i32);
    }

    /// How the HUD drew the chat: its lines, and those that came since (each scrolls it
    /// up one more while it is up). Taken in once.
    pub fn shown(&mut self, mut shown: ChatShown) {
        self.lines = shown.lines;
        self.hits = std::mem::take(&mut shown.hits);
        self.edit = std::mem::take(&mut shown.edit);
        let same = match (&self.newest, &shown.newest) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if self.scroll > 0 && shown.added > 0 {
            self.new_since_scroll = true;
            self.scroll_chat(shown.added);
        }
        self.newest = shown.newest;
    }

    /// What the HUD draws of it at `now`.
    pub fn input(&self, now: Instant) -> ChatInput {
        let blink = now.saturating_duration_since(self.focused).as_millis() / BLINK_MS;
        let selection = self.field.selection();
        let caret = self.field.caret();
        ChatInput {
            text: self.field.value().to_owned(),
            caret,
            anchor: if selection.start == caret {
                selection.end
            } else {
                selection.start
            },
            caret_on: blink.is_multiple_of(2),
            scroll: self.scroll,
            newest: self.newest.clone(),
            new_since_scroll: self.new_since_scroll,
            draft: self.draft,
            colours: self.suggest.colours().map(|c| {
                let v = self.field.value();
                c.into_iter()
                    .map(|(a, b, colour)| (byte_at(v, a), byte_at(v, b), colour))
                    .collect()
            }),
            suggestion: self.ghost.clone(),
            suggest: self.suggest_draw(),
            pointer: self.pointer,
            tooltip: self.tooltip.clone(),
        }
    }

    /// What a click at `pointer` (GUI units) on the chat's text takes
    /// (`ClickableStyleFinder`): text with a click event, or with `shift` with an
    /// insertion.
    pub fn chat_click_find(&self, pointer: (i32, i32), shift: bool) -> Option<Active> {
        self.hits
            .find(pointer, ChatFind::Click { insertions: shift })
            .cloned()
    }

    /// What the pointer is over in the chat (a tip's text, or text with a hover event).
    pub fn chat_click_hover(&self, pointer: (i32, i32)) -> Option<ChatHover<'_>> {
        self.hits.hover(pointer)
    }

    /// The pointer and what shows over it, for the HUD.
    pub fn chat_click_tooltip(
        &mut self,
        pointer: Option<(i32, i32)>,
        tooltip: Option<ChatTooltip>,
    ) {
        self.pointer = pointer;
        self.tooltip = tooltip;
    }

    /// A Shift+click's insertion (`EditBox.insertText`): in place of the selection, as far
    /// as there is room; it tells the responder when there is any (`onEdited`).
    pub fn chat_click_insert(&mut self, text: &str, ctx: Option<&mut Ctx<'_>>) {
        let edits = self.insert_edits();
        self.field.insert(text);
        if edits {
            self.draft = false;
            self.suggest_edited(ctx);
        }
    }

    /// `suggest_command` (`insertText(command, true)`, `setValue`): the text becomes the
    /// command, the caret at its end; the responder is told.
    pub fn chat_click_suggest(&mut self, command: &str, ctx: Option<&mut Ctx<'_>>) {
        self.field = TextField::new(command, MAX_LENGTH);
        self.draft = false;
        self.suggest_edited(ctx);
    }

    /// `setScreen` of this screen again (after a command a click ran, or a screen a click
    /// opened over it): `init` builds the edit box and the suggestions anew.
    pub fn chat_click_reopen(&mut self, history: &ChatHistory) {
        self.init(history);
        self.suggest = CommandSuggestions::new();
        self.suggest_ready = false;
        self.ghost = None;
        self.list_rect = None;
        self.hovered = None;
        self.dragging = false;
    }

    /// Whether a click now is a double click (`MouseHandler`: under 250 ms after the
    /// last one this screen took).
    pub fn chat_click_double(&self, now: Instant) -> bool {
        self.last_click
            .is_some_and(|t| now.saturating_duration_since(t).as_millis() < DOUBLE_CLICK_MS)
    }

    /// The screen took a click now.
    pub fn chat_click_taken(&mut self, now: Instant) {
        self.last_click = Some(now);
    }

    /// A click on the edit box (`EditBox.onClick`, at `x, y` GUI units): the caret where
    /// it lands, the selection stretched to it with `shift`, the word under it selected on
    /// a double click; dragging begins. Whether the click was on the box.
    pub fn chat_click_edit(&mut self, (x, y): (f64, f64), shift: bool, double: bool) -> bool {
        let e = &self.edit;
        let inside = x >= f64::from(e.x)
            && y >= f64::from(e.top)
            && x < f64::from(e.x + e.width)
            && y < f64::from(e.top + EDIT_HEIGHT);
        if !inside {
            return false;
        }
        let at = e.position(self.field.value(), x);
        if double {
            self.field.chat_click_select_word(at);
        } else {
            self.field.move_to(at, shift);
        }
        self.dragging = true;
        true
    }

    /// The pointer moved with the button held (`EditBox.onDrag`): the selection runs to it.
    pub fn chat_click_drag(&mut self, x: f64) {
        if self.dragging {
            let at = self.edit.position(self.field.value(), x);
            self.field.move_to(at, true);
        }
    }

    /// The button let go: dragging ends.
    pub fn chat_click_release(&mut self) {
        self.dragging = false;
    }

    /// What the HUD draws of the suggestions.
    fn suggest_draw(&self) -> SuggestDraw {
        let v = self.field.value();
        if let Some(l) = self.suggest.list() {
            return SuggestDraw {
                list: Some(SuggestListDraw {
                    texts: l.list.iter().map(|s| s.text.clone()).collect(),
                    offset: l.offset,
                    current: l.current,
                    range_start: byte_at(v, l.range_start),
                    tooltip: self
                        .hovered
                        .and_then(|(x, y)| Some((Arc::new(l.tooltip()?.clone()), x, y))),
                }),
                ..SuggestDraw::default()
            };
        }
        let (usage, at) = self.suggest.usage();
        SuggestDraw {
            list: None,
            usage: usage.iter().map(|u| Arc::new(u.tag())).collect(),
            usage_at: at.map(|a| byte_at(v, a)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Clip(RefCell<Option<String>>);

    impl Clipboard for Clip {
        fn get(&self) -> Option<String> {
            self.0.borrow().clone()
        }
        fn set(&self, text: &str) {
            *self.0.borrow_mut() = Some(text.to_owned());
        }
    }

    fn history(items: &[&str]) -> ChatHistory {
        let mut h = ChatHistory::default();
        for i in items {
            h.add(i);
        }
        h
    }

    #[test]
    fn typing_keeps_what_the_chat_allows_up_to_256() {
        let h = ChatHistory::default();
        let mut s = ChatScreen::new("/", &h);
        s.type_text("say a§b\tc\u{7F}é😀", None);
        assert_eq!(s.text(), "/say abcé😀");
        s.type_text(&"x".repeat(300), None);
        assert_eq!(s.text().encode_utf16().count(), 256);
        // A pair that does not fit is not cut in half.
        let mut s = ChatScreen::new(&"x".repeat(255), &h);
        s.type_text("😀y", None);
        assert_eq!(s.text(), "x".repeat(255));
    }

    #[test]
    fn keys_edit_as_the_edit_box_does() {
        let h = ChatHistory::default();
        let clip = Clip::default();
        let mut s = ChatScreen::new("hello big world", &h);
        let key = |s: &mut ChatScreen, code, shift, shortcut| {
            s.key(code, shift, shortcut, &h, &clip, None)
        };
        key(&mut s, SCANCODE_LEFT, false, true);
        key(&mut s, SCANCODE_BACKSPACE, false, true);
        assert_eq!(s.text(), "hello world");
        key(&mut s, SCANCODE_HOME, false, false);
        key(&mut s, SCANCODE_RIGHT, true, true);
        key(&mut s, SCANCODE_X, false, true);
        assert_eq!((s.text(), clip.get().as_deref()), ("world", Some("hello ")));
        key(&mut s, SCANCODE_END, false, false);
        key(&mut s, SCANCODE_V, false, true);
        assert_eq!(s.text(), "worldhello ");
        key(&mut s, SCANCODE_A, false, true);
        key(&mut s, SCANCODE_DELETE, false, false);
        assert_eq!(s.text(), "");
        assert_eq!(
            key(&mut s, SCANCODE_ESCAPE, false, false),
            ChatOutcome::Close
        );
        s.type_text("hi", None);
        assert_eq!(
            key(&mut s, SCANCODE_KP_ENTER, false, false),
            ChatOutcome::Send("hi".into())
        );
    }

    /// A screen opened by `method`, typed into, then closed for `reason`.
    fn close(d: &mut Drafts, method: ChatMethod, typed: &str, reason: ExitReason, save: bool) {
        let h = ChatHistory::default();
        let mut s = d.open(method, &h);
        s.type_text(typed, None);
        d.removed(&mut s, reason, save);
    }

    fn draft(text: &str, method: ChatMethod) -> Option<Draft> {
        Some(Draft {
            text: text.into(),
            method,
        })
    }

    #[test]
    fn a_draft_is_kept_unless_closed_on_purpose_or_blank() {
        use ChatMethod::{Command, Message};
        use ExitReason::{Done, Intentional, Interrupted};
        let mut d = Drafts::default();
        // Interrupted: kept, whatever the option.
        close(&mut d, Message, "hello", Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("hello", Message));
        // Escape: kept only with the option on.
        close(&mut d, Message, " again", Intentional, true);
        assert_eq!(d.latest().cloned(), draft("hello again", Message));
        close(&mut d, Message, "!", Intentional, false);
        assert_eq!(d.latest(), None);
        // Sent: dropped, whatever the option.
        close(&mut d, Message, "x", Interrupted, false);
        close(&mut d, Message, "y", Done, true);
        assert_eq!(d.latest(), None);
        // Nothing but Java's whitespace: dropped, even when interrupted.
        let h = ChatHistory::default();
        close(&mut d, Message, "x", Interrupted, false);
        d.removed(&mut ChatScreen::new("", &h), Interrupted, false);
        assert_eq!(d.latest(), None);
        let mut s = ChatScreen::new("", &h);
        s.type_text("  \u{3000}", None);
        d.removed(&mut s, Interrupted, true);
        assert_eq!(d.latest(), None);
        // A non-breaking space is not whitespace to Java.
        let mut s = ChatScreen::new("\u{A0}", &h);
        d.removed(&mut s, Interrupted, true);
        assert_eq!(d.latest().cloned(), draft("\u{A0}", Message));
        // A slash first makes it a command's, whichever key opened it.
        close(&mut d, Command, "say hi", Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("/say hi", Command));
        d.latest = None;
        close(&mut d, Message, "/me waves", Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("/me waves", Command));
    }

    #[test]
    fn the_chat_key_brings_any_draft_back_and_the_command_key_a_commands() {
        use ChatMethod::{Command, Message};
        use ExitReason::{Intentional, Interrupted};
        let h = ChatHistory::default();
        let mut d = Drafts::default();
        assert_eq!(d.open(Message, &h).text(), "");
        assert_eq!(d.open(Command, &h).text(), "/");
        close(&mut d, Message, "a message", Interrupted, false);
        let s = d.open(Message, &h);
        assert!(s.is_draft() && s.text() == "a message");
        assert!(s.input(Instant::now()).draft);
        // The Command key opens with a slash, not as a draft; the message's draft is
        // still there until this screen closes.
        let mut s = d.open(Command, &h);
        assert!(!s.is_draft() && s.text() == "/");
        assert!(!s.input(Instant::now()).draft);
        assert_eq!(d.latest().cloned(), draft("a message", Message));
        // Closed by Escape without the option: the message's draft goes too.
        d.removed(&mut s, Intentional, false);
        assert_eq!(d.latest(), None);
        // A command's draft comes back with either key.
        close(&mut d, Command, "tp ~ ~1 ~", Interrupted, false);
        assert!(d.open(Command, &h).is_draft());
        assert_eq!(d.open(Message, &h).text(), "/tp ~ ~1 ~");
        // Brought back and closed untouched, it stays; with none, a slash alone is a
        // command's draft too.
        close(&mut d, Command, "", Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("/tp ~ ~1 ~", Command));
        d.latest = None;
        close(&mut d, Command, "", Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("/", Command));
    }

    #[test]
    fn a_draft_closed_unedited_stays_as_it_was() {
        use ChatMethod::Message;
        use ExitReason::Interrupted;
        let h = ChatHistory::default();
        let clip = Clip::default();
        let mut d = Drafts::default();
        close(&mut d, Message, "first", Interrupted, false);
        // Brought back and closed again untouched (the caret moved): the same draft.
        let mut s = d.open(Message, &h);
        s.key(SCANCODE_LEFT, false, false, &h, &clip, None);
        s.key(SCANCODE_HOME, true, false, &h, &clip, None);
        assert!(s.is_draft());
        d.latest = draft("changed meanwhile", Message);
        d.removed(&mut s, Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("changed meanwhile", Message));
        // Edited: it is a draft no more, and what it says now is kept.
        let mut s = d.open(Message, &h);
        s.key(SCANCODE_END, false, false, &h, &clip, None);
        s.type_text("!", None);
        assert!(!s.is_draft());
        d.removed(&mut s, Interrupted, false);
        assert_eq!(d.latest().cloned(), draft("changed meanwhile!", Message));
    }

    #[test]
    fn backspace_clears_a_draft_and_editing_ends_it() {
        let clip = Clip::default();
        let h = history(&["sent"]);
        let draft_of = |text: &str| ChatScreen::with(text, true, &h);
        let key =
            |s: &mut ChatScreen, code, shortcut| s.key(code, false, shortcut, &h, &clip, None);
        // Backspace, with or without the shortcut, wherever the caret: all of it.
        for shortcut in [false, true] {
            let mut s = draft_of("one two");
            key(&mut s, SCANCODE_LEFT, false);
            key(&mut s, SCANCODE_BACKSPACE, shortcut);
            assert_eq!((s.text(), s.is_draft()), ("", false));
            // Once it is not a draft, Backspace takes a character again.
            s.type_text("ab", None);
            key(&mut s, SCANCODE_BACKSPACE, false);
            assert_eq!(s.text(), "a");
        }
        // What leaves the text as it is keeps the draft: moving, selecting, copying,
        // scrolling, Delete at the end, Down past the end of the history.
        let mut s = draft_of("one two");
        for (code, shortcut) in [
            (SCANCODE_LEFT, false),
            (SCANCODE_RIGHT, true),
            (SCANCODE_HOME, false),
            (SCANCODE_END, false),
            (SCANCODE_A, true),
            (SCANCODE_C, true),
            (SCANCODE_PAGE_UP, false),
            (SCANCODE_DOWN, false),
            (SCANCODE_END, false),
            (SCANCODE_DELETE, false),
            (SCANCODE_A, false),
        ] {
            key(&mut s, code, shortcut);
            assert!(s.is_draft(), "{code} {shortcut}");
        }
        // What edits ends it: Delete inside, typing, pasting (even nothing), cutting
        // (even nothing), Up into the history.
        let edits: [&dyn Fn(&mut ChatScreen); 6] = [
            &|s| {
                key(s, SCANCODE_HOME, false);
                key(s, SCANCODE_DELETE, false);
            },
            &|s| s.type_text("x", None),
            &|s| {
                key(s, SCANCODE_V, true);
            },
            &|s| {
                key(s, SCANCODE_X, true);
            },
            &|s| {
                key(s, SCANCODE_UP, false);
            },
            &|s| {
                key(s, SCANCODE_A, true);
                key(s, SCANCODE_X, true);
            },
        ];
        for (i, edit) in edits.iter().enumerate() {
            let mut s = draft_of("one two");
            edit(&mut s);
            assert!(!s.is_draft(), "edit {i}");
        }
        // Characters the chat leaves out are not typed, so they edit nothing.
        let mut s = draft_of("one two");
        s.type_text("§\t", None);
        assert!(s.is_draft() && s.text() == "one two");
        // A full box takes nothing, so it is not edited either; a selection makes room.
        let full = "x".repeat(MAX_LENGTH);
        let mut s = draft_of(&full);
        s.type_text("y", None);
        key(&mut s, SCANCODE_V, true);
        key(&mut s, SCANCODE_X, true);
        assert!(s.is_draft() && s.text() == full);
        key(&mut s, SCANCODE_LEFT, false);
        s.field.step(true, false, true);
        s.type_text("y", None);
        assert!(!s.is_draft() && s.text() == "x".repeat(MAX_LENGTH - 1) + "y");
    }

    #[test]
    fn a_screen_put_away_comes_back_as_it_was() {
        let h = history(&["a", "b"]);
        let clip = Clip::default();
        let mut d = Drafts::default();
        assert!(d.restore(&h).is_none());
        let mut s = ChatScreen::new("", &h);
        s.type_text("half typed", None);
        s.key(SCANCODE_LEFT, true, false, &h, &clip, None);
        s.key(SCANCODE_UP, false, false, &h, &clip, None);
        s.key(SCANCODE_DOWN, false, false, &h, &clip, None);
        s.shown(ChatShown {
            lines: 60,
            ..ChatShown::default()
        });
        s.key(SCANCODE_PAGE_UP, false, false, &h, &clip, None);
        s.new_since_scroll = true;
        d.removed(&mut s, ExitReason::Interrupted, false);
        assert_eq!(
            d.latest().cloned(),
            draft("half typed", ChatMethod::Message)
        );
        d.preserve(Box::new(s));
        let more = history(&["a", "b", "c"]);
        let mut s = d.restore(&more).unwrap();
        assert!(d.restore(&more).is_none(), "once");
        // The same text, not a draft, the caret at its end, scrolled down, and at the
        // end of the history.
        let i = s.input(Instant::now());
        assert_eq!((i.text.as_str(), i.caret, i.anchor), ("half typed", 10, 10));
        assert_eq!((i.scroll, i.new_since_scroll, i.draft), (0, false, false));
        s.key(SCANCODE_UP, false, false, &more, &clip, None);
        assert_eq!(s.text(), "c");
        // A draft put away comes back a draft.
        let mut s = ChatScreen::with("old", true, &h);
        d.removed(&mut s, ExitReason::Interrupted, false);
        d.preserve(Box::new(s));
        assert!(d.restore(&h).unwrap().is_draft());
    }

    #[test]
    fn the_same_message_twice_is_kept_once() {
        let h = history(&["a", "a", "/b", "/b", "a"]);
        assert_eq!(h.len(), 3);
        assert_eq!(
            (h.get(0), h.get(1), h.get(2)),
            (Some("a"), Some("/b"), Some("a"))
        );
    }

    #[test]
    fn up_and_down_step_through_what_was_sent() {
        let h = history(&["one", "/two", "three"]);
        let clip = Clip::default();
        let mut s = ChatScreen::new("", &h);
        s.type_text("draft", None);
        s.key(SCANCODE_UP, false, false, &h, &clip, None);
        assert_eq!(s.text(), "three");
        s.key(SCANCODE_UP, false, false, &h, &clip, None);
        s.key(SCANCODE_UP, false, false, &h, &clip, None);
        s.key(SCANCODE_UP, false, false, &h, &clip, None);
        assert_eq!(s.text(), "one");
        s.key(SCANCODE_DOWN, false, false, &h, &clip, None);
        assert_eq!(s.text(), "/two");
        s.key(SCANCODE_DOWN, false, false, &h, &clip, None);
        s.key(SCANCODE_DOWN, false, false, &h, &clip, None);
        assert_eq!(s.text(), "draft");
        s.key(SCANCODE_DOWN, false, false, &h, &clip, None);
        assert_eq!(s.text(), "draft");
    }

    #[test]
    fn the_history_keeps_100_and_the_file_50_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join("command_history.txt");
        let mut h = ChatHistory::load(Some(path.clone()));
        for i in 0..120 {
            h.add(&format!("/c{i}"));
            h.add(&format!("m{i}"));
        }
        h.add("m119");
        assert_eq!(h.len(), 100);
        assert_eq!(h.get(99), Some("m119"));
        let again = ChatHistory::load(Some(path.clone()));
        assert_eq!(again.len(), 50);
        assert_eq!((again.get(0), again.get(49)), (Some("/c70"), Some("/c119")));
    }

    #[test]
    fn the_chat_scrolls_within_its_lines() {
        let h = ChatHistory::default();
        let clip = Clip::default();
        let mut s = ChatScreen::new("", &h);
        s.shown(ChatShown {
            lines: 50,
            ..ChatShown::default()
        });
        assert_eq!(s.input(Instant::now()).scroll, 0);
        s.key(SCANCODE_PAGE_UP, false, false, &h, &clip, None);
        assert_eq!(s.input(Instant::now()).scroll, 19);
        s.wheel(3.0, false, None);
        assert_eq!(s.input(Instant::now()).scroll, 26);
        s.wheel(1.0, false, None);
        assert_eq!(s.input(Instant::now()).scroll, 30);
        s.wheel(-1.0, true, None);
        assert_eq!(s.input(Instant::now()).scroll, 29);
        // Two lines came: they push it up two, once.
        let message = |n: i32| {
            let mut state = ruthenium_sim::hud_text::HudTextState::default();
            state.system_message(n, ruthenium_protocol::nbt::Tag::String(n.to_string()));
            let mut texts = ruthenium_sim::hud_text::HudTexts::default();
            let none = Default::default();
            state.fill(
                &mut texts,
                0,
                "",
                false,
                false,
                &none,
                &Default::default(),
                &Default::default(),
            );
            texts.chat[0].clone()
        };
        let new = Some(message(1));
        let shown = ChatShown {
            lines: 52,
            added: 2,
            newest: new.clone(),
            suggest_list: None,
            ..ChatShown::default()
        };
        s.shown(shown.clone());
        s.shown(shown);
        let i = s.input(Instant::now());
        assert_eq!((i.scroll, i.new_since_scroll), (31, true));
        assert!(
            i.newest
                .is_some_and(|n| Arc::ptr_eq(&n, new.as_ref().unwrap()))
        );
        s.key(SCANCODE_PAGE_DOWN, false, false, &h, &clip, None);
        s.key(SCANCODE_PAGE_DOWN, false, false, &h, &clip, None);
        let i = s.input(Instant::now());
        assert_eq!((i.scroll, i.new_since_scroll), (0, false));
        // At the bottom, new lines leave it there.
        s.shown(ChatShown {
            lines: 53,
            added: 1,
            newest: Some(message(2)),
            suggest_list: None,
            ..ChatShown::default()
        });
        assert_eq!(s.input(Instant::now()).scroll, 0);
    }

    /// `tp <targets>` and `time set <time>`, for the suggestions.
    fn tree() -> ruthenium_protocol::commands::CommandTree {
        use ruthenium_data::v26_3::registries::CommandArgumentType;
        use ruthenium_protocol::commands::{ArgumentType, CommandNode, CommandTree, NodeKind};
        let node = |kind, children: &[usize], executable| CommandNode {
            kind,
            executable,
            restricted: false,
            children: children.to_vec(),
            redirect: None,
        };
        let argument = |name: &str, kind| NodeKind::Argument {
            name: name.into(),
            kind,
            suggestions: None,
        };
        let _ = CommandArgumentType::Entity;
        CommandTree {
            nodes: vec![
                node(NodeKind::Root, &[1, 3], false),
                node(NodeKind::Literal("tp".into()), &[2], false),
                node(
                    argument(
                        "targets",
                        ArgumentType::Entity {
                            single: false,
                            players_only: false,
                        },
                    ),
                    &[],
                    true,
                ),
                node(NodeKind::Literal("time".into()), &[4], false),
                node(NodeKind::Literal("set".into()), &[5], false),
                node(argument("time", ArgumentType::Time { min: 0 }), &[], true),
            ],
            root: 0,
        }
    }

    struct Suggest {
        tree: ruthenium_protocol::commands::CommandTree,
        source: ruthenium_sim::command::Source,
        asks: ruthenium_sim::command::suggest::Asks,
    }

    impl Suggest {
        fn new() -> Suggest {
            Suggest {
                tree: tree(),
                source: ruthenium_sim::command::Source {
                    players: vec!["Steve".into(), "Alex".into()],
                    ..Default::default()
                },
                asks: Default::default(),
            }
        }
        fn ctx(&mut self) -> Ctx<'_> {
            Ctx {
                tree: &self.tree,
                source: &self.source,
                asks: &mut self.asks,
                auto: true,
            }
        }
    }

    fn listed(s: &ChatScreen) -> Vec<String> {
        s.input(Instant::now())
            .suggest
            .list
            .map_or(Vec::new(), |l| l.texts)
    }

    #[test]
    fn suggestions_take_tab_and_escape_before_the_screen() {
        let h = ChatHistory::default();
        let clip = Clip::default();
        let mut w = Suggest::new();
        let mut s = ChatScreen::new("/", &h);
        // Opened with a slash: nothing until something is typed.
        s.suggest_frame(None, None, &mut w.ctx());
        assert!(listed(&s).is_empty());
        s.type_text("t", Some(&mut w.ctx()));
        assert_eq!(listed(&s), ["time", "tp"]);
        let i = s.input(Instant::now());
        assert_eq!(i.suggestion.as_deref(), Some("ime"));
        assert_eq!(i.suggest.list.unwrap().range_start, 1);
        // Tab puts the selected one in, the caret after it.
        let key = |s: &mut ChatScreen, w: &mut Suggest, code, shift| {
            s.key(code, shift, false, &h, &clip, Some(&mut w.ctx()))
        };
        assert_eq!(key(&mut s, &mut w, SCANCODE_TAB, false), ChatOutcome::Stay);
        assert_eq!((s.text(), s.input(Instant::now()).caret), ("/time", 5));
        // Escape closes the list first, then the screen.
        assert_eq!(
            key(&mut s, &mut w, SCANCODE_ESCAPE, false),
            ChatOutcome::Stay
        );
        assert!(listed(&s).is_empty());
        assert_eq!(
            key(&mut s, &mut w, SCANCODE_ESCAPE, false),
            ChatOutcome::Close
        );
    }

    #[test]
    fn up_and_down_move_in_the_list_while_it_is_up_and_in_the_history_else() {
        let h = history(&["/ti", "/tp Steve"]);
        let clip = Clip::default();
        let mut w = Suggest::new();
        let mut s = ChatScreen::new("", &h);
        s.suggest_frame(None, None, &mut w.ctx());
        s.type_text("/t", Some(&mut w.ctx()));
        let key = |s: &mut ChatScreen, w: &mut Suggest, code| {
            s.key(code, false, false, &h, &clip, Some(&mut w.ctx()))
        };
        key(&mut s, &mut w, SCANCODE_DOWN);
        assert_eq!(
            (s.text(), s.input(Instant::now()).suggestion),
            ("/t", Some("p".into()))
        );
        // Escape, then Up: the history; its messages show no list until edited.
        key(&mut s, &mut w, SCANCODE_ESCAPE);
        key(&mut s, &mut w, SCANCODE_UP);
        assert_eq!(s.text(), "/tp Steve");
        assert!(listed(&s).is_empty());
        key(&mut s, &mut w, SCANCODE_UP);
        assert_eq!(s.text(), "/ti");
        assert!(listed(&s).is_empty());
        key(&mut s, &mut w, SCANCODE_DOWN);
        // The command's colours: grey, then the argument in aqua.
        assert_eq!(
            s.input(Instant::now()).colours,
            Some(vec![(0, 4, 0xAAAAAA), (4, 9, 0x55FFFF)])
        );
        // Back down to what was typed: suggestions are allowed again.
        key(&mut s, &mut w, SCANCODE_DOWN);
        assert_eq!(
            (s.text(), listed(&s)),
            ("/t", vec!["time".into(), "tp".into()])
        );
    }

    #[test]
    fn the_mouse_and_the_wheel_go_to_the_list_where_it_was_drawn() {
        let h = ChatHistory::default();
        let mut w = Suggest::new();
        let mut s = ChatScreen::new("/time set ", &h);
        s.suggest_frame(None, None, &mut w.ctx());
        s.shown(ChatShown {
            lines: 60,
            ..ChatShown::default()
        });
        s.type_text("1", Some(&mut w.ctx()));
        // (The units, from after the number.)
        assert_eq!(listed(&s), ["d", "s", "t"]);
        let rect = Some([60, 192, 13, 36]);
        // The pointer moves over the second line: selected, its tooltip none.
        s.suggest_frame(rect, Some((65, 210)), &mut w.ctx());
        assert_eq!(s.input(Instant::now()).suggest.list.unwrap().current, 1);
        // The wheel over the list is the list's (nothing to scroll), not the chat's.
        s.wheel(1.0, false, Some((65, 210)));
        assert_eq!(s.input(Instant::now()).scroll, 0);
        s.wheel(1.0, false, Some((5, 5)));
        assert_eq!(s.input(Instant::now()).scroll, 7);
        // A click on the third line puts it in.
        assert!(s.click((65, 222), Some(&mut w.ctx())));
        assert_eq!(s.text(), "/time set 1t");
        assert!(!s.click((5, 5), Some(&mut w.ctx())));
    }

    #[test]
    fn plain_chat_completes_names_on_tab() {
        let h = ChatHistory::default();
        let clip = Clip::default();
        let mut w = Suggest::new();
        let mut s = ChatScreen::new("", &h);
        s.suggest_frame(None, None, &mut w.ctx());
        s.type_text("hi st", Some(&mut w.ctx()));
        assert!(listed(&s).is_empty());
        s.key(SCANCODE_TAB, false, false, &h, &clip, Some(&mut w.ctx()));
        assert_eq!(listed(&s), ["Steve"]);
        s.key(SCANCODE_TAB, false, false, &h, &clip, Some(&mut w.ctx()));
        assert_eq!(s.text(), "hi Steve");
        // Without the session's data, Tab does nothing.
        let mut s = ChatScreen::new("hi st", &h);
        s.key(SCANCODE_TAB, false, false, &h, &clip, None);
        assert_eq!(s.text(), "hi st");
    }

    /// The edit box as the HUD drew it: from the start, six units a character.
    fn drawn(s: &mut ChatScreen) {
        s.shown(ChatShown {
            edit: EditShown {
                from: 0,
                advances: vec![6.0; s.field.value().chars().count()],
                x: 4,
                width: 300,
                top: 100,
            },
            ..ChatShown::default()
        });
    }

    #[test]
    fn the_mouse_moves_the_caret_selects_and_drags_in_the_edit_box() {
        let h = history(&[]);
        let mut s = ChatScreen::new("one two three", &h);
        drawn(&mut s);
        // Outside the box (above it, or left of it): not taken.
        assert!(!s.chat_click_edit((50.0, 99.0), false, false));
        assert!(!s.chat_click_edit((3.9, 105.0), false, false));
        assert!(!s.chat_click_edit((50.0, 112.0), false, false));
        // In the "w" of "two": before it, as far as fits up to the click.
        assert!(s.chat_click_edit((4.0 + 6.0 * 5.0 + 3.0, 105.0), false, false));
        assert_eq!((s.field.caret(), s.field.selection()), (5, 5..5));
        // Shift: the selection runs from where the caret was.
        assert!(s.chat_click_edit((4.0 + 6.0 * 9.0, 111.9), true, false));
        assert_eq!((s.field.caret(), s.field.selection()), (9, 5..9));
        s.chat_click_release();
        // A double click: the word and the spaces after it.
        assert!(s.chat_click_edit((4.0 + 6.0 * 5.0, 105.0), false, true));
        assert_eq!(s.field.selected_text(), "two ");
        // Dragging from a click stretches the selection; after the release it does not.
        assert!(s.chat_click_edit((4.0, 105.0), false, false));
        s.chat_click_drag(4.0 + 6.0 * 3.0);
        assert_eq!(s.field.selected_text(), "one");
        s.chat_click_release();
        s.chat_click_drag(4.0 + 6.0 * 7.0);
        assert_eq!(s.field.selected_text(), "one");
        // Past the end: the end.
        assert!(s.chat_click_edit((290.0, 105.0), false, false));
        assert_eq!(s.field.caret(), 13);
    }

    #[test]
    fn a_double_click_is_a_second_click_on_the_screen_within_250_ms() {
        let h = history(&[]);
        let mut s = ChatScreen::new("", &h);
        let t = Instant::now();
        assert!(!s.chat_click_double(t));
        s.chat_click_taken(t);
        assert!(s.chat_click_double(t + std::time::Duration::from_millis(249)));
        assert!(!s.chat_click_double(t + std::time::Duration::from_millis(250)));
        // A new screen remembers no click.
        assert!(!ChatScreen::new("", &h).chat_click_double(t));
    }

    #[test]
    fn a_suggested_command_and_an_insertion_go_in_the_edit_box() {
        let h = history(&[]);
        let d = Drafts {
            latest: Some(Draft {
                text: "draft".into(),
                method: ChatMethod::Message,
            }),
            ..Drafts::default()
        };
        let mut s = d.open(ChatMethod::Message, &h);
        assert!(s.is_draft());
        // `setValue`: the command, the caret at its end, no longer a draft.
        s.chat_click_suggest("/say hi", None);
        assert_eq!(
            (s.text(), s.field.caret(), s.is_draft()),
            ("/say hi", 7, false)
        );
        // `insertText`: in place of the selection.
        s.field.move_to(1, false);
        s.field.move_to(4, true);
        s.chat_click_insert("tell", None);
        assert_eq!(s.text(), "/tell hi");
        // Opened again: the caret at the end, nothing selected.
        s.chat_click_reopen(&h);
        assert_eq!((s.field.caret(), s.field.selection()), (8, 8..8));
    }
}
