//! `CommandSuggestions` as the chat screen and a command block's use it (their
//! numbers are the [`Rules`]): what is
//! typed is parsed as it changes (`updateCommandInfo`), the suggestions at the caret
//! are worked out (asking the server where a node says so), the usage or the parse
//! error is put above the edit box when there are none (`updateUsageInfo`), and the
//! list of suggestions takes Tab, Shift+Tab, Up, Down, Escape, the wheel and the
//! mouse (`SuggestionsList`). Text that is not a command completes player names and
//! the server's chat completions on Tab.
//!
//! Where things are drawn is worked out by the HUD, which knows the font; it hands
//! the list's rectangle back for the mouse ([`ListRect`]).

use std::sync::Arc;

use ruthenium_protocol::commands::{CommandTree, NodeKind};
use ruthenium_protocol::nbt::{Compound, Tag};

use super::dispatcher::{Completion, Dispatcher, ParseResults};
use super::error::{self, CommandError};
use super::source::Source;
use super::suggestion::{self, Builder, Suggestion, Suggestions};

/// `COMMANDS_NOT_ALLOWED_TEXT` and `MESSAGES_NOT_ALLOWED_TEXT`'s keys.
const COMMANDS_NOT_ALLOWED: &str = "chat_screen.commands_not_allowed";
const MESSAGES_NOT_ALLOWED: &str = "chat_screen.messages_not_allowed";

/// What a screen makes its `CommandSuggestions` with, but for how they are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// `commandsOnly`: the text is a command without a slash too.
    pub commands_only: bool,
    /// `lineStartOffset`: lines kept after the selected one when scrolling down.
    pub line_start_offset: usize,
    /// `suggestionLineLimit`.
    pub lines: usize,
    /// `allowHiding`: with no list up, Tab goes on to the next widget.
    pub hides: bool,
}

impl Rules {
    /// `ChatScreen.init`.
    pub const CHAT: Rules = Rules {
        commands_only: false,
        line_start_offset: 1,
        lines: 10,
        hides: false,
    };
    /// `AbstractCommandBlockEditScreen.init`.
    pub const COMMAND_BLOCK: Rules = Rules {
        commands_only: true,
        line_start_offset: 0,
        lines: 7,
        hides: true,
    };
}

impl Default for Rules {
    fn default() -> Rules {
        Rules::CHAT
    }
}

/// `LINE_HEIGHT`.
pub const LINE_HEIGHT: i32 = 12;

/// The edit box as the suggestions use it. Places are in characters.
pub trait Input {
    fn value(&self) -> String;
    fn cursor(&self) -> usize;
    /// `setValue`: the text (cut to the box's length), the caret and the selection's
    /// end at its end. The suggestions are told by the caller of [`CommandSuggestions::key`]
    /// and the like through their return value, not by this.
    fn set_value(&mut self, value: &str);
    /// `setCursorPosition` and `setHighlightPos` to the same place.
    fn set_cursor(&mut self, at: usize);
    /// `setSuggestion`: the grey text after the caret.
    fn set_suggestion(&mut self, suggestion: Option<String>);
}

/// The client's questions to the server (`ClientSuggestionProvider`'s
/// `pendingSuggestionsId`): one connection's, kept from chat screen to chat screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asks {
    pending_id: i32,
    /// `ServerboundCommandSuggestionPacket`s to send: the id and the command.
    pub outbox: Vec<(i32, String)>,
}

impl Default for Asks {
    fn default() -> Asks {
        Asks {
            pending_id: -1,
            outbox: Vec::new(),
        }
    }
}

impl Asks {
    /// `customSuggestion`: a new question, which makes any earlier one stale.
    fn ask(&mut self, text: &str) -> i32 {
        self.pending_id += 1;
        self.outbox.push((self.pending_id, text.to_owned()));
        self.pending_id
    }

    /// `completeCustomSuggestions`: whether an answer is to the question waiting
    /// (then none waits, and the next question is 0 again).
    pub fn complete(&mut self, id: i32) -> bool {
        if id == self.pending_id && id >= 0 {
            self.pending_id = -1;
            return true;
        }
        false
    }
}

/// What the suggestions work with.
#[derive(Debug)]
pub struct Ctx<'a> {
    pub tree: &'a CommandTree,
    pub source: &'a Source,
    pub asks: &'a mut Asks,
    /// The Command Suggestions option (`autoSuggestions`).
    pub auto: bool,
}

/// `pendingSuggestions`.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Done(Suggestions),
    /// Waiting for the server (or never to come).
    Waiting,
}

/// `SuggestionsList`.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionsList {
    rules: Rules,
    pub list: Vec<Suggestion>,
    /// What each says, shared with what draws them.
    pub texts: Arc<[String]>,
    /// Where the suggestions' range starts (the list is drawn from there).
    pub range_start: usize,
    original: String,
    pub offset: usize,
    pub current: usize,
    tab_cycles: bool,
    last_mouse: (i32, i32),
}

