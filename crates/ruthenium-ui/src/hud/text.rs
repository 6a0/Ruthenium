//! The HUD's words (`Hud`, `ChatComponent`, `BossHealthOverlay`, `PlayerTabOverlay`), laid
//! out as vanilla lays them out: the selected item's name, the boss bars, the sidebar, the
//! message over the hotbar, the titles, the chat and the player list; and the chat screen
//! over them (`ChatScreen`, its `EditBox`): the chat in the foreground, scrolled, and what
//! is being typed.
//!
//! The chat screen keeps where its lines that do anything were drawn ([`super::ChatHits`])
//! and draws the tooltip of what the pointer is over ([`super::ChatTooltip`]).
//!
//! Not yet: text that runs from right to left, fonts other than the game's usual one, and
//! pictures within text; the selection drawn inverted (it is see-through blue), and the
//! pointing hand over the chat's text that can be clicked.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
use std::time::Instant;

/// Fast non-cryptographic FxHash-style hasher for internal HUD lookup caches (`lines`, `healths`).
#[derive(Default)]
struct FxHasher(u64);

impl FxHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    #[inline]
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(Self::K);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rem) = bytes.as_chunks::<8>();
        for c in chunks {
            self.mix(u64::from_ne_bytes(*c));
        }
        if !rem.is_empty() {
            let mut tail = [0u8; 8];
            tail[..rem.len()].copy_from_slice(rem);
            self.mix(u64::from_ne_bytes(tail));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.mix(u64::from(i));
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.mix(u64::from(i));
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.mix(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }

    #[inline]
    fn write_u128(&mut self, i: u128) {
        self.mix(i as u64);
        self.mix((i >> 64) as u64);
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

use ruthenium_assets::Font;
use ruthenium_javamath::mth;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::{Lang, Style, StyledText};
use ruthenium_sim::avatar::SkinSource;
use ruthenium_sim::hud_text::{
    BossBar, CHAT_MODIFIED_ICON_SIZE, ChatMessage, ListScores, ListedPlayer, Overlay, Title,
};

use super::advancements::progress_tag;
use super::{
    BLACK, ChatHits, ChatInput, ChatPart, ChatPose, ChatShown, ChatStamps, ChatTip, ChatTooltip,
    EditShown, Heart, HitLine, HudLayout, HudSprites, HudView, ListPing, SuggestDraw, WHITE,
    font_of, hsv_to_rgb, text_width, white,
};

/// Room between lines' tops.
const LINE: i32 = 9;
/// The chat's own links (`ChatComponent.QUEUE_EXPAND_ID`, `GO_TO_RESTRICTIONS_SCREEN`),
/// and what the restricted line says.
pub const QUEUE_EXPAND: &str = "minecraft:internal/expand_chat_queue";
pub const RESTRICTIONS: &str = "minecraft:internal/go_to_restrictions_screen";
const RESTRICTED: &str = "chat_screen.restricted";

/// One of the chat's own lines, laid out once, with what it does.
fn own_line(w: &mut Words<'_, '_>, tag: &Arc<Tag>) -> Arc<TextLine> {
    w.memory
        .lines(tag, Wrap::Chat(i32::MAX, true), w.font, w.lang)
        .first()
        .cloned()
        .unwrap_or_default()
}

/// A `custom` click event with no payload, in its NBT form.
fn custom_click(id: &str) -> Tag {
    let mut c = Compound::new();
    c.put("action", Tag::String("custom".into()));
    c.put("id", Tag::String(id.into()));
    Tag::Compound(c)
}

/// A `show_text` hover event of a translation, in its NBT form.
fn show_text(key: &str) -> Tag {
    let mut value = Compound::new();
    value.put("translate", Tag::String(key.into()));
    let mut c = Compound::new();
    c.put("action", Tag::String("show_text".into()));
    c.put("value", Tag::Compound(value));
    Tag::Compound(c)
}
/// Lines the chat keeps (`trimmedMessages`).
const CHAT_KEPT: usize = 100;
/// The chat screen's edit box: the ground behind it (`getBackgroundColor` with the
/// background only for the chat), its text (`EditBox.DEFAULT_TEXT_COLOR`), the
/// selection (`textHighlight`'s blue, drawn see-through) and its length in UTF-16 units.
const CHAT_INPUT_GROUND: u32 = 0x8000_0000;
const CHAT_INPUT_TEXT: u32 = 0xFFE0_E0E0;
const CHAT_INPUT_SELECTION: u32 = 0x8000_00FF;
/// A draft's text (`ChatFormatting.GRAY`), slanted.
const CHAT_DRAFT: u32 = 0xAA_AAAA;
const CHAT_INPUT_MAX: usize = 256;
/// `CommandSuggestions`: lines of the list and the usage, ten at most, its ground
/// (`ChatScreen`'s `-805306368`), the selected line's colour and the others', and the
/// edit box's grey suggestion (`-8355712`).
const SUGGEST_LINE: i32 = 12;
const SUGGEST_LINES: usize = 10;
const SUGGEST_GROUND: u32 = 0xD000_0000;
const SUGGEST_SELECTED: u32 = 0xFFFF_FF00;
const SUGGEST_OTHER: u32 = 0xFFAA_AAAA;
const SUGGEST_GHOST: u32 = 0xFF80_8080;
/// `CommandSuggestions`' top when it isn't anchored to the bottom.
const SUGGEST_TOP: i32 = 72;
/// The room a changed message's icon takes.
const CHAT_ICON: i32 = 9 + 4 + 2;
/// What the Chat module adds to a message (its stamp, how many times it came) is in
/// `ChatFormatting.GRAY`.
const CHAT_NOTE: u32 = 0xAA_AAAA;
/// What was laid out is forgotten after this many frames without it. One frame frees so
/// many texts at most (a long chat's all go at once), or this share of those kept if that
/// is more, as new ones may come faster.
const KEPT_FRAMES: u64 = 16;
const FORGOTTEN_A_FRAME: usize = 64;
const FORGOTTEN_SHARE: usize = 16;
const LIST_GROUND: u32 = 0x8000_0000;
const LIST_SLOT: u32 = 0x20FF_FFFF;
const LIST_SPECTATOR: u32 = 0x90FF_FFFF;
const LIST_ROWS: i32 = 20;

/// Where `CommandSuggestions` are drawn, and what a screen makes them with.
pub(super) struct SuggestPlace {
    /// The edit box's `getScreenX(0)` and `getInnerWidth`, and whether it has a border.
    pub x: i32,
    pub inner: i32,
    pub bordered: bool,
    /// `suggestionLineLimit` and `fillColor`.
    pub lines: usize,
    pub ground: u32,
    /// Over the bottom of a screen this high (`anchorToBottom`), else under the box.
    pub bottom: Option<i32>,
}

/// An edit box's text as it is drawn: places in it are byte offsets.
pub(super) struct EditLine<'a> {
    pub value: &'a str,
    /// Where it is scrolled to (`displayPos`), the caret and the selection's other end.
    pub display: usize,
    pub caret: usize,
    pub anchor: usize,
    pub caret_on: bool,
    /// As long as it may be.
    pub full: bool,
    pub draft: bool,
    /// A command's colours, by byte ranges.
    pub colours: Option<&'a [(usize, usize, u32)]>,
    pub suggestion: Option<&'a str>,
    pub colour: u32,
    /// The text's left and top, the room it has, the box's width and its right edge.
    pub at: [i32; 2],
    pub inner: i32,
    pub width: i32,
    pub right: i32,
}

/// Characters with their styles, on one line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextLine {
    pub chars: Vec<(char, Style)>,
    /// `Font.width`.
    pub width: i32,
    /// What the characters' [`Style::active`] are (a chat line's; empty for the rest).
    pub actives: Arc<[ruthenium_protocol::text::Active]>,
}

impl TextLine {
    pub(super) fn new(chars: Vec<(char, Style)>, font: &Font) -> TextLine {
        let width: f32 = chars
            .iter()
            .map(|(c, s)| font_of(font, *s).glyph(*c).advance(s.bold))
            .sum();
        TextLine {
            chars,
            width: width.ceil() as i32,
            actives: Arc::default(),
        }
    }
}

/// `Font.plainSubstrByWidth`: the longest start of `s` no wider than `width`.
pub(super) fn head_by_width<'a>(s: &'a str, width: i32, font: &Font) -> &'a str {
    let mut used = 0.0f32;
    for (i, c) in s.char_indices() {
        used += font.glyph(c).advance(false);
        if used > width as f32 {
            return &s[..i];
        }
    }
    s
}

/// The same from the end: the longest end of `s` no wider than `width`.
pub(super) fn tail_by_width<'a>(s: &'a str, width: i32, font: &Font) -> &'a str {
    let mut used = 0.0f32;
    for (i, c) in s.char_indices().rev() {
        used += font.glyph(c).advance(false);
        if used > width as f32 {
            return &s[i + c.len_utf8()..];
        }
    }
    s
}

/// A component's characters.
pub(super) fn characters(tag: &Tag, lang: &dyn Lang) -> Vec<(char, Style)> {
    StyledText::from_nbt_in(tag, lang)
        .spans
        .iter()
        .flat_map(|s| s.text.chars().map(|c| (c, s.style)))
        .collect()
}

/// A component's characters and what they do (a chat message's).
fn characters_active(
    tag: &Tag,
    lang: &dyn Lang,
) -> (Vec<(char, Style)>, Arc<[ruthenium_protocol::text::Active]>) {
    let mut text = StyledText::from_nbt_active(tag, lang);
    let chars = text
        .spans
        .iter()
        .flat_map(|s| s.text.chars().map(|c| (c, s.style)))
        .collect();
    (chars, text.take_actives().into())
}

/// `StringSplitter.splitLines` in vanilla's font: lines at most `width` wide, broken at
/// spaces where there are any, and whether each goes on from the one before it.
fn split(chars: &[(char, Style)], width: i32, font: &Font) -> Vec<(Vec<(char, Style)>, bool)> {
    crate::split::split_lines(chars, width as f32, usize::MAX, |c, style| {
        font_of(font, *style).glyph(c).advance(style.bold)
    })
}

/// How a text is made into lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Wrap {
    /// It is one.
    Single,
    /// As wide as this at most (`Font.split`).
    Split(i32),
    /// The same, with what the characters do kept ([`Style::active`]), for text that
    /// takes the pointer outside the chat (a dialog's body, `AbstractStringWidget`).
    Active(i32),
    /// The same, for the chat: what goes on from a line before is set in a little
    /// (`ComponentRenderUtils.wrapComponents`); with Colors off (`false`), legacy `§`
    /// codes are taken out first (`stripColor`).
    Chat(i32, bool),
}

#[derive(Debug)]
struct Kept {
    /// What the lines are of: while it is held, nothing else is where it is.
    _of: Arc<Tag>,
    lines: Arc<[Arc<TextLine>]>,
    used: u64,
}

/// A player's hearts in the list (`PlayerTabOverlay.HealthState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListHealth {
    last: i32,
    displayed: i32,
    updated: i64,
    blink_until: i64,
}

impl ListHealth {
    fn new(value: i32) -> ListHealth {
        ListHealth {
            last: value,
            displayed: value,
            updated: 0,
            blink_until: 0,
        }
    }

    fn update(&mut self, value: i32, tick: i64) {
        if value != self.last {
            self.blink_until = tick + if value < self.last { 20 } else { 10 };
            self.last = value;
            self.updated = tick;
        }
        if tick - self.updated > 20 {
            self.displayed = value;
        }
    }

    fn blinks(&self, tick: i64) -> bool {
        self.blink_until > tick && (self.blink_until - tick) % 6 >= 3
    }
}

/// What the texts remember between frames: the lines they were made into, and the
/// player list's hearts.
#[derive(Debug, Default)]
pub struct HudMemory {
    lines: FastMap<(usize, Wrap), Kept>,
    frame: u64,
    healths: FastMap<u128, ListHealth>,
    /// The chat screen's edit box: where its text is shown from (a byte offset), and the
    /// text and caret it was last moved for.
    edit: (usize, String, usize),
    /// Nick Hider: the player's own name shown as another in every text laid out.
    nick: Option<ruthenium_protocol::text::nick::NickSwap>,
    /// The chat's own lines, made once: the pending line for how many messages wait, and
    /// the restricted line for how wide the chat is.
    queue_line: Option<(usize, Arc<Tag>)>,
    restricted_line: Option<(i32, Arc<Tag>)>,
    /// The last two `advancements.progress` lines and their numbers: a hovered
    /// advancement's box is sized for one and shows the other.
    progress_lines: [Option<([i32; 2], Arc<Tag>)>; 2],
    /// The suggestions' list last drawn, held so that no other is where it is, and how
    /// wide its widest is.
    widest: Option<(Arc<[String]>, i32)>,
}

impl HudMemory {
    /// Lets go of every line laid out (what they say changed: the key bindings).
    pub fn forget_lines(&mut self) {
        self.lines.clear();
        self.widest = None;
    }

    /// Nick Hider's swap of the player's name, or none: the lines are laid out again
    /// when it changes. (What is being typed is never swapped: it is what is sent.)
    pub fn nick_set(&mut self, nick: Option<&ruthenium_protocol::text::nick::NickSwap>) {
        if self.nick.as_ref() != nick {
            self.nick = nick.cloned();
            self.lines.clear();
        }
    }

    /// Nick Hider's swap of the player's name, if it is on.
    pub fn nick(&self) -> Option<&ruthenium_protocol::text::nick::NickSwap> {
        self.nick.as_ref()
    }

    /// The chat's pending line (`ChatComponent`'s `chat.queue`, in `QUEUE_EXPAND_TEXT_STYLE`):
    /// how many messages Chat Delay holds back; a click shows the next, and the pointer
    /// over it says so.
    fn queue_line(&mut self, count: usize) -> Arc<Tag> {
        if let Some((n, line)) = &self.queue_line
            && *n == count
        {
            return line.clone();
        }
        let mut c = Compound::new();
        c.put("translate", Tag::String("chat.queue".into()));
        c.put("with", Tag::List(vec![Tag::String(count.to_string())]));
        c.put("click_event", custom_click(QUEUE_EXPAND));
        c.put("hover_event", show_text("chat.queue.tooltip"));
        let line = Arc::new(Tag::Compound(c));
        self.queue_line = Some((count, line.clone()));
        line
    }

    /// The chat screen's restricted line (`RESTRICTED_CHAT_MESSAGE`: red, underlined, a
    /// click to the restrictions), in a chat `max_width` wide: cut to fit with "..."
    /// after it when it is wider, and then saying itself under the pointer
    /// (`RESTRICTED_CHAT_MESSAGE_WITH_HOVER` through `ComponentRenderUtils.clipText`).
    fn restricted_line(&mut self, max_width: i32, font: &Font, lang: &dyn Lang) -> Arc<Tag> {
        if let Some((w, line)) = &self.restricted_line
            && *w == max_width
        {
            return line.clone();
        }
        let styled = |c: &mut Compound| {
            c.put("color", Tag::String("red".into()));
            c.put("underlined", Tag::Byte(1));
            c.put("click_event", custom_click(RESTRICTIONS));
        };
        let mut full = Compound::new();
        full.put("translate", Tag::String(RESTRICTED.into()));
        styled(&mut full);
        let full = Tag::Compound(full);
        let said = StyledText::from_nbt_in(&full, lang).plain();
        let line = if text_width(font, &said) > max_width {
            let room = max_width - text_width(font, "...");
            let mut cut = Compound::new();
            cut.put("text", Tag::String(head_by_width(&said, room, font).into()));
            styled(&mut cut);
            cut.put("hover_event", show_text(RESTRICTED));
            let mut both = Compound::new();
            both.put("text", Tag::String(String::new()));
            let parts = vec![Tag::Compound(cut), Tag::String("...".into())];
            both.put("extra", Tag::List(parts));
            Tag::Compound(both)
        } else {
            full
        };
        let line = Arc::new(line);
        self.restricted_line = Some((max_width, line.clone()));
        line
    }

    /// `advancements.progress` of two numbers.
    pub(super) fn progress_line(&mut self, a: i32, b: i32) -> Arc<Tag> {
        let mut kept = self.progress_lines.iter().flatten();
        if let Some((_, line)) = kept.find(|(n, _)| *n == [a, b]) {
            return line.clone();
        }
        let line = progress_tag(a, b);
        self.progress_lines.swap(0, 1);
        self.progress_lines[0] = Some(([a, b], line.clone()));
        line
    }

    /// How wide the widest of a suggestions' list is: measured once a list, which can be
    /// every item there is.
    fn widest(&mut self, texts: &Arc<[String]>, font: &Font) -> i32 {
        if let Some((of, width)) = &self.widest
            && Arc::ptr_eq(of, texts)
        {
            return *width;
        }
        let widths = texts.iter().map(|t| text_width(font, t));
        let width = widths.max().unwrap_or(0);
        self.widest = Some((texts.clone(), width));
        width
    }

    /// A frame begins: what has not been asked for in a while is let go of.
    pub(super) fn begin(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        let mut left = FORGOTTEN_A_FRAME.max(self.lines.len() / FORGOTTEN_SHARE);
        self.lines.retain(|_, k| {
            let goes = left > 0 && frame - k.used >= KEPT_FRAMES;
            left -= usize::from(goes);
            !goes
        });
    }

    /// Where the edit box shows `value` from with the caret at `caret`
    /// (`EditBox.scrollTo`, each time the text or the caret has moved).
    pub(super) fn edit_display(
        &mut self,
        value: &str,
        caret: usize,
        font: &Font,
        width: i32,
    ) -> usize {
        let (display, text, at) = &mut self.edit;
        if text != value || *at != caret {
            text.clear();
            text.push_str(value);
            *at = caret;
            let mut d = (*display).min(value.len());
            while !value.is_char_boundary(d) {
                d -= 1;
            }
            let last = d + head_by_width(&value[d..], width, font).len();
            if caret == d {
                // (Back by what fits of the whole text's end, as vanilla counts it.)
                let back = tail_by_width(value, width, font).chars().count();
                for _ in 0..back {
                    d = value[..d].char_indices().next_back().map_or(0, |(i, _)| i);
                }
            }
            if caret > last {
                // On by as many characters as the caret is past the end.
                let past = value[last..caret].chars().count();
                for _ in 0..past {
                    d += value[d..].chars().next().map_or(0, char::len_utf8);
                }
            } else if caret <= d {
                d = caret;
            }
            *display = d.min(value.len());
        }
        self.edit.0
    }

    pub(super) fn lines(
        &mut self,
        text: &Arc<Tag>,
        wrap: Wrap,
        font: &Font,
        lang: &dyn Lang,
    ) -> Arc<[Arc<TextLine>]> {
        let (frame, nick) = (self.frame, &self.nick);
        let kept = self
            .lines
            .entry((Arc::as_ptr(text) as usize, wrap))
            .or_insert_with(|| {
                // (A chat message's characters with what they do, for the pointer.)
                let (mut chars, actives) = match wrap {
                    Wrap::Chat(_, true) | Wrap::Active(_) => characters_active(text, lang),
                    Wrap::Chat(_, false) => {
                        let stripped = ruthenium_protocol::text::strip_formatting_nbt(text);
                        characters_active(&stripped, lang)
                    }
                    _ => (characters(text, lang), Arc::default()),
                };
                if let Some(nick) = nick {
                    nick.apply(&mut chars);
                }
                let line = |chars| {
                    let mut line = TextLine::new(chars, font);
                    line.actives = actives.clone();
                    Arc::new(line)
                };
                let lines = match wrap {
                    Wrap::Single => vec![line(chars)],
                    Wrap::Split(width) | Wrap::Active(width) => split(&chars, width, font)
                        .into_iter()
                        .map(|(chars, _)| line(chars))
                        .collect(),
                    Wrap::Chat(width, _) => {
                        let mut lines: Vec<_> = split(&chars, width, font)
                            .into_iter()
                            .map(|(mut chars, wrapped)| {
                                if wrapped {
                                    chars.insert(0, (' ', Style::default()));
                                }
                                line(chars)
                            })
                            .collect();
                        if lines.is_empty() {
                            lines.push(line(Vec::new()));
                        }
                        lines
                    }
                };
                Kept {
                    _of: text.clone(),
                    lines: lines.into(),
                    used: frame,
                }
            });
        kept.used = frame;
        kept.lines.clone()
    }
}

/// A line of text, in the game's own font: plain (`text`) or styled.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HudText {
    pub text: String,
    pub line: Option<Arc<TextLine>>,
    /// Where it begins, in GUI units, and how much larger than those it is.
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    /// `0xAARRGGBB`: what has a colour of its own takes the alpha alone.
    pub color: u32,
    pub shadow: bool,
    /// How many of the layout's `over` are under it (of its `under`, for one that is
    /// `under`).
    pub at: usize,
    /// It is in the `minecraft:alt` font (an enchanting table's words).
    pub alt: bool,
    /// It lies under the items, among the layout's `under`: a container's labels.
    pub under: bool,
    /// What it is cut to (x0, y0, x1, y1, in GUI units): a label scrolling in its button.
    pub clip: Option<[i32; 4]>,
}

/// A player's face (`PlayerFaceExtractor`): eight by eight units, unless its part was
/// made larger or smaller ([`super::PartPlace`]).
#[derive(Debug, Clone, PartialEq)]
pub struct HudFace {
    pub skin: Arc<SkinSource>,
    /// Its top left corner, and its side, in GUI units.
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub hat: bool,
    pub flipped: bool,
    /// How many of the layout's `over` are under it.
    pub at: usize,
    /// What it is tinted by (`0xAARRGGBB`; white: as the skin has it).
    pub color: u32,
}

/// What the texts are laid out with.
pub(super) struct Words<'a, 'v> {
    pub sprites: &'a HudSprites,
    pub font: &'a Font,
    pub lang: &'a dyn Lang,
    pub view: &'a HudView<'v>,
    pub memory: &'a mut HudMemory,
}

impl Words<'_, '_> {
    pub(super) fn line(&mut self, text: &Arc<Tag>) -> Arc<TextLine> {
        self.memory
            .lines(text, Wrap::Single, self.font, self.lang)
            .first()
            .cloned()
            .unwrap_or_default()
    }

    fn split(&mut self, text: &Arc<Tag>, width: i32) -> Arc<[Arc<TextLine>]> {
        self.memory
            .lines(text, Wrap::Split(width), self.font, self.lang)
    }
}

/// `ARGB.black(float)`.
fn black(alpha: f32) -> u32 {
    (mth::floor_f32(alpha * 255.0) as u32) << 24
}

/// `ARGB.multiply` (ARGB.java:82-87): each channel of one times the other's, over 255.
fn argb_multiply(lhs: u32, rhs: u32) -> u32 {
    if lhs == u32::MAX {
        return rhs;
    }
    if rhs == u32::MAX {
        return lhs;
    }
    (0..4).fold(0, |out, i| {
        let shift = 24 - 8 * i;
        let channel = (lhs >> shift & 0xFF) * (rhs >> shift & 0xFF) / 255;
        out | channel << shift
    })
}

/// How much of a chat message still shows, `age` ticks after it came in
/// (`AlphaCalculator.timeBased`).
fn chat_alpha(age: i32) -> f32 {
    let t = 1.0 - f64::from(age) / 200.0;
    let t = (t * 10.0).clamp(0.0, 1.0);
    (t * t) as f32
}