/// Where the HUD drew the list (`rect`), in GUI units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ListRect {
    /// `Rect2i.contains` (both edges in).
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
}

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct CommandSuggestions {
    rules: Rules,
    parse: Option<ParseResults>,
    parse_is_command: bool,
    parse_is_message: bool,
    pending: Option<Pending>,
    /// The completion whose question to the server is still open.
    waiting: Option<Completion>,
    list: Option<SuggestionsList>,
    /// `commandUsage`, and where it is drawn from (`commandUsagePosition`: the place
    /// in the text, or the left edge).
    usage: Vec<UsageLine>,
    usage_at: Option<usize>,
    allow_suggestions: bool,
    keep_suggestions: bool,
    /// What the Chat option takes away (`setRestrictions`, as not `messagesAllowed` and
    /// not `commandsAllowed`).
    no_messages: bool,
    no_commands: bool,
}

/// `Character.isWhitespace`'s ASCII part, as `\\s` matches it.
fn regex_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{B}' | '\u{C}' | '\r')
}

/// `getLastWordIndex`: where the last word starts (after the last run of spaces).
fn last_word_index(text: &[char]) -> usize {
    let mut result = 0;
    let mut i = 0;
    while i < text.len() {
        if regex_space(text[i]) {
            while i < text.len() && regex_space(text[i]) {
                i += 1;
            }
            result = i;
        } else {
            i += 1;
        }
    }
    result
}

/// A literal component in a colour.
fn coloured(text: &str, colour: &str) -> Tag {
    let mut c = Compound::new();
    c.put("text", Tag::String(text.to_owned()));
    c.put("color", Tag::String(colour.to_owned()));
    Tag::Compound(c)
}

/// `LITERAL_STYLE`, `UNPARSED_STYLE` and `ARGUMENT_STYLES`' colours.
pub const LITERAL_COLOUR: u32 = 0xAAAAAA;
pub const UNPARSED_COLOUR: u32 = 0xFF5555;
pub const ARGUMENT_COLOURS: [u32; 5] = [0x55FFFF, 0xFFFF55, 0x55FF55, 0xFF55FF, 0xFFAA00];

impl CommandSuggestions {
    pub fn new() -> CommandSuggestions {
        CommandSuggestions::default()
    }

    /// The suggestions of a screen with these rules.
    pub fn with(rules: Rules) -> CommandSuggestions {
        CommandSuggestions {
            rules,
            ..CommandSuggestions::default()
        }
    }

    pub fn rules(&self) -> Rules {
        self.rules
    }

    /// `setAllowSuggestions`.
    pub fn set_allow(&mut self, allow: bool) {
        self.allow_suggestions = allow;
        if !allow {
            self.list = None;
        }
    }

    /// `setRestrictions`: whether messages and commands may be sent (the Chat option).
    pub fn set_restrictions(&mut self, messages_allowed: bool, commands_allowed: bool) {
        self.no_messages = !messages_allowed;
        self.no_commands = !commands_allowed;
    }

    /// `hasAllowedInput`: what is typed may be sent (Enter does nothing else).
    pub fn has_allowed_input(&self) -> bool {
        !(self.parse_is_message && self.no_messages || self.parse_is_command && self.no_commands)
    }

    /// The list, if it is up (`isVisible`).
    pub fn list(&self) -> Option<&SuggestionsList> {
        self.list.as_ref()
    }

    /// The lines above the edit box when there is no list, and the place in the text
    /// they are drawn from (`None`: the left edge).
    pub fn usage(&self) -> (&[UsageLine], Option<usize>) {
        (&self.usage, self.usage_at)
    }

    /// `ChatScreen.onEdited`: the text changed.
    pub fn edited(&mut self, input: &mut dyn Input, ctx: &mut Ctx<'_>) {
        self.set_allow(true);
        self.update(input, ctx);
    }