/// Where the chat goes, in its own units (`ChatComponent.extractRenderState`).
struct ChatGeometry {
    /// The Chat Text Size.
    scale: f32,
    /// How wide it is drawn (`Mth.ceil(getWidth() / scale)`), and how wide its lines are
    /// broken (`Mth.floor(getWidth() / getScale())`, `addMessageToDisplayQueue`).
    max_width: i32,
    wrap: i32,
    /// Its lowest line's bottom (`Mth.floor((screenHeight - 40) / scale)`).
    bottom: i32,
    /// A line's room, and from its bottom up to its words.
    entry: i32,
    to_text: i32,
}

impl ChatGeometry {
    /// None at a size of nothing, where nothing of it is seen.
    fn of(o: &super::ChatOptions, height: i32) -> Option<ChatGeometry> {
        let scale = o.scale as f32;
        if scale <= 0.0 {
            return None;
        }
        let width = super::ChatOptions::width_units(o.width);
        Some(ChatGeometry {
            scale,
            max_width: mth::ceil(f64::from(width as f32 / scale)),
            wrap: mth::floor(f64::from(width) / o.scale),
            bottom: mth::floor_f32((height - 40) as f32 / scale),
            entry: o.line_height(),
            to_text: o.bottom_to_text(),
        })
    }
}

impl ChatGeometry {
    /// The room for `page` lines (`x, y, w, h` in GUI units): from the left edge of
    /// their ground to its right, from the top of the highest to the bottom of the lowest.
    fn part_box(&self, page: i32) -> [f32; 4] {
        let s = self.scale;
        let height = (page.max(0) * self.entry) as f32 * s;
        let width = (self.max_width + 12) as f32 * s;
        [0.0, self.bottom as f32 * s - height, width, height]
    }
}

/// What the Chat module changes of the chat's lines.
struct ChatDecor {
    stamps: ChatStamps,
    utc_offset: i32,
    /// The room before every line of a message, for the stamp before its first.
    stamp_width: i32,
    background: Option<f32>,
}

impl ChatDecor {
    fn of(part: Option<&ChatPart>, font: &Font) -> ChatDecor {
        let stamps = part.map_or(ChatStamps::Off, |p| p.stamps);
        let stamp_width = match stamps {
            ChatStamps::Off => 0,
            ChatStamps::Minutes => text_width(font, "[00:00] "),
            ChatStamps::Seconds => text_width(font, "[00:00:00] "),
        };
        ChatDecor {
            stamps,
            utc_offset: part.map_or(0, |p| p.utc_offset),
            stamp_width,
            background: part.and_then(|p| p.background),
        }
    }

    /// How wide `message`'s lines are broken in a chat that breaks them at `wrap`: less
    /// the room for its icon, its stamp and its count.
    fn wrap(&self, message: &ChatMessage, wrap: i32, font: &Font) -> i32 {
        let icon = if message.tag.as_ref().is_some_and(|t| t.icon) {
            CHAT_ICON
        } else {
            0
        };
        let count = if message.repeats > 1 {
            text_width(font, &format!(" (x{})", message.repeats))
        } else {
            0
        };
        wrap - icon - self.stamp_width - count
    }
}

/// How many bars a latency shows in the player list (`PlayerTabOverlay.extractPingIcon`):
/// none when it is not known.
fn ping_bars(latency: i32) -> usize {
    match latency {
        ..0 => 0,
        0..150 => 5,
        150..300 => 4,
        300..600 => 3,
        600..1000 => 2,
        _ => 1,
    }
}

/// A latency as the Player List module writes it, by how many bars it shows: not known
/// in red, then dark red, red, gold, yellow and green (`ChatFormatting`'s).
const PING_COLOURS: [u32; 6] = [
    0xFFFF_5555,
    0xFFAA_0000,
    0xFFFF_5555,
    0xFFFF_AA00,
    0xFFFF_FF55,
    0xFF55_FF55,
];

/// A latency in milliseconds as the Player List module writes it (`?` where it is not
/// known), written into `out`.
fn ping_text(latency: i32, out: &mut [u8; 12]) -> &str {
    if latency < 0 {
        "?"
    } else {
        super::decimal(latency, out)
    }
}

/// `Mth.positiveCeilDiv`.
fn ceil_div(a: i32, b: i32) -> i32 {
    -(-a).div_euclid(b)
}

impl HudLayout {
    /// The next line of text, empty.
    fn next_text(&mut self) -> &mut HudText {
        if self.texts_used == self.texts.len() {
            self.texts.push(HudText::default());
        }
        let at = self.over.quads().len();
        let t = &mut self.texts[self.texts_used];
        self.texts_used += 1;
        t.text.clear();
        t.line = None;
        t.scale = 1.0;
        t.at = at;
        t.alt = false;
        t.under = false;
        t.clip = None;
        t
    }

    /// A container's label (`extractLabels`): a styled line without a shadow, under
    /// the items and over what is under them so far, as the game lays the labels out
    /// before the slots. A server's title may be a picture as large as the window (a
    /// glyph of its resource pack's font): the items in the slots show over it.
    pub(super) fn label(&mut self, line: &Arc<TextLine>, x: i32, y: i32, color: u32) {
        let before = self.texts_used;
        self.styled(line, [0, 0], 1, x, y, color, false);
        if self.texts_used > before {
            let at = self.under.quads().len();
            let t = &mut self.texts[before];
            (t.under, t.at) = (true, at);
        }
    }

    /// A label between `left` and `right`, and `top` and `bottom`
    /// (`ActiveTextCollector.defaultScrollingHelper`): centred if it fits, else scrolling
    /// to and fro in its room, by the clock's `millis`.
    pub(super) fn scrolling_label(
        &mut self,
        line: &Arc<TextLine>,
        [left, top, right, bottom]: [i32; 4],
        color: u32,
        millis: i64,
    ) {
        let y = (top + bottom - 9) / 2 + 1;
        let excess = line.width - (right - left);
        if excess <= 0 {
            let half = line.width / 2;
            let centre = ((left + right) / 2).clamp(left + half, right - half);
            self.styled(line, [0, 0], 1, centre - half, y, color, true);
            return;
        }
        let before = self.texts_used;
        let x = left - super::dialog::scrolled(excess, millis);
        self.styled(line, [0, 0], 1, x, y, color, true);
        if self.texts_used > before {
            self.texts[before].clip = Some([left, top, right, bottom]);
        }
    }

    /// The text laid out last is in the `minecraft:alt` font.
    pub(super) fn mark_alt(&mut self) {
        if let Some(t) = self
            .texts_used
            .checked_sub(1)
            .and_then(|i| self.texts.get_mut(i))
        {
            t.alt = true;
        }
    }

    pub(super) fn text(
        &mut self,
        text: std::fmt::Arguments<'_>,
        x: i32,
        y: i32,
        color: u32,
        shadow: bool,
    ) {
        use std::fmt::Write;
        let t = self.next_text();
        let _ = t.text.write_fmt(text);
        (t.x, t.y, t.color, t.shadow) = (x as f32, y as f32, color, shadow);
    }

    /// Plain text at `(x, y)`, `scale` times as large as unit GUI size.
    pub(super) fn text_scaled(
        &mut self,
        text: std::fmt::Arguments<'_>,
        x: f32,
        y: f32,
        scale: f32,
        color: u32,
        shadow: bool,
    ) {
        use std::fmt::Write;
        let t = self.next_text();
        let _ = t.text.write_fmt(text);
        (t.x, t.y, t.scale, t.color, t.shadow) = (x, y, scale, color, shadow);
    }