    /// `updateCommandInfo`.
    pub fn update(&mut self, input: &mut dyn Input, ctx: &mut Ctx<'_>) {
        let command = input.value();
        let chars: Vec<char> = command.chars().collect();
        if self.parse.as_ref().is_some_and(|p| p.input != chars) {
            self.parse = None;
            self.parse_is_command = false;
            self.parse_is_message = false;
        }
        if !self.keep_suggestions {
            input.set_suggestion(None);
            self.list = None;
        }
        self.usage.clear();
        let slash = chars.first() == Some(&'/');
        let cursor = input.cursor().min(chars.len());
        if slash || self.rules.commands_only {
            // (Past the slash; `parseStart` is there too.)
            let start = usize::from(slash);
            let dispatcher = Dispatcher::new(ctx.tree, ctx.source);
            if self.parse.is_none() {
                let parse = dispatcher.parse(&command, start);
                self.parse_is_command = true;
                self.parse_is_message = parse
                    .visit_arguments(ctx.tree, false)
                    .iter()
                    .any(|a| a.message);
                self.parse = Some(parse);
            }
            if cursor >= start && (self.list.is_none() || !self.keep_suggestions) {
                let Some(parse) = &self.parse else { return };
                let completion = dispatcher.completion(parse, cursor);
                let asks = completion.asks();
                if asks == 0 {
                    let done = completion.merge(None).unwrap_or_default();
                    self.pending = Some(Pending::Done(done.clone()));
                    self.update_usage(done, input, ctx);
                } else {
                    for _ in 0..asks {
                        ctx.asks.ask(&completion.asked);
                    }
                    // (Each question cancels the one before: with two, none is answered.)
                    self.waiting = (asks == 1).then_some(completion);
                    self.pending = Some(Pending::Waiting);
                }
            }
        } else if !crate::chat::is_blank(&command) {
            self.parse_is_message = true;
            let partial = &chars[..cursor];
            let mut b = Builder::new(partial, last_word_index(partial));
            suggestion::suggest(ctx.source.custom_tab_suggestions(), &mut b);
            self.pending = Some(Pending::Done(b.build()));
            if self.no_messages {
                self.usage.push(UsageLine::NotAllowed(MESSAGES_NOT_ALLOWED));
            }
            self.usage_at = None;
        } else {
            self.pending = None;
        }
    }

    /// The server answered the question waiting (`ClientboundCommandSuggestionsPacket`,
    /// already matched by [`Asks::complete`]): its range is in UTF-16 units of the
    /// command asked about.
    pub fn answered(
        &mut self,
        start: usize,
        length: usize,
        entries: Vec<(String, Option<Tag>)>,
        input: &mut dyn Input,
        ctx: &mut Ctx<'_>,
    ) {
        let Some(completion) = self.waiting.take() else {
            return;
        };
        let asked: Vec<char> = completion.asked.chars().collect();
        let to_chars = |units: usize| {
            let mut u = 0;
            for (i, c) in asked.iter().enumerate() {
                if u >= units {
                    return i;
                }
                u += c.len_utf16();
            }
            asked.len() + units.saturating_sub(u)
        };
        let (s, e) = (to_chars(start), to_chars(start + length));
        let answer = Suggestions {
            start: s,
            end: e,
            list: entries
                .into_iter()
                .map(|(text, tooltip)| Suggestion {
                    start: s,
                    end: e,
                    text,
                    tooltip,
                    int: None,
                })
                .collect(),
        };
        let Some(result) = completion.merge(Some(&answer)) else {
            return;
        };
        let current = matches!(self.pending, Some(Pending::Waiting));
        if current {
            self.pending = Some(Pending::Done(result.clone()));
        }
        // (`thenAccept`: whatever is pending now, if it is done.)
        if matches!(self.pending, Some(Pending::Done(_))) {
            self.update_usage(result, input, ctx);
        }
    }

    /// `updateUsageInfo`.
    fn update_usage(&mut self, suggestions: Suggestions, input: &mut dyn Input, ctx: &mut Ctx<'_>) {
        let Some(parse) = self.parse.clone() else {
            return;
        };
        let value: Vec<char> = input.value().chars().collect();
        let cursor = input.cursor().min(value.len());
        let mut trailing = false;
        if cursor == value.len() {
            if suggestions.is_empty() && !parse.errors.is_empty() {
                let mut literals = 0;
                for (_, e) in &parse.errors {
                    if e.key == error::LITERAL_INCORRECT {
                        literals += 1;
                    } else {
                        self.usage.push(UsageLine::error(e, &parse.input));
                    }
                }
                if literals > 0 {
                    let e = CommandError::at(error::UNKNOWN_ARGUMENT, &[], parse.cursor);
                    self.usage.push(UsageLine::error(&e, &parse.input));
                }
            } else if parse.unread() {
                trailing = true;
            }
        }
        let (_, parent, start) = parse.context.suggestion_context(cursor);
        if self.usage.is_empty() {
            let dispatcher = Dispatcher::new(ctx.tree, ctx.source);
            let entries: Vec<UsageLine> = dispatcher
                .smart_usage(parent)
                .into_iter()
                .filter(|&(node, _)| !matches!(ctx.tree.nodes[node].kind, NodeKind::Literal(_)))
                .map(|(_, usage)| UsageLine::Usage(usage))
                .collect();
            if entries.is_empty()
                && trailing
                && let Some(e) = parse.parse_exception()
            {
                self.usage.push(UsageLine::error(&e, &parse.input));
            }
            self.usage.extend(entries);
        }
        if self.parse_is_command && self.no_commands {
            self.usage.push(UsageLine::NotAllowed(COMMANDS_NOT_ALLOWED));
        }
        if self.parse_is_message && self.no_messages {
            self.usage.push(UsageLine::NotAllowed(MESSAGES_NOT_ALLOWED));
        }
        self.usage_at = (!self.usage.is_empty()).then_some(start);
        self.list = None;
        if self.allow_suggestions && ctx.auto {
            self.show(input);
        }
    }