    /// A styled line, `scale` times as large about `origin` (`GuiGraphics.text` under a
    /// translated and scaled pose).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn styled(
        &mut self,
        line: &Arc<TextLine>,
        origin: [i32; 2],
        scale: i32,
        x: i32,
        y: i32,
        color: u32,
        shadow: bool,
    ) {
        // (`text` adds nothing that is not seen at all.)
        if color >> 24 == 0 || line.chars.is_empty() {
            return;
        }
        let t = self.next_text();
        t.line = Some(line.clone());
        t.scale = scale as f32;
        t.x = (origin[0] + x * scale) as f32;
        t.y = (origin[1] + y * scale) as f32;
        (t.color, t.shadow) = (color, shadow);
    }

    /// A styled line from `(x, y)`, `scale` times as large, both of any size (a map
    /// decoration's name).
    pub(super) fn map_text(
        &mut self,
        line: &Arc<TextLine>,
        x: f32,
        y: f32,
        scale: f32,
        color: u32,
        shadow: bool,
    ) {
        if color >> 24 == 0 || line.chars.is_empty() {
            return;
        }
        let t = self.next_text();
        t.line = Some(line.clone());
        (t.x, t.y, t.scale) = (x, y, scale);
        (t.color, t.shadow) = (color, shadow);
    }

    fn plain(&mut self, line: &Arc<TextLine>, x: i32, y: i32, color: u32, shadow: bool) {
        self.styled(line, [0, 0], 1, x, y, color, shadow);
    }

    /// Ruthenium's own ([`super::HudExtras`]), over what is laid out so far: what is
    /// sunk under the items after the quads under them, the rest over all of it, the
    /// sprites where the HUD's sprites are, as their `gui` metadata lays them out.
    pub(super) fn extras(&mut self, sprites: &super::HudSprites, extras: &super::HudExtras) {
        let quads = extras.quads();
        let mut texts = extras.texts().iter().peekable();
        for i in 0..=quads.len() {
            // The texts written before quad `i`, over what is over so far.
            while let Some(e) = texts.next_if(|e| e.at <= i) {
                // (As `styled`: nothing for what is not seen at all.)
                if e.color >> 24 == 0 || e.text.is_empty() {
                    continue;
                }
                let at = self.over.quads().len();
                let t = self.next_text();
                t.text.push_str(&e.text);
                (t.x, t.y, t.scale, t.color, t.shadow) = (e.x, e.y, e.scale, e.color, e.shadow);
                t.at = at;
            }
            let Some(&q) = quads.get(i) else {
                break;
            };
            let list = if extras.is_under(i) {
                &mut self.under
            } else {
                &mut self.over
            };
            match extras.sprite_drawn(&q) {
                Some((sprite, drawn)) => {
                    let info = sprites.extra(sprite);
                    extras_sprite(list, info, sprites.texture, q, drawn);
                }
                None => list.extend(&[q]),
            }
        }
    }

    /// `GuiGraphicsExtractor.textWithBackdrop`'s ground (GuiGraphicsExtractor.java:293-298)
    /// under words `width` wide at `(x, y)` of a pose `scale` times as large from
    /// `origin`: `ground` (`getBackgroundColor(0.0F)`, so nothing while Text Background
    /// is for the chat only) as clear as the words' `color` (`ARGB.multiply`), two units
    /// round them. Where it went (`x, y, w, h`), if anywhere.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn backdrop(
        &mut self,
        ground: u32,
        origin: [i32; 2],
        scale: i32,
        [x, y]: [i32; 2],
        width: i32,
        color: u32,
    ) -> Option<[f32; 4]> {
        if ground == 0 {
            return None;
        }
        let [x0, y0] = [origin[0] + (x - 2) * scale, origin[1] + (y - 2) * scale];
        let [x1, y1] = [
            origin[0] + (x + width + 2) * scale,
            origin[1] + (y + LINE + 2) * scale,
        ];
        let colour = argb_multiply(ground, color);
        // (A fill that is not seen at all adds nothing.)
        if colour >> 24 != 0 {
            self.over.fill(x0, y0, x1, y1, colour);
        }
        Some([x0, y0, x1 - x0, y1 - y0].map(|v| v as f32))
    }

    /// `extractSelectedItemName`, over its `textWithBackdrop` ground.
    pub(super) fn selected_name(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let Some((name, left)) = &v.hud.texts.selected else {
            return;
        };
        let line = w.line(name);
        let x = (v.width - line.width) / 2;
        let y = v.height - 59 + if v.hud.survival { 0 } else { 14 };
        let alpha = ((*left as f32 * 256.0 / 10.0) as i32).min(255);
        if alpha > 0 {
            let color = (alpha as u32) << 24 | 0xFF_FFFF;
            let ground = v.options.chat.background_colour_for_opacity(0.0);
            self.backdrop(ground, [0, 0], 1, [x, y], line.width, color);
            self.plain(&line, x, y, color, true);
        }
    }

    /// The boss bars where their module puts them (`Hud.extractBossOverlay`), unless it
    /// is off.
    pub(super) fn moved_bosses(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        if parts.off.bosses {
            return;
        }
        let mark = self.part_mark();
        let drawn = self.bosses(w);
        self.parts_shown.bosses = drawn.map(|[_, _, w, h]| [w, h]);
        if let (Some(from), Some(place)) = (drawn, parts.bosses.and_then(|b| b.place)) {
            let screen = [v.width as f32, v.height as f32];
            self.part_move(mark, from, &place, screen, parts.px);
        }
    }

    /// `BossHealthOverlay.extractRenderState`; where the bars and their names went
    /// (`x, y, w, h`), if there were any.
    pub(super) fn bosses(&mut self, w: &mut Words<'_, '_>) -> Option<[f32; 4]> {
        let v = w.view;
        let s = w.sprites;
        let mut y = 12;
        let (mut left, mut right, mut bottom) = (i32::MAX, i32::MIN, None);
        for bar in v.hud.texts.bosses.iter() {
            let x = v.width / 2 - 91;
            let (color, notches) = (usize::from(bar.color), usize::from(bar.overlay));
            let full = boss_width(bar, v.now);
            let bg_covers = s
                .boss_progress_covers_bg
                .get(color)
                .copied()
                .unwrap_or(false);
            let bg_from = if bg_covers { full.clamp(0, 182) } else { 0 };
            for (filled, width) in [(0, 182), (1, full)] {
                if width <= 0 {
                    continue;
                }
                let overlay = notches.checked_sub(1).and_then(|n| s.boss_notches.get(n));
                if let Some(bar_sprites) = s.boss_bars.get(color) {
                    if filled == 0 && bg_from > 0 {
                        if bg_from < 182 {
                            self.over.blit_part(
                                &bar_sprites[0],
                                s.texture,
                                [182, 5],
                                [bg_from, 0],
                                x + bg_from,
                                y,
                                182 - bg_from,
                                5,
                                WHITE,
                            );
                        }
                    } else {
                        self.over.blit_part(
                            &bar_sprites[filled],
                            s.texture,
                            [182, 5],
                            [0, 0],
                            x,
                            y,
                            width,
                            5,
                            WHITE,
                        );
                    }
                }
                if let Some(ov) = overlay {
                    self.over.blit_part(
                        &ov[filled],
                        s.texture,
                        [182, 5],
                        [0, 0],
                        x,
                        y,
                        width,
                        5,
                        WHITE,
                    );
                }
            }
            let name = w.line(&bar.name);
            let name_x = v.width / 2 - name.width / 2;
            self.plain(&name, name_x, y - LINE, WHITE, true);
            left = left.min(x).min(name_x);
            right = right.max(x + 182).max(name_x + name.width);
            bottom = Some(y + 5);
            y += 10 + LINE;
            if y >= v.height / 3 {
                break;
            }
        }
        // (The first name's top is 12 less a line from the top.)
        let top = 12 - LINE;
        bottom.map(|b| [left, top, right - left, b - top].map(|v| v as f32))
    }

    /// `displayScoreboardSidebar`, where its module puts it and as its settings say,
    /// unless it is off.
    pub(super) fn sidebar(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let Some(bar) = &v.hud.texts.sidebar else {
            return;
        };
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        if parts.off.sidebar {
            return;
        }
        let part = parts.sidebar;
        let titled = part.is_none_or(|p| p.title);
        let shadow = part.is_some_and(|p| p.shadow);
        // (A number the module hides is as a score written blank: no room for it.)
        let numbers = part.is_none_or(|p| p.numbers);
        let shows = |i: usize| numbers || !bar.is_number(i);
        let mark = self.part_mark();
        let title = w.line(&bar.title);
        let spacer = text_width(w.font, ": ");
        let mut lines = std::mem::take(&mut self.sidebar_scratch);
        lines.clear();
        lines.extend(bar.lines.iter().map(|(n, s)| (w.line(n), w.line(s))));
        let widest = if titled { title.width } else { 0 };
        let width = (0..).zip(&lines).fold(widest, |width, (i, (name, score))| {
            let score = if score.width > 0 && shows(i) {
                spacer + score.width
            } else {
                0
            };
            width.max(name.width + score)
        });
        let count = lines.len() as i32;
        let bottom = v.height / 2 + count * LINE / 3;
        let left = v.width - width - 3;
        let right = v.width - 3 + 2;
        let header = bottom - count * LINE;
        // (Hud.java:712-713: `getBackgroundColor(0.3F)` and `(0.4F)`; the module's
        // Background instead while it says one.)
        let o = &v.options.chat;
        let (ground, title_ground) = match part.and_then(|p| p.background) {
            None => (
                o.background_colour_for_opacity(0.3),
                o.background_colour_for_opacity(0.4),
            ),
            Some(k) if k > 0.0 => (black(k), black((k + 0.1).min(1.0))),
            Some(_) => (0, 0),
        };
        if titled && title_ground != 0 {
            self.over
                .fill(left - 2, header - LINE - 1, right, header - 1, title_ground);
        }
        if ground != 0 {
            self.over.fill(left - 2, header - 1, right, bottom, ground);
        }
        if titled {
            let x = left + width / 2 - title.width / 2;
            self.plain(&title, x, header - LINE, WHITE, shadow);
        }
        for (i, (name, score)) in (0..).zip(&lines) {
            let y = header + i as i32 * LINE;
            self.plain(name, left, y, WHITE, shadow);
            if shows(i) {
                self.plain(score, right - score.width, y, WHITE, shadow);
            }
        }
        lines.clear();
        self.sidebar_scratch = lines;
        let top = if titled {
            header - LINE - 1
        } else {
            header - 1
        };
        let from = [left - 2, top, right - (left - 2), bottom - top].map(|v| v as f32);
        self.parts_shown.sidebar = Some(from);
        if let Some(place) = part.and_then(|p| p.place) {
            let screen = [v.width as f32, v.height as f32];
            self.part_move(mark, from, &place, screen, parts.px);
        }
    }

    /// `extractOverlayMessage`, where its module puts it and as its settings say, unless
    /// it is off.
    pub(super) fn overlay_message(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        if parts.off.action_bar {
            return;
        }
        let Some(overlay) = &v.hud.texts.overlay else {
            return;
        };
        let t = overlay.time as f32 - v.partial;
        let alpha = overlay_alpha(overlay, v.partial);
        if alpha <= 0 {
            return;
        }
        let colour = if overlay.animated {
            hsv_to_rgb(t / 50.0, 0.7, 0.6)
        } else {
            0xFF_FFFF
        };
        let line = w.line(&overlay.text);
        let part = parts.action_bar;
        let own = part.and_then(|p| p.background);
        // The game's ground (`textWithBackdrop`) unless the module says its own; it shows
        // even round no words at all.
        let ground = match own {
            None => v.options.chat.background_colour_for_opacity(0.0),
            Some(_) => 0,
        };
        if line.chars.is_empty() && ground == 0 {
            return;
        }
        let shadow = part.is_none_or(|p| p.shadow);
        let mark = self.part_mark();
        let origin = [v.width / 2, v.height - 68];
        let color = (alpha as u32) << 24 | colour;
        let (tx, ty, tw) = (
            (origin[0] - line.width / 2) as f32,
            (origin[1] - 4) as f32,
            line.width as f32,
        );
        let backdrop = self.backdrop(ground, origin, 1, [-line.width / 2, -4], line.width, color);
        let from = if let Some(bg) = own.filter(|&b| b > 0.0) {
            let (x0, y0, bw, bh) = (tx - 3.0, ty - 2.0, tw + 6.0, 8.0 + 4.0);
            let bg_alpha =
                mth::floor_f32((alpha as f32 * bg.clamp(0.0, 1.0)).clamp(0.0, 255.0)) as u32;
            if bg_alpha > 0 {
                self.over.fill_f32(x0, y0, x0 + bw, y0 + bh, bg_alpha << 24);
            }
            [x0, y0, bw, bh]
        } else {
            backdrop.unwrap_or([tx, ty, tw, LINE as f32])
        };
        self.styled(&line, origin, 1, -line.width / 2, -4, color, shadow);
        self.parts_shown.action_bar = Some([from[2], from[3]]);
        if let Some(place) = part.and_then(|p| p.place) {
            let screen = [v.width as f32, v.height as f32];
            self.part_move(mark, from, &place, screen, parts.px);
        }
    }

    /// `extractTitle`, where its module puts it and as its settings say, unless it is off.
    pub(super) fn title(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        if parts.off.title {
            return;
        }
        let Some(title) = &v.hud.texts.title else {
            return;
        };
        let alpha = title_alpha(title, v.partial);
        if alpha == 0 {
            return;
        }
        let part = parts.title;
        let show_subtitle = part.is_none_or(|p| p.subtitle);
        let shadow = part.is_none_or(|p| p.shadow);
        let mark = self.part_mark();
        let color = (alpha as u32) << 24 | 0xFF_FFFF;
        let origin = [v.width / 2, v.height / 2];
        let mut bounds: Option<[f32; 4]> = None;
        let mut include = |x0: f32, y0: f32, x1: f32, y1: f32| {
            bounds = Some(match bounds {
                Some([ax0, ay0, ax1, ay1]) => [ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1)],
                None => [x0, y0, x1, y1],
            });
        };
        // Each over its `textWithBackdrop` ground (the title module has no ground of its
        // own), which shows even round no words at all.
        let ground = v.options.chat.background_colour_for_opacity(0.0);
        let line = w.line(&title.title);
        let at = [-line.width / 2, -10];
        if let Some([x, y, w, h]) = self.backdrop(ground, origin, 4, at, line.width, color) {
            include(x, y, x + w, y + h);
        }
        self.styled(&line, origin, 4, -line.width / 2, -10, color, shadow);
        if !line.chars.is_empty() {
            let x0 = (origin[0] + (-line.width / 2) * 4) as f32;
            let y0 = (origin[1] - 40) as f32;
            include(x0, y0, x0 + (line.width * 4) as f32, y0 + (LINE * 4) as f32);
        }
        if show_subtitle && let Some(subtitle) = &title.subtitle {
            let sub = w.line(subtitle);
            let at = [-sub.width / 2, 5];
            if let Some([x, y, w, h]) = self.backdrop(ground, origin, 2, at, sub.width, color) {
                include(x, y, x + w, y + h);
            }
            self.styled(&sub, origin, 2, -sub.width / 2, 5, color, shadow);
            if !sub.chars.is_empty() {
                let x0 = (origin[0] + (-sub.width / 2) * 2) as f32;
                let y0 = (origin[1] + 10) as f32;
                include(x0, y0, x0 + (sub.width * 2) as f32, y0 + (LINE * 2) as f32);
            }
        }
        let Some([min_x, min_y, max_x, max_y]) = bounds else {
            return;
        };
        let from = [min_x, min_y, max_x - min_x, max_y - min_y];
        self.parts_shown.title = Some([from[2], from[3]]);
        if let Some(place) = part.and_then(|p| p.place) {
            let screen = [v.width as f32, v.height as f32];
            self.part_move(mark, from, &place, screen, parts.px);
        }
    }

    /// A chat line's words at `(x, y)` of the chat's own units, under its scale (the
    /// pose's `scale`, then `translate(4, 0)`).
    fn chat_line(&mut self, line: &Arc<TextLine>, chat: &ChatGeometry, x: i32, y: i32, color: u32) {
        if color >> 24 == 0 || line.chars.is_empty() {
            return;
        }
        let t = self.next_text();
        t.line = Some(line.clone());
        t.scale = chat.scale;
        (t.x, t.y) = ((4 + x) as f32 * chat.scale, y as f32 * chat.scale);
        (t.color, t.shadow) = (color, true);
    }

    /// Plain words in the chat, as [`Self::chat_line`] puts a line.
    fn chat_note(
        &mut self,
        text: std::fmt::Arguments<'_>,
        chat: &ChatGeometry,
        x: i32,
        y: i32,
        color: u32,
    ) {
        if color >> 24 == 0 {
            return;
        }
        use std::fmt::Write;
        let t = self.next_text();
        let _ = t.text.write_fmt(text);
        t.scale = chat.scale;
        (t.x, t.y) = ((4 + x) as f32 * chat.scale, y as f32 * chat.scale);
        (t.color, t.shadow) = (color, true);
    }

    /// One of a message's lines in the chat, its words' top at `y`: after the room for
    /// the stamp, which goes before the message's first line, and with the count of a
    /// stacked message after its last ([`ChatDecor`]).
    #[allow(clippy::too_many_arguments)]
    fn chat_entry(
        &mut self,
        chat: &ChatGeometry,
        decor: &ChatDecor,
        message: &ChatMessage,
        line: &Arc<TextLine>,
        (first, last): (bool, bool),
        y: i32,
        color: u32,
    ) {
        self.chat_line(line, chat, decor.stamp_width, y, color);
        let note = color & 0xFF00_0000 | CHAT_NOTE;
        if first && decor.stamps != ChatStamps::Off {
            let local = message.received + i64::from(decor.utc_offset);
            let day = local.rem_euclid(86_400);
            let (h, m, s) = (day / 3600, day % 3600 / 60, day % 60);
            if decor.stamps == ChatStamps::Seconds {
                self.chat_note(format_args!("[{h:02}:{m:02}:{s:02}]"), chat, 0, y, note);
            } else {
                self.chat_note(format_args!("[{h:02}:{m:02}]"), chat, 0, y, note);
            }
        }
        if last && message.repeats > 1 {
            let x = decor.stamp_width + line.width;
            let n = message.repeats;
            self.chat_note(format_args!(" (x{n})"), chat, x, y, note);
        }
    }

    /// A fill in the chat's own units, under its scale.
    fn chat_fill(&mut self, chat: &ChatGeometry, x0: i32, y0: i32, x1: i32, y1: i32, color: u32) {
        let s = chat.scale;
        let at = |v: i32| v as f32 * s;
        self.over
            .fill_f32(at(x0 + 4), at(y0), at(x1 + 4), at(y1), color);
    }

    /// `ChatComponent.extractRenderState`, for a chat that is not typed in, unless its
    /// module is off.
    pub(super) fn chat(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        // (`Hud.extractChat`: the chat screen draws it then.)
        if v.chat.is_some() {
            return;
        }
        let o = &v.options.chat;
        let Some(chat) = ChatGeometry::of(o, v.height) else {
            return;
        };
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        if parts.off.chat {
            return;
        }
        let decor = ChatDecor::of(parts.chat.as_ref(), w.font);
        let page = o.lines_per_page(false).max(0) as usize;
        let mark = self.part_mark();
        // The lines that show, the newest first: the first of them is the lowest; and
        // whether each is its message's first and last.
        let mut shown = std::mem::take(&mut self.chat_scratch);
        shown.clear();
        'messages: for (msg_idx, message) in v.hud.texts.chat.iter().enumerate() {
            let alpha = chat_alpha(v.hud.ticks.wrapping_sub(message.added));
            // (The ones before it are older.)
            if alpha <= 1e-5 {
                break;
            }
            let width = decor.wrap(message, chat.wrap, w.font);
            let lines = w.memory.lines(
                &message.content,
                Wrap::Chat(width, o.colours),
                w.font,
                w.lang,
            );
            for (k, line) in lines.iter().enumerate().rev() {
                if shown.len() == page.min(CHAT_KEPT) {
                    break 'messages;
                }
                shown.push((msg_idx, alpha, line.clone(), (k == 0, k + 1 == lines.len())));
            }
        }
        // The highest first: the ground of all of them, and then what they say.
        let (entry, text) = (chat.entry, chat.to_text);
        let background = decor.background.unwrap_or(o.background as f32);
        for (i, &(_, alpha, ..)) in shown.iter().enumerate().rev() {
            let y = chat.bottom - i as i32 * entry;
            let ground = black(alpha * background);
            self.chat_fill(&chat, -4, y - entry, chat.max_width + 8, y, ground);
        }
        // Chat Delay's pending line, under the messages, faded or not, while any are kept.
        let queue = v.hud.texts.chat_queue;
        let pending = (queue > 0 && !v.hud.texts.chat.is_empty()).then(|| {
            let ground = black(background);
            self.chat_fill(
                &chat,
                -2,
                chat.bottom,
                chat.max_width + 4,
                chat.bottom + LINE,
                ground,
            );
            let tag = w.memory.queue_line(queue);
            own_line(w, &tag)
        });
        let strength = o.text_opacity();
        // Batch chat tag bars ahead of the text loop so all untextured chat fills emit
        // in one `WorldGuiFlat` run instead of alternating flat/uniform per chat line.
        for (i, &(msg_idx, alpha, ..)) in shown.iter().enumerate().rev() {
            let message = &v.hud.texts.chat[msg_idx];
            if let Some(tag) = &message.tag {
                let y = chat.bottom - i as i32 * entry;
                let colour = black(alpha * strength) | tag.colour;
                self.chat_fill(&chat, -4, y - entry, -2, y, colour);
            }
        }
        for (i, (msg_idx, alpha, line, ends)) in shown.iter().enumerate().rev() {
            let message = &v.hud.texts.chat[*msg_idx];
            let y = chat.bottom - i as i32 * entry;
            let color = white(*alpha * strength);
            self.chat_entry(&chat, &decor, message, line, *ends, y - text, color);
        }
        if let Some(line) = &pending {
            self.chat_line(line, &chat, 0, chat.bottom + 1, white(0.5 * strength));
        }
        let from = chat.part_box(page as i32);
        self.parts_shown.chat = Some([from[2], from[3]]);
        self.parts_shown.chat_lines = !shown.is_empty();
        shown.clear();
        self.chat_scratch = shown;
        if let Some(place) = parts.chat.and_then(|c| c.place) {
            let screen = [v.width as f32, v.height as f32];
            self.part_move(mark, from, &place, screen, parts.px);
        }
    }

    /// The player list, while it is asked for (`PlayerTabOverlay.extractRenderState`)
    /// and its module is not off.
    pub(super) fn player_list(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        let Some(list) = v.hud.texts.players.as_ref().filter(|_| !parts.off.list) else {
            // (`setVisible`: the hearts begin anew when it shows again.)
            w.memory.healths.clear();
            return;
        };
        let part = parts.list;
        let ping = part.map_or(ListPing::Bars, |p| p.ping);
        let per_column = part.map_or(LIST_ROWS, |p| p.rows.max(1));
        let mark = self.part_mark();
        let names: Vec<_> = list.players.iter().map(|p| w.line(&p.name)).collect();
        let spacer = text_width(w.font, " ");
        let name_width = names.iter().map(|n| n.width).max().unwrap_or(0);
        let scores: Vec<Option<Arc<TextLine>>> = list
            .players
            .iter()
            .map(|p| match (list.scores, &p.score) {
                (ListScores::Numbers, Some((_, text))) => Some(w.line(text)),
                _ => None,
            })
            .collect();
        let score_width = match list.scores {
            ListScores::None => 0,
            ListScores::Hearts => 90,
            ListScores::Numbers => scores
                .iter()
                .flatten()
                .filter(|s| s.width > 0)
                .map(|s| spacer + s.width)
                .max()
                .unwrap_or(0),
        };
        let healths = &mut w.memory.healths;
        healths.retain(|id, _| list.players.iter().any(|p| p.id == *id));
        let slots = list.players.len() as i32;
        let (mut rows, mut columns) = (slots, 1);
        while rows > per_column {
            columns += 1;
            rows = (slots + columns - 1) / columns;
        }
        let faces = list.faces && part.is_none_or(|p| p.heads);
        let face = if faces { 9 } else { 0 };
        // The latency's room: the bars' 13, or the widest number's with as much round it.
        let mut digits = [0u8; 12];
        let number_width = if ping == ListPing::Bars {
            0
        } else {
            let width = |p: &ListedPlayer| text_width(w.font, ping_text(p.latency, &mut digits));
            list.players.iter().map(width).max().unwrap_or(0)
        };
        let ping_width = match ping {
            ListPing::Bars => 13,
            ListPing::Number => number_width + 3,
            ListPing::Both => number_width + 1 + 13,
        };
        let slot_width =
            (columns * (face + name_width + score_width + ping_width)).min(v.width - 50) / columns;
        let middle = v.width / 2;
        let all = slot_width * columns + (columns - 1) * 5;
        let first = middle - all / 2;
        let header = list.header.as_ref().map(|t| w.split(t, v.width - 50));
        let footer = list.footer.as_ref().map(|t| w.split(t, v.width - 50));
        let widest = [&header, &footer]
            .into_iter()
            .flatten()
            .flat_map(|lines| lines.iter())
            .fold(all, |widest, line| widest.max(line.width));
        let mut y = 10;
        let sides = [middle - widest / 2 - 1, middle + widest / 2 + 1];
        let around = |layout: &mut HudLayout, lines: &[Arc<TextLine>], y: &mut i32| {
            let bottom = *y + lines.len() as i32 * LINE;
            layout
                .over
                .fill(sides[0], *y - 1, sides[1], bottom, LIST_GROUND);
            for line in lines {
                layout.plain(line, middle - line.width / 2, *y, WHITE, true);
                *y += LINE;
            }
        };
        if let Some(lines) = &header {
            around(self, lines, &mut y);
            y += 1;
        }
        self.over
            .fill(sides[0], y - 1, sides[1], y + rows * LINE, LIST_GROUND);
        // (PlayerTabOverlay.java:192: `getBackgroundColor(553648127)`.)
        let slot_ground = v.options.chat.background_colour(LIST_SLOT);
        for (i, p) in (0..).zip(&list.players) {
            let left = first + i / rows * (slot_width + 5);
            let top = y + i % rows * LINE;
            if slot_ground != 0 {
                self.over
                    .fill(left, top, left + slot_width, top + 8, slot_ground);
            }
            let mut x = left;
            if faces {
                self.faces.push(HudFace {
                    skin: p.skin.clone(),
                    x: x as f32,
                    y: top as f32,
                    size: 8.0,
                    hat: p.show_hat,
                    flipped: p.flipped,
                    at: self.over.quads().len(),
                    color: WHITE,
                });
                x += face;
            }
            let color = if p.spectator { LIST_SPECTATOR } else { WHITE };
            self.plain(&names[i as usize], x, top, color, true);
            let from = x + name_width + 1;
            let to = from + score_width;
            if !p.spectator && to - from > 5 {
                if list.scores == ListScores::Hearts {
                    self.list_hearts(w, p, top, from, to);
                } else if let Some(score) = &scores[i as usize] {
                    self.plain(score, to - score.width, top, WHITE, true);
                }
            }
            let bars = ping_bars(p.latency);
            if ping != ListPing::Number {
                self.over.blit(
                    &w.sprites.ping[bars],
                    w.sprites.texture,
                    left + slot_width - 11,
                    top,
                    10,
                    8,
                    WHITE,
                );
            }
            if ping != ListPing::Bars {
                let right = left + slot_width - if ping == ListPing::Both { 12 } else { 1 };
                let text = ping_text(p.latency, &mut digits);
                let x = right - text_width(w.font, text);
                self.text(format_args!("{text}"), x, top, PING_COLOURS[bars], true);
            }
        }
        // (The list's ground begins a unit over its first line.)
        let top = 10 - 1;
        let bottom = match &footer {
            Some(lines) => {
                y += rows * LINE + 1;
                around(self, lines, &mut y);
                y
            }
            None => y + rows * LINE,
        };
        let from = [sides[0], top, sides[1] - sides[0], bottom - top].map(|v| v as f32);
        self.parts_shown.list = Some([from[2], from[3]]);
        if let Some(place) = part.and_then(|p| p.place) {
            let screen = [v.width as f32, v.height as f32];
            self.part_move(mark, from, &place, screen, parts.px);
        }
    }

    /// `extractTablistHearts`.
    fn list_hearts(
        &mut self,
        w: &mut Words<'_, '_>,
        p: &ListedPlayer,
        y: i32,
        left: i32,
        right: i32,
    ) {
        let tick = i64::from(w.view.hud.ticks);
        let score = p.score.as_ref().map_or(0, |s| s.0);
        let health = w
            .memory
            .healths
            .entry(p.id)
            .or_insert_with(|| ListHealth::new(score));
        health.update(score, tick);
        let (displayed, blink) = (health.displayed, health.blinks(tick));
        let full = ceil_div(score.max(displayed), 2);
        let hearts = score.max(displayed.max(20)) / 2;
        if full <= 0 {
            return;
        }
        let per_heart = mth::floor_f32(((right - left - 4) as f32 / hearts as f32).min(9.0));
        if per_heart <= 3 {
            let part = (score as f32 / 20.0).clamp(0.0, 1.0);
            let colour =
                (((1.0 - part) * 255.0) as u32) << 16 | ((part * 255.0) as u32) << 8 | BLACK;
            let number = format!("{:?}", score as f32 / 2.0);
            let format = w.lang.get("multiplayer.player.list.hp").unwrap_or("%s hp");
            let long = format.replacen("%s", &number, 1);
            let text = if right - text_width(w.font, &long) >= left {
                long
            } else {
                number
            };
            let x = (right + left - text_width(w.font, &text)) / 2;
            self.text(format_args!("{text}"), x, y, colour, true);
            return;
        }
        let (s, t) = (w.sprites, w.sprites.texture);
        let mut heart = |i: i32, kind: Heart, half: bool, blinking: bool| {
            let sprite = s.heart(kind, false, half, blinking);
            self.over
                .blit(sprite, t, left + i * per_heart, y, 9, 9, WHITE);
        };
        for i in full..hearts {
            heart(i, Heart::Container, false, blink);
        }
        for i in 0..full {
            heart(i, Heart::Container, false, blink);
            let own = i * 2 + 1;
            if blink && own < displayed {
                heart(i, Heart::Normal, false, true);
            }
            if blink && own == displayed {
                heart(i, Heart::Normal, true, true);
            }
            let (kind, blinking) = if i >= 10 {
                (Heart::Absorbing, true)
            } else {
                (Heart::Normal, false)
            };
            if own < score {
                heart(i, kind, false, blinking);
            }
            if own == score {
                heart(i, kind, true, blinking);
            }
        }
    }

    pub(super) fn words(&mut self, w: &mut Words<'_, '_>) {
        self.sidebar(w);
        self.overlay_message(w);
        self.title(w);
        self.chat(w);
        self.player_list(w);
        self.chat_screen(w);
    }

    /// `ChatScreen.extractRenderState`, over the rest of the HUD: the edit box's ground,
    /// the chat in the foreground (`DisplayMode.FOREGROUND`: its focused height, every
    /// line at full strength, scrolled, with the scroll bar), and the edit box.
    fn chat_screen(&mut self, w: &mut Words<'_, '_>) {
        let v = w.view;
        let Some(input) = v.chat else { return };
        let (width, height) = (v.width, v.height);
        let o = &v.options.chat;
        let chat_wrap = ChatGeometry::of(o, height).map_or(i32::MAX, |g| g.wrap);
        // (`getBackgroundColor(0x80000000)`, ChatScreen.java:275: Text Background.)
        let ground = o.background_colour(CHAT_INPUT_GROUND);
        self.over
            .fill(2, height - 14, width - 2, height - 2, ground);
        let parts = v.extras.map(|e| e.parts).unwrap_or_default();
        let decor = ChatDecor::of(parts.chat.as_ref(), w.font);
        // (The Chat module's longer history; never less than vanilla's.)
        let kept = parts.chat.map_or(CHAT_KEPT, |c| c.lines.max(CHAT_KEPT));
        let mark = self.part_mark();
        // Every line kept, the newest first (`trimmedMessages`), and whether each is its
        // message's first and last.
        let mut lines: Vec<(&ChatMessage, Arc<TextLine>, (bool, bool))> = Vec::new();
        let mut newer = 0;
        let mut found = input.newest.is_none();
        'messages: for message in v.hud.texts.chat.iter() {
            if input
                .newest
                .as_ref()
                .is_some_and(|n| Arc::ptr_eq(n, message))
            {
                found = true;
            }
            let wrap = decor.wrap(message, chat_wrap, w.font);
            let split = w.memory.lines(
                &message.content,
                Wrap::Chat(wrap, o.colours),
                w.font,
                w.lang,
            );
            for (k, line) in split.iter().enumerate().rev() {
                if lines.len() == kept {
                    break 'messages;
                }
                if !found {
                    newer += 1;
                }
                lines.push((message, line.clone(), (k == 0, k + 1 == split.len())));
            }
        }
        // `addMessageToDisplayQueue` while scrolled up: `scrollChat(1)` a new line.
        let total = lines.len() as i32;
        let (mut scroll, mut new_since) = (input.scroll, input.new_since_scroll);
        if scroll > 0 && found && newer > 0 {
            scroll += newer;
            new_since = true;
        }
        // (The screen takes the new lines in from `chat_shown` for the frames after.)
        // `scrollChat`'s bounds.
        let page = o.lines_per_page(true);
        scroll = scroll.min(total - page);
        if scroll <= 0 {
            scroll = 0;
            new_since = false;
        }
        self.chat_shown = Some(ChatShown {
            lines: lines.len(),
            added: if found { newer } else { 0 },
            newest: v.hud.texts.chat.first().cloned(),
            suggest_list: None,
            hits: ChatHits::default(),
            edit: EditShown::default(),
        });
        // The lines that do anything, for the pointer.
        let mut hits = ChatHits::default();
        if let Some(chat) = ChatGeometry::of(o, height) {
            let from = chat.part_box(page);
            let page =
                &lines[scroll as usize..lines.len().min(scroll as usize + page.max(0) as usize)];
            let (entry, text) = (chat.entry, chat.to_text);
            let ground = black(decor.background.unwrap_or(o.background as f32));
            for i in (0..page.len()).rev() {
                let y = chat.bottom - i as i32 * entry;
                self.chat_fill(&chat, -4, y - entry, chat.max_width + 8, y, ground);
            }
            // `DisplayMode.FOREGROUND_RESTRICTED`: a line above the messages says the Chat
            // option restricts the chat; Chat Delay's pending line goes under them.
            let restricted = v.hud.texts.chat_abilities.has_any_restrictions();
            let queue = v.hud.texts.chat_queue;
            let above = chat.bottom - (page.len() as i32 + 1) * entry;
            let pending = (queue > 0 && (total > 0 || restricted)).then(|| {
                let (x1, y1) = (chat.max_width + 4, chat.bottom + LINE);
                self.chat_fill(&chat, -2, chat.bottom, x1, y1, ground);
                let tag = w.memory.queue_line(queue);
                own_line(w, &tag)
            });
            let restricted_line = restricted.then(|| {
                let x1 = chat.max_width + 8;
                self.chat_fill(&chat, -2, above, x1, above + entry, ground);
                let tag = w.memory.restricted_line(chat.max_width, w.font, w.lang);
                own_line(w, &tag)
            });
            let strength = o.text_opacity();
            for (i, (message, line, ends)) in page.iter().enumerate().rev() {
                let y = chat.bottom - i as i32 * entry;
                let color = white(strength);
                self.chat_entry(&chat, &decor, message, line, *ends, y - text, color);
                // (Not without the pointer: `--chat-hover off`.)
                let at = (decor.stamp_width, y - text);
                let pose = ChatPose::chat(chat.scale);
                if input.pointer.is_some()
                    && let Some(h) = HitLine::of(line, w.font, pose, at, strength)
                {
                    hits.lines.push(h);
                }
                if let Some(tag) = &message.tag {
                    let colour = black(strength) | tag.colour;
                    self.chat_fill(&chat, -4, y - entry, -2, y, colour);
                }
            }
            // The tags' bars and icons: what shows over them is the screen's to ask.
            let tips = self.chat_tags(w.sprites, w.font, &chat, &decor, page, input.pointer);
            hits.tips.extend(tips);
            let pose = ChatPose::chat(chat.scale);
            let own = [
                (pending, chat.bottom + 1, 0.5 * strength),
                (restricted_line, above + entry - text - 1, strength),
            ];
            for (line, y, opacity) in own {
                let Some(line) = line else { continue };
                self.chat_line(&line, &chat, 0, y, white(opacity));
                if input.pointer.is_some()
                    && let Some(h) = HitLine::of(&line, w.font, pose, (0, y), opacity)
                {
                    hits.lines.push(h);
                }
            }
            // The scroll bar (its `y` is mostly negative, so it is mostly faint).
            let count = page.len() as i32;
            if total > 0 && count != total {
                let chat_height = count * entry;
                let virtual_height = total * entry;
                let y = scroll * chat_height / total - chat.bottom;
                let bar = chat_height * chat_height / virtual_height;
                let alpha: u32 = if y > 0 { 170 } else { 96 };
                let colour = if new_since { 0xCC_3333 } else { 0x33_33AA };
                let x = chat.max_width + 4;
                self.chat_fill(&chat, x, -y, x + 2, -y - bar, alpha << 24 | colour);
                let light = alpha << 24 | 0xCC_CCCC;
                self.chat_fill(&chat, x + 2, -y, x + 1, -y - bar, light);
            }
            self.parts_shown.chat = Some([from[2], from[3]]);
            self.parts_shown.chat_lines = !page.is_empty();
            if let Some(place) = parts.chat.and_then(|c| c.place) {
                let screen = [width as f32, height as f32];
                self.part_move(mark, from, &place, screen, parts.px);
                let to = place.origin([from[2], from[3]], screen, parts.px);
                hits.moved([from[0], from[1]], to, place.scale);
            }
        }
        let edit = self.edit_box(w, input);
        let list = self.command_suggestions(w, input);
        let suggest_tip = list.is_some()
            && input
                .suggest
                .list
                .as_ref()
                .is_some_and(|l| l.tooltip.is_some());
        self.chat_tooltip(w, input, suggest_tip);
        if let Some(shown) = &mut self.chat_shown {
            shown.suggest_list = list;
            shown.hits = hits;
            shown.edit = edit;
        }
    }

    /// The focused chat's tags under the pointer (`ChatComponent`'s line pass with
    /// `DrawingFocusedGraphicsAccess`), its lines the lowest first: the changed-message
    /// icon after a line, drawn while the pointer is on it, or after the last line of a
    /// message while the pointer is on the words of it (or, as vanilla's pass goes, on
    /// those of the message below's lines above its last). Returns the bars and icons
    /// with their texts, for what shows over the pointer ([`ChatTip`]).
    fn chat_tags(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        chat: &ChatGeometry,
        decor: &ChatDecor,
        page: &[(&ChatMessage, Arc<TextLine>, (bool, bool))],
        pointer: Option<(i32, i32)>,
    ) -> Vec<ChatTip> {
        // The pointer in the chat's units (its scale, then 4 to the right).
        let local = pointer.map(|(x, y)| (x as f32 / chat.scale - 4.0, y as f32 / chat.scale));
        let over = |x0: i32, y0: i32, x1: i32, y1: i32| {
            local.is_some_and(|(x, y)| {
                x >= x0 as f32 && x < x1 as f32 && y >= y0 as f32 && y < y1 as f32
            })
        };
        let (entry, text) = (chat.entry, chat.to_text);
        let mut hovered = false;
        let pose = ChatPose::chat(chat.scale);
        let mut tips = Vec::new();
        for (i, (message, line, (_, last))) in page.iter().enumerate() {
            let bottom = chat.bottom - i as i32 * entry;
            let text_top = bottom - text;
            let left = decor.stamp_width;
            // A glyph of the line under the pointer (`findElementUnderCursor`: each
            // glyph's advance, and the default font's 8 from the words' top).
            hovered |= over(left, text_top, left + line.width, text_top + 8);
            let force = if *last {
                std::mem::take(&mut hovered)
            } else {
                false
            };
            let Some(tag) = &message.tag else { continue };
            if let Some((rect, text)) = chat_tag_bar(message, bottom, entry) {
                tips.push(ChatTip {
                    pose,
                    rect,
                    text: text.clone(),
                });
            }
            if !tag.icon {
                continue;
            }
            // `getTagIconLeft`: 4 after the words (and the stack's count, here).
            let mut x = left + line.width + 4;
            if *last && message.repeats > 1 {
                x += text_width(font, &format!(" (x{})", message.repeats));
            }
            let size = CHAT_MODIFIED_ICON_SIZE;
            let (top, icon_bottom) = (text_top + 9 - size - 1, text_top + 9);
            let on = over(x, top, x + size, icon_bottom);
            if let Some(text) = &tag.text {
                tips.push(ChatTip {
                    pose,
                    rect: [x, top, x + size, icon_bottom],
                    text: text.clone(),
                });
            }
            if force || on {
                let s = chat.scale;
                let at = |v: i32| v as f32 * s;
                self.over.extend(&[crate::draw::Quad {
                    rect: [at(x + 4), at(top), at(x + 4 + size), at(top + size)],
                    uv: sprites.chat_modified.uv,
                    color: WHITE,
                    texture: sprites.texture,
                    slant: [0.0; 2],
                }]);
            }
        }
        tips
    }

    /// What shows over the pointer (`setTooltipForNextFrame`: the first asked for wins):
    /// a message tag's text before the suggestions' tooltip, the text's hover after it.
    fn chat_tooltip(&mut self, w: &mut Words<'_, '_>, input: &ChatInput, suggest_tip: bool) {
        let (Some(tip), Some(mouse)) = (&input.tooltip, input.pointer) else {
            return;
        };
        if suggest_tip && !matches!(tip, ChatTooltip::Tag(_)) {
            return;
        }
        let v = w.view;
        let (lines, gap, style): (Vec<Arc<TextLine>>, bool, Option<&str>) = match tip {
            ChatTooltip::Tag(t) => (w.split(t, 210).to_vec(), false, None),
            ChatTooltip::Text(t) => (w.split(t, (v.width / 2).max(200)).to_vec(), false, None),
            ChatTooltip::Lines(l) => (l.iter().map(|t| w.line(t)).collect(), false, None),
            ChatTooltip::Item(item) => (
                item.lines.iter().map(|t| w.line(t)).collect(),
                true,
                item.style.as_deref(),
            ),
        };
        self.tooltip_text(w.sprites, &lines, gap, style, mouse, (v.width, v.height));
    }

    /// The chat's `CommandSuggestions` over its edit box, and the selected line's
    /// tooltip. Returns where the list was drawn.
    fn command_suggestions(
        &mut self,
        w: &mut Words<'_, '_>,
        input: &ChatInput,
    ) -> Option<[i32; 4]> {
        let v = w.view;
        let place = SuggestPlace {
            x: 4,
            inner: v.width - 4,
            bordered: false,
            lines: SUGGEST_LINES,
            ground: SUGGEST_GROUND,
            bottom: Some(v.height),
        };
        let words = (w.font, w.lang, &mut *w.memory);
        let list = self.suggestions(words, &place, &input.text, &input.suggest);
        // (A message tag's tooltip was asked for first.)
        if let Some(l) = &input.suggest.list
            && let Some((tip, mx, my)) = &l.tooltip
            && !matches!(input.tooltip, Some(ChatTooltip::Tag(_)))
        {
            let line = w.line(tip);
            self.suggest_tooltip(w.sprites, &line, (*mx, *my), (v.width, v.height));
        }
        list
    }

    /// `CommandSuggestions.extractRenderState`: the list if it is up, else the usage
    /// lines. Returns where the list was drawn.
    pub(super) fn suggestions(
        &mut self,
        (font, lang, memory): (&Font, &dyn Lang, &mut HudMemory),
        place: &SuggestPlace,
        value: &str,
        suggest: &SuggestDraw,
    ) -> Option<[i32; 4]> {
        let ground = place.ground;
        let screen_x = |at: usize| place.x + text_width(font, &value[..at.min(value.len())]);
        let end = screen_x(0) + place.inner;
        // `Mth.clamp` of ints.
        let clamp = |x: i32, lo: i32, hi: i32| if x < lo { lo } else { x.min(hi) };
        if let Some(l) = &suggest.list {
            let widest = memory.widest(&l.texts, font);
            let shown = l.texts.len().min(place.lines);
            let (rw, rh) = (widest + 1, shown as i32 * SUGGEST_LINE);
            let border = i32::from(place.bordered);
            let rx = clamp(screen_x(l.range_start), 0, end - widest) - (1 - border);
            let ry = match place.bottom {
                Some(height) => height - 12 - 3 - rh,
                None => SUGGEST_TOP - border,
            };
            let previous = l.offset > 0;
            let next = l.texts.len() > l.offset + shown;
            if previous || next {
                self.over.fill(rx, ry - 1, rx + rw, ry, ground);
                self.over.fill(rx, ry + rh, rx + rw, ry + rh + 1, ground);
                for dx in (0..rw).step_by(2) {
                    if previous {
                        self.over.fill(rx + dx, ry - 1, rx + dx + 1, ry, WHITE);
                    }
                    if next {
                        self.over
                            .fill(rx + dx, ry + rh, rx + dx + 1, ry + rh + 1, WHITE);
                    }
                }
            }
            for i in 0..shown {
                let top = ry + SUGGEST_LINE * i as i32;
                self.over.fill(rx, top, rx + rw, top + SUGGEST_LINE, ground);
                let index = i + l.offset;
                let colour = if index == l.current {
                    SUGGEST_SELECTED
                } else {
                    SUGGEST_OTHER
                };
                if let Some(t) = l.texts.get(index) {
                    self.text(format_args!("{t}"), rx + 1, top + 2, colour, true);
                }
            }
            return Some([rx, ry, rw, rh]);
        }
        // `extractUsage`.
        let lines: Vec<Arc<TextLine>> = suggest
            .usage
            .iter()
            .filter_map(|t| memory.lines(t, Wrap::Single, font, lang).first().cloned())
            .collect();
        let width = lines.iter().map(|l| l.width).max().unwrap_or(0);
        let x = match suggest.usage_at {
            Some(at) if !lines.is_empty() => clamp(screen_x(at), 0, end - width),
            _ => 0,
        };
        for (i, line) in lines.iter().enumerate() {
            let y = match place.bottom {
                Some(height) => height - 27 - SUGGEST_LINE * i as i32,
                None => SUGGEST_TOP + SUGGEST_LINE * i as i32,
            };
            self.over
                .fill(x - 1, y, x + width + 1, y + SUGGEST_LINE, ground);
            self.plain(line, x, y + 2, WHITE, true);
        }
        None
    }

    /// `setTooltipForNextFrame` of one line at the pointer (`DefaultTooltipPositioner`,
    /// `TooltipRenderUtil`).
    pub(super) fn suggest_tooltip(
        &mut self,
        sprites: &HudSprites,
        line: &Arc<TextLine>,
        (mx, my): (i32, i32),
        (sw, sh): (i32, i32),
    ) {
        let (w, h) = (line.width, 8);
        let (mut x, mut y) = (mx + 12, my - 12);
        if x + w > sw {
            x = (x - 24 - w).max(4);
        }
        if y + h + 3 > sh {
            y = sh - (h + 3);
        }
        self.tooltip_lines(sprites, std::slice::from_ref(line), (x, y));
    }

    /// The chat screen's `EditBox` (`extractWidgetRenderState`): no border, at 4 and
    /// 12 above the bottom, as wide as the screen less 4.
    fn edit_box(&mut self, w: &mut Words<'_, '_>, input: &ChatInput) -> EditShown {
        let v = w.view;
        let font = w.font;
        let (x, text_y, box_width) = (4, v.height - 12, v.width - 4);
        let value = input.text.as_str();
        let display = w.memory.edit_display(value, input.caret, font, box_width);
        let edit = EditShown {
            from: display,
            advances: value[display..]
                .chars()
                .map(|c| font.glyph(c).advance(false))
                .collect(),
            x,
            width: box_width,
            top: text_y,
        };
        let line = EditLine {
            value,
            display,
            caret: input.caret,
            anchor: input.anchor,
            caret_on: input.caret_on,
            full: value.encode_utf16().count() >= CHAT_INPUT_MAX,
            draft: input.draft,
            colours: input.colours.as_deref(),
            suggestion: input.suggestion.as_deref(),
            colour: CHAT_INPUT_TEXT,
            at: [x, text_y],
            inner: box_width,
            width: box_width,
            right: x + box_width,
        };
        self.edit_line(font, &line);
        edit
    }

    /// An edit box's text (`EditBox.extractWidgetRenderState`) from where it is
    /// scrolled to, the caret (a bar inside the text, `_` at its end) and the selection.
    pub(super) fn edit_line(&mut self, font: &Font, e: &EditLine<'_>) {
        let ([x, text_y], value, display) = (e.at, e.value, e.display);
        let shown = head_by_width(&value[display..], e.inner, font);
        let shown_end = display + shown.len();
        let on_screen = (display..=shown_end).contains(&e.caret);
        let mut draw_x = x;
        if !shown.is_empty() {
            let half = if on_screen {
                &value[display..e.caret]
            } else {
                shown
            };
            if !half.is_empty() {
                self.edit_text(half, display, e, draw_x, font);
            }
            draw_x += text_width(font, half) + 1;
        }
        let insert = e.caret < value.len() || e.full;
        let mut cursor_x = draw_x;
        if !on_screen {
            cursor_x = if e.caret > display { x + e.width } else { x };
        } else if insert {
            cursor_x -= 1;
            draw_x -= 1;
        }
        if !shown.is_empty() && on_screen && e.caret < shown_end {
            self.edit_text(&value[e.caret..shown_end], e.caret, e, draw_x, font);
        }
        // The suggestion's grey rest, after the caret at the end.
        if !insert && let Some(s) = e.suggestion {
            self.text(
                format_args!("{s}"),
                cursor_x - 1,
                text_y,
                SUGGEST_GHOST,
                true,
            );
        }
        let anchor = e.anchor.clamp(display, shown_end);
        if anchor != e.caret {
            let highlight_x = x + text_width(font, &value[display..anchor]);
            let (x0, x1) = (cursor_x.min(e.right), (highlight_x - 1).min(e.right));
            self.over.fill(
                x0.min(x1),
                text_y - 1,
                x0.max(x1),
                text_y + 1 + LINE,
                CHAT_INPUT_SELECTION,
            );
        }
        if e.caret_on && on_screen {
            // (The caret is not a draft's: it keeps the box's colour, upright.)
            if insert {
                self.over
                    .fill(cursor_x, text_y - 1, cursor_x + 1, text_y + LINE, e.colour);
            } else {
                self.text(format_args!("_"), cursor_x, text_y, e.colour, true);
            }
        }
    }

    /// Part of an edit box's text, from byte `start` of it: a draft's grey and slanted
    /// (`ChatScreen.formatChat`'s style over the box's colour), else a command's colours
    /// (`CommandSuggestions.formatChat`), else as it is.
    fn edit_text(&mut self, s: &str, start: usize, e: &EditLine<'_>, x: i32, font: &Font) {
        let y = e.at[1];
        if !e.draft
            && let Some(colours) = e.colours
        {
            let chars = s
                .char_indices()
                .map(|(i, c)| {
                    let at = start + i;
                    let colour = colours
                        .iter()
                        .find(|&&(a, b, _)| a <= at && at < b)
                        .map(|&(_, _, c)| c);
                    (
                        c,
                        Style {
                            color: colour,
                            ..Style::default()
                        },
                    )
                })
                .collect();
            let line = TextLine::new(chars, font);
            self.plain(&Arc::new(line), x, y, e.colour, true);
            return;
        }
        if e.draft {
            let style = Style {
                color: Some(CHAT_DRAFT),
                italic: true,
                ..Style::default()
            };
            let line = TextLine::new(s.chars().map(|c| (c, style)).collect(), font);
            self.plain(&Arc::new(line), x, y, e.colour, true);
        } else {
            self.text(format_args!("{s}"), x, y, e.colour, true);
        }
    }
}
/// A chat line's tag mark as vanilla's chat draws it (`ChatComponent`'s `handleTag`), in
/// the chat's own units: the bar left of the line (x -4 to -2, the line's entry from top
/// to bottom, `entry_bottom` its bottom), and the text shown while the pointer is on it
/// (`GuiMessageTag.text`, broken at 210 wide). `None` for a message with no tag or
/// none to show.
pub(super) fn chat_tag_bar(
    message: &ChatMessage,
    entry_bottom: i32,
    entry: i32,
) -> Option<([i32; 4], &Arc<Tag>)> {
    let text = message.tooltip()?;
    Some(([-4, entry_bottom - entry, -2, entry_bottom], text))
}

/// How opaque the message over the hotbar is: whole until its last second.
fn overlay_alpha(overlay: &Overlay, partial: f32) -> i32 {
    let t = overlay.time as f32 - partial;
    ((t * 255.0 / 20.0) as i32).min(255)
}

/// How many of a boss bar's 182 units are full at `now` (`Mth.lerpDiscrete`): all that is
/// drawn of its progress.
pub fn boss_width(bar: &BossBar, now: Instant) -> i32 {
    let progress = bar.progress(now);
    mth::floor_f32(progress * 181.0) + i32::from(progress > 0.0)
}

/// Whether the message over the hotbar looks the same from frame to frame: it neither
/// fades yet nor goes round the rainbow.
pub fn overlay_holds(overlay: &Overlay, partial: f32) -> bool {
    !overlay.animated && overlay_alpha(overlay, partial) == 255
}

/// How opaque the title is, 0 to 255.
fn title_alpha(title: &Title, partial: f32) -> i32 {
    let t = title.time as f32 - partial;
    let mut alpha = 255;
    if title.time > title.fade_out + title.stay {
        let gone = (title.fade_in + title.stay + title.fade_out) as f32 - t;
        alpha = (gone * 255.0 / title.fade_in as f32) as i32;
    }
    if title.time <= title.fade_out {
        alpha = (t * 255.0 / title.fade_out as f32) as i32;
    }
    alpha.clamp(0, 255)
}

/// Whether the title is between its fades, where it looks the same from frame to frame.
pub fn title_holds(title: &Title) -> bool {
    title.time > title.fade_out && title.time <= title.fade_out + title.stay
}