    /// `showSuggestions`: the list, if the suggestions are there and there are some.
    pub fn show(&mut self, input: &mut dyn Input) {
        let Some(Pending::Done(s)) = &self.pending else {
            return;
        };
        if s.is_empty() {
            return;
        }
        let sorted = self.sorted(s, input);
        let mut list = SuggestionsList {
            rules: self.rules,
            texts: sorted.iter().map(|s| s.text.clone()).collect(),
            list: sorted,
            range_start: s.start,
            original: input.value(),
            offset: 0,
            current: 0,
            tab_cycles: false,
            last_mouse: (0, 0),
        };
        list.select(0, input);
        self.list = Some(list);
    }

    /// `sortSuggestions`: those that start with the last word typed (or with
    /// `minecraft:` and it) first.
    fn sorted(&self, s: &Suggestions, input: &dyn Input) -> Vec<Suggestion> {
        let value: Vec<char> = input.value().chars().collect();
        let partial = &value[..input.cursor().min(value.len())];
        let last: String = partial[last_word_index(partial)..].iter().collect();
        let last = suggestion::lowercase(&last);
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for x in &s.list {
            if x.text.starts_with(&last) || x.text.starts_with(&format!("minecraft:{last}")) {
                first.push(x.clone());
            } else {
                rest.push(x.clone());
            }
        }
        first.extend(rest);
        first
    }

    /// `hide`.
    pub fn hide(&mut self) {
        self.list = None;
    }

    /// `keyPressed`: whether the key was taken, and whether the text changed (the
    /// screen is then edited, as `setValue` tells its responder).
    pub fn key(
        &mut self,
        key: Key,
        shift: bool,
        input: &mut dyn Input,
        ctx: &mut Ctx<'_>,
    ) -> (bool, bool) {
        if let Some(list) = &mut self.list {
            match key {
                Key::Up => {
                    list.cycle(-1, input);
                    list.tab_cycles = false;
                    return (true, false);
                }
                Key::Down => {
                    list.cycle(1, input);
                    list.tab_cycles = false;
                    return (true, false);
                }
                Key::Tab => {
                    if list.tab_cycles {
                        list.cycle(if shift { -1 } else { 1 }, input);
                    }
                    self.use_suggestion(input, ctx);
                    return (true, true);
                }
                Key::Escape => {
                    self.hide();
                    input.set_suggestion(None);
                    return (true, false);
                }
                Key::Other => {}
            }
        }
        // (The chat's suggestions are never hidden, so Tab shows them.)
        if key != Key::Tab || self.rules.hides {
            return (false, false);
        }
        self.show(input);
        (true, false)
    }

    /// `useSuggestion`: the selected suggestion goes in place, the caret after it.
    fn use_suggestion(&mut self, input: &mut dyn Input, ctx: &mut Ctx<'_>) {
        let Some(list) = &self.list else { return };
        let s = list.list[list.current].clone();
        let value = s.apply(&list.original);
        self.keep_suggestions = true;
        input.set_value(&value);
        self.edited(input, ctx);
        let end = s.start + s.text.chars().count();
        input.set_cursor(end);
        if let Some(list) = &mut self.list {
            let current = list.current;
            list.select(current, input);
            list.tab_cycles = true;
        }
        self.keep_suggestions = false;
    }

    /// `mouseScrolled` over the list (`rect` where it was drawn).
    pub fn wheel(&mut self, notches: f64, mouse: (i32, i32), rect: Option<ListRect>) -> bool {
        let (Some(list), Some(rect)) = (&mut self.list, rect) else {
            return false;
        };
        if !rect.contains(mouse.0, mouse.1) {
            return false;
        }
        let scroll = notches.clamp(-1.0, 1.0);
        let max = list.list.len().saturating_sub(self.rules.lines) as i32;
        list.offset = ((list.offset as f64 - scroll) as i32).clamp(0, max) as usize;
        true
    }

    /// `mouseClicked`: a click in the list uses the line clicked.
    pub fn click(
        &mut self,
        mouse: (i32, i32),
        rect: Option<ListRect>,
        input: &mut dyn Input,
        ctx: &mut Ctx<'_>,
    ) -> (bool, bool) {
        let (Some(list), Some(rect)) = (&mut self.list, rect) else {
            return (false, false);
        };
        if !rect.contains(mouse.0, mouse.1) {
            return (false, false);
        }
        let line = (mouse.1 - rect.y) / LINE_HEIGHT + list.offset as i32;
        if line >= 0 && (line as usize) < list.list.len() {
            list.select(line as usize, input);
            self.use_suggestion(input, ctx);
            return (true, true);
        }
        (true, false)
    }