/// One of the extras' sprites over its quad `q` (already moved and scaled by the layout),
/// as its `gui` metadata lays it out: stretched over it, or tiled or in nine slices as
/// they would be at the size the module drew it (`drawn`, rounded to whole units),
/// scaled with the rest of the module.
fn extras_sprite(
    list: &mut crate::draw::DrawList,
    info: &crate::draw::SpriteInfo,
    texture: u32,
    mut q: crate::draw::Quad,
    drawn: [f32; 2],
) {
    use ruthenium_assets::meta::GuiScaling;
    q.texture = texture;
    q.uv = info.uv;
    let [w, h] = drawn.map(|v| v.round() as i32);
    if matches!(info.scaling, GuiScaling::Stretch) || w <= 0 || h <= 0 {
        list.extend(&[q]);
        return;
    }
    let mut laid = crate::draw::DrawList::new();
    laid.blit(info, texture, 0, 0, w, h, q.color);
    let [x0, y0, x1, y1] = q.rect;
    let (sx, sy) = ((x1 - x0) / w as f32, (y1 - y0) / h as f32);
    for part in laid.quads() {
        let mut part = *part;
        let [a, b, c, d] = part.rect;
        part.rect = [x0 + a * sx, y0 + b * sy, x0 + c * sx, y0 + d * sy];
        list.extend(&[part]);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use ruthenium_assets::font::Glyph;
    use ruthenium_assets::meta::GuiScaling;
    use ruthenium_protocol::nbt::Compound;
    use ruthenium_sim::hud::HudRecord;
    use ruthenium_sim::hud_text::{BossBar, HudTexts, Overlay, PlayerList, Title};
    use ruthenium_sim::scoreboard::Sidebar;

    use super::super::{HudHealth, HudOptions};
    use super::*;
    use crate::draw::SpriteInfo;

    #[test]
    fn an_extras_sprite_in_nine_slices_keeps_its_corners_at_the_modules_scale() {
        let nine = SpriteInfo {
            uv: [0.0, 0.0, 1.0, 1.0],
            width: 16,
            height: 16,
            scaling: GuiScaling::NineSlice {
                width: 16,
                height: 16,
                border: ruthenium_assets::meta::Border {
                    left: 4,
                    top: 4,
                    right: 4,
                    bottom: 4,
                },
                stretch_inner: true,
            },
        };
        // Drawn 32 by 24 by the module, laid out twice as large.
        let q = crate::draw::Quad {
            rect: [10.0, 20.0, 74.0, 68.0],
            uv: [0.0; 4],
            color: 0xFFFF_FFFF,
            texture: 0,
            slant: [0.0; 2],
        };
        let mut list = crate::draw::DrawList::new();
        extras_sprite(&mut list, &nine, 3, q, [32.0, 24.0]);
        let parts = list.quads();
        assert_eq!(parts.len(), 9);
        assert!(parts.iter().all(|p| p.texture == 3));
        // The top left corner 4 units of the drawn size, so 8 here, from the corner;
        // the parts fill the quad and no more.
        let corner = parts.iter().find(|p| p.rect[..2] == [10.0, 20.0]).unwrap();
        assert_eq!(corner.rect, [10.0, 20.0, 18.0, 28.0]);
        assert_eq!(corner.uv, [0.0, 0.0, 0.25, 0.25]);
        let area: f32 = parts
            .iter()
            .map(|p| (p.rect[2] - p.rect[0]) * (p.rect[3] - p.rect[1]))
            .sum();
        assert_eq!(area, 64.0 * 48.0);
        assert!(parts.iter().all(|p| p.rect[0] >= 10.0
            && p.rect[1] >= 20.0
            && p.rect[2] <= 74.0
            && p.rect[3] <= 68.0));
        // Stretched: the one quad.
        let mut list = crate::draw::DrawList::new();
        let stretch = SpriteInfo {
            scaling: GuiScaling::Stretch,
            ..nine
        };
        extras_sprite(&mut list, &stretch, 3, q, [32.0, 24.0]);
        assert_eq!(list.quads().len(), 1);
        assert_eq!(
            (list.quads()[0].rect, list.quads()[0].uv),
            (q.rect, nine.uv)
        );
    }

    /// Every character six wide, a space four.
    fn font() -> Font {
        let glyph = |advance| Glyph {
            advance,
            ..Glyph::MISSING
        };
        Font::of_glyphs((' '..='~').map(|c| (c, glyph(if c == ' ' { 4.0 } else { 6.0 }))))
    }

    fn text(s: &str) -> Arc<Tag> {
        Arc::new(Tag::String(s.to_owned()))
    }

    fn shown(line: &[(char, Style)]) -> String {
        line.iter().map(|(c, _)| *c).collect()
    }

    fn plain(s: &str) -> Vec<(char, Style)> {
        s.chars().map(|c| (c, Style::default())).collect()
    }

    /// What the game's own splitter makes of the same made-up texts.
    #[test]
    fn lines_break_where_the_games_do() {
        const WANT: [u64; 12] = [
            0x344F_5E97_C6EA_7B91,
            0xB716_7F2F_27BD_D911,
            0x6C6D_0102_800D_450B,
            0x3386_5A81_9BD0_BF61,
            0x58C2_FBD5_A9D9_621B,
            0xA95D_EAC9_947B_2D46,
            0x393F_F4AD_8F43_E0E4,
            0x2D7B_29C2_FD98_215F,
            0x58D0_94CB_BFCB_ADA0,
            0x748F_765D_A9E8_D3EE,
            0x9E5C_530C_DCC6_46BF,
            0x7C14_D678_D7F8_98AF,
        ];
        const ALPHABET: &str = "abcdefghij.";
        let mut glyphs: Vec<(char, Glyph)> = (0..)
            .zip(ALPHABET.chars())
            .map(|(k, c)| {
                let glyph = Glyph {
                    advance: if k == 9 { 0.0 } else { (2 + k % 7) as f32 },
                    bold_offset: if k % 4 == 3 { 0.5 } else { 1.0 },
                    ..Glyph::MISSING
                };
                (c, glyph)
            })
            .collect();
        glyphs.push((
            ' ',
            Glyph {
                advance: 4.0,
                ..Glyph::MISSING
            },
        ));
        let font = Font::of_glyphs(glyphs);
        let mut state = 20_261_125u64;
        let mut next = |n: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % n
        };
        for (batch, want) in WANT.into_iter().enumerate() {
            let mut hash = 0xCBF2_9CE4_8422_2325u64;
            let mut word = |v: i32| {
                for byte in v.to_le_bytes() {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
                }
            };
            for _ in 0..50 {
                let max = 1 + next(60) as i32;
                let runs = 1 + next(3);
                let mut parts = Vec::new();
                for _ in 0..runs {
                    let bold = next(3) == 0;
                    let colour = next(4);
                    let mut s = String::new();
                    for _ in 0..next(24) {
                        match next(16) as usize {
                            c @ 0..11 => s.push_str(&ALPHABET[c..=c]),
                            11..14 => s.push(' '),
                            14 => s.push(if next(3) == 0 { '\n' } else { 'b' }),
                            _ if next(2) == 0 => {
                                s.push('§');
                                let code = next(5) as usize;
                                s.push_str(&"clonm"[code..=code]);
                            }
                            _ => {}
                        }
                    }
                    let mut part = Compound::new();
                    part.put("text", Tag::String(s));
                    if bold {
                        part.put("bold", Tag::Byte(1));
                    }
                    if colour == 1 {
                        part.put("color", Tag::String("gold".into()));
                    }
                    parts.push(Tag::Compound(part));
                }
                let mut all = Compound::new();
                all.put("text", Tag::String(String::new()));
                all.put("extra", Tag::List(parts));
                let chars = characters(&Tag::Compound(all), &());
                for (line, wrapped) in split(&chars, max, &font) {
                    word(if wrapped { -2 } else { -1 });
                    for (c, s) in line {
                        word(c as i32);
                        let flags = [s.bold, s.italic, s.underlined, s.strikethrough];
                        word((0..).zip(flags).map(|(i, f)| i32::from(f) << i).sum());
                        word(s.color.map_or(-1, |c| c as i32));
                    }
                }
                word(-3);
            }
            assert_eq!(hash, want, "batch {batch}");
        }
    }

    #[test]
    fn lines_are_made_once_and_set_in_where_the_chat_goes_on() {
        let (f, mut m) = (font(), HudMemory::default());
        let t = text("aaa bbb\nc");
        let chat = m.lines(&t, Wrap::Chat(20, true), &f, &());
        let lines: Vec<String> = chat.iter().map(|l| shown(&l.chars)).collect();
        assert_eq!(lines, ["aaa", " bbb", "c"]);
        assert_eq!([chat[0].width, chat[1].width], [18, 22]);
        let split = m.lines(&t, Wrap::Split(20), &f, &());
        assert_eq!(shown(&split[1].chars), "bbb");
        assert!(Arc::ptr_eq(
            &chat,
            &m.lines(&t, Wrap::Chat(20, true), &f, &())
        ));
        // An empty message is one empty line, an empty header none.
        let empty = text("");
        assert_eq!(m.lines(&empty, Wrap::Chat(20, true), &f, &()).len(), 1);
        assert_eq!(m.lines(&empty, Wrap::Split(20), &f, &()).len(), 0);
        // Ends of lines: a break at the end begins another, a space does not.
        let ends = |s: &str| super::split(&plain(s), 18, &f).len();
        assert_eq!([ends("a\n"), ends("aaa "), ends("a\n\nb")], [2, 1, 3]);
        // What has not been asked for in a while goes.
        for _ in 0..KEPT_FRAMES - 1 {
            m.begin();
        }
        assert_eq!(m.lines.len(), 4);
        m.lines(&t, Wrap::Chat(20, true), &f, &());
        m.begin();
        assert_eq!(m.lines.len(), 1);
    }

    /// No frame lets go of very many texts, and however many come with each frame, those
    /// kept stay few.
    #[test]
    fn old_lines_go_a_few_a_frame_and_as_fast_as_new_ones_come() {
        let (f, mut m) = (font(), HudMemory::default());
        let lay = |m: &mut HudMemory, n: usize| {
            for _ in 0..n {
                m.lines(&text("a"), Wrap::Single, &f, &());
            }
        };
        // A long chat closes: all of it was last asked for in one frame.
        lay(&mut m, 500);
        let shown = text("b");
        let first = m.lines(&shown, Wrap::Single, &f, &());
        let mut before = m.lines.len();
        for _ in 0..KEPT_FRAMES + 8 {
            m.begin();
            assert!(before - m.lines.len() <= FORGOTTEN_A_FRAME);
            before = m.lines.len();
            assert!(Arc::ptr_eq(&first, &m.lines(&shown, Wrap::Single, &f, &())));
        }
        assert_eq!(m.lines.len(), 1);
        // More new ones come each frame than the few that always may go.
        let each = 3 * FORGOTTEN_A_FRAME;
        for _ in 0..200 {
            m.begin();
            lay(&mut m, each);
        }
        let most = each * (KEPT_FRAMES as usize + FORGOTTEN_SHARE + 1);
        assert!(m.lines.len() <= most, "{} kept", m.lines.len());
    }

    #[test]
    fn an_advancements_progress_is_made_again_only_for_other_numbers() {
        let mut m = HudMemory::default();
        let (all, some) = (m.progress_line(5, 5), m.progress_line(2, 5));
        for _ in 0..3 {
            assert!(Arc::ptr_eq(&all, &m.progress_line(5, 5)));
            assert!(Arc::ptr_eq(&some, &m.progress_line(2, 5)));
        }
        // Progress comes while the box shows: its new numbers at once, both kept again.
        let more = m.progress_line(3, 5);
        assert_eq!(*more, *progress_tag(3, 5));
        let all = m.progress_line(5, 5);
        assert_eq!(*all, *progress_tag(5, 5));
        assert!(Arc::ptr_eq(&more, &m.progress_line(3, 5)));
        assert!(Arc::ptr_eq(&all, &m.progress_line(5, 5)));
    }

    #[test]
    fn nick_hider_swaps_the_name_in_what_is_laid_out_and_lays_it_out_again() {
        use ruthenium_protocol::text::nick::NickSwap;
        let (f, mut m) = (font(), HudMemory::default());
        let t = text("<Developer> hi developer, Developers");
        let words = |m: &mut HudMemory| {
            let lines = m.lines(&t, Wrap::Single, &f, &());
            (shown(&lines[0].chars), lines[0].width)
        };
        let before = words(&mut m);
        assert_eq!(before.0, "<Developer> hi developer, Developers");
        let nick = NickSwap::new("Developer", "You").unwrap();
        m.nick_set(Some(&nick));
        // Laid out again, and as wide as it is now.
        assert_eq!(
            words(&mut m),
            ("<You> hi You, Developers".into(), 6 * 21 + 4 * 3)
        );
        // The same swap again keeps what was laid out.
        let kept = m.lines(&t, Wrap::Single, &f, &());
        m.nick_set(Some(&nick.clone()));
        assert!(Arc::ptr_eq(&kept, &m.lines(&t, Wrap::Single, &f, &())));
        m.nick_set(None);
        assert_eq!(words(&mut m), before);
    }

    struct Laid {
        layout: HudLayout,
        names: Vec<String>,
    }

    impl Laid {
        /// Each text: what it says, where, its scale and its colour.
        fn texts(&self) -> Vec<(String, [i32; 2], i32, u32)> {
            self.layout
                .texts()
                .iter()
                .map(|t| {
                    let says = match &t.line {
                        Some(line) => shown(&line.chars),
                        None => t.text.clone(),
                    };
                    (says, [t.x as i32, t.y as i32], t.scale as i32, t.color)
                })
                .collect()
        }

        /// Each quad over the items: its sprite (nothing for a fill), its place, colour.
        fn over(&self) -> Vec<(String, [i32; 4], u32)> {
            self.layout
                .over
                .quads()
                .iter()
                .map(|q| {
                    let name = if q.texture == crate::NO_TEXTURE {
                        String::new()
                    } else {
                        self.names[q.uv[0].floor() as usize].clone()
                    };
                    let [x0, y0, x1, y1] = q.rect.map(|v| v as i32);
                    (name, [x0, y0, x1 - x0, y1 - y0], q.color)
                })
                .collect()
        }
    }

    /// A HUD of 427 by 240 with nothing on it but its texts.
    fn lay_with(hud: &HudRecord, partial: f32, now: Instant, memory: &mut HudMemory) -> Laid {
        lay_with_options(hud, partial, now, memory, HudOptions::default())
    }

    /// The same with these options.
    fn lay_with_options(
        hud: &HudRecord,
        partial: f32,
        now: Instant,
        memory: &mut HudMemory,
        options: HudOptions,
    ) -> Laid {
        let names = RefCell::new(Vec::new());
        let sprites = HudSprites::with(7, |id| {
            let mut names = names.borrow_mut();
            names.push(id.path().to_owned());
            let n = (names.len() - 1) as f32;
            SpriteInfo {
                uv: [n, 0.0, n + 1.0, 1.0],
                width: 16,
                height: 16,
                scaling: GuiScaling::Stretch,
            }
        });
        let mut layout = HudLayout::new();
        let view = HudView {
            hud,
            partial,
            width: 427,
            height: 240,
            millis: 0,
            now,
            options,
            chat: None,
            extras: None,
        };
        let mut health = HudHealth::default();
        layout.build(&sprites, &font(), &(), &view, &mut health, memory);
        Laid {
            layout,
            names: names.into_inner(),
        }
    }

    /// The HUD of `lay_with` with the chat screen open over it.
    fn lay_typing(hud: &HudRecord, input: &ChatInput, memory: &mut HudMemory) -> Laid {
        lay_typing_with(hud, input, memory, HudOptions::default())
    }

    /// The same with these options.
    fn lay_typing_with(
        hud: &HudRecord,
        input: &ChatInput,
        memory: &mut HudMemory,
        options: HudOptions,
    ) -> Laid {
        let sprites = HudSprites::with(7, |_| SpriteInfo {
            uv: [0.0, 0.0, 1.0, 1.0],
            width: 16,
            height: 16,
            scaling: GuiScaling::Stretch,
        });
        let mut layout = HudLayout::new();
        let view = HudView {
            hud,
            partial: 0.0,
            width: 427,
            height: 240,
            millis: 0,
            now: Instant::now(),
            options,
            chat: Some(input),
            extras: None,
        };
        layout.build(
            &sprites,
            &font(),
            &(),
            &view,
            &mut HudHealth::default(),
            memory,
        );
        Laid {
            layout,
            names: vec![String::new()],
        }
    }

    /// `n` messages `m0` to `m{n-1}`, long faded, the newest first.
    fn many(n: usize) -> HudRecord {
        use ruthenium_sim::hud_text::HudTextState;
        let mut state = HudTextState::default();
        for i in 0..n {
            state.system_message(0, Tag::String(format!("m{i}")));
        }
        let mut texts = HudTexts::default();
        state.fill(
            &mut texts,
            0,
            "",
            false,
            false,
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        HudRecord {
            ticks: 1000,
            texts,
            ..HudRecord::default()
        }
    }

    #[test]
    fn the_suggestions_list_is_drawn_over_the_edit_box_where_vanillas_is() {
        use super::super::{SuggestDraw, SuggestListDraw};
        let hud = many(0);
        let mut input = ChatInput {
            text: "/ti".into(),
            caret: 3,
            anchor: 3,
            suggestion: Some("ck".into()),
            suggest: SuggestDraw {
                list: Some(SuggestListDraw {
                    texts: ["tick", "time", "title"].map(String::from).into(),
                    offset: 0,
                    current: 1,
                    range_start: 1,
                    tooltip: None,
                }),
                ..SuggestDraw::default()
            },
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        // From under the slash (`getScreenX(1)`), one less; three lines of twelve, three
        // above the box's line; as wide as the widest and one.
        assert_eq!(
            l.layout.chat_shown.as_ref().unwrap().suggest_list,
            Some([9, 189, 31, 36])
        );
        let over = l.over();
        for i in 0..3 {
            assert!(over.contains(&(String::new(), [9, 189 + 12 * i, 31, 12], SUGGEST_GROUND)));
        }
        let texts = l.texts();
        assert!(texts.contains(&("tick".into(), [10, 191], 1, SUGGEST_OTHER)));
        assert!(texts.contains(&("time".into(), [10, 203], 1, SUGGEST_SELECTED)));
        assert!(texts.contains(&("title".into(), [10, 215], 1, SUGGEST_OTHER)));
        // The grey rest after the caret at the end, one to the left of it.
        assert!(texts.contains(&("ck".into(), [22, 228], 1, SUGGEST_GHOST)));
        // Twelve, scrolled: the dotted edges above and below, the lines from the offset.
        let all = (0..12).map(|i| format!("s{i}")).collect();
        input.suggest.list = Some(SuggestListDraw {
            texts: all,
            offset: 1,
            current: 1,
            range_start: 1,
            tooltip: None,
        });
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let [x, y, w, h] = l.layout.chat_shown.as_ref().unwrap().suggest_list.unwrap();
        assert_eq!((x, y, w, h), (9, 105, 19, 120));
        let over = l.over();
        assert!(over.contains(&(String::new(), [9, 104, 19, 1], SUGGEST_GROUND)));
        assert!(over.contains(&(String::new(), [9, 104, 1, 1], WHITE)));
        assert!(over.contains(&(String::new(), [11, 225, 1, 1], WHITE)));
        let texts = l.texts();
        assert!(texts.contains(&("s1".into(), [10, 107], 1, SUGGEST_SELECTED)));
        assert!(!texts.iter().any(|t| t.0 == "s0" || t.0 == "s11"));
        // Near the right edge it is pulled in, to end where the box does.
        input.text = format!("/{}", "x".repeat(68));
        input.caret = input.text.len();
        input.suggest.list = Some(SuggestListDraw {
            texts: ["abcdefghij".into()].into(),
            range_start: input.text.len(),
            ..SuggestListDraw::default()
        });
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let [x, ..] = l.layout.chat_shown.as_ref().unwrap().suggest_list.unwrap();
        assert_eq!(x, 4 + 423 - 60 - 1);
    }

    /// The box is as wide as the widest of the whole list, in view or not, measured once
    /// a list: never another list's width, nor another font's.
    #[test]
    fn a_suggestions_list_is_measured_once_and_the_next_one_anew() {
        let mut m = HudMemory::default();
        let list = |n: usize| -> Arc<[String]> {
            let long = "a".repeat(n);
            (0..12).map(|_| "b".into()).chain([long]).collect()
        };
        let texts = list(5);
        assert_eq!(m.widest(&texts, &font()), 30);
        let wide = |c| {
            let glyph = Glyph {
                advance: 7.0,
                ..Glyph::MISSING
            };
            (c, glyph)
        };
        let other = Font::of_glyphs(['a', 'b'].map(wide));
        assert_eq!(m.widest(&texts, &other), 30, "not measured again");
        m.forget_lines();
        assert_eq!(m.widest(&texts, &other), 35);
        // (The list before is held, so the next cannot be where it was.)
        drop(texts);
        for n in 6..20 {
            assert_eq!(m.widest(&list(n), &font()), 6 * n as i32);
        }
        assert_eq!(m.widest(&[].into(), &font()), 0);
    }

    #[test]
    fn the_usage_lines_go_above_the_edit_box_from_their_argument() {
        use super::super::SuggestDraw;
        let hud = many(0);
        let input = ChatInput {
            text: "/tp ".into(),
            caret: 4,
            anchor: 4,
            suggest: SuggestDraw {
                list: None,
                usage: vec![text("<location>"), text("<targets>")],
                usage_at: Some(4),
            },
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert_eq!(l.layout.chat_shown.as_ref().unwrap().suggest_list, None);
        // At `getScreenX(4)`: the box's 4 and "/tp " (6 * 3 + 4); 27 and then 12 a line up.
        let texts = l.texts();
        assert!(texts.contains(&("<location>".into(), [26, 215], 1, WHITE)));
        assert!(texts.contains(&("<targets>".into(), [26, 203], 1, WHITE)));
        let over = l.over();
        assert!(over.contains(&(String::new(), [25, 213, 62, 12], SUGGEST_GROUND)));
        assert!(over.contains(&(String::new(), [25, 201, 62, 12], SUGGEST_GROUND)));
    }

    #[test]
    fn the_chat_screen_shows_twenty_lines_at_full_strength_scrolled() {
        let hud = many(25);
        // Not typed in, faded long ago: nothing.
        assert!(
            lay_with(&hud, 0.0, Instant::now(), &mut HudMemory::default())
                .texts()
                .is_empty()
        );
        let input = ChatInput::default();
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let lines: Vec<_> = l
            .texts()
            .into_iter()
            .filter(|t| t.0.starts_with('m'))
            .collect();
        assert_eq!(lines.len(), 20);
        // The highest first; the newest lowest, at the chat's bottom less 8.
        assert_eq!(lines[0], ("m5".into(), [4, 21], 1, WHITE));
        assert_eq!(lines[19], ("m24".into(), [4, 192], 1, WHITE));
        assert_eq!(l.layout.chat_shown.as_ref().unwrap().lines, 25);
        // Each line's ground, the edit box's ground, and the scroll bar's two parts.
        let over = l.over();
        assert!(over.contains(&(String::new(), [2, 226, 423, 12], 0x8000_0000)));
        assert!(over.contains(&(String::new(), [0, 191, 332, 9], 0x7F00_0000)));
        // (Its `y` is the scroll's share less the chat's bottom: from 200 up, 180 * 180 / 225
        // long.)
        assert!(over.contains(&(String::new(), [328, 56, 2, 144], 96 << 24 | 0x33_33AA)));
        assert!(over.contains(&(String::new(), [329, 56, 1, 144], 96 << 24 | 0xCC_CCCC)));

        // Scrolled up three, and too far.
        let up = |scroll| {
            let input = ChatInput {
                scroll,
                ..ChatInput::default()
            };
            let l = lay_typing(&hud, &input, &mut HudMemory::default());
            l.texts()
                .into_iter()
                .rfind(|t| t.0.starts_with('m'))
                .unwrap()
                .0
        };
        assert_eq!(up(3), "m21");
        assert_eq!(up(100), "m19");
        assert_eq!(up(-4), "m24");
        // Two lines since the newest it was scrolled at: up two more, and the bar red.
        let input = ChatInput {
            scroll: 1,
            newest: Some(hud.texts.chat[2].clone()),
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let last = l
            .texts()
            .into_iter()
            .rfind(|t| t.0.starts_with('m'))
            .unwrap();
        assert_eq!(last.0, "m21");
        assert_eq!(l.layout.chat_shown.as_ref().unwrap().added, 2);
        assert!(l.over().iter().any(|q| q.2 == 96 << 24 | 0xCC_3333));
        // At the bottom it stays there.
        let input = ChatInput {
            newest: Some(hud.texts.chat[2].clone()),
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let last = l
            .texts()
            .into_iter()
            .rfind(|t| t.0.starts_with('m'))
            .unwrap();
        assert_eq!(last.0, "m24");
    }

    #[test]
    fn a_draft_shows_grey_and_slanted_but_its_caret_does_not() {
        let hud = HudRecord::default();
        let input = ChatInput {
            text: "hello".into(),
            caret: 2,
            anchor: 2,
            caret_on: true,
            draft: true,
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        // In the same places as plain text, each half grey and slanted over the box's
        // colour (the style's colour wins, with the box's alpha).
        let texts = l.layout.texts();
        assert_eq!(
            l.texts(),
            [
                ("he".into(), [4, 228], 1, CHAT_INPUT_TEXT),
                ("llo".into(), [16, 228], 1, CHAT_INPUT_TEXT)
            ]
        );
        for t in texts {
            let line = t.line.as_ref().unwrap();
            assert!(t.shadow);
            assert!(
                line.chars
                    .iter()
                    .all(|(_, s)| s.italic && s.color == Some(0xAA_AAAA) && !s.bold)
            );
        }
        // The bar between stays the box's colour.
        assert!(
            l.over()
                .contains(&(String::new(), [16, 227, 1, 10], CHAT_INPUT_TEXT))
        );
        // At the end, the `_` is upright and plain.
        let input = ChatInput {
            caret: 5,
            anchor: 5,
            ..input
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let caret = &l.layout.texts()[1];
        assert_eq!((caret.text.as_str(), caret.line.is_none()), ("_", true));
        // Not a draft: plain text, as before.
        let input = ChatInput {
            draft: false,
            ..input
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert!(l.layout.texts().iter().all(|t| t.line.is_none()));
    }

    #[test]
    fn the_edit_box_shows_the_text_the_caret_and_the_selection() {
        let hud = HudRecord::default();
        let typed = |text: &str, caret, anchor, caret_on, memory: &mut HudMemory| {
            let input = ChatInput {
                text: text.into(),
                caret,
                anchor,
                caret_on,
                ..ChatInput::default()
            };
            let l = lay_typing(&hud, &input, memory);
            (l.texts(), l.over())
        };
        const T: u32 = 0xFFE0_E0E0;
        let m = &mut HudMemory::default();
        // At the end: the text and `_` after it, when the caret blinks on.
        let (texts, _) = typed("hello", 5, 5, true, m);
        assert_eq!(
            texts,
            [
                ("hello".into(), [4, 228], 1, T),
                ("_".into(), [35, 228], 1, T)
            ]
        );
        let (texts, _) = typed("hello", 5, 5, false, m);
        assert_eq!(texts, [("hello".into(), [4, 228], 1, T)]);
        // Inside: the text in two, a bar between, and the selection back to the start.
        let (texts, over) = typed("hello", 2, 0, true, m);
        assert_eq!(
            texts,
            [
                ("he".into(), [4, 228], 1, T),
                ("llo".into(), [16, 228], 1, T)
            ]
        );
        assert!(over.contains(&(String::new(), [16, 227, 1, 10], T)));
        assert!(over.contains(&(String::new(), [3, 227, 13, 11], 0x8000_00FF)));
        // Longer than the box: shown from where the caret's end fits.
        let long = "a".repeat(100);
        let (texts, _) = typed(&long, 100, 100, true, m);
        assert_eq!(texts[0], ("a".repeat(70), [4, 228], 1, T));
        assert_eq!(texts[1], ("_".into(), [425, 228], 1, T));
        // Home: back to its start.
        let (texts, _) = typed(&long, 0, 0, false, m);
        assert_eq!(texts[0], ("a".repeat(70), [4, 228], 1, T));
        let (texts, _) = typed(&long, 99, 99, false, m);
        assert_eq!(texts, [("a".repeat(70), [4, 228], 1, T)]);
        let (texts, _) = typed(&long, 100, 100, false, m);
        assert_eq!(texts, [("a".repeat(70), [4, 228], 1, T)]);
    }

    fn lay(texts: HudTexts) -> Laid {
        lay_at(texts, 0.0)
    }

    fn lay_at(texts: HudTexts, partial: f32) -> Laid {
        let hud = HudRecord {
            texts,
            ..HudRecord::default()
        };
        lay_with(&hud, partial, Instant::now(), &mut HudMemory::default())
    }

    const CLEAR: u32 = 0xFF_FFFF;

    #[test]
    fn the_selected_items_name_stands_over_the_bars_and_fades() {
        let named = |left, survival, spectator| {
            let hud = HudRecord {
                survival,
                spectator,
                health: 20.0,
                texts: HudTexts {
                    selected: Some((text("Sword"), left)),
                    ..HudTexts::default()
                },
                ..HudRecord::default()
            };
            let l = lay_with(&hud, 0.5, Instant::now(), &mut HudMemory::default());
            l.texts()
        };
        // 30 wide, in the middle of 427.
        assert_eq!(
            named(40, true, false),
            [("Sword".into(), [198, 181], 1, WHITE)]
        );
        assert_eq!(named(40, false, false)[0].1, [198, 195]);
        // In its last ten ticks it fades, in whole ticks.
        assert_eq!(named(10, true, false)[0].3, WHITE);
        assert_eq!(named(5, true, false)[0].3, 128 << 24 | CLEAR);
        assert_eq!(named(1, true, false)[0].3, 25 << 24 | CLEAR);
        assert!(named(40, false, true).is_empty());
    }

    #[test]
    fn the_message_over_the_hotbar_fades_in_its_last_second() {
        let at = |time, partial, animated| {
            lay_at(
                HudTexts {
                    overlay: Some(Overlay {
                        text: text("abc"),
                        time,
                        animated,
                    }),
                    ..HudTexts::default()
                },
                partial,
            )
            .texts()
        };
        // 18 wide, and its middle 68 over the bottom.
        assert_eq!(
            at(60, 0.0, false),
            [("abc".into(), [213 - 9, 168], 1, WHITE)]
        );
        assert_eq!(at(10, 0.5, false)[0].3, 121 << 24 | CLEAR);
        assert!(at(1, 1.0, false).is_empty());
        // The rainbow: a fifth of the way round is between yellow and green.
        assert_eq!(
            at(10, 0.0, true)[0].3,
            127 << 24 | hsv_to_rgb(0.2, 0.7, 0.6)
        );
        assert_eq!(hsv_to_rgb(0.2, 0.7, 0.6), 0x83_992D);
    }

    fn title(time: i32, partial: f32) -> Vec<(String, [i32; 2], i32, u32)> {
        lay_at(
            HudTexts {
                title: Some(Title {
                    title: text("Hello"),
                    subtitle: Some(text("abc")),
                    time,
                    fade_in: 10,
                    stay: 70,
                    fade_out: 20,
                }),
                ..HudTexts::default()
            },
            partial,
        )
        .texts()
    }

    #[test]
    fn titles_are_large_and_fade_in_and_out() {
        // Four and two times as large, about the middle: (213, 120).
        assert_eq!(
            title(50, 0.0),
            [
                ("Hello".into(), [213 - 60, 120 - 40], 4, WHITE),
                ("abc".into(), [213 - 18, 120 + 10], 2, WHITE),
            ]
        );
        let alpha = |time, partial| title(time, partial).first().map(|t| t.3 >> 24);
        assert_eq!(alpha(100, 0.0), None);
        assert_eq!(alpha(100, 0.5), Some(12));
        assert_eq!(alpha(95, 0.0), Some(127));
        assert_eq!(alpha(91, 0.5), Some(242));
        assert_eq!(alpha(90, 0.0), Some(255));
        assert_eq!([alpha(21, 0.9), alpha(20, 0.0)], [Some(255); 2]);
        assert_eq!(alpha(10, 0.5), Some(121));
        assert_eq!(alpha(1, 1.0), None);
        // Without a subtitle there is the title alone, and nothing without one that shows.
        assert!(lay(HudTexts::default()).texts().is_empty());
    }

    fn chat_of(messages: &[(&str, i32)], ticks: i32) -> Laid {
        chat_with(messages, ticks, crate::hud::ChatOptions::default())
    }

    /// The chat of `chat_of` under these chat options.
    fn chat_with(messages: &[(&str, i32)], ticks: i32, chat: crate::hud::ChatOptions) -> Laid {
        use ruthenium_sim::hud_text::HudTextState;
        let mut state = HudTextState::default();
        for (says, added) in messages {
            state.system_message(*added, Tag::String((*says).to_owned()));
        }
        let mut texts = HudTexts::default();
        state.fill(
            &mut texts,
            0,
            "",
            false,
            false,
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        let hud = HudRecord {
            ticks,
            texts,
            ..HudRecord::default()
        };
        let options = HudOptions {
            chat,
            ..HudOptions::default()
        };
        lay_with_options(
            &hud,
            0.0,
            Instant::now(),
            &mut HudMemory::default(),
            options,
        )
    }

    /// The chat options (`ChatComponent.extractRenderState` and its getters): how many
    /// lines, how far apart, how wide, how strong and how large.
    #[test]
    fn the_chat_follows_its_options() {
        use crate::hud::ChatOptions;
        let long = "x".repeat(60);
        let many: Vec<(&str, i32)> = (0..30).map(|_| ("line", 0)).collect();
        let d = ChatOptions::default();
        assert_eq!((d.lines_per_page(false), d.lines_per_page(true)), (10, 20));
        // Unfocused Height to the full 180 units: twenty lines.
        let tall = ChatOptions {
            height_unfocused: 1.0,
            ..d
        };
        assert_eq!(chat_with(&many, 0, tall).texts().len(), 20);
        // Line Spacing all the way: 18 units a line, the words 12 over its bottom, and 5
        // of them in the 90 units.
        let spaced = ChatOptions {
            line_spacing: 1.0,
            ..d
        };
        let l = chat_with(&many, 0, spaced);
        let ys: Vec<i32> = l.texts().iter().map(|t| t.1[1]).collect();
        assert_eq!(ys, [116, 134, 152, 170, 188]);
        assert_eq!(l.over()[4], (String::new(), [0, 182, 332, 18], 127 << 24));
        // Opacities: the words at least a tenth (25 of 255), the ground none.
        let faint = ChatOptions {
            opacity: 0.0,
            background: 0.0,
            ..d
        };
        let l = chat_with(&[("hi", 0)], 0, faint);
        assert_eq!(l.texts()[0].3, 25 << 24 | 0xFF_FFFF);
        assert_eq!(l.over()[0].2, 0);
        // Width at nothing: 40 units, the long line broken to fit.
        let narrow = ChatOptions { width: 0.0, ..d };
        let l = chat_with(&[(&long, 0)], 0, narrow);
        assert!(l.texts().len() > 1, "{:?}", l.texts());
        assert_eq!(l.over()[0].1[2], 52);
        // Half size: the bottom at 400 of its units, drawn at half; twice as wide in them.
        let half = ChatOptions { scale: 0.5, ..d };
        let l = chat_with(&[(&long, 0)], 0, half);
        let t = &l.layout.texts()[0];
        assert_eq!((t.x, t.y, t.scale), (2.0, 196.0, 0.5));
        assert_eq!(l.texts().len(), 1, "the line is not broken");
        // (From 195.5 to 200: whole units as the helper cuts them.)
        assert_eq!(l.over()[0].1, [0, 195, 326, 5]);
        assert_eq!(l.layout.over.quads()[0].rect, [0.0, 195.5, 326.0, 200.0]);
        // At no size at all nothing is drawn.
        let none = ChatOptions { scale: 0.0, ..d };
        let l = chat_with(&[("hi", 0)], 0, none);
        assert!(l.texts().is_empty() && l.over().is_empty());
    }

    #[test]
    fn the_chat_stands_over_its_ground_and_fades_after_nine_seconds() {
        let l = chat_of(&[("first", 0), ("second", 10)], 10);
        assert_eq!(
            l.texts(),
            [
                ("first".into(), [4, 183], 1, WHITE),
                ("second".into(), [4, 192], 1, WHITE)
            ]
        );
        assert!(l.layout.texts().iter().all(|t| t.shadow));
        let half = 127 << 24;
        let grey = 0xFFD0_D0D0;
        assert_eq!(
            l.over(),
            [
                (String::new(), [0, 182, 332, 9], half),
                (String::new(), [0, 191, 332, 9], half),
                (String::new(), [0, 182, 2, 9], grey),
                (String::new(), [0, 191, 2, 9], grey),
            ]
        );
        // All the ground is under all the words.
        assert!(l.layout.texts().iter().all(|t| t.at >= 2));
        // At 190 ticks it is half way out: a quarter of it is left.
        let l = chat_of(&[("old", 0)], 190);
        assert_eq!(l.texts()[0].3, 63 << 24 | CLEAR);
        let colours: Vec<u32> = l.over().iter().map(|q| q.2).collect();
        assert_eq!(colours, [31 << 24, 63 << 24 | 0xD0_D0D0]);
        assert_eq!(chat_of(&[("old", 0)], 180).texts()[0].3, WHITE);
        assert!(chat_of(&[("old", 0)], 200).texts().is_empty());
        assert!(chat_of(&[("old", 0)], 200).over().is_empty());
        // What is left of it at the very end is not seen.
        assert!(chat_of(&[("old", 0)], 199).texts().is_empty());
        // The newer ones show below it all the same.
        assert_eq!(chat_of(&[("old", 0), ("new", 150)], 250).texts().len(), 1);
    }

    #[test]
    fn the_chat_shows_ten_lines_the_newest_lowest() {
        let long = "x".repeat(60);
        let many: Vec<(&str, i32)> = (0..4).flat_map(|_| [("top", 0), (&*long, 0)]).collect();
        // Four times a line and two: the two lowest of the last, and so on.
        let l = chat_of(&many, 0);
        let texts = l.texts();
        assert_eq!(texts.len(), 10);
        assert_eq!(texts[9].0, format!(" {}", "x".repeat(60 - 53)));
        assert_eq!(texts[8].0, "x".repeat(53));
        assert_eq!((texts[7].0.as_str(), texts[0].0.len()), ("top", 8));
        assert_eq!((texts[0].1, texts[9].1), ([4, 111], [4, 192]));
    }

    #[test]
    fn a_changed_message_leaves_room_for_its_icon() {
        use ruthenium_sim::hud_text::{ChatMessage, ChatTag};
        let lines = |tag| {
            let message = ChatMessage::secure_tagged(0, text(&"x".repeat(52)), tag);
            let hud = HudRecord {
                texts: HudTexts {
                    chat: Arc::new(vec![Arc::new(message)]),
                    ..HudTexts::default()
                },
                ..HudRecord::default()
            };
            let l = lay_with(&hud, 0.0, Instant::now(), &mut HudMemory::default());
            (l.texts().len(), l.over()[l.over().len() - 1].2)
        };
        // Secure: it fits, and nothing is beside it.
        assert_eq!(lines(None), (1, 127 << 24));
        // Changed: less fits, and a dark bar is beside it.
        assert_eq!(lines(Some(ChatTag::modified("y"))), (2, 0xFF60_6060));
    }

    #[test]
    fn a_changed_messages_icon_and_text_show_under_the_pointer() {
        use ruthenium_sim::hud_text::{ChatMessage, ChatTag};
        let message = ChatMessage::secure_tagged(0, text("hello"), Some(ChatTag::modified("hi")));
        let hud = HudRecord {
            ticks: 1000,
            texts: HudTexts {
                chat: Arc::new(vec![Arc::new(message)]),
                ..HudTexts::default()
            },
            ..HudRecord::default()
        };
        let at = |pointer| {
            let input = ChatInput {
                pointer,
                ..ChatInput::default()
            };
            lay_typing(&hud, &input, &mut HudMemory::default())
        };
        let icons = |l: &Laid| -> Vec<[i32; 4]> {
            l.layout
                .over
                .quads()
                .iter()
                .filter(|q| q.texture == 7 && q.rect[2] - q.rect[0] == 9.0)
                .map(|q| q.rect.map(|v| v as i32))
                .collect()
        };
        // The tag's text is the screen's to show: it asks the chat as drawn what is under
        // the pointer ([`ChatHits::hover`]), and the tag's areas come first.
        let tip = |l: &Laid, pointer: Option<(i32, i32)>| {
            let shown = l.layout.chat_shown.as_ref().unwrap();
            match pointer.and_then(|p| shown.hits.hover(p)) {
                Some(super::super::ChatHover::Tip(text)) => {
                    assert_eq!(text, ChatTag::modified("hi").text.as_ref().unwrap());
                    true
                }
                _ => false,
            }
        };
        let away = at(None);
        assert!(icons(&away).is_empty() && !tip(&away, None));
        let [x, y] = away.texts().into_iter().find(|t| t.0 == "hello").unwrap().1;
        // On its words: the icon, 4 after them (five glyphs of 6) and one above.
        let icon = [x + 34, y - 1, x + 43, y + 8];
        let p = Some((x + 2, y + 2));
        let on_words = at(p);
        assert_eq!((icons(&on_words), tip(&on_words, p)), (vec![icon], false));
        // Past them, the icon's place: the icon and the tag's text.
        let p = Some((x + 36, y + 7));
        let on_icon = at(p);
        assert_eq!((icons(&on_icon), tip(&on_icon, p)), (vec![icon], true));
        // On the bar left of the line: the text alone.
        let p = Some((x - 3, y));
        let on_bar = at(p);
        assert_eq!((icons(&on_bar), tip(&on_bar, p)), (vec![], true));
        let p = Some((x + 32, y + 2));
        let between = at(p);
        assert_eq!((icons(&between), tip(&between, p)), (vec![], false));
    }

    #[test]
    fn boss_bars_stand_under_their_names_from_the_top() {
        let bar = |id, name: &str, progress, color, overlay| {
            BossBar::new(id, text(name), progress, color, overlay)
        };
        let bosses = vec![bar(1, "abc", 0.5, 2, 0), bar(2, "", 0.0, 6, 4)];
        let l = lay(HudTexts {
            bosses: Arc::new(bosses),
            ..HudTexts::default()
        });
        assert_eq!(
            l.over(),
            [
                ("boss_bar/red_background".into(), [122, 12, 182, 5], WHITE),
                ("boss_bar/red_progress".into(), [122, 12, 91, 5], WHITE),
                ("boss_bar/white_background".into(), [122, 31, 182, 5], WHITE),
                (
                    "boss_bar/notched_20_background".into(),
                    [122, 31, 182, 5],
                    WHITE
                ),
            ]
        );
        assert_eq!(l.texts(), [("abc".into(), [213 - 9, 3], 1, WHITE)]);
        // The least that is left shows, and all of it all.
        let full = |progress| {
            let l = lay(HudTexts {
                bosses: Arc::new(vec![bar(1, "", progress, 0, 1)]),
                ..HudTexts::default()
            });
            let widths: Vec<i32> = l.over().iter().map(|q| q.1[2]).collect();
            widths
        };
        assert_eq!(full(0.0), [182, 182]);
        assert_eq!(full(0.001), [182, 182, 1, 1]);
        assert_eq!(full(1.0), [182, 182, 182, 182]);
        // A bar is drawn otherwise when `boss_width` changes and only then: whoever keeps
        // the HUD from frame to frame goes by it.
        let drawn = |thousandths: u16| {
            let bosses = Arc::new(vec![bar(1, "", f32::from(thousandths) / 1000.0, 0, 1)]);
            let width = boss_width(&bosses[0], Instant::now());
            let l = lay(HudTexts {
                bosses,
                ..HudTexts::default()
            });
            (width, l.layout.over.quads().to_vec())
        };
        let mut before = drawn(0);
        for thousandths in 1..=1000 {
            let after = drawn(thousandths);
            assert_eq!(before.0 == after.0, before.1 == after.1, "{thousandths}");
            before = after;
        }
        // A third of the height is the most they take: 80 of 240.
        let many = (0..9).map(|i| bar(i, "n", 0.0, 0, 0)).collect();
        let l = lay(HudTexts {
            bosses: Arc::new(many),
            ..HudTexts::default()
        });
        assert_eq!(l.texts().len(), 4);
    }

    #[test]
    fn the_sidebar_is_as_wide_as_its_widest_line() {
        let line = |name: &str, score: &str| (text(name), text(score));
        let l = lay(HudTexts {
            sidebar: Some(Arc::new(Sidebar {
                title: text("Top"),
                lines: vec![line("abcd", "12"), line("x", ""), line("y", "7")],
                numbers: u16::MAX,
            })),
            ..HudTexts::default()
        });
        // "abcd", ": " and "12": 24 + 10 + 12.
        let (left, right) = (427 - 46 - 3, 426);
        let bottom = 120 + 27 / 3;
        assert_eq!(
            l.over(),
            [
                (
                    String::new(),
                    [left - 2, bottom - 37, right - left + 2, 9],
                    102 << 24
                ),
                (
                    String::new(),
                    [left - 2, bottom - 28, right - left + 2, 28],
                    76 << 24
                ),
            ]
        );
        assert_eq!(
            l.texts(),
            [
                ("Top".into(), [left + 23 - 9, bottom - 36], 1, WHITE),
                ("abcd".into(), [left, bottom - 27], 1, WHITE),
                ("12".into(), [right - 12, bottom - 27], 1, WHITE),
                ("x".into(), [left, bottom - 18], 1, WHITE),
                ("y".into(), [left, bottom - 9], 1, WHITE),
                ("7".into(), [right - 6, bottom - 9], 1, WHITE),
            ]
        );
        assert!(l.layout.texts().iter().all(|t| !t.shadow));
        // A line without a score has no room for one.
        let l = lay(HudTexts {
            sidebar: Some(Arc::new(Sidebar {
                title: text("T"),
                lines: vec![line("widest", ""), line("a", "1")],
                numbers: u16::MAX,
            })),
            ..HudTexts::default()
        });
        assert_eq!(l.texts()[1].1[0], 427 - 36 - 3);
        // A title wider than its lines.
        let l = lay(HudTexts {
            sidebar: Some(Arc::new(Sidebar {
                title: text("A wide title"),
                lines: vec![line("a", "1")],
                numbers: u16::MAX,
            })),
            ..HudTexts::default()
        });
        assert_eq!(l.texts()[1].1[0], 427 - 68 - 3);
    }

    fn player(id: u128, name: &str, latency: i32) -> ListedPlayer {
        ListedPlayer {
            id,
            name: text(name),
            spectator: false,
            latency,
            score: None,
            skin: Arc::new(SkinSource::Player { id, textures: None }),
            show_hat: true,
            flipped: false,
        }
    }

    fn list(players: Vec<ListedPlayer>, scores: ListScores) -> PlayerList {
        PlayerList {
            header: None,
            footer: None,
            players,
            scores,
            faces: false,
        }
    }

    fn lay_list(list: PlayerList) -> Laid {
        lay(HudTexts {
            players: Some(Arc::new(list)),
            ..HudTexts::default()
        })
    }

    #[test]
    fn the_player_list_has_a_row_for_each_player() {
        let mut spectator = player(2, "bb", 2000);
        spectator.spectator = true;
        let l = lay_list(list(
            vec![player(1, "aaaa", 20), spectator],
            ListScores::None,
        ));
        // 24 and 13 wide, about the middle.
        let left = 213 - 37 / 2;
        assert_eq!(
            l.over(),
            [
                (String::new(), [213 - 18 - 1, 9, 38, 19], LIST_GROUND),
                (String::new(), [left, 10, 37, 8], LIST_SLOT),
                ("icon/ping_5".into(), [left + 26, 10, 10, 8], WHITE),
                (String::new(), [left, 19, 37, 8], LIST_SLOT),
                ("icon/ping_1".into(), [left + 26, 19, 10, 8], WHITE),
            ]
        );
        assert_eq!(
            l.texts(),
            [
                ("aaaa".into(), [left, 10], 1, WHITE),
                ("bb".into(), [left, 19], 1, LIST_SPECTATOR),
            ]
        );
        let ping = |latency| {
            let l = lay_list(list(vec![player(1, "a", latency)], ListScores::None));
            l.over()[2].0.clone()
        };
        let pings = [-1, 0, 149, 150, 299, 300, 599, 600, 999, 1000].map(ping);
        let want = ["unknown", "5", "5", "4", "4", "3", "3", "2", "2", "1"];
        assert_eq!(pings.to_vec(), want.map(|n| format!("icon/ping_{n}")));
        // Nobody: the ground of no rows.
        assert_eq!(lay_list(list(Vec::new(), ListScores::None)).over().len(), 1);
    }

    #[test]
    fn the_player_list_stands_between_its_header_and_its_footer() {
        let l = lay_list(PlayerList {
            header: Some(text("The header\nb")),
            footer: Some(text("foot")),
            ..list(vec![player(1, "a", 0)], ListScores::None)
        });
        // The header's 58 wide; the names' ground is as wide as it.
        let sides = [213 - 29 - 1, 60];
        let grounds: Vec<[i32; 4]> = l
            .over()
            .iter()
            .filter(|q| q.2 == LIST_GROUND)
            .map(|q| q.1)
            .collect();
        assert_eq!(
            grounds,
            [
                [sides[0], 9, sides[1], 19],
                [sides[0], 28, sides[1], 10],
                [sides[0], 38, sides[1], 10],
            ]
        );
        let texts = l.texts();
        assert_eq!(texts[0], ("The header".into(), [213 - 29, 10], 1, WHITE));
        assert_eq!(texts[1], ("b".into(), [210, 19], 1, WHITE));
        assert_eq!(texts[2].1[1], 29);
        assert_eq!(texts[3], ("foot".into(), [213 - 12, 39], 1, WHITE));
    }

    #[test]
    fn more_than_twenty_players_stand_in_columns() {
        let many = |n: u128| -> Vec<ListedPlayer> { (0..n).map(|i| player(i, "abc", 0)).collect() };
        let l = lay_list(list(many(45), ListScores::None));
        // Three columns of fifteen, 31 wide each and five apart.
        let first = 213 - (31 * 3 + 10) / 2;
        let texts = l.texts();
        assert_eq!((texts[14].1, texts[15].1), ([first, 136], [first + 36, 10]));
        assert_eq!(texts[44].1, [first + 72, 136]);
        // No wider than the GUI less fifty.
        let wide = (0..80).map(|i| player(i, "a_very_long_name", 0)).collect();
        let l = lay_list(list(wide, ListScores::None));
        let slot = (427 - 50) / 4;
        assert_eq!(l.over()[1].1[2], slot);
        assert_eq!(l.texts()[20].1[0] - l.texts()[0].1[0], slot + 5);
    }

    #[test]
    fn faces_stand_before_the_names() {
        let mut upside_down = player(7, "ab", 0);
        (upside_down.flipped, upside_down.show_hat) = (true, false);
        let l = lay_list(PlayerList {
            faces: true,
            ..list(vec![upside_down], ListScores::None)
        });
        let left = 213 - (9 + 12 + 13) / 2;
        let face = &l.layout.faces[0];
        assert_eq!(
            (face.x, face.y, face.size, face.flipped, face.hat),
            (left as f32, 10.0, 8.0, true, false)
        );
        // Over the ground and the row, under the bars.
        assert_eq!(face.at, 2);
        assert_eq!(l.texts()[0].1, [left + 9, 10]);
        assert_eq!(l.over()[2].1[0], left + 34 - 11);
        assert!(lay(HudTexts::default()).layout.faces.is_empty());
    }

    fn scored(id: u128, name: &str, score: i32) -> ListedPlayer {
        ListedPlayer {
            score: Some((score, text(&score.to_string()))),
            ..player(id, name, 0)
        }
    }

    #[test]
    fn scores_stand_to_the_right_of_the_names() {
        let mut watching = scored(3, "c", 5);
        watching.spectator = true;
        let l = lay_list(list(
            vec![scored(1, "abc", 120), player(2, "b", 0), watching],
            ListScores::Numbers,
        ));
        // A space and "120": 22.
        let left = 213 - (18 + 22 + 13) / 2;
        let texts = l.texts();
        assert_eq!(
            texts[1],
            ("120".into(), [left + 18 + 1 + 22 - 18, 10], 1, WHITE)
        );
        assert_eq!(texts.len(), 4);
    }

    fn hearts_of(l: &Laid) -> Vec<(String, i32)> {
        l.over()
            .iter()
            .filter(|q| q.0.starts_with("hud/heart"))
            .map(|q| (q.0.trim_start_matches("hud/heart/").to_owned(), q.1[0]))
            .collect()
    }

    #[test]
    fn scores_can_be_hearts() {
        let l = lay_list(list(vec![scored(1, "abc", 5)], ListScores::Hearts));
        let left = 213 - (18 + 90 + 13) / 2 + 18 + 1;
        // Seven empty ones, then two whole and a half, eight apart (86 for ten).
        let hearts = hearts_of(&l);
        assert_eq!(hearts[0], ("container".into(), left + 24));
        assert_eq!(hearts[6], ("container".into(), left + 72));
        assert_eq!(
            hearts[7..],
            [
                ("container".into(), left),
                ("full".into(), left),
                ("container".into(), left + 8),
                ("full".into(), left + 8),
                ("container".into(), left + 16),
                ("half".into(), left + 16),
            ]
        );
        // What is over ten is golden.
        let l = lay_list(list(vec![scored(1, "abc", 23)], ListScores::Hearts));
        let last = hearts_of(&l);
        assert_eq!(last[last.len() - 1].0, "absorbing_half_blinking");
        assert_eq!(last[last.len() - 3].0, "absorbing_full_blinking");
        // Too many for their room are a number, from red to green.
        let l = lay_list(list(vec![scored(1, "abc", 60)], ListScores::Hearts));
        assert!(hearts_of(&l).is_empty());
        let t = l.texts()[1].clone();
        assert_eq!((t.0.as_str(), t.3), ("30.0 hp", 0xFF00_FF00));
        assert_eq!(t.1[0], (left + left + 90 - 40) / 2);
        // Nothing at all without a heart.
        let l = lay_list(list(vec![scored(1, "abc", 0)], ListScores::Hearts));
        assert!(hearts_of(&l).is_empty());
        let spectator = ListedPlayer {
            spectator: true,
            ..scored(1, "abc", 5)
        };
        let l = lay_list(list(vec![spectator], ListScores::Hearts));
        assert!(hearts_of(&l).is_empty());
    }

    #[test]
    fn the_lists_hearts_blink_when_they_change() {
        let mut memory = HudMemory::default();
        let mut at = |score, ticks, shown: bool| {
            let players = list(vec![scored(1, "abc", score)], ListScores::Hearts);
            let hud = HudRecord {
                ticks,
                texts: HudTexts {
                    players: shown.then(|| Arc::new(players)),
                    ..HudTexts::default()
                },
                ..HudRecord::default()
            };
            hearts_of(&lay_with(&hud, 0.0, Instant::now(), &mut memory))
        };
        let blinking = |h: &[(String, i32)]| h.iter().any(|(n, _)| n == "container_blinking");
        assert!(!blinking(&at(20, 100, true)));
        at(10, 101, true);
        let lost = at(10, 104, true);
        let lost = lost.iter().filter(|(n, _)| n == "full_blinking").count();
        assert_eq!(lost, 10);
        // Less: it blinks for 20 ticks, three of six on, and shows what was lost.
        let pattern: String = (101..122)
            .map(|t| if blinking(&at(10, t, true)) { '1' } else { '0' })
            .collect();
        assert_eq!(pattern, "000111000111000111000");
        // A second later what was lost is forgotten; more blinks for ten ticks only.
        assert!(
            !at(10, 130, true)
                .iter()
                .any(|(n, _)| n.contains("blinking"))
        );
        // Shown by what it blinks with when it changes again.
        at(9, 131, true);
        let blink = at(9, 134, true);
        let lost = blink.iter().filter(|(n, _)| n == "full_blinking").count();
        assert_eq!(lost, 5);
        assert!(!blinking(&at(9, 160, true)));
        at(14, 140, true);
        assert!((140..150).any(|t| blinking(&at(14, t, true))));
        assert!((150..170).all(|t| !blinking(&at(14, t, true))));
        // Hidden and shown again, it begins anew.
        at(14, 171, false);
        assert!((172..190).all(|t| !blinking(&at(2, t, true))));
    }

    #[test]
    fn bars_fill_as_time_goes_by() {
        // The frame's own time counts, not the layout's.
        use ruthenium_protocol::packets::play::BossEvent;
        use ruthenium_sim::hud_text::HudTextState;
        let start = Instant::now();
        let mut state = HudTextState::default();
        let add = BossEvent::Add {
            name: Tag::String("b".into()),
            progress: 0.0,
            color: 0,
            overlay: 0,
            flags: 0,
        };
        state.boss_event(1, add, start);
        state.boss_event(1, BossEvent::Progress(1.0), start);
        let mut hud = HudRecord::default();
        state.fill(
            &mut hud.texts,
            0,
            "",
            false,
            false,
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        let width = |ms| {
            let now = start + Duration::from_millis(ms);
            let l = lay_with(&hud, 0.0, now, &mut HudMemory::default());
            l.over().get(1).map_or(0, |q| q.1[2])
        };
        assert_eq!([width(0), width(50), width(100)], [0, 91, 182]);
    }

    #[test]
    fn a_word_belongs_over_what_was_there_before_it() {
        // The sidebar's ground, the title, the chat's ground: each text between.
        let l = lay(HudTexts {
            sidebar: Some(Arc::new(Sidebar {
                title: text("s"),
                lines: Vec::new(),
                numbers: u16::MAX,
            })),
            overlay: Some(Overlay {
                text: text("o"),
                time: 60,
                animated: false,
            }),
            selected: Some((text("n"), 40)),
            bosses: Arc::new(vec![BossBar::new(1, text("b"), 0.0, 0, 0)]),
            ..HudTexts::default()
        });
        let order: Vec<(String, usize)> = l
            .layout
            .texts()
            .iter()
            .map(|t| (shown(&t.line.as_ref().unwrap().chars), t.at))
            .collect();
        assert_eq!(
            order,
            [
                ("n".into(), 0),
                ("b".into(), 1),
                ("s".into(), 3),
                ("o".into(), 3)
            ]
        );
    }

    /// The HUD of `hud` with modules placing the game's parts as `parts` says, and the
    /// chat screen open over it when there is `input`.
    fn lay_parts(hud: &HudRecord, parts: crate::hud::HudParts, input: Option<&ChatInput>) -> Laid {
        lay_parts_with(hud, parts, input, HudOptions::default())
    }

    /// The same with these options.
    fn lay_parts_with(
        hud: &HudRecord,
        parts: crate::hud::HudParts,
        input: Option<&ChatInput>,
        options: HudOptions,
    ) -> Laid {
        let names = RefCell::new(Vec::new());
        let sprites = HudSprites::with(7, |id| {
            let mut names = names.borrow_mut();
            names.push(id.path().to_owned());
            let n = (names.len() - 1) as f32;
            SpriteInfo {
                uv: [n, 0.0, n + 1.0, 1.0],
                width: 16,
                height: 16,
                scaling: GuiScaling::Stretch,
            }
        });
        let mut extras = crate::hud::HudExtras::new();
        extras.parts = parts;
        let view = HudView {
            hud,
            partial: 0.0,
            width: 427,
            height: 240,
            millis: 0,
            now: Instant::now(),
            options,
            chat: input,
            extras: Some(&extras),
        };
        let mut layout = HudLayout::new();
        let mut memory = HudMemory::default();
        layout.build(
            &sprites,
            &font(),
            &(),
            &view,
            &mut HudHealth::default(),
            &mut memory,
        );
        Laid {
            layout,
            names: names.into_inner(),
        }
    }

    /// Each text's words, place (unrounded) and scale.
    fn placed_texts(l: &Laid) -> Vec<(String, [f32; 2], f32)> {
        l.layout
            .texts()
            .iter()
            .map(|t| {
                let says = t.line.as_ref().map_or(t.text.clone(), |l| shown(&l.chars));
                (says, [t.x, t.y], t.scale)
            })
            .collect()
    }

    /// A record of the chat's messages `says`, the newest last, all come at tick 0 and at
    /// `received`, with repeats stacked.
    fn chat_record(says: &[&str], received: i64) -> HudRecord {
        use ruthenium_sim::hud_text::{ChatKeep, HudTextState};
        let mut state = HudTextState::default();
        state.chat_set_keep(ChatKeep {
            messages: 1000,
            stack: true,
        });
        for s in says {
            state.system_message(0, Tag::String((*s).to_owned()));
        }
        let mut texts = HudTexts::default();
        state.fill(
            &mut texts,
            0,
            "",
            false,
            false,
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        let at = |m: &Arc<ChatMessage>| {
            let mut m = ChatMessage::clone(m);
            m.received = received;
            Arc::new(m)
        };
        texts.chat = Arc::new(texts.chat.iter().map(at).collect());
        HudRecord {
            ticks: 10,
            texts,
            ..HudRecord::default()
        }
    }

    fn chat_part(place: Option<crate::hud::PartPlace>) -> crate::hud::ChatPart {
        crate::hud::ChatPart {
            place,
            stamps: ChatStamps::Off,
            utc_offset: 0,
            background: None,
            lines: 100,
        }
    }

    #[test]
    fn a_part_its_module_leaves_where_it_starts_is_the_games_own() {
        use crate::hud::{BossPart, HudParts, ListPart};
        let mut hud = chat_record(&["first", "second"], 0);
        hud.texts.bosses = Arc::new(vec![BossBar::new(1, text("abc"), 0.5, 2, 0)]);
        hud.texts.players = Some(Arc::new(PlayerList {
            faces: true,
            ..list(vec![player(1, "aaaa", 20)], ListScores::None)
        }));
        hud.texts.sidebar = Some(sidebar_of(&[("abcd", "12"), ("y", "7")]));
        let game = lay_parts(&hud, HudParts::default(), None);
        let unmoved = HudParts {
            chat: Some(chat_part(None)),
            bosses: Some(BossPart { place: None }),
            list: Some(ListPart {
                place: None,
                ping: ListPing::Bars,
                heads: true,
                rows: 20,
            }),
            sidebar: Some(sidebar_part(None)),
            px: 2.0,
            ..HudParts::default()
        };
        let modules = lay_parts(&hud, unmoved, None);
        assert_eq!(placed_texts(&game), placed_texts(&modules));
        assert_eq!(game.over(), modules.over());
        assert_eq!(game.layout.faces, modules.layout.faces);
        // How large each was, for its module: the chat's room for ten lines, the bar
        // with its name, the list from its ground's top.
        let shown = game.layout.parts_shown;
        assert_eq!(shown.chat, Some([332.0, 90.0]));
        assert!(shown.chat_lines);
        assert_eq!(shown.bosses, Some([182.0, 14.0]));
        assert_eq!(shown.list, Some([9.0 + 24.0 + 13.0 + 2.0, 10.0]));
        // The sidebar where it was: "abcd: 12" wide and two units to the left and to the
        // right, its title and two lines high and a unit over.
        let bottom = 120.0 + 6.0;
        assert_eq!(
            shown.sidebar,
            Some([427.0 - 46.0 - 5.0, bottom - 28.0, 50.0, 28.0])
        );
        assert_eq!(modules.layout.parts_shown, shown);
    }

    /// A sidebar titled "Top" with these lines (names and scores), every score a number.
    fn sidebar_of(lines: &[(&str, &str)]) -> Arc<Sidebar> {
        Arc::new(Sidebar {
            title: text("Top"),
            lines: lines.iter().map(|(n, s)| (text(n), text(s))).collect(),
            numbers: u16::MAX,
        })
    }

    fn sidebar_part(place: Option<crate::hud::PartPlace>) -> crate::hud::SidebarPart {
        crate::hud::SidebarPart {
            place,
            numbers: true,
            title: true,
            background: None,
            shadow: false,
        }
    }

    #[test]
    fn a_moved_part_is_the_games_part_where_and_as_large_as_its_module_says() {
        use crate::hud::{BossPart, HudParts, ListPart, PartPlace};
        let mut hud = chat_record(&["first", "second"], 0);
        hud.texts.bosses = Arc::new(vec![BossBar::new(1, text("abc"), 0.5, 2, 0)]);
        hud.texts.players = Some(Arc::new(PlayerList {
            faces: true,
            ..list(vec![player(1, "aaaa", 20)], ListScores::None)
        }));
        // The chat half as large ten units from the top left corner: its room (110 down,
        // 90 high) begins there.
        let chat = PartPlace {
            unit: [0.0, 0.0],
            offset: [10.0, 20.0],
            scale: 0.5,
        };
        // The bars 30 over the bottom's middle; the list twice as large at the right.
        let bosses = PartPlace {
            unit: [0.5, 1.0],
            offset: [0.0, -30.0],
            scale: 1.0,
        };
        let list_place = PartPlace {
            unit: [1.0, 0.0],
            offset: [-2.0, 40.0],
            scale: 2.0,
        };
        let parts = HudParts {
            chat: Some(chat_part(Some(chat))),
            bosses: Some(BossPart {
                place: Some(bosses),
            }),
            list: Some(ListPart {
                place: Some(list_place),
                ping: ListPing::Bars,
                heads: true,
                rows: 20,
            }),
            px: 1.0,
            ..HudParts::default()
        };
        let l = lay_parts(&hud, parts, None);
        let texts = placed_texts(&l);
        // The name over the bar: (204, 3) of a box from (122, 3), 182 wide and 14 high,
        // whose middle is now the screen's (213.5 on whole pixels: 214) and its bottom 30
        // over the screen's.
        let (bx, by) = (214.0 - 91.0, 240.0 - 30.0 - 14.0);
        assert_eq!(texts[0], ("abc".into(), [bx + 82.0, by], 1.0));
        assert_eq!(l.over()[0].1, [bx as i32, by as i32 + 9, 182, 5]);
        // The chat's lines: (4, 183) and (4, 192) in a room from (0, 110).
        assert_eq!(texts[1], ("first".into(), [12.0, 20.0 + 36.5], 0.5));
        assert_eq!(texts[2], ("second".into(), [12.0, 20.0 + 41.0], 0.5));
        let grounds: Vec<[f32; 4]> = l.layout.over.quads()[2..4].iter().map(|q| q.rect).collect();
        assert_eq!(
            grounds,
            [[10.0, 56.0, 176.0, 60.5], [10.0, 60.5, 176.0, 65.0]]
        );
        // The list, twice as large, its right edge two units from the screen's.
        let (lx, ly) = (427.0 - 2.0 - 2.0 * 48.0, 40.0);
        let face = &l.layout.faces[0];
        assert_eq!((face.x, face.y, face.size), (lx + 2.0, ly + 2.0, 16.0));
        assert_eq!(texts[3], ("aaaa".into(), [lx + 2.0 + 18.0, ly + 2.0], 2.0));
    }

    #[test]
    fn a_part_whose_module_is_off_is_not_drawn_but_an_open_chat_is() {
        use crate::hud::{HudParts, PartsOff};
        let mut hud = chat_record(&["first", "second"], 0);
        hud.texts.bosses = Arc::new(vec![BossBar::new(1, text("abc"), 0.5, 2, 0)]);
        hud.texts.players = Some(Arc::new(list(
            vec![player(1, "aaaa", 20)],
            ListScores::None,
        )));
        hud.texts.sidebar = Some(sidebar_of(&[("abcd", "12")]));
        let off = HudParts {
            off: PartsOff {
                chat: true,
                bosses: true,
                list: true,
                sidebar: true,
                ..PartsOff::default()
            },
            ..HudParts::default()
        };
        // Nothing of them, and no size said; the hotbar's sprites are all there is.
        let l = lay_parts(&hud, off, None);
        assert!(placed_texts(&l).is_empty(), "{:?}", placed_texts(&l));
        assert!(!l.over().iter().any(|q| q.0.starts_with("boss_bar")));
        assert!(l.layout.faces.is_empty());
        assert_eq!(
            l.layout.parts_shown,
            crate::hud::PartsShown {
                vanilla: l.layout.parts_shown.vanilla,
                ..crate::hud::PartsShown::default()
            }
        );
        assert!(l.layout.parts_shown.vanilla.hotbar.is_some());
        // Typed in, the chat shows its lines all the same, where the game puts them.
        let input = ChatInput::default();
        let game = lay_parts(&hud, HudParts::default(), Some(&input));
        let l = lay_parts(&hud, off, Some(&input));
        let said = |l: &Laid| -> Vec<(String, [f32; 2], f32)> {
            let all = placed_texts(l);
            all.into_iter()
                .filter(|t| t.0 == "first" || t.0 == "second")
                .collect()
        };
        assert_eq!(said(&l).len(), 2);
        assert_eq!(said(&l), said(&game));
    }

    #[test]
    fn the_sidebar_module_hides_numbers_and_title_and_sets_ground_and_shadow() {
        use crate::hud::{HudParts, PartPlace};
        let mut hud = HudRecord::default();
        let mut bar = Sidebar::clone(&sidebar_of(&[("abcd", "12"), ("x", "top")]));
        // The second line's score is a server's words (a fixed format).
        bar.numbers = 0b01;
        hud.texts.sidebar = Some(Arc::new(bar));
        let with = |part| HudParts {
            sidebar: Some(part),
            ..HudParts::default()
        };
        // No numbers, no title, no ground, shadowed: as wide as "x: top", from where
        // its lines begin.
        let bare = crate::hud::SidebarPart {
            numbers: false,
            title: false,
            background: Some(0.0),
            shadow: true,
            ..sidebar_part(None)
        };
        let l = lay_parts(&hud, with(bare), None);
        let width = 6 + 10 + 18;
        let (left, right) = (427 - width - 3, 426);
        let bottom = 120 + 18 / 3;
        assert_eq!(
            l.texts(),
            [
                ("abcd".into(), [left, bottom - 18], 1, WHITE),
                ("x".into(), [left, bottom - 9], 1, WHITE),
                ("top".into(), [right - 18, bottom - 9], 1, WHITE),
            ]
        );
        assert!(l.layout.texts().iter().all(|t| t.shadow));
        assert!(l.over().is_empty());
        let box_ = [left - 2, bottom - 19, right - left + 2, 19].map(|v| v as f32);
        assert_eq!(l.layout.parts_shown.sidebar, Some(box_));
        // A ground of a half; its title's a tenth stronger.
        let half = crate::hud::SidebarPart {
            background: Some(0.5),
            ..sidebar_part(None)
        };
        let l = lay_parts(&hud, with(half), None);
        let grounds: Vec<u32> = l.over().iter().map(|q| q.2).collect();
        assert_eq!(grounds, [153 << 24, 127 << 24]);
        // Moved to the top left corner, twice as large: the box starts there.
        let corner = PartPlace {
            unit: [0.0, 0.0],
            offset: [4.0, 4.0],
            scale: 2.0,
        };
        let l = lay_parts(&hud, with(sidebar_part(Some(corner))), None);
        let texts = placed_texts(&l);
        assert_eq!(texts[0].0, "Top");
        assert_eq!(
            texts[1],
            ("abcd".into(), [4.0 + 4.0, 4.0 + 2.0 * 10.0], 2.0)
        );
    }

    #[test]
    fn the_chat_module_stamps_and_stacks_its_messages_on_its_own_ground() {
        use crate::hud::{ChatPart, HudParts};
        let long = "x".repeat(60);
        // 22:13:20 UTC, and an hour ahead.
        let hud = chat_record(&[&long, "hi", "hi", "hi"], 1_700_000_000);
        let parts = HudParts {
            chat: Some(ChatPart {
                stamps: ChatStamps::Seconds,
                utc_offset: 3600,
                background: Some(0.25),
                ..chat_part(None)
            }),
            ..HudParts::default()
        };
        let l = lay_parts(&hud, parts, None);
        // "[00:00:00] ": ten characters six wide and a space four.
        let room = 64;
        let texts = l.texts();
        let grey = 0xFFAA_AAAA;
        let want = [
            ("x".repeat(42), [4 + room, 174], WHITE),
            ("[23:13:20]".into(), [4, 174], grey),
            (format!(" {}", "x".repeat(18)), [4 + room, 183], WHITE),
            ("hi".into(), [4 + room, 192], WHITE),
            ("[23:13:20]".into(), [4, 192], grey),
            (" (x3)".into(), [4 + room + 12, 192], grey),
        ];
        let got: Vec<(String, [i32; 2], u32)> =
            texts.into_iter().map(|t| (t.0, t.1, t.3)).collect();
        assert_eq!(got, want.map(|(s, at, c)| (s, at, c)));
        // A quarter's ground.
        assert_eq!(l.over()[0], (String::new(), [0, 173, 332, 9], 63 << 24));
        // Minutes alone.
        let minutes = HudParts {
            chat: Some(ChatPart {
                stamps: ChatStamps::Minutes,
                ..parts.chat.unwrap()
            }),
            ..parts
        };
        let l = lay_parts(&hud, minutes, None);
        assert_eq!(l.texts()[1].0, "[23:13]");
        assert_eq!(l.texts()[0].1[0], 4 + 7 * 6 + 4);
    }

    #[test]
    fn the_typed_in_chat_moves_with_its_module_and_keeps_its_history() {
        use crate::hud::{HudParts, PartPlace};
        let says: Vec<String> = (0..150).map(|i| format!("m{i}")).collect();
        let says: Vec<&str> = says.iter().map(String::as_str).collect();
        let hud = chat_record(&says, 0);
        let input = ChatInput {
            text: "hey".into(),
            caret: 3,
            anchor: 3,
            ..ChatInput::default()
        };
        // The game keeps a hundred lines to scroll through; the module as many as it says.
        let game = lay_parts(&hud, HudParts::default(), Some(&input));
        assert_eq!(game.layout.chat_shown.as_ref().unwrap().lines, 100);
        let place = PartPlace {
            unit: [1.0, 0.0],
            offset: [0.0, 0.0],
            scale: 1.0,
        };
        let parts = HudParts {
            chat: Some(crate::hud::ChatPart {
                lines: 500,
                ..chat_part(Some(place))
            }),
            px: 1.0,
            ..HudParts::default()
        };
        let l = lay_parts(&hud, parts, Some(&input));
        assert_eq!(l.layout.chat_shown.as_ref().unwrap().lines, 150);
        // Twenty lines' room while typing, now against the top right corner: the newest
        // line's words a line over its bottom.
        assert_eq!(l.layout.parts_shown.chat, Some([332.0, 180.0]));
        let texts = placed_texts(&l);
        let newest = texts.iter().find(|t| t.0 == "m149").unwrap();
        assert_eq!(newest.1, [427.0 - 332.0 + 4.0, 180.0 - 8.0]);
        // The edit box stays at the bottom.
        let typed = texts.iter().find(|t| t.0 == "hey").unwrap();
        assert_eq!(typed.1, [4.0, 228.0]);
    }

    #[test]
    fn the_list_module_writes_pings_and_breaks_columns_as_it_is_told() {
        use crate::hud::{HudParts, ListPart};
        let mut hud = HudRecord::default();
        hud.texts.players = Some(Arc::new(PlayerList {
            faces: true,
            ..list(
                vec![
                    player(1, "aaaa", 20),
                    player(2, "bb", 2000),
                    player(3, "c", -1),
                ],
                ListScores::None,
            )
        }));
        let with = |ping, heads, rows| {
            let parts = HudParts {
                list: Some(ListPart {
                    place: None,
                    ping,
                    heads,
                    rows,
                }),
                ..HudParts::default()
            };
            lay_parts(&hud, parts, None)
        };
        // In milliseconds, without the faces: the widest number's room and three more.
        let l = with(ListPing::Number, false, 20);
        assert!(l.layout.faces.is_empty());
        assert!(!l.over().iter().any(|q| q.0.starts_with("icon/ping")));
        let slot = 24 + 24 + 3;
        let left = 213 - slot / 2;
        let numbers: Vec<(String, [i32; 2], u32)> = l
            .texts()
            .into_iter()
            .filter(|t| !t.0.chars().any(|c| c.is_ascii_lowercase()))
            .map(|t| (t.0, t.1, t.3))
            .collect();
        assert_eq!(
            numbers,
            [
                ("20".into(), [left + slot - 1 - 12, 10], 0xFF55_FF55),
                ("2000".into(), [left + slot - 1 - 24, 19], 0xFFAA_0000),
                ("?".into(), [left + slot - 1 - 6, 28], 0xFFFF_5555),
            ]
        );
        // Both: the bars at the edge, the number before them.
        let l = with(ListPing::Both, true, 20);
        let slot = 9 + 24 + 24 + 14;
        let left = 213 - slot / 2;
        assert_eq!(
            l.over()[2],
            ("icon/ping_5".into(), [left + slot - 11, 10, 10, 8], WHITE)
        );
        let n20 = l.texts().into_iter().find(|t| t.0 == "20").unwrap();
        assert_eq!(n20.1, [left + slot - 12 - 12, 10]);
        assert_eq!(l.layout.faces.len(), 3);
        // Two rows a column: two columns.
        let l = with(ListPing::Bars, false, 2);
        let slot = 24 + 13;
        let first = 213 - (2 * slot + 5) / 2;
        let at: Vec<[i32; 2]> = l.texts().into_iter().map(|t| t.1).collect();
        assert_eq!(at, [[first, 10], [first, 19], [first + slot + 5, 10]]);
    }

    #[test]
    fn action_bar_part_matches_vanilla_hides_styles_and_moves() {
        use crate::hud::{ActionBarPart, HudParts, PartPlace, PartsOff};
        let mut hud = HudRecord::default();
        hud.texts.overlay = Some(Overlay {
            text: text("abc"),
            time: 60,
            animated: false,
        });
        // Default part is pixel-identical to vanilla (no extras/None part).
        let game = lay_parts(&hud, HudParts::default(), None);
        let unmoved = HudParts {
            action_bar: Some(ActionBarPart {
                place: None,
                background: None,
                shadow: true,
            }),
            px: 2.0,
            ..HudParts::default()
        };
        let modules = lay_parts(&hud, unmoved, None);
        assert_eq!(placed_texts(&game), placed_texts(&modules));
        assert_eq!(game.over(), modules.over());
        assert_eq!(game.layout.parts_shown.action_bar, Some([18.0, 9.0]));
        assert_eq!(modules.layout.parts_shown.action_bar, Some([18.0, 9.0]));
        assert!(modules.layout.texts()[0].shadow);
        // Hidden via parts.off.action_bar.
        let hidden = lay_parts(
            &hud,
            HudParts {
                off: PartsOff {
                    action_bar: true,
                    ..PartsOff::default()
                },
                ..HudParts::default()
            },
            None,
        );
        assert!(placed_texts(&hidden).is_empty());
        assert!(hidden.over().is_empty());
        assert_eq!(hidden.layout.parts_shown.action_bar, None);
        // Background + no shadow + faded alpha scales backdrop alpha.
        let mut fading = hud.clone();
        fading.texts.overlay = Some(Overlay {
            text: text("abc"),
            time: 10,
            animated: false,
        });
        let styled = lay_parts(
            &fading,
            HudParts {
                action_bar: Some(ActionBarPart {
                    place: None,
                    background: Some(0.5),
                    shadow: false,
                }),
                ..HudParts::default()
            },
            None,
        );
        assert!(!styled.layout.texts()[0].shadow);
        assert_eq!(styled.layout.parts_shown.action_bar, Some([24.0, 12.0]));
        let q = styled.layout.over.quads()[0];
        assert_eq!(q.rect, [201.0, 166.0, 225.0, 178.0]);
        // time=10, partial=0 -> alpha=127, 127 * 0.5 -> floor(63.5) = 63.
        assert_eq!(q.color, 63 << 24);
        assert_eq!(styled.layout.texts()[0].at, 1, "backdrop drawn under text");
        // Moved and scaled with background.
        let moved = lay_parts(
            &hud,
            HudParts {
                action_bar: Some(ActionBarPart {
                    place: Some(PartPlace {
                        unit: [0.0, 0.0],
                        offset: [10.0, 20.0],
                        scale: 2.0,
                    }),
                    background: Some(0.5),
                    shadow: true,
                }),
                px: 1.0,
                ..HudParts::default()
            },
            None,
        );
        assert_eq!(
            moved.layout.over.quads()[0].rect,
            [10.0, 20.0, 10.0 + 48.0, 20.0 + 24.0]
        );
        assert_eq!(
            placed_texts(&moved),
            [("abc".into(), [10.0 + 6.0, 20.0 + 4.0], 2.0)]
        );
    }

    #[test]
    fn title_part_matches_vanilla_hides_subtitle_shadow_and_moves() {
        use crate::hud::{HudParts, PartPlace, PartsOff, TitlePart};
        let mut hud = HudRecord::default();
        hud.texts.title = Some(Title {
            title: text("Hello"),
            subtitle: Some(text("abc")),
            time: 50,
            fade_in: 10,
            stay: 70,
            fade_out: 20,
        });
        // Default part is pixel-identical to vanilla.
        let game = lay_parts(&hud, HudParts::default(), None);
        let unmoved = HudParts {
            title: Some(TitlePart {
                place: None,
                subtitle: true,
                shadow: true,
            }),
            px: 2.0,
            ..HudParts::default()
        };
        let modules = lay_parts(&hud, unmoved, None);
        assert_eq!(placed_texts(&game), placed_texts(&modules));
        // "Hello" width 30 * 4 = 120, y = 80..116; "abc" width 18 * 2 = 36, y = 130..148 -> 120 x 68.
        assert_eq!(game.layout.parts_shown.title, Some([120.0, 68.0]));
        assert_eq!(modules.layout.parts_shown.title, Some([120.0, 68.0]));
        // Hidden via parts.off.title.
        let hidden = lay_parts(
            &hud,
            HudParts {
                off: PartsOff {
                    title: true,
                    ..PartsOff::default()
                },
                ..HudParts::default()
            },
            None,
        );
        assert!(placed_texts(&hidden).is_empty());
        assert_eq!(hidden.layout.parts_shown.title, None);
        // Subtitle hidden and shadow disabled.
        let no_sub = lay_parts(
            &hud,
            HudParts {
                title: Some(TitlePart {
                    place: None,
                    subtitle: false,
                    shadow: false,
                }),
                ..HudParts::default()
            },
            None,
        );
        assert_eq!(placed_texts(&no_sub).len(), 1);
        assert_eq!(placed_texts(&no_sub)[0].0, "Hello");
        assert!(!no_sub.layout.texts()[0].shadow);
        assert_eq!(no_sub.layout.parts_shown.title, Some([120.0, 36.0]));
        // Moved and scaled down to half at (10, 20).
        let moved = lay_parts(
            &hud,
            HudParts {
                title: Some(TitlePart {
                    place: Some(PartPlace {
                        unit: [0.0, 0.0],
                        offset: [10.0, 20.0],
                        scale: 0.5,
                    }),
                    subtitle: true,
                    shadow: true,
                }),
                px: 1.0,
                ..HudParts::default()
            },
            None,
        );
        assert_eq!(
            placed_texts(&moved),
            [
                ("Hello".into(), [10.0, 20.0], 2.0),
                (
                    "abc".into(),
                    [10.0 + (195.0 - 153.0) * 0.5, 20.0 + 25.0],
                    1.0
                ),
            ]
        );
    }

    /// Text Background Opacity at `opacity`, for everything or for the chat only.
    fn text_background(opacity: f64, everywhere: bool) -> HudOptions {
        let mut o = HudOptions::default();
        o.chat.background = opacity;
        o.chat.background_everywhere = everywhere;
        o
    }

    /// The fills of `texts` laid out with these options and modules.
    fn grounds(
        texts: HudTexts,
        parts: crate::hud::HudParts,
        o: HudOptions,
    ) -> Vec<([i32; 4], u32)> {
        let hud = HudRecord {
            texts,
            ..HudRecord::default()
        };
        let l = lay_parts_with(&hud, parts, None, o);
        let fills = l.over().into_iter().filter(|q| q.0.is_empty());
        fills.map(|(_, at, colour)| (at, colour)).collect()
    }

    #[test]
    fn text_background_everywhere_grounds_the_sidebar_titles_action_bar_and_list() {
        use crate::hud::{ActionBarPart, HudParts, SidebarPart};
        // `getBackgroundColor` at 0.8 where it is Everywhere: `ARGB.colorFromFloat`,
        // floor(0.8 * 255) = 204, black.
        const EVERY: u32 = 204 << 24;
        let (chat_only, everywhere) = (text_background(0.8, false), text_background(0.8, true));
        let none = HudParts::default;

        // The sidebar (Hud.java:712-715): 0.3 and 0.4 (76, 102) for the chat only, the
        // option's for both where it is Everywhere, nothing at all at 0.
        let sidebar = || HudTexts {
            sidebar: Some(sidebar_of(&[("abcd", "12")])),
            ..HudTexts::default()
        };
        let colours = |g: Vec<([i32; 4], u32)>| g.into_iter().map(|q| q.1).collect::<Vec<_>>();
        assert_eq!(
            colours(grounds(sidebar(), none(), chat_only)),
            [102 << 24, 76 << 24]
        );
        assert_eq!(colours(grounds(sidebar(), none(), everywhere)), [EVERY; 2]);
        let clear = text_background(0.0, true);
        assert!(grounds(sidebar(), none(), clear).is_empty());
        // The Scoreboard module's Background wins while it says one; As Options is the
        // option's.
        let board = |background| HudParts {
            sidebar: Some(SidebarPart {
                background,
                ..sidebar_part(None)
            }),
            ..HudParts::default()
        };
        let own = grounds(sidebar(), board(Some(0.5)), everywhere);
        assert_eq!(colours(own), [153 << 24, 127 << 24]);
        assert!(grounds(sidebar(), board(Some(0.0)), everywhere).is_empty());
        assert_eq!(
            colours(grounds(sidebar(), board(None), everywhere)),
            [EVERY; 2]
        );

        // The title and subtitle (Hud.java:382, 388; `textWithBackdrop`,
        // GuiGraphicsExtractor.java:293-298): nothing for the chat only
        // (`getBackgroundColor(0.0F)` is 0), else two units round the words at their
        // scale, as clear as they are (`ARGB.multiply`).
        let titled = |time, title: &str| HudTexts {
            title: Some(Title {
                title: text(title),
                subtitle: Some(text("abc")),
                time,
                fade_in: 10,
                stay: 70,
                fade_out: 20,
            }),
            ..HudTexts::default()
        };
        assert!(grounds(titled(50, "Hello"), none(), chat_only).is_empty());
        // "Hello", 30 wide, four times as large from (213, 120): -17 to 17 across, -12 to
        // 1 down; "abc", 18 wide, twice: -11 to 11, 3 to 16.
        let (title_box, sub_box) = ([145, 72, 136, 52], [191, 126, 44, 26]);
        assert_eq!(
            grounds(titled(50, "Hello"), none(), everywhere),
            [(title_box, EVERY), (sub_box, EVERY)]
        );
        // At 127 of 255: 204 * 127 / 255 = 101.
        assert_eq!(
            colours(grounds(titled(95, "Hello"), none(), everywhere)),
            [101 << 24; 2]
        );
        // A title of no words still has its ground, four units wide.
        assert_eq!(
            grounds(titled(50, ""), none(), everywhere)[0],
            ([213 - 8, 72, 16, 52], EVERY)
        );
        // The title module draws the words where they were: the grounds go first.
        let hud = HudRecord {
            texts: titled(50, "Hello"),
            ..HudRecord::default()
        };
        let l = lay_parts_with(&hud, none(), None, everywhere);
        let ats: Vec<usize> = l.layout.texts().iter().map(|t| t.at).collect();
        assert_eq!(ats, [1, 2]);
        assert_eq!(
            l.layout.parts_shown.title,
            Some([136.0, 126.0 + 26.0 - 72.0])
        );

        // The action bar (Hud.java:350): the same, 18 wide from (213, 172).
        let message = |time, animated, says: &str| HudTexts {
            overlay: Some(Overlay {
                text: text(says),
                time,
                animated,
            }),
            ..HudTexts::default()
        };
        assert!(grounds(message(60, false, "abc"), none(), chat_only).is_empty());
        let bar_box = [213 - 11, 172 - 6, 22, 13];
        assert_eq!(
            grounds(message(60, false, "abc"), none(), everywhere),
            [(bar_box, EVERY)]
        );
        // Fading and in the rainbow: black still, as clear as the words (127).
        assert_eq!(
            grounds(message(10, true, "abc"), none(), everywhere),
            [(bar_box, 101 << 24)]
        );
        assert_eq!(
            grounds(message(60, false, ""), none(), everywhere),
            [([213 - 2, 166, 4, 13], EVERY)]
        );
        assert!(grounds(message(60, false, ""), none(), chat_only).is_empty());
        // The Action Bar module: As Options is the option's, Off none, its own instead.
        let bar = |background| HudParts {
            action_bar: Some(ActionBarPart {
                place: None,
                background,
                shadow: true,
            }),
            ..HudParts::default()
        };
        assert_eq!(
            grounds(message(60, false, "abc"), bar(None), everywhere),
            [(bar_box, EVERY)]
        );
        assert!(grounds(message(60, false, "abc"), bar(Some(0.0)), everywhere).is_empty());
        assert_eq!(
            grounds(message(60, false, "abc"), bar(Some(0.5)), everywhere),
            [([201, 166, 24, 12], 127 << 24)]
        );

        // The selected item's name (Hud.java:648): "Sword", 30 wide at (198, 195) (out of
        // survival, 14 lower).
        let named = HudTexts {
            selected: Some((text("Sword"), 40)),
            ..HudTexts::default()
        };
        assert!(grounds(named.clone(), none(), chat_only).is_empty());
        assert_eq!(
            grounds(named, none(), everywhere),
            [([196, 193, 34, 13], EVERY)]
        );

        // The player list's slots (PlayerTabOverlay.java:192): `getBackgroundColor(553648127)`,
        // a faint white for the chat only, else the option's black; none at 0.
        let players = || HudTexts {
            players: Some(Arc::new(list(
                vec![player(1, "aaaa", 20)],
                ListScores::None,
            ))),
            ..HudTexts::default()
        };
        let slot = |o| grounds(players(), none(), o)[1].1;
        assert_eq!(slot(chat_only), 0x20FF_FFFF);
        assert_eq!(slot(everywhere), EVERY);
        // (The list's own ground stays the game's 0x80000000 either way.)
        assert_eq!(
            grounds(players(), none(), clear),
            [(grounds(players(), none(), chat_only)[0].0, 0x8000_0000)]
        );
    }

    #[test]
    fn argb_multiply_is_the_games() {
        // ARGB.java:82-87: white on either side gives the other unchanged.
        assert_eq!(argb_multiply(u32::MAX, 0x1234_5678), 0x1234_5678);
        assert_eq!(argb_multiply(204 << 24, u32::MAX), 204 << 24);
        assert_eq!(argb_multiply(0xFF80_40C0, 0x80FF_8080), 0x8080_2060);
    }

    /// A chat message whose text copies "x" when clicked and says "tip" when pointed at.
    fn clickable(text: &str) -> HudRecord {
        use ruthenium_protocol::nbt::Compound;
        use ruthenium_sim::hud_text::HudTextState;
        let mut click = Compound::new();
        click.put("action", Tag::String("copy_to_clipboard".into()));
        click.put("value", Tag::String("x".into()));
        let mut hover = Compound::new();
        hover.put("action", Tag::String("show_text".into()));
        hover.put("value", Tag::String("tip".into()));
        let mut c = Compound::new();
        c.put("text", Tag::String(text.into()));
        c.put("click_event", Tag::Compound(click));
        c.put("hover_event", Tag::Compound(hover));
        let mut state = HudTextState::default();
        state.system_message(0, Tag::Compound(c));
        let mut texts = HudTexts::default();
        state.fill(
            &mut texts,
            0,
            "",
            false,
            false,
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        HudRecord {
            ticks: 1000,
            texts,
            ..HudRecord::default()
        }
    }

    #[test]
    fn chat_delays_pending_line_stands_under_the_chat_and_shows_the_next_on_a_click() {
        use super::super::{ChatFind, ChatHover};
        use ruthenium_protocol::dialog::ClickEvent;
        let mut hud = clickable("ab");
        hud.texts.chat_queue = 3;
        // The chat faded long ago: the line still shows, half as strong, on its ground
        // from the chat's bottom down.
        let l = lay_with(&hud, 0.0, Instant::now(), &mut HudMemory::default());
        let texts = l.texts();
        let pending = texts.iter().find(|t| t.0 == "chat.queue").unwrap();
        assert_eq!((pending.1, pending.3), ([4, 201], 0x7FFF_FFFF));
        let ground = ([2, 200, 326, 9], 0x7F00_0000);
        assert!(
            l.over()
                .iter()
                .any(|(n, r, c)| n.is_empty() && (*r, *c) == ground)
        );
        // Not while the chat keeps nothing.
        hud.texts.chat = Arc::default();
        let l = lay_with(&hud, 0.0, Instant::now(), &mut HudMemory::default());
        assert!(l.texts().iter().all(|t| t.0 != "chat.queue"));
        // The chat screen: its click and what the pointer over it says.
        let mut hud = clickable("ab");
        hud.texts.chat_queue = 1;
        let input = ChatInput {
            pointer: Some((0, 0)),
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let shown = l.layout.chat_shown.as_ref().unwrap();
        assert_eq!(shown.hits.lines.len(), 2);
        let at = (4 + 1, 201 + 4);
        let found = shown.hits.find(at, ChatFind::Click { insertions: false });
        assert!(matches!(
            found.and_then(|a| a.click.clone()),
            Some(ClickEvent::Custom { id, .. }) if id == QUEUE_EXPAND
        ));
        assert!(matches!(shown.hits.hover(at), Some(ChatHover::Text(_))));
    }

    #[test]
    fn a_restricted_chat_says_so_above_its_messages_in_the_chat_screen() {
        use super::super::ChatFind;
        use ruthenium_protocol::dialog::ClickEvent;
        use ruthenium_protocol::packets::ChatVisibility;
        use ruthenium_sim::chat_abilities::ChatAbilities;
        let mut hud = clickable("ab");
        hud.ticks = 0;
        hud.texts.chat_abilities = ChatAbilities::of(ChatVisibility::System);
        let restricted = |l: &Laid| {
            l.layout
                .texts()
                .iter()
                .find(|t| {
                    t.line
                        .as_ref()
                        .is_some_and(|x| shown(&x.chars).starts_with("cha"))
                })
                .cloned()
        };
        // Not in the chat over the world.
        let l = lay_with(&hud, 0.0, Instant::now(), &mut HudMemory::default());
        assert!(restricted(&l).is_none());
        let input = ChatInput {
            pointer: Some((0, 0)),
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let t = restricted(&l).unwrap();
        // A line above the one message (its words at 192): ground from 182, words at 182.
        assert_eq!((t.x as i32, t.y as i32, t.color), (4, 182, 0xFFFF_FFFF));
        let first = t.line.as_ref().unwrap().chars[0].1;
        assert!(first.underlined && first.color == Some(0xFF5555));
        let ground = ([2, 182, 330, 9], 0x7F00_0000);
        assert!(
            l.over()
                .iter()
                .any(|(n, r, c)| n.is_empty() && (*r, *c) == ground)
        );
        let shown_ = l.layout.chat_shown.as_ref().unwrap();
        let found = shown_
            .hits
            .find((5, 186), ChatFind::Click { insertions: false });
        assert!(matches!(
            found.and_then(|a| a.click.clone()),
            Some(ClickEvent::Custom { id, .. }) if id == RESTRICTIONS
        ));
        // With nothing in the chat it still says so, above where the messages would be.
        hud.texts.chat = Arc::default();
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert_eq!(restricted(&l).unwrap().y as i32, 191);
        // A chat too narrow for it: cut, with "..." after, and the words say themselves
        // under the pointer.
        let options = HudOptions {
            chat: crate::hud::ChatOptions {
                width: 0.0,
                ..Default::default()
            },
            ..HudOptions::default()
        };
        let l = lay_typing_with(&hud, &input, &mut HudMemory::default(), options);
        let t = restricted(&l).unwrap();
        let says = shown(&t.line.as_ref().unwrap().chars);
        assert!(says.ends_with("...") && says.len() < "chat_screen.restricted...".len());
        assert!(text_width(&font(), &says) <= 40);
        let shown_ = l.layout.chat_shown.as_ref().unwrap();
        assert!(shown_.hits.hover((5, 195)).is_some());
        // Unrestricted, nothing.
        hud.texts.chat_abilities = ChatAbilities::default();
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert!(restricted(&l).is_none());
    }

    #[test]
    fn with_colors_off_the_chat_leaves_legacy_codes_out() {
        let colour = |colours| {
            let chat = crate::hud::ChatOptions {
                colours,
                ..Default::default()
            };
            let l = chat_with(&[("§cred §lbold", 990)], 1000, chat);
            let t = l.layout.texts()[0].clone();
            let line = t.line.unwrap();
            (
                shown(&line.chars),
                line.chars[0].1.color,
                line.chars[5].1.bold,
            )
        };
        assert_eq!(colour(true), ("red bold".into(), Some(0xFF5555), true));
        assert_eq!(colour(false), ("red bold".into(), None, false));
    }

    #[test]
    fn the_chats_text_that_does_anything_is_kept_for_the_pointer() {
        use super::super::{ChatFind, ChatHover};
        use ruthenium_protocol::dialog::ClickEvent;
        let hud = clickable("ab cd");
        let input = ChatInput {
            pointer: Some((0, 0)),
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        let shown = l.layout.chat_shown.as_ref().unwrap();
        assert_eq!(shown.hits.lines.len(), 1);
        // Where its text is drawn: from 4 units in (the pose's translate), its top 9
        // above the chat's bottom (`(240 - 40) / 1`, `entryBottomToMessageY`).
        let line = l.layout.texts().iter().find(|t| t.line.is_some()).unwrap();
        let (x, y) = (line.x as i32, line.y as i32);
        assert_eq!((x, y), (4, 200 - 9 + 1));
        let click = ChatFind::Click { insertions: false };
        let found = shown.hits.find((x + 1, y + 4), click).unwrap();
        assert_eq!(found.click, Some(ClickEvent::CopyToClipboard("x".into())));
        assert!(matches!(
            shown.hits.hover((x + 1, y + 4)),
            Some(ChatHover::Text(_))
        ));
        // Five characters of six and four wide: 28 units, the last of them active.
        assert!(shown.hits.find((x + 27, y + 4), click).is_some());
        assert!(shown.hits.find((x + 28, y + 4), click).is_none());
        assert!(shown.hits.find((x - 1, y + 4), click).is_none());
        // The edit box: from 4, as wide as the screen less 4, 12 above the bottom.
        assert_eq!(
            (shown.edit.x, shown.edit.width, shown.edit.top),
            (4, 423, 228)
        );
        // Without the pointer (`--chat-hover off`), nothing is kept.
        let l = lay_typing(&hud, &ChatInput::default(), &mut HudMemory::default());
        assert!(l.layout.chat_shown.as_ref().unwrap().hits.lines.is_empty());
    }

    #[test]
    fn a_tooltip_shows_at_the_pointer_after_a_tags_and_the_suggestions() {
        use super::super::{ChatTooltip, SuggestDraw, SuggestListDraw};
        let hud = many(0);
        let words = |l: &Laid| -> Vec<String> {
            l.layout
                .texts()
                .iter()
                .filter_map(|t| t.line.as_ref().map(|l| shown(&l.chars)))
                .collect()
        };
        let mut input = ChatInput {
            pointer: Some((100, 100)),
            tooltip: Some(ChatTooltip::Text(text("hello there"))),
            ..ChatInput::default()
        };
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert_eq!(words(&l), ["hello there"]);
        // Right of the pointer and above it (`DefaultTooltipPositioner`).
        let t = l.layout.texts().iter().find(|t| t.line.is_some()).unwrap();
        assert_eq!((t.x, t.y), (112.0, 88.0));
        // The suggestions' tooltip was asked for first: the text's waits.
        input.suggest = SuggestDraw {
            list: Some(SuggestListDraw {
                texts: ["tick".into()].into(),
                offset: 0,
                current: 0,
                range_start: 1,
                tooltip: Some((text("usage"), 50, 50)),
            }),
            ..SuggestDraw::default()
        };
        input.text = "/t".into();
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert_eq!(words(&l), ["usage"]);
        // A tag's comes before both.
        input.tooltip = Some(ChatTooltip::Tag(text("tagged")));
        let l = lay_typing(&hud, &input, &mut HudMemory::default());
        assert_eq!(words(&l), ["tagged"]);
    }
}