    /// The list's frame (`SuggestionsList.extractRenderState`): the line under a mouse
    /// that has moved is selected. Whether the mouse is over a line (its tooltip shows).
    pub fn hover(
        &mut self,
        mouse: (i32, i32),
        rect: Option<ListRect>,
        input: &mut dyn Input,
    ) -> bool {
        // (The list's place is known once the HUD has drawn it; vanilla knows it from
        // the start, so the mouse has not "moved" before then.)
        let (Some(list), Some(rect)) = (&mut self.list, rect) else {
            return false;
        };
        let moved = list.last_mouse != mouse;
        if moved {
            list.last_mouse = mouse;
        }
        let shown = list.list.len().min(self.rules.lines);
        let mut hovered = false;
        for i in 0..shown {
            let top = rect.y + LINE_HEIGHT * i as i32;
            if mouse.0 > rect.x
                && mouse.0 < rect.x + rect.width
                && mouse.1 > top
                && mouse.1 < top + LINE_HEIGHT
            {
                if moved {
                    list.select(i + list.offset, input);
                }
                hovered = true;
            }
        }
        hovered
    }

    /// `formatChat`: the text's colours by the parse (the arguments of the last
    /// context in turn, red from where it stopped reading, grey between), as
    /// character ranges; `None` when the text is not a command parsed.
    pub fn colours(&self) -> Option<Vec<(usize, usize, u32)>> {
        let parse = self.parse.as_ref()?;
        let len = parse.input.len();
        let mut out = Vec::new();
        let mut unformatted = 0;
        let context = parse.context.last_child();
        let mut next = None::<usize>;
        for a in &context.arguments {
            let colour = next.map_or(0, |n| (n + 1) % ARGUMENT_COLOURS.len());
            next = Some(colour);
            let start = a.start;
            if start >= len {
                break;
            }
            let end = a.end.min(len);
            if end > 0 {
                out.push((unformatted, start, LITERAL_COLOUR));
                out.push((start, end, ARGUMENT_COLOURS[colour]));
                unformatted = end;
            }
        }
        if parse.unread() {
            let start = parse.cursor;
            if start < len {
                out.push((unformatted, start, LITERAL_COLOUR));
                out.push((start, len, UNPARSED_COLOUR));
                unformatted = len;
            }
        }
        out.push((unformatted, len, LITERAL_COLOUR));
        out.retain(|&(s, e, _)| s < e);
        Some(out)
    }
}

/// A line of `commandUsage`: an exception (white) or a node's usage (grey).
#[derive(Debug, Clone, PartialEq)]
pub enum UsageLine {
    Error {
        error: CommandError,
        shown: Tag,
    },
    Usage(String),
    /// What the Chat option doesn't allow (`COMMANDS_NOT_ALLOWED_TEXT`,
    /// `MESSAGES_NOT_ALLOWED_TEXT`): its translation key, in red.
    NotAllowed(&'static str),
}

impl UsageLine {
    fn error(e: &CommandError, input: &[char]) -> UsageLine {
        UsageLine::Error {
            error: e.clone(),
            shown: e.shown(input),
        }
    }

    /// What is drawn (`getExceptionMessage`, or the usage in `USAGE_FORMAT`).
    pub fn tag(&self) -> Tag {
        match self {
            UsageLine::Error { shown, .. } => shown.clone(),
            UsageLine::Usage(u) => coloured(u, "gray"),
            UsageLine::NotAllowed(key) => {
                let mut c = Compound::new();
                c.put("translate", Tag::String((*key).to_owned()));
                c.put("color", Tag::String("red".to_owned()));
                Tag::Compound(c)
            }
        }
    }
}

/// The keys the list takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    /// `isCycleFocus`.
    Tab,
    Escape,
    Other,
}

impl SuggestionsList {
    /// `select`: the line, around the ends; the grey text shows what it would add.
    fn select(&mut self, index: usize, input: &mut dyn Input) {
        let n = self.list.len();
        self.current = index % n.max(1);
        let applied = self.list[self.current].apply(&self.original);
        let value = input.value();
        input.set_suggestion(applied.strip_prefix(value.as_str()).map(str::to_owned));
    }

    /// `cycle`: the next or the one before, scrolled into view.
    fn cycle(&mut self, direction: i32, input: &mut dyn Input) {
        let n = self.list.len() as i32;
        let index = (self.current as i32 + direction).rem_euclid(n.max(1));
        self.select(index as usize, input);
        let first = self.offset;
        let Rules {
            lines,
            line_start_offset,
            ..
        } = self.rules;
        let last = self.offset + lines - 1;
        let max = self.list.len().saturating_sub(lines);
        if self.current < first {
            self.offset = self.current.min(max);
        } else if self.current > last {
            self.offset = (self.current + line_start_offset)
                .saturating_sub(lines)
                .min(max);
        }
    }

    /// The line's tooltip, if the selected one has one.
    pub fn tooltip(&self) -> Option<&Tag> {
        self.list.get(self.current)?.tooltip.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::super::golden_tests::{Field, source, tree};
    use super::*;

    const LINES: usize = Rules::CHAT.lines;

    struct World {
        tree: CommandTree,
        source: Source,
        asks: Asks,
        auto: bool,
    }

    impl World {
        fn new(auto: bool) -> World {
            World {
                tree: tree(),
                source: source(true, true),
                asks: Asks::default(),
                auto,
            }
        }
        fn ctx(&mut self) -> Ctx<'_> {
            Ctx {
                tree: &self.tree,
                source: &self.source,
                asks: &mut self.asks,
                auto: self.auto,
            }
        }
    }

    fn field(s: &str) -> Field {
        Field {
            value: s.to_owned(),
            cursor: s.chars().count(),
            ghost: None,
        }
    }

    /// Types `text` at the end, as the edit box and `onEdited` do.
    fn type_text(cs: &mut CommandSuggestions, f: &mut Field, w: &mut World, text: &str) {
        f.value.push_str(text);
        f.cursor = f.value.chars().count();
        cs.edited(f, &mut w.ctx());
    }

    fn texts(cs: &CommandSuggestions) -> Vec<String> {
        cs.list().map_or(Vec::new(), |l| {
            l.list.iter().map(|s| s.text.clone()).collect()
        })
    }

    #[test]
    fn tab_shows_the_list_then_applies_and_cycles() {
        let mut w = World::new(false);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/");
        cs.update(&mut f, &mut w.ctx());
        type_text(&mut cs, &mut f, &mut w, "ti");
        // Off: nothing until Tab, which only shows the list (the grey text is the first's).
        assert!(cs.list().is_none());
        assert_eq!(cs.key(Key::Tab, false, &mut f, &mut w.ctx()), (true, false));
        assert_eq!(texts(&cs), ["tick", "time", "title"]);
        // (Literals are matched ignoring case.)
        let mut upper = field("/TI");
        let mut other = CommandSuggestions::new();
        other.edited(&mut upper, &mut w.ctx());
        other.key(Key::Tab, false, &mut upper, &mut w.ctx());
        assert_eq!(texts(&other), ["tick", "time", "title"]);
        assert_eq!((f.value.as_str(), f.ghost.as_deref()), ("/ti", Some("ck")));
        // Tab again puts it in; then each Tab goes on to the next, Shift+Tab back.
        assert_eq!(cs.key(Key::Tab, false, &mut f, &mut w.ctx()), (true, true));
        assert_eq!((f.value.as_str(), f.cursor), ("/tick", 5));
        cs.key(Key::Tab, false, &mut f, &mut w.ctx());
        assert_eq!(f.value, "/time");
        cs.key(Key::Tab, true, &mut f, &mut w.ctx());
        assert_eq!(f.value, "/tick");
        // Up and Down move the selection without putting it in.
        cs.key(Key::Down, false, &mut f, &mut w.ctx());
        assert_eq!((f.value.as_str(), cs.list().unwrap().current), ("/tick", 1));
        // Escape closes the list and the grey text, then is the screen's.
        assert_eq!(
            cs.key(Key::Escape, false, &mut f, &mut w.ctx()),
            (true, false)
        );
        assert!(cs.list().is_none() && f.ghost.is_none());
        assert_eq!(
            cs.key(Key::Escape, false, &mut f, &mut w.ctx()),
            (false, false)
        );
    }

    /// A command block's: a command with or without its slash, seven lines, and Tab left
    /// to the screen while no list is up.
    #[test]
    fn a_command_blocks_text_is_a_command_without_a_slash() {
        let mut w = World::new(true);
        let mut ask = |text: &str| {
            let mut cs = CommandSuggestions::with(Rules::COMMAND_BLOCK);
            cs.set_allow(true);
            let mut f = field(text);
            cs.update(&mut f, &mut w.ctx());
            (cs, f)
        };
        let (bare, _) = ask("ti");
        let (slashed, _) = ask("/ti");
        assert_eq!(texts(&bare), ["tick", "time", "title"]);
        assert_eq!(texts(&bare), texts(&slashed));
        let start = |cs: &CommandSuggestions| cs.list().unwrap().range_start;
        assert_eq!((start(&bare), start(&slashed)), (0, 1));
        assert_eq!(bare.colours(), Some(vec![(0, 2, UNPARSED_COLOUR)]));
        // Nothing typed: every command, seven lines of them.
        let (mut all, mut f) = ask("");
        let n = all.list().unwrap().list.len();
        assert!(n > 10, "{n}");
        let mut world = World::new(true);
        for _ in 0..8 {
            all.key(Key::Down, false, &mut f, &mut world.ctx());
        }
        // (With none kept after it, the line selected is one under the last shown, as
        // in the game.)
        let l = all.list().unwrap();
        assert_eq!((l.current, l.offset), (8, 1));
        // Escape hides the list; Tab then is the screen's.
        let mut key = |k| all.key(k, false, &mut f, &mut world.ctx()).0;
        assert!(key(Key::Escape));
        assert!(!key(Key::Tab) && !key(Key::Escape));
    }

    #[test]
    fn what_the_chat_option_takes_away_is_said_in_red_and_not_sent() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        cs.set_restrictions(false, true);
        let mut f = field("hi");
        cs.update(&mut f, &mut w.ctx());
        assert_eq!(cs.usage().0, [UsageLine::NotAllowed(MESSAGES_NOT_ALLOWED)]);
        assert!(!cs.has_allowed_input());
        // Commands may still go.
        let mut f = field("/gamemode ");
        cs.update(&mut f, &mut w.ctx());
        assert!(cs.has_allowed_input());
        assert!(
            !cs.usage()
                .0
                .iter()
                .any(|u| matches!(u, UsageLine::NotAllowed(_)))
        );
        // Hidden: neither.
        cs.set_restrictions(false, false);
        cs.update(&mut f, &mut w.ctx());
        assert!(!cs.has_allowed_input());
        assert_eq!(
            cs.usage().0.last(),
            Some(&UsageLine::NotAllowed(COMMANDS_NOT_ALLOWED))
        );
        assert!(matches!(
            &cs.usage().0.last().unwrap().tag(),
            Tag::Compound(c) if c.get("color") == Some(&Tag::String("red".into()))
        ));
        // Nothing typed is nothing to send.
        let mut f = field("");
        cs.update(&mut f, &mut w.ctx());
        assert!(cs.has_allowed_input());
    }

    #[test]
    fn the_option_shows_the_list_as_it_is_typed() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/");
        // Opened with a slash: suggestions are not allowed until something is typed.
        cs.update(&mut f, &mut w.ctx());
        assert!(cs.list().is_none());
        type_text(&mut cs, &mut f, &mut w, "gamem");
        assert_eq!(texts(&cs), ["gamemode"]);
        type_text(&mut cs, &mut f, &mut w, "ode ");
        assert_eq!(
            texts(&cs),
            ["adventure", "creative", "spectator", "survival"]
        );
        // Past what the command takes: the usage, or the error in red when at the end.
        type_text(&mut cs, &mut f, &mut w, "nope");
        assert!(cs.list().is_none());
        let (lines, at) = cs.usage();
        assert_eq!(at, Some(10));
        assert!(
            matches!(&lines[0], UsageLine::Error { error, .. } if error.key == "argument.gamemode.invalid")
        );
    }

    #[test]
    fn the_last_word_typed_sorts_first() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/give @s ");
        cs.edited(&mut f, &mut w.ctx());
        type_text(&mut cs, &mut f, &mut w, "ston");
        let t = texts(&cs);
        // `minecraft:ston...` before those that only match after a separator.
        let first_other = t
            .iter()
            .position(|s| !s.starts_with("minecraft:ston"))
            .unwrap();
        assert!(first_other > 0);
        assert!(
            t[first_other..]
                .iter()
                .all(|s| !s.starts_with("minecraft:ston"))
        );
        assert!(t[first_other..].iter().any(|s| s.contains("_stone")));
        // A whole item: only what may follow it.
        type_text(&mut cs, &mut f, &mut w, "e");
        assert_eq!(texts(&cs), ["["]);
    }

    #[test]
    fn a_long_list_scrolls_with_the_selection() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/");
        cs.update(&mut f, &mut w.ctx());
        type_text(&mut cs, &mut f, &mut w, "s");
        let n = cs.list().unwrap().list.len();
        assert!(n > LINES, "{n}");
        for _ in 0..LINES {
            cs.key(Key::Down, false, &mut f, &mut w.ctx());
        }
        // The eleventh line: scrolled one (`current + lineStartOffset - limit`).
        let l = cs.list().unwrap();
        assert_eq!((l.current, l.offset), (LINES, 1));
        // Up from the first wraps to the last, scrolled to the end.
        for _ in 0..=LINES {
            cs.key(Key::Up, false, &mut f, &mut w.ctx());
        }
        let l = cs.list().unwrap();
        assert_eq!((l.current, l.offset), (n - 1, n - LINES));
        // The wheel over the list scrolls it, within its ends.
        let rect = Some(ListRect {
            x: 0,
            y: 0,
            width: 100,
            height: 120,
        });
        assert!(cs.wheel(1.0, (5, 5), rect));
        assert_eq!(cs.list().unwrap().offset, n - LINES - 1);
        assert!(!cs.wheel(1.0, (500, 5), rect));
    }

    #[test]
    fn the_mouse_selects_what_it_moves_over_and_clicks_put_it_in() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/");
        cs.update(&mut f, &mut w.ctx());
        type_text(&mut cs, &mut f, &mut w, "ti");
        let rect = Some(ListRect {
            x: 10,
            y: 100,
            width: 40,
            height: 36,
        });
        // Over the second line: it is selected once the mouse has moved.
        assert!(cs.hover((20, 118), rect, &mut f));
        assert_eq!(cs.list().unwrap().current, 1);
        // Keys move the selection away; the mouse standing still leaves it.
        cs.key(Key::Down, false, &mut f, &mut w.ctx());
        assert!(cs.hover((20, 118), rect, &mut f));
        assert_eq!(cs.list().unwrap().current, 2);
        // A new list under a pointer that stands still: its line is selected once the
        // list has been drawn (vanilla's first frame of it).
        cs.key(Key::Escape, false, &mut f, &mut w.ctx());
        cs.key(Key::Tab, false, &mut f, &mut w.ctx());
        assert!(!cs.hover((20, 118), None, &mut f));
        assert_eq!(cs.list().unwrap().current, 0);
        assert!(cs.hover((20, 118), rect, &mut f));
        assert_eq!(cs.list().unwrap().current, 1);
        // On a line's edge it is not over it (`>` and `<`).
        assert!(!cs.hover((20, 112), rect, &mut f));
        assert_eq!(
            cs.click((20, 130), rect, &mut f, &mut w.ctx()),
            (true, true)
        );
        assert_eq!(f.value, "/title");
        assert_eq!(
            cs.click((200, 130), rect, &mut f, &mut w.ctx()),
            (false, false)
        );
    }

    #[test]
    fn the_server_is_asked_and_only_its_last_answer_counts() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/scoreboard objectives remove ");
        cs.edited(&mut f, &mut w.ctx());
        assert_eq!(
            w.asks.outbox,
            [(0, "/scoreboard objectives remove ".to_owned())]
        );
        assert!(cs.list().is_none());
        type_text(&mut cs, &mut f, &mut w, "k");
        assert_eq!(
            w.asks.outbox[1],
            (1, "/scoreboard objectives remove k".to_owned())
        );
        // The answer to the first is stale; the second's is taken, and the ids start over.
        assert!(!w.asks.complete(0));
        assert!(w.asks.complete(1));
        let answer = vec![("kills".to_owned(), None), ("kd".to_owned(), None)];
        cs.answered(30, 1, answer, &mut f, &mut w.ctx());
        // (One part: the server's list as it came, not sorted again.)
        assert_eq!(texts(&cs), ["kills", "kd"]);
        assert_eq!(cs.list().unwrap().range_start, 30);
        assert!(!w.asks.complete(1));
        type_text(&mut cs, &mut f, &mut w, "i");
        assert_eq!(w.asks.outbox[2].0, 0);
    }

    #[test]
    fn chat_text_completes_names_and_the_servers_completions() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("hi st");
        cs.edited(&mut f, &mut w.ctx());
        // Never shown by themselves; Tab shows them, from the last word.
        assert!(cs.list().is_none());
        cs.key(Key::Tab, false, &mut f, &mut w.ctx());
        assert_eq!(texts(&cs), ["Steve"]);
        cs.key(Key::Tab, false, &mut f, &mut w.ctx());
        assert_eq!(f.value, "hi Steve");
        w.source.modify_completions(2, &["stars".to_owned()]);
        let mut f = field("st");
        cs.edited(&mut f, &mut w.ctx());
        cs.key(Key::Tab, false, &mut f, &mut w.ctx());
        assert_eq!(texts(&cs), ["stars", "Steve"]);
        w.source.modify_completions(1, &["stars".to_owned()]);
        cs.edited(&mut f, &mut w.ctx());
        cs.key(Key::Tab, false, &mut f, &mut w.ctx());
        assert_eq!(texts(&cs), ["Steve"]);
        // Blank: nothing.
        let mut f = field("  ");
        cs.edited(&mut f, &mut w.ctx());
        assert_eq!(cs.key(Key::Tab, false, &mut f, &mut w.ctx()), (true, false));
        assert!(cs.list().is_none());
    }

    #[test]
    fn arguments_are_coloured_in_turn_and_the_rest_red() {
        let mut w = World::new(true);
        let mut cs = CommandSuggestions::new();
        let mut f = field("/give @s stone 5 x");
        cs.edited(&mut f, &mut w.ctx());
        let colours = cs.colours().unwrap();
        assert_eq!(
            colours,
            [
                (0, 6, LITERAL_COLOUR),
                (6, 8, ARGUMENT_COLOURS[0]),
                (8, 9, LITERAL_COLOUR),
                (9, 14, ARGUMENT_COLOURS[1]),
                (14, 15, LITERAL_COLOUR),
                (15, 16, ARGUMENT_COLOURS[2]),
                (16, 17, LITERAL_COLOUR),
                (17, 18, UNPARSED_COLOUR),
            ]
        );
        // (`tp @s` read as `<destination>` reads everything it can without an error, so
        // the rest is red from there, as brigadier picks.)
        let mut f = field("/tp @s ~ ~1 ~ 5 x");
        cs.edited(&mut f, &mut w.ctx());
        assert_eq!(cs.colours().unwrap()[3], (7, 17, UNPARSED_COLOUR));
        let mut f = field("hello");
        cs.edited(&mut f, &mut w.ctx());
        assert!(cs.colours().is_none());
    }
}
