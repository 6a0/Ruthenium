//! What the HUD says in words: the selected item's name, the message over the hotbar, the
//! titles, the chat, the boss bars, the sidebar and the player list (`Hud`, `ChatListener`,
//! `ChatComponent`, `BossHealthOverlay`, `PlayerTabOverlay`), as the packets and the HUD's
//! ticks leave them. Laying them out and drawing them is done elsewhere, on what a frame
//! carries of them.
//!
//! Texts are components in their NBT form: what draws them has the language. A text's
//! `Arc` stays the same one for as long as the text does, so that what was made of it can
//! be kept.
//!
//! Players' messages are checked as [`crate::secure_chat`] says, and marked as vanilla marks
//! them (`GuiMessageTag`). Not yet: blocked players (so Hide Matched Names has nothing
//! to hide).
//!
//! The Chat option restricts what comes in and what shows ([`ChatAbilities`]): each
//! message keeps where it came from, and those the option hides now come back when it
//! changes again. Chat Delay holds players' messages back (`ChatListener`'s delayed queue):
//! one shows each delay after the last that did, a click on the chat's "pending" line
//! shows the next at once, and a delay set back to none shows them all.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::packets::configuration::RegistryEntry;
use ruthenium_protocol::packets::play::{
    self, BossEvent, BoundChatType, ChatDecoration, ChatParameter, ChatTypeRef, FilterMask,
    PackedSignature, PlayerChat,
};
use ruthenium_protocol::text::StyledText;

use crate::avatar::SkinSource;
use crate::chat_abilities::{ChatAbilities, ChatSource};
use crate::entity::{PlayerInfos, Teams};
use crate::item::Stack;
use crate::item_name::{styled_name, translation};
use crate::scoreboard::{Scoreboard, Sidebar, ignoring_case, keep};

/// Messages kept (`ChatComponent.MAX_CHAT_HISTORY`).
const MESSAGES: usize = 100;
/// A message shows at least this long before it is taken away, in ticks.
const DELETION_DELAY: i32 = 60;
/// Signatures both sides keep (`MessageSignatureCache`).
const SIGNATURES: usize = 128;
/// Signed messages taken in before the server is told.
const ACK_AFTER: i32 = 64;
/// How long a message shows over the hotbar, in ticks.
const OVERLAY_TICKS: i32 = 60;
/// How many of those, its last, it fades out over.
const OVERLAY_FADE_TICKS: i32 = 20;
/// The ages, in ticks, at which a message in the closed chat looks another way than the
/// tick before (`ChatComponent.getTimeFactor`): whole until 180, gone from 200 on.
pub const CHAT_FADE: std::ops::RangeInclusive<i32> = 181..=200;
/// The titles' usual times, in ticks: fading in, staying, fading out.
const TITLE_TIMES: [i32; 3] = [10, 70, 20];
/// Players the list shows at most.
const LISTED: usize = 80;

/// What a chat message's edge is marked with (`GuiMessageTag`): the bar's colour, the
/// icon at the end of a changed message (`icon/chat_modified`, 9 by 9), and the text
/// shown over either (`GuiMessageTag.text`, broken at 210 wide). See [`ChatMessage::tooltip`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChatTag {
    /// 0xRRGGBB.
    pub colour: u32,
    /// The icon of a changed message takes room at the line's end.
    pub icon: bool,
    pub text: Option<Arc<Tag>>,
}

/// `GuiMessageTag`'s colours: of system and unverified messages, of changed ones, and of
/// errors.
const TAG_SYSTEM: u32 = 0xD0_D0D0;
const TAG_MODIFIED: u32 = 0x60_6060;
const TAG_ERROR: u32 = 0xFF_5555;
/// `GuiMessageTag.Icon.CHAT_MODIFIED`'s sprite and size.
pub const CHAT_MODIFIED_ICON: &str = "icon/chat_modified";
pub const CHAT_MODIFIED_ICON_SIZE: i32 = 9;

impl ChatTag {
    fn plain(colour: u32, key: &str) -> ChatTag {
        ChatTag {
            colour,
            icon: false,
            text: Some(Arc::new(translation(key, Vec::new()))),
        }
    }

    /// `GuiMessageTag.system` (a deleted message's marker, a disguised message).
    pub fn system() -> ChatTag {
        ChatTag::plain(TAG_SYSTEM, "chat.tag.system")
    }

    /// `GuiMessageTag.systemSinglePlayer` (26.3 gives it to every system message,
    /// `ChatComponent.addServerSystemMessage`).
    pub fn system_single_player() -> ChatTag {
        ChatTag::plain(TAG_SYSTEM, "chat.tag.system_single_player")
    }

    /// `GuiMessageTag.chatNotSecure`.
    pub fn not_secure() -> ChatTag {
        ChatTag::plain(TAG_SYSTEM, "chat.tag.not_secure")
    }

    /// `GuiMessageTag.chatError`.
    pub fn error() -> ChatTag {
        ChatTag::plain(TAG_ERROR, "chat.tag.error")
    }

    /// `GuiMessageTag.chatModified`: what was signed, under a line saying so.
    pub fn modified(original: &str) -> ChatTag {
        let mut c = Compound::new();
        c.put("text", Tag::String(original.to_owned()));
        c.put("color", Tag::String("gray".into()));
        let mut text = Compound::new();
        text.put("text", Tag::String(String::new()));
        text.put(
            "extra",
            Tag::List(vec![
                translation("chat.tag.modified", Vec::new()),
                Tag::String(
                    "
"
                    .into(),
                ),
                Tag::Compound(c),
            ]),
        );
        ChatTag {
            colour: TAG_MODIFIED,
            icon: true,
            text: Some(Arc::new(Tag::Compound(text))),
        }
    }
}

use crate::chat::{LastSeenTracker, Signature};
use crate::secure_chat::{SenderChat, TrustLevel};

/// A message in the chat.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    /// The HUD's tick it came in.
    pub added: i32,
    pub content: Arc<Tag>,
    pub tag: Option<ChatTag>,
    /// Where it came from: the Chat option hides some ([`ChatAbilities::shows`]).
    pub source: ChatSource,
    signature: Option<Signature>,
    /// The signatures of the repeats counted on it before the newest (whose own is
    /// `signature`), the oldest first, at most [`SIGNATURES`]: the server may take any of
    /// them back ([`HudTextState::delete_chat`]), which counts that one off.
    stacked: Vec<Signature>,
    /// When it came in, in seconds since 1970 began (UTC), for the chat's timestamps.
    pub received: i64,
    /// How many times it came one right after another: more than once only where
    /// repeats are stacked ([`ChatKeep::stack`]).
    pub repeats: u32,
}

impl ChatMessage {
    /// What shows over the message's mark and icon (`GuiMessageTag.text`), if anything.
    /// The chat screen shows it as a tooltip at the pointer, broken at 210 wide, while the
    /// pointer is over the bar left of a line of the message (2 wide, the line's height)
    /// or over the changed-message icon after its last line
    /// (`ChatComponent.DrawingFocusedGraphicsAccess.handleTag`, `handleTagIcon`).
    pub fn tooltip(&self) -> Option<&Arc<Tag>> {
        self.tag.as_ref()?.text.as_ref()
    }

    /// A message as the chat keeps it, a player's with no signature (for what is drawn
    /// of it elsewhere, and tests).
    pub fn secure_tagged(added: i32, content: Arc<Tag>, tag: Option<ChatTag>) -> ChatMessage {
        ChatMessage {
            added,
            content,
            tag,
            source: ChatSource::Player,
            signature: None,
            stacked: Vec::new(),
            received: 0,
            repeats: 1,
        }
    }
}

/// How much of the chat is kept, and whether a message that comes again right after
/// itself is counted on it rather than added again (Ruthenium's Chat module; vanilla
/// keeps [`ChatKeep::VANILLA`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatKeep {
    /// Messages kept (`ChatComponent.MAX_CHAT_HISTORY`: 100).
    pub messages: usize,
    /// An exact repeat of the newest message (the same words and the same mark) is
    /// not added: the newest counts it, and shows again as if it had just come.
    pub stack: bool,
}

impl ChatKeep {
    pub const VANILLA: ChatKeep = ChatKeep {
        messages: MESSAGES,
        stack: false,
    };
}

impl Default for ChatKeep {
    fn default() -> ChatKeep {
        ChatKeep::VANILLA
    }
}

/// Seconds since 1970 began, by the system's clock.
fn unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The message over the hotbar.
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    pub text: Arc<Tag>,
    /// How long it still shows, in ticks.
    pub time: i32,
    /// Its colour goes round the rainbow.
    pub animated: bool,
}

/// The title, and the subtitle under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Title {
    pub title: Arc<Tag>,
    pub subtitle: Option<Arc<Tag>>,
    /// How long it still shows, in ticks, and how it does.
    pub time: i32,
    pub fade_in: i32,
    pub stay: i32,
    pub fade_out: i32,
}

/// A boss bar (`LerpingBossEvent`).
#[derive(Debug, Clone, PartialEq)]
pub struct BossBar {
    id: u128,
    pub name: Arc<Tag>,
    /// How full it was when it was last set, and how full it is to be a tenth of a second
    /// after.
    from: f32,
    target: f32,
    set: Instant,
    /// Ordinals of `BossBarColor` and `BossBarOverlay`.
    pub color: u8,
    pub overlay: u8,
    /// Bit 0 darkens the screen, 1 plays the boss music, 2 makes fog.
    pub flags: u8,
}

impl BossBar {
    /// A bar that has been as full as this for a while.
    pub fn new(id: u128, name: Arc<Tag>, progress: f32, color: u8, overlay: u8) -> BossBar {
        BossBar {
            id,
            name,
            from: progress,
            target: progress,
            set: Instant::now(),
            color,
            overlay,
            flags: 0,
        }
    }

    /// How full it is at `now`.
    pub fn progress(&self, now: Instant) -> f32 {
        let since = now.saturating_duration_since(self.set).as_millis() as f32;
        let t = (since / 100.0).clamp(0.0, 1.0);
        self.from + t * (self.target - self.from)
    }
}

/// How the player list shows scores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListScores {
    None,
    Numbers,
    Hearts,
}

/// A player in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedPlayer {
    pub id: u128,
    pub name: Arc<Tag>,
    pub spectator: bool,
    /// In milliseconds.
    pub latency: i32,
    /// The score, and how it is written; nothing for a player without one.
    pub score: Option<(i32, Arc<Tag>)>,
    pub skin: Arc<SkinSource>,
    pub show_hat: bool,
    /// Its face is upside down.
    pub flipped: bool,
}

/// What the player list shows (`PlayerTabOverlay`).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerList {
    pub header: Option<Arc<Tag>>,
    pub footer: Option<Arc<Tag>>,
    pub players: Vec<ListedPlayer>,
    pub scores: ListScores,
    /// The players' faces show.
    pub faces: bool,
}

impl PlayerList {
    /// Keeps the names, scores and skins of `old` that are the same (see [`keep`]).
    fn keep_texts(&mut self, old: &PlayerList) {
        for p in &mut self.players {
            let Some(old) = old.players.iter().find(|o| o.id == p.id) else {
                continue;
            };
            keep(&mut p.name, [&old.name]);
            keep(&mut p.skin, [&old.skin]);
            if let (Some((_, new)), Some((_, old))) = (&mut p.score, &old.score) {
                keep(new, [old]);
            }
        }
    }
}

/// A frame's texts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HudTexts {
    /// The selected item's name, and how long it still shows, in ticks.
    pub selected: Option<(Arc<Tag>, i32)>,
    pub overlay: Option<Overlay>,
    pub title: Option<Title>,
    /// The newest first.
    pub chat: Arc<Vec<Arc<ChatMessage>>>,
    pub bosses: Arc<Vec<BossBar>>,
    pub sidebar: Option<Arc<Sidebar>>,
    /// While it is asked for.
    pub players: Option<Arc<PlayerList>>,
    /// Messages Chat Delay holds back (`ChatListener.queueSize`).
    pub chat_queue: usize,
    /// What the Chat option allows: the chat screen says when it restricts anything.
    pub chat_abilities: ChatAbilities,
}

/// How kinds of chat message are written: the `chat_type` registry.
#[derive(Debug, Clone, Default)]
pub struct ChatTypes(Vec<ChatDecoration>);

impl ChatTypes {
    /// From the registry's entries; those the server left to the client are vanilla's.
    pub fn from_registry(entries: &[RegistryEntry]) -> ChatTypes {
        let read = |e: &RegistryEntry| {
            let c = e.data.as_ref()?.as_compound()?.get("chat")?.as_compound()?;
            Some(ChatDecoration {
                translation_key: c.string("translation_key")?.to_owned(),
                parameters: c
                    .list("parameters")
                    .iter()
                    .filter_map(|p| match p {
                        Tag::String(s) => match s.as_str() {
                            "sender" => Some(ChatParameter::Sender),
                            "target" => Some(ChatParameter::Target),
                            "content" => Some(ChatParameter::Content),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect(),
                style: c.get("style").cloned(),
            })
        };
        ChatTypes(
            entries
                .iter()
                .map(|e| read(e).unwrap_or_else(|| ChatTypes::vanilla(&e.id)))
                .collect(),
        )
    }

    /// Vanilla's own (`ChatType.bootstrap`).
    fn vanilla(id: &str) -> ChatDecoration {
        use ChatParameter::{Content, Sender, Target};
        let whisper = || {
            let mut style = Compound::new();
            style.put("color", Tag::String("gray".into()));
            style.put("italic", Tag::Byte(1));
            Some(Tag::Compound(style))
        };
        let (key, parameters, style) = match id.trim_start_matches("minecraft:") {
            "say_command" => ("chat.type.announcement", vec![Sender, Content], None),
            "msg_command_incoming" => (
                "commands.message.display.incoming",
                vec![Sender, Content],
                whisper(),
            ),
            "msg_command_outgoing" => (
                "commands.message.display.outgoing",
                vec![Target, Content],
                whisper(),
            ),
            "team_msg_command_incoming" => {
                ("chat.type.team.text", vec![Target, Sender, Content], None)
            }
            "team_msg_command_outgoing" => {
                ("chat.type.team.sent", vec![Target, Sender, Content], None)
            }
            "emote_command" => ("chat.type.emote", vec![Sender, Content], None),
            _ => ("chat.type.text", vec![Sender, Content], None),
        };
        ChatDecoration {
            translation_key: key.to_owned(),
            parameters,
            style,
        }
    }

    /// `ChatType.Bound.decorate`.
    fn decorate(&self, kind: &BoundChatType, content: &Tag) -> Result<Tag, String> {
        let decoration = match &kind.kind {
            ChatTypeRef::Direct(d) => d,
            ChatTypeRef::Id(id) => self.0.get(*id).ok_or("a chat message of no known kind")?,
        };
        let with = decoration
            .parameters
            .iter()
            .map(|p| match p {
                ChatParameter::Sender => kind.name.clone(),
                ChatParameter::Target => kind
                    .target
                    .clone()
                    .unwrap_or_else(|| Tag::String(String::new())),
                ChatParameter::Content => content.clone(),
            })
            .collect();
        let mut text = translation(&decoration.translation_key, with);
        if let (Some(Tag::Compound(style)), Tag::Compound(c)) = (&decoration.style, &mut text) {
            for (k, v) in style.iter() {
                c.put(k, v.clone());
            }
        }
        Ok(text)
    }
}

/// What is left of a message a filter hides parts of (`FilterMask.applyWithFormatting`).
fn filtered(content: &str, mask: &[u8]) -> Tag {
    let hidden = |i: usize| mask.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 != 0);
    let units: Vec<u16> = content.encode_utf16().collect();
    let mut parts = Vec::new();
    let mut start = 0;
    while start < units.len() {
        let hide = hidden(start);
        let end = (start..units.len())
            .find(|i| hidden(*i) != hide)
            .unwrap_or(units.len());
        parts.push(if hide {
            let mut c = Compound::new();
            c.put("text", Tag::String("#".repeat(end - start)));
            c.put("color", Tag::String("dark_gray".into()));
            Tag::Compound(c)
        } else {
            Tag::String(String::from_utf16_lossy(&units[start..end]))
        });
        start = end;
    }
    let mut c = Compound::new();
    c.put("text", Tag::String(String::new()));
    if !parts.is_empty() {
        c.put("extra", Tag::List(parts));
    }
    Tag::Compound(c)
}

/// What a play connection keeps of the chat (`ClientPacketListener`).
#[derive(Debug, Clone, Default)]
struct ChatSession {
    next_index: i32,
    signatures: Vec<Signature>,
    /// The signed messages seen, and how many the server has not been told of.
    seen: LastSeenTracker,
    /// More than 64 have been seen since the server was last told.
    acknowledge: bool,
}

/// How the player takes players' messages in: Only Show Secure Chat
/// (`onlyShowSecureChat`), and the language the messages are judged in (what
/// `Component.getString` makes of them).
#[derive(Clone, Copy)]
#[allow(missing_debug_implementations)]
pub struct ChatReceive<'a> {
    pub only_secure: bool,
    pub lang: &'a dyn ruthenium_protocol::text::Lang,
}

impl ChatReceive<'static> {
    /// Vanilla's default: every message, in no language.
    pub const DEFAULT: ChatReceive<'static> = ChatReceive {
        only_secure: false,
        lang: &(),
    };
}

impl ChatSession {
    /// `MessageSignatureCache.push`: the newest first, each once.
    fn push(&mut self, seen: Vec<Signature>, own: Option<&Signature>) {
        let mut queue: Vec<Signature> = seen;
        queue.extend(own.cloned());
        queue.reverse();
        for s in std::mem::take(&mut self.signatures) {
            if !queue.contains(&s) {
                queue.push(s);
            }
        }
        queue.truncate(SIGNATURES);
        self.signatures = queue;
    }

    fn unpack(&self, s: &PackedSignature) -> Option<Signature> {
        match s {
            PackedSignature::Full(s) => Some(s.clone()),
            PackedSignature::Cached(i) => self.signatures.get(*i).cloned(),
        }
    }
}

/// A message Chat Delay holds back (`ChatListener.Message`): what is to be done with it
/// once it is let through.
#[derive(Debug, Clone)]
enum Delayed {
    /// A player's message (`showMessageToPlayer`), as it is to show if it shows at all,
    /// and whether it is to (Only Show Secure Chat, filtered out).
    Player {
        text: Tag,
        signature: Option<Signature>,
        tag: Option<ChatTag>,
        shows: bool,
    },
    /// A player's message that failed its checks (`handleChatMessageError`).
    Error {
        signature: Option<Signature>,
        text: Tag,
    },
    /// `handleDisguisedChatMessage`.
    Disguised { text: Tag },
}

impl Delayed {
    /// The signature the queue knows it by (`Message.signature`): a player's message's.
    fn signature(&self) -> Option<&Signature> {
        match self {
            Delayed::Player { signature, .. } => signature.as_ref(),
            Delayed::Error { .. } | Delayed::Disguised { .. } => None,
        }
    }
}

/// The chat's messages, shared with the HUD.
type ChatLines = Arc<Vec<Arc<ChatMessage>>>;

/// The HUD's texts as they stand (see the module docs).
#[derive(Debug, Clone)]
pub struct HudTextState {
    selected: Option<Arc<Tag>>,
    overlay: Option<Overlay>,
    title: Option<Arc<Tag>>,
    subtitle: Option<Arc<Tag>>,
    title_time: i32,
    title_times: [i32; 3],
    chat: Arc<Vec<Arc<ChatMessage>>>,
    /// Messages to be taken away, and when.
    deletions: Vec<(Signature, i32)>,
    session: ChatSession,
    bosses: Arc<Vec<BossBar>>,
    header: Option<Arc<Tag>>,
    footer: Option<Arc<Tag>>,
    /// The sidebar and the player list as they were last made, and of what.
    sidebar: Option<([u64; 2], Option<Arc<Sidebar>>)>,
    players: Option<([u64; 3], Arc<PlayerList>)>,
    /// How much of the chat is kept, and how.
    keep: ChatKeep,
    /// Nick Hider: the player's own id, while its entry in the list shows the default
    /// skin for it.
    pub(crate) nick_skin: Option<u128>,
    /// What the Chat option allows (`LocalPlayer.chatAbilities`).
    abilities: ChatAbilities,
    /// The chat as it shows under a restriction, and the chat it was made of.
    shown: Option<(ChatLines, ChatLines)>,
    /// Chat Delay (`messageDelay`), in milliseconds; the messages it holds back
    /// (`delayedMessageQueue`); and when the last one showed (`previousMessageTime`),
    /// in milliseconds since 1970 began.
    delay: i64,
    delayed: VecDeque<Delayed>,
    previous_message_time: i64,
}

impl Default for HudTextState {
    fn default() -> HudTextState {
        HudTextState {
            selected: None,
            overlay: None,
            title: None,
            subtitle: None,
            title_time: 0,
            title_times: TITLE_TIMES,
            chat: Arc::default(),
            deletions: Vec::new(),
            session: ChatSession::default(),
            bosses: Arc::default(),
            header: None,
            footer: None,
            sidebar: None,
            players: None,
            keep: ChatKeep::VANILLA,
            nick_skin: None,
            abilities: ChatAbilities::default(),
            shown: None,
            delay: 0,
            delayed: VecDeque::new(),
            previous_message_time: 0,
        }
    }
}

impl HudTextState {
    /// The part of `Hud.tick` that is the texts', at the HUD's tick `ticks`.
    pub fn tick(&mut self, ticks: i32) {
        self.tick_with_changed(ticks);
    }

    /// Same as [`Self::tick`], returning whether any HUD-visible text state changed or
    /// is actively fading (overlay, title/subtitle, pending deletions, or chat).
    pub fn tick_with_changed(&mut self, ticks: i32) -> bool {
        let mut changed = false;
        if let Some(overlay) = &mut self.overlay {
            overlay.time -= 1;
            // (Whole until its last second; two ticks more, as a frame may be drawn a
            // little past its tick.)
            changed = overlay.animated || overlay.time < OVERLAY_FADE_TICKS + 2;
            if overlay.time <= 0 {
                self.overlay = None;
            }
        }
        if self.title_time > 0 {
            self.title_time -= 1;
            // (Between its fades it looks the same: only the fades and their first and
            // last ticks change the HUD.)
            let [_, stay, fade_out] = self.title_times;
            changed |= self.title_time + 1 >= fade_out + stay || self.title_time <= fade_out;
            if self.title_time <= 0 {
                self.title = None;
                self.subtitle = None;
            }
        }
        if !self.deletions.is_empty() {
            let due: Vec<Signature> = {
                let (due, later) = std::mem::take(&mut self.deletions)
                    .into_iter()
                    .partition(|(_, at)| ticks >= *at);
                self.deletions = later;
                let due: Vec<(Signature, i32)> = due;
                due.into_iter().map(|(s, _)| s).collect()
            };
            if !due.is_empty() {
                changed = true;
                for signature in due {
                    self.delete_message(&signature, ticks);
                }
            }
        }
        changed
            || self
                .chat
                .iter()
                .any(|m| CHAT_FADE.contains(&ticks.wrapping_sub(m.added)))
    }

    /// The selected item is now this one.
    pub fn select(&mut self, stack: &Stack) {
        self.selected = (!stack.is_empty()).then(|| Arc::new(styled_name(stack)));
    }

    /// `setOverlayMessage`.
    pub fn set_overlay(&mut self, text: Tag, animated: bool) {
        self.overlay = Some(Overlay {
            text: Arc::new(text),
            time: OVERLAY_TICKS,
            animated,
        });
    }

    /// `BossHealthOverlay.shouldPlayMusic`: a bar asks for the boss music.
    pub fn music_boss(&self) -> bool {
        self.bosses.iter().any(|b| b.flags & 2 != 0)
    }

    /// `BossHealthOverlay.shouldCreateWorldFog`: a bar asks for world fog (bit 2).
    pub fn creates_world_fog(&self) -> bool {
        self.bosses.iter().any(|b| b.flags & 4 != 0)
    }

    /// `setNowPlaying`.
    pub fn now_playing(&mut self, song: Tag) {
        self.set_overlay(translation("record.nowPlaying", vec![song]), true);
    }

    pub fn set_title(&mut self, text: Tag) {
        self.title = Some(Arc::new(text));
        self.title_time = self.title_times.iter().sum();
    }

    pub fn set_subtitle(&mut self, text: Tag) {
        self.subtitle = Some(Arc::new(text));
    }

    /// `setTimes`: those that are not below 0.
    pub fn set_title_times(&mut self, times: [i32; 3]) {
        for (kept, new) in self.title_times.iter_mut().zip(times) {
            if new >= 0 {
                *kept = new;
            }
        }
        if self.title_time > 0 {
            self.title_time = self.title_times.iter().sum();
        }
    }

    /// `clearTitles`, and `resetTitleTimes` if it is to.
    pub fn clear_titles(&mut self, reset_times: bool) {
        self.title = None;
        self.subtitle = None;
        self.title_time = 0;
        if reset_times {
            self.title_times = TITLE_TIMES;
        }
    }

    /// `ChatComponent.addMessage`: only if a message from `source` shows.
    fn add(
        &mut self,
        ticks: i32,
        text: Tag,
        signature: Option<Signature>,
        tag: Option<ChatTag>,
        source: ChatSource,
    ) {
        if !self.abilities.shows(source) {
            return;
        }
        let received = unix_seconds();
        let chat = Arc::make_mut(&mut self.chat);
        if self.keep.stack
            && let Some(newest) = chat.first_mut()
            && newest.tag == tag
            && newest.source == source
            && *newest.content == text
        {
            // (A new one in its place: what was made of the old one is let go of. The
            // repeats' signatures are kept, so that any of them can be taken back.)
            let mut stacked = newest.stacked.clone();
            stacked.extend(newest.signature.clone());
            let over = stacked.len().saturating_sub(SIGNATURES);
            stacked.drain(..over);
            *newest = Arc::new(ChatMessage {
                added: ticks,
                signature,
                stacked,
                received,
                repeats: newest.repeats.saturating_add(1),
                ..ChatMessage::clone(newest)
            });
            return;
        }
        chat.insert(
            0,
            Arc::new(ChatMessage {
                added: ticks,
                content: Arc::new(text),
                tag,
                source,
                signature,
                stacked: Vec::new(),
                received,
                repeats: 1,
            }),
        );
        chat.truncate(self.keep.messages);
    }

    /// What the Chat option allows from now on (`refreshChatAbilities`): the chat shows
    /// what it lets through of the messages kept.
    pub fn set_abilities(&mut self, abilities: ChatAbilities) {
        if self.abilities != abilities {
            self.abilities = abilities;
            self.shown = None;
        }
    }

    /// Chat Delay, in seconds, from now on (`setMessageDelay`): none lets through every
    /// message held back.
    pub fn set_message_delay(&mut self, ticks: i32, seconds: f64) {
        let delay = (seconds * 1000.0) as i64;
        if delay == 0 && self.delay > 0 {
            self.flush_delayed(ticks);
        }
        self.delay = delay;
    }

    /// `ChatListener.tick` at `now` (milliseconds since 1970 began): with no delay,
    /// whatever is held back goes; else, a delay after the last message shown, the next
    /// that shows does (those that don't show go on the way).
    pub fn tick_delayed(&mut self, ticks: i32, now: i64) {
        self.tick_delayed_changed(ticks, now);
    }

    /// Same as [`Self::tick_delayed`], returning whether any delayed message was shown.
    pub fn tick_delayed_changed(&mut self, ticks: i32, now: i64) -> bool {
        if self.delay == 0 {
            if !self.delayed.is_empty() {
                self.flush_delayed(ticks);
                return true;
            }
            return false;
        }
        let mut released = false;
        if now >= self.previous_message_time + self.delay {
            while let Some(message) = self.delayed.pop_front() {
                released = true;
                if self.accept(message, ticks, now) {
                    break;
                }
            }
        }
        released
    }

    /// `acceptNextDelayedMessage`: the next message held back, now (the chat's "pending"
    /// line was clicked). Nothing when none is.
    pub fn accept_next_delayed(&mut self, ticks: i32, now: i64) {
        if let Some(message) = self.delayed.pop_front() {
            self.accept(message, ticks, now);
        }
    }

    /// `flushQueue`: every message held back, now.
    fn flush_delayed(&mut self, ticks: i32) {
        for message in std::mem::take(&mut self.delayed) {
            // (When does not matter: the time is forgotten after.)
            self.accept(message, ticks, 0);
        }
        self.previous_message_time = 0;
    }

    /// `handleMessage`: held back while there is a delay, else let through now.
    fn handle_message(&mut self, message: Delayed, ticks: i32, now: i64) {
        if self.delay > 0 {
            self.delayed.push_back(message);
        } else {
            self.accept(message, ticks, now);
        }
    }

    /// `Message.accept`: what a message held back does once let through. Whether it
    /// showed.
    fn accept(&mut self, message: Delayed, ticks: i32, now: i64) -> bool {
        let players = self.abilities.can_receive_player_messages();
        let shown = match message {
            Delayed::Player {
                text,
                signature,
                tag,
                shows,
            } => {
                let shown = shows && players;
                let processed = signature.clone();
                if shown {
                    self.add(ticks, text, signature, tag, ChatSource::Player);
                }
                self.mark_processed(processed.as_ref(), shown);
                shown
            }
            Delayed::Error { signature, text } => {
                self.mark_processed(signature.as_ref(), false);
                if players {
                    self.add(
                        ticks,
                        text,
                        None,
                        Some(ChatTag::error()),
                        ChatSource::Player,
                    );
                }
                players
            }
            Delayed::Disguised { text } => {
                if players {
                    self.add(
                        ticks,
                        text,
                        None,
                        Some(ChatTag::system()),
                        ChatSource::Player,
                    );
                }
                players
            }
        };
        if shown {
            self.previous_message_time = now;
        }
        shown
    }

    /// Nick Hider: the player's own entry in the list shows the default skin for `own`
    /// (its id), or its own skin (`None`); the list is made again when this changes.
    pub fn nick_set_default_skin(&mut self, own: Option<u128>) {
        if self.nick_skin != own {
            self.nick_skin = own;
            self.players = None;
        }
    }

    /// `ChatComponent.clearMessages(false)` (F3 + D): the messages held back are let
    /// through first (`flushQueue`), then every message goes, and those waiting to be
    /// taken away with them. What was typed stays in the history.
    pub fn clear_messages(&mut self, ticks: i32) {
        self.flush_delayed(ticks);
        self.deletions.clear();
        self.chat = Arc::default();
        self.shown = None;
    }

    /// From now on keeps the chat as `keep` says; what is past its length goes now.
    pub fn chat_set_keep(&mut self, keep: ChatKeep) {
        self.keep = keep;
        if self.chat.len() > keep.messages {
            Arc::make_mut(&mut self.chat).truncate(keep.messages);
        }
    }

    /// `handleSystemMessage` (`addServerSystemMessage`), if the Chat option lets the
    /// server's messages in.
    pub fn system_message(&mut self, ticks: i32, text: Tag) {
        if self.abilities.can_receive_system_messages() {
            let tag = Some(ChatTag::system_single_player());
            self.add(ticks, text, None, tag, ChatSource::SystemServer);
        }
    }

    /// The client's own line (`addClientSystemMessage`, as `debugFeedback` writes one):
    /// shown whatever the Chat option.
    pub fn client_message(&mut self, ticks: i32, text: Tag) {
        let tag = Some(ChatTag::system_single_player());
        self.add(ticks, text, None, tag, ChatSource::SystemClient);
    }

    /// `handleDisguisedChatMessage` at `now` (milliseconds since 1970 began).
    pub fn disguised(
        &mut self,
        ticks: i32,
        now: i64,
        message: &Tag,
        kind: &BoundChatType,
        types: &ChatTypes,
    ) -> Result<(), String> {
        let text = types.decorate(kind, message)?;
        self.handle_message(Delayed::Disguised { text }, ticks, now);
        Ok(())
    }

    /// `handlePlayerChat` at `now` (milliseconds of the epoch), of a sender the player
    /// list has (with what the client keeps of their chat) or not. Returns how many signed
    /// messages to tell the server were taken in, when it is time to; an error ends the
    /// connection.
    pub fn player_chat(
        &mut self,
        ticks: i32,
        now: i64,
        chat: &PlayerChat,
        sender: Option<&mut SenderChat>,
        types: &ChatTypes,
        receive: &ChatReceive<'_>,
    ) -> Result<Option<i32>, String> {
        let expected = self.session.next_index;
        self.session.next_index = expected.wrapping_add(1);
        if chat.global_index != expected {
            return Err("a chat message is missing or out of order".into());
        }
        let seen = chat
            .last_seen
            .iter()
            .map(|s| self.session.unpack(s))
            .collect::<Option<Vec<_>>>()
            .ok_or("a chat message refers to one that is not known")?;
        self.session.push(seen.clone(), chat.signature.as_ref());
        let validated = sender.and_then(|sender| {
            let message = sender.message(chat, seen);
            sender.validator.update_and_validate(message, now)
        });
        let Some(message) = validated else {
            // `handleChatMessageError`.
            let mut error = Compound::new();
            error.put("translate", Tag::String("chat.validation_error".into()));
            error.put("color", Tag::String("red".into()));
            error.put("italic", Tag::Byte(1));
            let text = types.decorate(&chat.kind, &Tag::Compound(error))?;
            let signature = chat.signature.clone();
            self.handle_message(Delayed::Error { signature, text }, ticks, now);
            return Ok(self.acknowledge_due());
        };
        // `ChatListener.handlePlayerChatMessage`: with Only Show Secure Chat, the words
        // signed rather than the server's.
        let displayed = if receive.only_secure {
            message.without_unsigned_content()
        } else {
            message.clone()
        };
        let content = displayed
            .unsigned_content
            .clone()
            .unwrap_or_else(|| Tag::String(displayed.content.clone()));
        let decorated = types.decorate(&chat.kind, &content)?;
        // `showMessageToPlayer`.
        let plain = StyledText::from_nbt_in(&decorated, receive.lang).plain();
        let trust = TrustLevel::evaluate(&message, &plain, now, receive.lang);
        let shows = !(receive.only_secure && trust == TrustLevel::NotSecure)
            && message.filter != FilterMask::FullyFiltered;
        let tag = match trust {
            TrustLevel::Secure => None,
            TrustLevel::Modified => Some(ChatTag::modified(&message.content)),
            TrustLevel::NotSecure => Some(ChatTag::not_secure()),
        };
        let text = match &message.filter {
            FilterMask::Partly(mask) if shows => {
                types.decorate(&chat.kind, &filtered(&message.content, mask))?
            }
            _ => decorated,
        };
        let delayed = Delayed::Player {
            text,
            signature: message.signature.clone(),
            tag,
            shows,
        };
        self.handle_message(delayed, ticks, now);
        Ok(self.acknowledge_due())
    }

    /// `markMessageAsProcessed` of a message with this signature (none: nothing to do),
    /// shown or not.
    fn mark_processed(&mut self, signature: Option<&Signature>, shown: bool) {
        if let Some(signature) = signature
            && self.session.seen.add_pending(signature, shown)
            && self.session.seen.offset() > ACK_AFTER
        {
            self.session.acknowledge = true;
        }
    }

    /// The acknowledgement `markMessageAsProcessed` found due, if any (a message let
    /// through by Chat Delay can make one due).
    pub fn acknowledge_due(&mut self) -> Option<i32> {
        if std::mem::take(&mut self.session.acknowledge) {
            self.take_acknowledgement()
        } else {
            None
        }
    }

    /// The signed messages the server is to be told of now, if any.
    pub fn take_acknowledgement(&mut self) -> Option<i32> {
        let offset = self.session.seen.take_offset();
        (offset > 0).then_some(offset)
    }

    /// What a message or a signed command sent now says the player has seen
    /// (`LastSeenMessagesTracker.generateAndApplyUpdate`): the signatures to sign with,
    /// and the update to send.
    pub fn last_seen_update(&mut self) -> (Vec<Signature>, play::LastSeenUpdate) {
        self.session.seen.update()
    }

    /// `handleDeleteChat`.
    pub fn delete_chat(&mut self, ticks: i32, packed: &PackedSignature) -> Result<(), String> {
        let signature = self
            .session
            .unpack(packed)
            .ok_or("the server deletes a chat message that is not known")?;
        self.session.seen.ignore_pending(&signature);
        // (One held back by Chat Delay just goes: `removeFromDelayedMessageQueue`.)
        let held = self.delayed.len();
        self.delayed.retain(|m| m.signature() != Some(&signature));
        if self.delayed.len() == held {
            self.delete_message(&signature, ticks);
        }
        Ok(())
    }

    /// `deleteMessageOrDelay`. One of the repeats stacked on a line (the Chat module's)
    /// is counted off it at once, the line staying as it is for the others; the last one
    /// left goes as vanilla's message does.
    fn delete_message(&mut self, signature: &Signature, ticks: i32) {
        let found = self
            .chat
            .iter()
            .position(|m| m.signature.as_ref() == Some(signature) || m.stacked.contains(signature));
        let Some(i) = found else {
            return;
        };
        if self.chat[i].repeats > 1 {
            let mut m = ChatMessage::clone(&self.chat[i]);
            if m.signature.as_ref() == Some(signature) {
                m.signature = m.stacked.pop();
            } else {
                m.stacked.retain(|s| s != signature);
            }
            m.repeats -= 1;
            Arc::make_mut(&mut self.chat)[i] = Arc::new(m);
            return;
        }
        let (added, received) = (self.chat[i].added, self.chat[i].received);
        if ticks < added + DELETION_DELAY {
            self.deletions
                .push((signature.clone(), added + DELETION_DELAY));
            return;
        }
        let mut marker = Compound::new();
        marker.put("translate", Tag::String("chat.deleted_marker".into()));
        marker.put("color", Tag::String("gray".into()));
        marker.put("italic", Tag::Byte(1));
        Arc::make_mut(&mut self.chat)[i] = Arc::new(ChatMessage {
            added,
            content: Arc::new(Tag::Compound(marker)),
            tag: Some(ChatTag::system()),
            source: ChatSource::SystemServer,
            signature: None,
            stacked: Vec::new(),
            received,
            repeats: 1,
        });
    }

    /// `BossHealthOverlay.update` at `now`. A change to a bar that is not there does
    /// nothing.
    pub fn boss_event(&mut self, id: u128, event: BossEvent, now: Instant) {
        let bosses = Arc::make_mut(&mut self.bosses);
        let at = bosses.iter().position(|b| b.id == id);
        match event {
            BossEvent::Add {
                name,
                progress,
                color,
                overlay,
                flags,
            } => {
                let bar = BossBar {
                    id,
                    name: Arc::new(name),
                    from: progress,
                    target: progress,
                    set: now,
                    color,
                    overlay,
                    flags,
                };
                // One that is there already keeps its place.
                match at {
                    Some(i) => bosses[i] = bar,
                    None => bosses.push(bar),
                }
            }
            BossEvent::Remove => bosses.retain(|b| b.id != id),
            change => {
                let Some(bar) = at.map(|i| &mut bosses[i]) else {
                    return;
                };
                match change {
                    BossEvent::Progress(progress) => {
                        bar.from = bar.progress(now);
                        bar.target = progress;
                        bar.set = now;
                    }
                    BossEvent::Name(name) => bar.name = Arc::new(name),
                    BossEvent::Style { color, overlay } => {
                        bar.color = color;
                        bar.overlay = overlay;
                    }
                    BossEvent::Properties { flags } => bar.flags = flags,
                    BossEvent::Add { .. } | BossEvent::Remove => {}
                }
            }
        }
    }

    /// `handleTabListCustomisation`: an empty text is none.
    pub fn set_tab_list(&mut self, header: Tag, footer: Tag) {
        let set = |was: &mut Option<Arc<Tag>>, t: Tag| {
            // (A translation is taken not to be empty.)
            let empty = StyledText::from_nbt_in(&t, &()).is_empty();
            let new = (!empty).then(|| Arc::new(t));
            let changed = *was != new;
            if changed {
                *was = new;
            }
            changed
        };
        let changed = [set(&mut self.header, header), set(&mut self.footer, footer)];
        if changed != [false; 2]
            && let Some((of, _)) = &mut self.players
        {
            // Of no revision there is: the list is made again.
            *of = [u64::MAX; 3];
        }
    }

    /// The connection goes back to configuration (`clearClientLevel`): the chat stays,
    /// what belongs to the play connection goes.
    pub fn reconfigure(&mut self) {
        *self = HudTextState {
            selected: self.selected.take(),
            overlay: self.overlay.take(),
            chat: std::mem::take(&mut self.chat),
            deletions: std::mem::take(&mut self.deletions),
            keep: self.keep,
            nick_skin: self.nick_skin,
            abilities: self.abilities,
            delay: self.delay,
            // (The chat's listener is the client's, not the connection's.)
            delayed: std::mem::take(&mut self.delayed),
            previous_message_time: self.previous_message_time,
            ..HudTextState::default()
        };
    }

    /// Takes the frame's texts into its record. `highlight` is how long the selected
    /// item's name still shows; the player list is made only when it is `wanted`.
    #[allow(clippy::too_many_arguments)]
    pub fn fill(
        &mut self,
        out: &mut HudTexts,
        highlight: i32,
        own_name: &str,
        wanted: bool,
        faces: bool,
        players: &PlayerInfos,
        teams: &Teams,
        scores: &Scoreboard,
    ) {
        out.selected = self
            .selected
            .clone()
            .filter(|_| highlight > 0)
            .map(|name| (name, highlight));
        out.overlay.clone_from(&self.overlay);
        out.title = self
            .title
            .clone()
            .filter(|_| self.title_time > 0)
            .map(|title| {
                let [fade_in, stay, fade_out] = self.title_times;
                Title {
                    title,
                    subtitle: self.subtitle.clone(),
                    time: self.title_time,
                    fade_in,
                    stay,
                    fade_out,
                }
            });
        out.chat = self.shown_chat();
        out.chat_queue = self.delayed.len();
        out.chat_abilities = self.abilities;
        out.bosses.clone_from(&self.bosses);
        self.refresh_lists(own_name, wanted, faces, players, teams, scores);
        out.sidebar = self.sidebar.as_ref().and_then(|(_, s)| s.clone());
        out.players = (self.players.as_ref())
            .filter(|_| wanted)
            .map(|(_, p)| p.clone());
    }

    /// Makes the sidebar, and the player list when it is `wanted`, again if what they are
    /// made of changed. Returns whether either shows something else than before.
    pub fn refresh_lists(
        &mut self,
        own_name: &str,
        wanted: bool,
        faces: bool,
        players: &PlayerInfos,
        teams: &Teams,
        scores: &Scoreboard,
    ) -> bool {
        let mut changed = false;
        let of = [scores.rev(), teams.rev()];
        if self.sidebar.as_ref().is_none_or(|(was, _)| *was != of) {
            let old = self.sidebar.take().and_then(|(_, s)| s);
            let mut new = scores.sidebar(own_name, teams);
            let sidebar = if new.as_ref() == old.as_deref() {
                old
            } else {
                changed = true;
                if let (Some(new), Some(old)) = (&mut new, &old) {
                    new.keep_texts(old);
                }
                new.map(Arc::new)
            };
            self.sidebar = Some((of, sidebar));
        }
        let of = [players.rev(), scores.rev(), teams.rev()];
        if wanted && self.players.as_ref().is_none_or(|(was, _)| *was != of) {
            let mut new = self.player_list(faces, players, teams, scores);
            let list = match self.players.take() {
                Some((_, old)) if *old == new => old,
                old => {
                    changed = true;
                    if let Some((_, old)) = &old {
                        new.keep_texts(old);
                    }
                    Arc::new(new)
                }
            };
            self.players = Some((of, list));
        }
        changed
    }

    /// The chat as it shows (`refreshTrimmedMessages` with the visible messages' filter):
    /// all of it unless the Chat option hides some, made again only when the chat changed.
    fn shown_chat(&mut self) -> Arc<Vec<Arc<ChatMessage>>> {
        if !self.abilities.has_any_restrictions() {
            self.shown = None;
            return self.chat.clone();
        }
        if let Some((of, shown)) = &self.shown
            && Arc::ptr_eq(of, &self.chat)
        {
            return shown.clone();
        }
        let abilities = self.abilities;
        let shown: Arc<Vec<_>> = Arc::new(
            self.chat
                .iter()
                .filter(|m| abilities.shows(m.source))
                .cloned()
                .collect(),
        );
        self.shown = Some((self.chat.clone(), shown.clone()));
        shown
    }

    /// `PlayerTabOverlay`'s players, in its order, and how they show.
    fn player_list(
        &self,
        faces: bool,
        players: &PlayerInfos,
        teams: &Teams,
        scores: &Scoreboard,
    ) -> PlayerList {
        let mut listed: Vec<_> = players.iter().filter(|(_, p)| p.listed).collect();
        let team = |name: &str| teams.team_of(name).map_or("", |t| t.name.as_str());
        listed.sort_by(|(a_id, a), (b_id, b)| {
            let spectator = |mode: i32| mode == play::SPECTATOR;
            b.list_order
                .cmp(&a.list_order)
                .then(spectator(a.game_mode).cmp(&spectator(b.game_mode)))
                .then_with(|| {
                    // `String.compareTo`: by UTF-16 units.
                    team(&a.name)
                        .encode_utf16()
                        .cmp(team(&b.name).encode_utf16())
                })
                .then_with(|| ignoring_case(&a.name, &b.name))
                .then(a_id.cmp(b_id))
        });
        listed.truncate(LISTED);
        let players = listed
            .into_iter()
            .map(|(id, p)| {
                let spectator = p.game_mode == play::SPECTATOR;
                let name = match &p.display_name {
                    Some(name) => name.clone(),
                    None => teams.decorated(&p.name, Tag::String(p.name.clone())),
                };
                let name = if spectator {
                    let mut c = Compound::new();
                    c.put("text", Tag::String(String::new()));
                    c.put("italic", Tag::Byte(1));
                    c.put("extra", Tag::List(vec![name]));
                    Tag::Compound(c)
                } else {
                    name
                };
                ListedPlayer {
                    id,
                    name: Arc::new(name),
                    spectator,
                    latency: p.latency,
                    score: scores.list_score(&p.name).map(|(v, t)| (v, Arc::new(t))),
                    skin: Arc::new(SkinSource::Player {
                        id,
                        // (Nick Hider: the default skin for the id.)
                        textures: p.textures.clone().filter(|_| self.nick_skin != Some(id)),
                    }),
                    show_hat: p.show_hat,
                    flipped: matches!(p.name.as_str(), "Dinnerbone" | "Grumm"),
                }
            })
            .collect();
        PlayerList {
            header: self.header.clone(),
            footer: self.footer.clone(),
            players,
            scores: match scores.list_hearts() {
                None => ListScores::None,
                Some(false) => ListScores::Numbers,
                Some(true) => ListScores::Hearts,
            },
            faces,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn text(s: &str) -> Tag {
        Tag::String(s.to_owned())
    }

    /// The frame's texts, with nothing but `state` to take them from.
    fn shown(state: &mut HudTextState) -> HudTexts {
        let mut out = HudTexts::default();
        state.fill(
            &mut out,
            0,
            "Kai",
            false,
            false,
            &PlayerInfos::default(),
            &Teams::default(),
            &Scoreboard::default(),
        );
        out
    }

    fn plain(tag: &Tag) -> String {
        StyledText::from_nbt_in(tag, &()).plain()
    }

    #[test]
    fn titles_fade_by_the_times_they_were_given() {
        let mut s = HudTextState::default();
        // A subtitle alone shows nothing, and waits for its title.
        s.set_subtitle(text("under"));
        assert_eq!(shown(&mut s).title, None);
        s.set_title(text("Title"));
        let t = shown(&mut s).title.unwrap();
        assert_eq!((t.time, t.fade_in, t.stay, t.fade_out), (100, 10, 70, 20));
        assert_eq!(
            (&*t.title, t.subtitle.as_deref()),
            (&text("Title"), Some(&text("under")))
        );
        s.tick(1);
        assert_eq!(shown(&mut s).title.unwrap().time, 99);
        // New times start a title that shows again; those below 0 stay.
        s.set_title_times([5, -1, 0]);
        let t = shown(&mut s).title.unwrap();
        assert_eq!((t.time, t.fade_in, t.stay, t.fade_out), (75, 5, 70, 0));
        for tick in 2..76 {
            s.tick(tick);
        }
        assert_eq!(shown(&mut s).title.unwrap().time, 1);
        s.tick(76);
        assert_eq!(shown(&mut s).title, None);
        // The subtitle went with it; the times did not.
        s.set_title(text("Again"));
        let t = shown(&mut s).title.unwrap();
        assert_eq!((t.time, t.subtitle), (75, None));
        s.clear_titles(false);
        assert_eq!(shown(&mut s).title, None);
        s.set_title(text("Again"));
        assert_eq!(shown(&mut s).title.unwrap().time, 75);
        s.clear_titles(true);
        s.set_title(text("Again"));
        assert_eq!(shown(&mut s).title.unwrap().time, 100);
        // Times set while nothing shows start nothing.
        s.clear_titles(true);
        s.set_title_times([1, 1, 1]);
        assert_eq!(shown(&mut s).title, None);
    }

    #[test]
    fn a_message_over_the_hotbar_shows_for_three_seconds() {
        let mut s = HudTextState::default();
        s.set_overlay(text("Low"), false);
        let o = shown(&mut s).overlay.unwrap();
        assert_eq!((&*o.text, o.time, o.animated), (&text("Low"), 60, false));
        for tick in 0..59 {
            s.tick(tick);
        }
        assert_eq!(shown(&mut s).overlay.unwrap().time, 1);
        s.tick(59);
        assert_eq!(shown(&mut s).overlay, None);
        s.now_playing(text("cat"));
        let o = shown(&mut s).overlay.unwrap();
        assert!(o.animated);
        let c = o.text.as_compound().unwrap();
        assert_eq!(c.string("translate"), Some("record.nowPlaying"));
        assert_eq!(c.list("with"), [text("cat")]);
    }

    fn kind(id: usize) -> BoundChatType {
        BoundChatType {
            kind: ChatTypeRef::Id(id),
            name: text("Kai"),
            target: None,
        }
    }

    fn types() -> ChatTypes {
        let entry = |id: &str, data| RegistryEntry {
            id: id.to_owned(),
            data,
        };
        let mut chat = Compound::new();
        chat.put("translation_key", text("%s>%s"));
        chat.put(
            "parameters",
            Tag::List(vec![text("content"), text("target")]),
        );
        let mut style = Compound::new();
        style.put("color", text("red"));
        chat.put("style", Tag::Compound(style));
        let mut own = Compound::new();
        own.put("chat", Tag::Compound(chat));
        ChatTypes::from_registry(&[
            entry("minecraft:chat", None),
            entry("minecraft:msg_command_outgoing", None),
            entry("example:own", Some(Tag::Compound(own))),
        ])
    }

    fn signature(n: u8) -> Signature {
        Box::new([n; play::SIGNATURE_BYTES])
    }

    /// Messages taken in as they are by default, in the goldens' English.
    fn english() -> &'static ChatReceive<'static> {
        static R: std::sync::OnceLock<std::collections::HashMap<String, String>> =
            std::sync::OnceLock::new();
        Box::leak(Box::new(ChatReceive {
            only_secure: false,
            lang: R.get_or_init(crate::secure_chat::tests::english),
        }))
    }

    /// An unsigned message, from a player without a chat session.
    fn said(index: i32, content: &str) -> PlayerChat {
        PlayerChat {
            global_index: index,
            sender: 1,
            index: 0,
            signature: None,
            content: content.to_owned(),
            time: 1000,
            salt: 0,
            last_seen: Vec::new(),
            unsigned_content: None,
            filter: FilterMask::PassThrough,
            kind: kind(0),
        }
    }

    /// A player who signs what he says with the secure chat goldens' key, and the
    /// client's view of his chat session.
    struct Bob {
        key: crate::chat::LocalChatSession,
        index: i32,
        chat: SenderChat,
    }

    fn bob() -> Bob {
        use crate::secure_chat::tests as secure;
        Bob {
            key: crate::chat::LocalChatSession::new(
                secure::SESSION,
                crate::chat::tests::keys(),
                secure::SENDER,
            )
            .unwrap(),
            index: 0,
            chat: secure::sender(i64::MAX / 4),
        }
    }

    impl Bob {
        /// His next message, signed, having seen `seen`.
        fn says(&mut self, global_index: i32, content: &str, seen: &[Signature]) -> PlayerChat {
            let signature = self.key.sign(content, 1000, 7, seen).unwrap();
            self.index += 1;
            PlayerChat {
                sender: crate::secure_chat::tests::SENDER,
                index: self.index - 1,
                signature: Some(signature),
                salt: 7,
                last_seen: seen.iter().cloned().map(PackedSignature::Full).collect(),
                ..said(global_index, content)
            }
        }

        fn chat(&mut self) -> Option<&mut SenderChat> {
            Some(&mut self.chat)
        }
    }

    /// A player listed without a chat session (`ACCEPT_UNSIGNED`).
    fn kai() -> SenderChat {
        SenderChat::new(false)
    }

    #[test]
    fn only_messages_shown_and_not_taken_back_are_acknowledged() {
        let t = types();
        let mut s = HudTextState::default();
        let mut bob = bob();
        let mut hidden = bob.says(0, "hidden", &[]);
        hidden.filter = FilterMask::FullyFiltered;
        s.player_chat(0, 0, &hidden, bob.chat(), &t, english())
            .unwrap();
        let shown_ = bob.says(1, "shown", &[]);
        s.player_chat(0, 0, &shown_, bob.chat(), &t, english())
            .unwrap();
        // From someone not listed: an error line, its signature counted as not shown.
        s.player_chat(0, 0, &bob.says(2, "unknown", &[]), None, &t, english())
            .unwrap();
        let back = bob.says(3, "taken back", &[]);
        s.player_chat(0, 0, &back, bob.chat(), &t, english())
            .unwrap();
        s.delete_chat(0, &PackedSignature::Full(back.signature.unwrap()))
            .unwrap();
        // Unsigned ones are not counted.
        s.player_chat(0, 0, &said(4, "plain"), Some(&mut kai()), &t, english())
            .unwrap();
        let (seen, update) = s.last_seen_update();
        assert_eq!(seen, [shown_.signature.unwrap()]);
        assert_eq!(update.offset, 4);
    }

    /// What the newest messages say (their content argument), the newest first.
    fn said_in(s: &mut HudTextState) -> Vec<String> {
        shown(s)
            .chat
            .iter()
            .map(|m| match m.content.as_compound() {
                Some(c) if !c.list("with").is_empty() => plain(&c.list("with")[1]),
                _ => plain(&m.content),
            })
            .collect()
    }

    #[test]
    fn chat_delay_lets_one_message_through_each_delay_after_the_last_shown() {
        let t = types();
        let mut s = HudTextState::default();
        s.set_message_delay(0, 2.0);
        for (i, w) in ["one", "two", "three"].into_iter().enumerate() {
            s.player_chat(1, 0, &said(i as i32, w), Some(&mut kai()), &t, english())
                .unwrap();
        }
        s.disguised(1, 0, &text("four"), &kind(0), &t).unwrap();
        let o = shown(&mut s);
        assert!(o.chat.is_empty());
        assert_eq!(o.chat_queue, 4);
        // Nothing has shown yet: the first tick lets one through, at its tick.
        s.tick_delayed(2, 10_000);
        assert_eq!(said_in(&mut s), ["one"]);
        assert_eq!(shown(&mut s).chat[0].added, 2);
        s.tick_delayed(3, 11_999);
        assert_eq!(shown(&mut s).chat_queue, 3);
        s.tick_delayed(4, 12_000);
        assert_eq!(said_in(&mut s), ["two", "one"]);
        // The pending line's click: the next at once, and the delay counts from it.
        s.accept_next_delayed(5, 12_500);
        assert_eq!(said_in(&mut s), ["three", "two", "one"]);
        s.tick_delayed(6, 14_000);
        assert_eq!(shown(&mut s).chat_queue, 1);
        // No delay: what is left goes at once, and so does what comes after.
        s.set_message_delay(7, 0.0);
        assert_eq!(said_in(&mut s)[0], "four");
        assert_eq!(shown(&mut s).chat_queue, 0);
        s.player_chat(8, 0, &said(3, "five"), Some(&mut kai()), &t, english())
            .unwrap();
        assert_eq!(said_in(&mut s)[0], "five");
        // A click with nothing held back does nothing.
        s.accept_next_delayed(9, 15_000);
        assert_eq!(shown(&mut s).chat.len(), 5);
    }

    #[test]
    fn chat_delay_skips_what_does_not_show_and_counts_what_it_lets_through() {
        let t = types();
        let mut s = HudTextState::default();
        s.set_message_delay(0, 1.0);
        let only = &ChatReceive {
            only_secure: true,
            ..*english()
        };
        let mut bob = bob();
        // Not secure, so not shown: passed over in the same tick as the next.
        s.player_chat(0, 0, &said(0, "plain"), Some(&mut kai()), &t, only)
            .unwrap();
        let signed = bob.says(1, "signed", &[]);
        s.player_chat(0, 1000, &signed, bob.chat(), &t, only)
            .unwrap();
        let taken_back = bob.says(2, "taken back", &[]);
        s.player_chat(0, 1000, &taken_back, bob.chat(), &t, only)
            .unwrap();
        // Signed messages count as seen only once they are let through.
        assert_eq!(s.last_seen_update().1.offset, 0);
        // Taken back while held: it just goes, and is not counted.
        s.delete_chat(0, &PackedSignature::Full(taken_back.signature.unwrap()))
            .unwrap();
        assert_eq!(shown(&mut s).chat_queue, 2);
        s.tick_delayed(1, 5000);
        assert_eq!(said_in(&mut s), ["signed"]);
        assert_eq!(shown(&mut s).chat_queue, 0);
        let (seen, update) = s.last_seen_update();
        assert_eq!((seen, update.offset), (vec![signed.signature.unwrap()], 1));
        // Kept through a reconfiguration.
        s.player_chat(0, 0, &said(3, "later"), Some(&mut kai()), &t, english())
            .unwrap();
        s.reconfigure();
        assert_eq!(shown(&mut s).chat_queue, 1);
    }

    /// F3 + D (`clearMessages(false)`): a message held back by Chat Delay goes through
    /// first (it counts as seen), then the chat is empty; the messages after it show.
    #[test]
    fn clearing_the_chat_lets_through_what_is_held_back_and_empties_it() {
        let t = types();
        let mut s = HudTextState::default();
        s.client_message(0, text("client"));
        s.system_message(0, text("server"));
        s.set_message_delay(0, 2.0);
        let mut bob = bob();
        let signed = bob.says(0, "held", &[]);
        s.player_chat(0, 1000, &signed, bob.chat(), &t, english())
            .unwrap();
        assert_eq!(shown(&mut s).chat_queue, 1);
        assert_eq!(s.last_seen_update().1.offset, 0);
        s.clear_messages(0);
        assert!(said_in(&mut s).is_empty());
        assert_eq!(shown(&mut s).chat_queue, 0);
        let (seen, _) = s.last_seen_update();
        assert_eq!(seen, vec![signed.signature.unwrap()]);
        s.client_message(0, text("after"));
        assert_eq!(said_in(&mut s), ["after"]);
    }

    #[test]
    fn the_chat_option_hides_players_then_the_server_but_never_the_client() {
        use crate::chat_abilities::ChatAbilities;
        use ruthenium_protocol::packets::ChatVisibility;
        let t = types();
        let mut s = HudTextState::default();
        let player = |s: &mut HudTextState, i: i32, w: &str| {
            s.player_chat(0, 0, &said(i, w), Some(&mut kai()), &t, english())
                .unwrap();
        };
        player(&mut s, 0, "hi");
        s.system_message(0, text("server"));
        s.client_message(0, text("client"));
        s.set_abilities(ChatAbilities::of(ChatVisibility::System));
        let o = shown(&mut s);
        assert_eq!(o.chat_abilities, ChatAbilities::of(ChatVisibility::System));
        assert_eq!(said_in(&mut s), ["client", "server"]);
        // What comes in that does not show is not kept either.
        player(&mut s, 1, "unseen");
        s.disguised(0, 0, &text("psst"), &kind(0), &t).unwrap();
        s.system_message(0, text("server 2"));
        assert_eq!(said_in(&mut s), ["server 2", "client", "server"]);
        s.set_abilities(ChatAbilities::of(ChatVisibility::Hidden));
        s.system_message(0, text("server 3"));
        s.client_message(0, text("client 2"));
        assert_eq!(said_in(&mut s), ["client 2", "client"]);
        // Shown again, the messages kept come back.
        s.set_abilities(ChatAbilities::default());
        assert_eq!(
            said_in(&mut s),
            ["client 2", "server 2", "client", "server", "hi"]
        );
        // (The same list while nothing changes.)
        s.set_abilities(ChatAbilities::of(ChatVisibility::System));
        let a = shown(&mut s).chat;
        assert!(Arc::ptr_eq(&a, &shown(&mut s).chat));
        assert_eq!(a.len(), 4);
    }

    #[test]
    fn kinds_of_message_are_written_as_the_registry_says() {
        let t = types();
        let content = text("hello");
        let d = t.decorate(&kind(0), &content).unwrap();
        let c = d.as_compound().unwrap();
        assert_eq!(c.string("translate"), Some("chat.type.text"));
        assert_eq!(c.list("with"), [text("Kai"), text("hello")]);
        assert_eq!(c.string("color"), None);
        let to = BoundChatType {
            target: Some(text("Efe")),
            ..kind(1)
        };
        let d = t.decorate(&to, &content).unwrap();
        let c = d.as_compound().unwrap();
        assert_eq!(
            c.string("translate"),
            Some("commands.message.display.outgoing")
        );
        assert_eq!(c.list("with"), [text("Efe"), text("hello")]);
        assert_eq!(
            (c.string("color"), c.boolean("italic")),
            (Some("gray"), Some(true))
        );
        let d = t.decorate(&kind(2), &content).unwrap();
        let c = d.as_compound().unwrap();
        assert_eq!(c.list("with"), [text("hello"), text("")]);
        assert_eq!(c.string("color"), Some("red"));
        assert!(t.decorate(&kind(3), &content).is_err());
        let direct = BoundChatType {
            kind: ChatTypeRef::Direct(Box::new(ChatTypes::vanilla("emote_command"))),
            ..kind(0)
        };
        let d = t.decorate(&direct, &content).unwrap();
        assert_eq!(
            d.as_compound().unwrap().string("translate"),
            Some("chat.type.emote")
        );
    }

    #[test]
    fn messages_are_marked_by_how_far_they_can_be_trusted() {
        let mut s = HudTextState::default();
        let t = types();
        let mut tag = |chat: &PlayerChat, now: i64, sender: Option<&mut SenderChat>| {
            s.session.next_index = chat.global_index;
            s.player_chat(5, now, chat, sender, &t, english()).unwrap();
            let m = shown(&mut s).chat[0].clone();
            assert_eq!(m.added, 5);
            m.tag.clone()
        };
        let mut bob = bob();
        assert_eq!(tag(&bob.says(0, "hi", &[]), 1000, bob.chat()), None);
        assert_eq!(
            tag(&said(1, "hi"), 1000, Some(&mut kai())),
            Some(ChatTag::not_secure())
        );
        // A signature counts for seven minutes.
        assert_eq!(tag(&bob.says(2, "hi", &[]), 421_000, bob.chat()), None);
        assert_eq!(
            tag(&bob.says(3, "hi", &[]), 421_001, bob.chat()),
            Some(ChatTag::not_secure())
        );
        // A signature the session's key didn't make: the chain is broken for good.
        let mut forged = said(4, "hi");
        forged.signature = Some(signature(1));
        forged.sender = crate::secure_chat::tests::SENDER;
        let mut broken = self::bob();
        assert_eq!(tag(&forged, 1000, broken.chat()), Some(ChatTag::error()));
        assert_eq!(
            tag(&broken.says(5, "hi", &[]), 1000, broken.chat()),
            Some(ChatTag::error())
        );
        let mut shows = |index, unsigned: Tag| PlayerChat {
            unsigned_content: Some(unsigned),
            ..bob.says(index, "hi", &[])
        };
        let oh_hi = shows(6, text("oh hi!"));
        let no = shows(7, text("no"));
        let mut fancy = Compound::new();
        fancy.put("text", text("hi"));
        fancy.put("font", text("minecraft:alt"));
        let fancy = shows(8, Tag::Compound(fancy));
        assert_eq!(tag(&oh_hi, 1000, bob.chat()), None);
        assert_eq!(tag(&no, 1000, bob.chat()), Some(ChatTag::modified("hi")));
        assert_eq!(tag(&fancy, 1000, bob.chat()), Some(ChatTag::modified("hi")));
        assert_eq!(
            tag(&bob.says(9, "hi", &[]), 1000, None),
            Some(ChatTag::error())
        );
        let m = shown(&mut s).chat[0].clone();
        assert!(plain(&m.content).contains("chat.type.text"));
        let with = m.content.as_compound().unwrap().list("with").to_vec();
        assert_eq!(plain(&with[1]), "chat.validation_error");
        // The server's own.
        s.system_message(9, text("Saved"));
        s.disguised(9, 0, &text("psst"), &kind(0), &t).unwrap();
        let chat = shown(&mut s).chat;
        assert_eq!(chat[1].content, Arc::new(text("Saved")));
        assert_eq!(
            [chat[0].tag.clone(), chat[1].tag.clone()],
            [
                Some(ChatTag::system()),
                Some(ChatTag::system_single_player())
            ]
        );
        assert_eq!(chat.len(), 12);
    }

    #[test]
    fn only_show_secure_chat_shows_what_was_signed_or_nothing() {
        let mut s = HudTextState::default();
        let t = types();
        let only = &ChatReceive {
            only_secure: true,
            ..*english()
        };
        let mut bob = bob();
        let no = PlayerChat {
            unsigned_content: Some(text("no")),
            ..bob.says(0, "hi", &[])
        };
        s.player_chat(0, 1000, &no, bob.chat(), &t, only).unwrap();
        let m = shown(&mut s).chat[0].clone();
        assert_eq!(m.tag, None);
        let with = m.content.as_compound().unwrap().list("with").to_vec();
        assert_eq!(with[1], text("hi"));
        // Not secure: not shown, but counted as seen.
        let late = bob.says(1, "late", &[]);
        s.player_chat(0, 421_001, &late, bob.chat(), &t, only)
            .unwrap();
        s.player_chat(0, 0, &said(2, "plain"), Some(&mut kai()), &t, only)
            .unwrap();
        assert_eq!(shown(&mut s).chat.len(), 1);
        let (seen, update) = s.last_seen_update();
        assert_eq!(update.offset, 2);
        assert_eq!(seen, [no.signature.unwrap()]);
    }

    #[test]
    fn filters_hide_parts_of_a_message_or_all_of_it() {
        let mut s = HudTextState::default();
        let t = types();
        let mut chat = said(0, "so bad 😀 x");
        // Units 3, 4 and 5, and the second half of the face.
        chat.filter = FilterMask::Partly(vec![0b0011_1000, 0b0000_0001]);
        s.player_chat(0, 0, &chat, Some(&mut kai()), &t, english())
            .unwrap();
        let with = |s: &mut HudTextState| {
            let m = shown(s).chat[0].clone();
            m.content.as_compound().unwrap().list("with")[1].clone()
        };
        let Tag::Compound(c) = with(&mut s) else {
            panic!()
        };
        let parts = c.list("extra");
        assert_eq!(parts[0], text("so "));
        let hidden = parts[1].as_compound().unwrap();
        assert_eq!(
            (hidden.string("text"), hidden.string("color")),
            (Some("###"), Some("dark_gray"))
        );
        assert!(plain(&parts[3]) == "#" && plain(&parts[4]) == " x");
        // Nothing of it: no message.
        let mut chat = said(1, "bad");
        chat.filter = FilterMask::FullyFiltered;
        s.player_chat(0, 0, &chat, Some(&mut kai()), &t, english())
            .unwrap();
        assert_eq!(shown(&mut s).chat.len(), 1);
        assert_eq!(
            filtered("ab", &[0xFF, 0xFF])
                .as_compound()
                .unwrap()
                .list("extra")
                .len(),
            1
        );
    }

    #[test]
    fn the_server_is_told_of_every_65_signed_messages() {
        let mut s = HudTextState::default();
        let t = types();
        let mut bob = bob();
        let mut kai = kai();
        let mut last = None;
        for n in 0..64 {
            let chat = bob.says(n, "x", &[]);
            assert_eq!(
                s.player_chat(0, 0, &chat, bob.chat(), &t, english())
                    .unwrap(),
                None
            );
            last = Some(chat);
        }
        // Unsigned ones do not count, nor the same one again.
        let unsigned = said(64, "x");
        assert_eq!(
            s.player_chat(0, 0, &unsigned, Some(&mut kai), &t, english())
                .unwrap(),
            None
        );
        let again = PlayerChat {
            global_index: 65,
            ..last.unwrap()
        };
        assert_eq!(
            s.player_chat(0, 0, &again, bob.chat(), &t, english())
                .unwrap(),
            None
        );
        let next = bob.says(66, "x", &[]);
        assert_eq!(
            s.player_chat(0, 0, &next, bob.chat(), &t, english())
                .unwrap(),
            Some(65)
        );
        assert_eq!(s.take_acknowledgement(), None);
        let next = bob.says(67, "x", &[]);
        assert_eq!(
            s.player_chat(0, 0, &next, bob.chat(), &t, english())
                .unwrap(),
            None
        );
        assert_eq!(s.take_acknowledgement(), Some(1));
        // A message that does not follow the last ends the connection.
        assert!(
            s.player_chat(0, 0, &said(3, "x"), Some(&mut kai), &t, english())
                .is_err()
        );
    }

    #[test]
    fn signatures_are_kept_for_messages_to_refer_to() {
        let mut s = HudTextState::default();
        let t = types();
        let mut bob = bob();
        let a = bob.says(0, "a", &[]);
        s.player_chat(0, 0, &a, bob.chat(), &t, english()).unwrap();
        let a = a.signature.unwrap();
        // The second saw the first, and one that only it knows.
        let mut b = bob.says(1, "b", &[signature(9), a.clone()]);
        b.last_seen = vec![
            PackedSignature::Full(signature(9)),
            PackedSignature::Cached(0),
        ];
        s.player_chat(0, 0, &b, bob.chat(), &t, english()).unwrap();
        // Signed over what the packed signatures stand for.
        assert_eq!(shown(&mut s).chat[0].tag, None);
        // The newest first: its own, then what it saw, the last seen first.
        assert_eq!(
            s.session.signatures,
            [b.signature.unwrap(), a, signature(9)]
        );
        let mut c = said(2, "c");
        c.last_seen = vec![PackedSignature::Cached(3)];
        assert!(
            s.player_chat(0, 0, &c, Some(&mut kai()), &t, english())
                .is_err()
        );
        for n in 10..150u8 {
            s.session.push(Vec::new(), Some(&signature(n)));
        }
        assert_eq!(s.session.signatures.len(), 128);
        assert_eq!(s.session.signatures[0], signature(149));
    }

    #[test]
    fn deleted_messages_show_for_three_seconds_first() {
        let mut s = HudTextState::default();
        let t = types();
        let mut bob = bob();
        let bad = bob.says(0, "bad", &[]);
        s.player_chat(100, 0, &bad, bob.chat(), &t, english())
            .unwrap();
        let worse = bob.says(1, "worse", &[]);
        s.player_chat(100, 0, &worse, bob.chat(), &t, english())
            .unwrap();
        let cached = |i| PackedSignature::Cached(i);
        // The older one long after, at once.
        s.delete_chat(160, &cached(1)).unwrap();
        let chat = shown(&mut s).chat;
        assert_eq!(plain(&chat[1].content), "chat.deleted_marker");
        assert_eq!(
            (chat[1].added, chat[1].tag.clone()),
            (100, Some(ChatTag::system()))
        );
        assert!(plain(&chat[0].content).contains("chat.type.text"));
        // A new one when it has been seen.
        let new = bob.says(2, "new", &[]);
        s.player_chat(200, 0, &new, bob.chat(), &t, english())
            .unwrap();
        s.delete_chat(210, &cached(0)).unwrap();
        s.tick(259);
        let is_gone =
            |s: &mut HudTextState| plain(&shown(s).chat[0].content) == "chat.deleted_marker";
        assert!(!is_gone(&mut s));
        s.tick(260);
        assert!(is_gone(&mut s));
        assert!(s.deletions.is_empty());
        // One that is not known ends the connection.
        assert!(s.delete_chat(300, &cached(3)).is_err());
    }

    #[test]
    fn the_chat_module_keeps_more_and_stacks_repeats_in_a_row() {
        let mut s = HudTextState::default();
        let longer = ChatKeep {
            messages: 500,
            stack: true,
        };
        s.chat_set_keep(longer);
        for i in 0..600 {
            s.system_message(i, text(&i.to_string()));
        }
        assert_eq!(shown(&mut s).chat.len(), 500);
        // The same words again, right after: counted on the newest, which shows anew.
        s.system_message(700, text("599"));
        s.system_message(701, text("599"));
        let chat = shown(&mut s).chat;
        assert_eq!(chat.len(), 500);
        assert_eq!(
            (plain(&chat[0].content).as_str(), chat[0].repeats),
            ("599", 3)
        );
        assert_eq!((chat[0].added, chat[1].repeats), (701, 1));
        assert!(chat[0].received > 1_700_000_000, "{}", chat[0].received);
        // Only in a row, and only the same mark: a player's "599" is another message.
        s.system_message(702, text("x"));
        s.system_message(703, text("599"));
        let chat = shown(&mut s).chat;
        assert_eq!(
            (chat[0].repeats, chat[1].repeats, chat[2].repeats),
            (1, 1, 3)
        );
        let t = types();
        s.player_chat(704, 0, &said(0, "599"), Some(&mut kai()), &t, english())
            .unwrap();
        assert_eq!(shown(&mut s).chat[0].repeats, 1);
        // Kept through a reconfiguration; back to vanilla's, the oldest go at once and
        // repeats are added again.
        s.reconfigure();
        s.system_message(705, text("y"));
        s.system_message(706, text("y"));
        assert_eq!(shown(&mut s).chat[0].repeats, 2);
        s.chat_set_keep(ChatKeep::VANILLA);
        assert_eq!(shown(&mut s).chat.len(), 100);
        s.system_message(707, text("y"));
        let chat = shown(&mut s).chat;
        assert_eq!((chat[0].repeats, chat[1].repeats, chat.len()), (1, 2, 100));
    }

    #[test]
    fn a_repeat_taken_back_is_counted_off_its_stacked_line() {
        let t = types();
        let mut s = HudTextState::default();
        s.chat_set_keep(ChatKeep {
            messages: 100,
            stack: true,
        });
        let mut bob = bob();
        let hi: Vec<PlayerChat> = (0..3).map(|i| bob.says(i, "hi", &[])).collect();
        for m in &hi {
            s.player_chat(0, 0, m, bob.chat(), &t, english()).unwrap();
        }
        let line = |s: &mut HudTextState| {
            let chat = shown(s).chat;
            (chat.len(), plain(&chat[0].content), chat[0].repeats)
        };
        let hi_line = line(&mut s);
        assert_eq!((hi_line.0, hi_line.2), (1, 3));
        let back = |s: &mut HudTextState, m: &PlayerChat| {
            let packed = PackedSignature::Full(m.signature.clone().unwrap());
            s.delete_chat(1000, &packed).unwrap();
        };
        // An older repeat, then the newest: each counted off, the line staying.
        back(&mut s, &hi[1]);
        assert_eq!(line(&mut s), (1, hi_line.1.clone(), 2));
        back(&mut s, &hi[2]);
        assert_eq!(line(&mut s), (1, hi_line.1.clone(), 1));
        // Taken back twice, the second time it is no longer there.
        back(&mut s, &hi[1]);
        assert_eq!(line(&mut s), (1, hi_line.1.clone(), 1));
        // The last one left goes as vanilla's does.
        back(&mut s, &hi[0]);
        assert_eq!(line(&mut s), (1, "chat.deleted_marker".to_owned(), 1));
    }

    #[test]
    fn the_chat_keeps_a_hundred_messages_through_a_reconfiguration() {
        let mut s = HudTextState::default();
        for i in 0..120 {
            s.system_message(i, text(&i.to_string()));
        }
        let chat = shown(&mut s).chat;
        assert_eq!((chat.len(), chat[0].added, chat[99].added), (100, 119, 20));
        // What has been published stays as it was.
        s.system_message(120, text("new"));
        assert_eq!((chat[0].added, shown(&mut s).chat[0].added), (119, 120));
        s.set_title(text("t"));
        s.set_overlay(text("o"), false);
        s.set_tab_list(text("h"), text(""));
        s.session.next_index = 7;
        s.boss_event(1, boss("b", 1.0), Instant::now());
        s.reconfigure();
        let after = shown(&mut s);
        assert!(after.chat.len() == 100 && after.overlay.is_some());
        assert!(after.title.is_none() && after.bosses.is_empty());
        assert_eq!((s.session.next_index, s.header), (0, None));
    }

    fn boss(name: &str, progress: f32) -> BossEvent {
        BossEvent::Add {
            name: text(name),
            progress,
            color: 1,
            overlay: 2,
            flags: 0,
        }
    }

    #[test]
    fn boss_bars_stay_in_order_and_fill_over_a_tenth_of_a_second() {
        let mut s = HudTextState::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        s.boss_event(1, boss("a", 0.5), at(0));
        s.boss_event(2, boss("b", 1.0), at(0));
        s.boss_event(1, BossEvent::Progress(1.0), at(1000));
        let bars = shown(&mut s).bosses;
        let a = &bars[0];
        let progress = [999, 1000, 1050, 1100, 5000].map(|ms| a.progress(at(ms)));
        assert_eq!(progress, [0.5, 0.5, 0.75, 1.0, 1.0]);
        // Set again on the way, it goes on from where it is.
        s.boss_event(1, BossEvent::Progress(0.0), at(1050));
        let a = shown(&mut s).bosses[0].clone();
        assert_eq!((a.progress(at(1050)), a.progress(at(1150))), (0.75, 0.0));
        s.boss_event(2, BossEvent::Name(text("c")), at(2000));
        s.boss_event(
            2,
            BossEvent::Style {
                color: 6,
                overlay: 0,
            },
            at(2000),
        );
        s.boss_event(2, BossEvent::Properties { flags: 5 }, at(2000));
        let b = shown(&mut s).bosses[1].clone();
        assert_eq!(
            (&*b.name, b.color, b.overlay, b.flags),
            (&text("c"), 6, 0, 5)
        );
        // Added again it keeps its place; what is not there is not changed.
        s.boss_event(1, boss("again", 0.25), at(3000));
        s.boss_event(9, BossEvent::Progress(0.5), at(3000));
        let names: Vec<Tag> = shown(&mut s)
            .bosses
            .iter()
            .map(|b| (*b.name).clone())
            .collect();
        assert_eq!(names, [text("again"), text("c")]);
        s.boss_event(1, BossEvent::Remove, at(4000));
        assert_eq!(shown(&mut s).bosses.len(), 1);
    }

    #[test]
    fn the_player_list_is_in_order_and_only_there_when_wanted() {
        let mut players = PlayerInfos::default();
        let entry = |uuid, name: &str| play::PlayerInfoEntry {
            uuid,
            name: Some(name.into()),
            listed: Some(true),
            latency: Some(20),
            game_mode: Some(0),
            ..Default::default()
        };
        let mut entries = vec![
            entry(1, "zed"),
            entry(2, "Ann"),
            entry(3, "bob"),
            entry(4, "Spec"),
            entry(5, "first"),
            entry(6, "hidden"),
        ];
        entries[3].game_mode = Some(play::SPECTATOR);
        entries[4].list_order = Some(1);
        entries[5].listed = Some(false);
        entries[2].display_name = Some(Some(text("Bobby")));
        entries[2].show_hat = Some(false);
        players.update(play::PLAYER_INFO_ADD, &entries);
        let mut teams = Teams::default();
        let params = play::TeamParameters {
            display_name: text(""),
            prefix: text("<"),
            suffix: text(">"),
            name_tag_visibility: 0,
            collision_rule: 0,
            color: None,
            options: 0,
        };
        teams.apply("a", 0, Some(&params), &["zed".to_owned()]);
        let mut scores = Scoreboard::default();
        scores.set_objective("o", 0, Some(text("")), true, None);
        scores.set_display(play::DISPLAY_SLOT_LIST, "o");
        scores.set_score("Ann", "o", 13, None, None);
        let mut s = HudTextState::default();
        let mut out = HudTexts::default();
        let mut fill = |s: &mut HudTextState, wanted, scores: &Scoreboard| {
            s.fill(&mut out, 0, "Kai", wanted, true, &players, &teams, scores);
            out.players.clone()
        };
        assert_eq!(fill(&mut s, false, &scores), None);
        let list = fill(&mut s, true, &scores).unwrap();
        let ids: Vec<u128> = list.players.iter().map(|p| p.id).collect();
        // By order, spectators last, then by team (none first), then by name.
        assert_eq!(ids, [5, 2, 3, 1, 4]);
        let of = |id| list.players.iter().find(|p| p.id == id).unwrap();
        assert_eq!(plain(&of(1).name), "<zed>");
        assert_eq!(*of(3).name, text("Bobby"));
        assert!(!of(3).show_hat && of(2).show_hat);
        assert_eq!(
            of(4).name.as_compound().unwrap().boolean("italic"),
            Some(true)
        );
        assert!(of(4).spectator && !of(2).spectator);
        assert_eq!(of(2).score.as_ref().unwrap().0, 13);
        assert_eq!((of(1).score.as_ref(), of(1).latency), (None, 20));
        assert_eq!((list.scores, list.faces), (ListScores::Hearts, true));
        // The same one until something changes.
        let again = fill(&mut s, true, &scores).unwrap();
        assert!(Arc::ptr_eq(&list, &again));
        s.set_tab_list(text("Top"), text(""));
        let list = fill(&mut s, true, &scores).unwrap();
        assert_eq!(
            (list.header.as_deref(), &list.footer),
            (Some(&text("Top")), &None)
        );
        scores.set_score("Ann", "o", 14, None, None);
        let list = fill(&mut s, true, &scores).unwrap();
        assert_eq!(list.players[1].score.as_ref().unwrap().0, 14);
    }

    #[test]
    fn nick_hider_shows_the_own_entry_with_the_default_skin_for_its_id() {
        let mut players = PlayerInfos::default();
        let skin = ruthenium_protocol::packets::Property {
            name: "textures".into(),
            value: "e30=".into(),
            signature: Some("signed".into()),
        };
        let entry = |uuid, name: &str| play::PlayerInfoEntry {
            uuid,
            name: Some(name.into()),
            properties: vec![skin.clone()],
            listed: Some(true),
            game_mode: Some(0),
            ..Default::default()
        };
        players.update(play::PLAYER_INFO_ADD, &[entry(7, "Me"), entry(8, "Other")]);
        let (teams, scores) = (Teams::default(), Scoreboard::default());
        let mut s = HudTextState::default();
        let mut out = HudTexts::default();
        let mut fill = |s: &mut HudTextState| {
            s.fill(&mut out, 0, "Me", true, true, &players, &teams, &scores);
            out.players.clone().unwrap()
        };
        let textures = |list: &PlayerList, id| match &*list
            .players
            .iter()
            .find(|p| p.id == id)
            .unwrap()
            .skin
        {
            SkinSource::Player { id: of, textures } => (*of, textures.clone()),
            SkinSource::Profile(_) => panic!("a list entry's skin is its player's"),
        };
        let own = fill(&mut s);
        assert_eq!(textures(&own, 7), (7, Some(skin.clone())));
        s.nick_set_default_skin(Some(7));
        let hidden = fill(&mut s);
        assert_eq!(textures(&hidden, 7), (7, None));
        assert_eq!(textures(&hidden, 8), (8, Some(skin.clone())));
        // The same list until it changes back, kept through a reconfiguration.
        s.nick_set_default_skin(Some(7));
        assert!(Arc::ptr_eq(&hidden, &fill(&mut s)));
        s.reconfigure();
        assert_eq!(textures(&fill(&mut s), 7), (7, None));
        s.nick_set_default_skin(None);
        assert_eq!(textures(&fill(&mut s), 7), (7, Some(skin)));
    }

    #[test]
    fn the_sidebar_is_made_again_only_when_something_changed() {
        let mut scores = Scoreboard::default();
        scores.set_objective("o", 0, Some(text("O")), false, None);
        scores.set_display(play::DISPLAY_SLOT_SIDEBAR, "o");
        let mut s = HudTextState::default();
        let fill = |s: &mut HudTextState, scores: &Scoreboard| {
            let mut out = HudTexts::default();
            let (players, teams) = (PlayerInfos::default(), Teams::default());
            s.fill(&mut out, 0, "Kai", false, false, &players, &teams, scores);
            out.sidebar.unwrap()
        };
        let first = fill(&mut s, &scores);
        assert!(Arc::ptr_eq(&first, &fill(&mut s, &scores)));
        scores.set_score("Kai", "o", 1, None, None);
        assert_eq!(fill(&mut s, &scores).lines.len(), 1);
    }

    #[test]
    fn what_stays_the_same_in_the_sidebar_keeps_its_arcs() {
        let (players, teams) = (PlayerInfos::default(), Teams::default());
        let mut scores = Scoreboard::default();
        scores.set_objective("o", 0, Some(text("O")), false, None);
        scores.set_display(play::DISPLAY_SLOT_SIDEBAR, "o");
        for (owner, score) in [("a", 3), ("b", 2), ("c", 1)] {
            scores.set_score(owner, "o", score, None, None);
        }
        let mut s = HudTextState::default();
        let refresh = |s: &mut HudTextState, scores: &Scoreboard| {
            let changed = s.refresh_lists("Kai", false, false, &players, &teams, scores);
            (changed, s.sidebar.clone().unwrap().1.unwrap())
        };
        let (changed, first) = refresh(&mut s, &scores);
        assert!(changed);
        // The lowest goes to the top: the others' names and scores move down with it.
        scores.set_score("c", "o", 5, None, None);
        let (changed, second) = refresh(&mut s, &scores);
        assert!(changed && Arc::ptr_eq(&second.title, &first.title));
        assert_eq!(
            *second.lines[0].1,
            *scores.sidebar("Kai", &teams).unwrap().lines[0].1
        );
        for (new, old) in [(0, 2), (1, 0), (2, 1)] {
            let (new, old) = (&second.lines[new], &first.lines[old]);
            assert!(Arc::ptr_eq(&new.0, &old.0));
            assert_eq!(Arc::ptr_eq(&new.1, &old.1), *new.0 != text("c"));
        }
        // The same score again, and one that does not show, change nothing.
        scores.set_score("c", "o", 5, None, None);
        scores.set_objective("other", 0, Some(text("Other")), false, None);
        scores.set_score("c", "other", 9, None, None);
        let (changed, third) = refresh(&mut s, &scores);
        assert!(!changed && Arc::ptr_eq(&third, &second));
    }

    #[test]
    fn what_stays_the_same_in_the_player_list_keeps_its_arcs() {
        let (teams, mut scores) = (Teams::default(), Scoreboard::default());
        scores.set_objective("o", 0, Some(text("")), false, None);
        scores.set_display(play::DISPLAY_SLOT_LIST, "o");
        scores.set_score("Ann", "o", 1, None, None);
        scores.set_score("Bob", "o", 1, None, None);
        let entry = |uuid, name: &str| play::PlayerInfoEntry {
            uuid,
            name: Some(name.into()),
            listed: Some(true),
            ..Default::default()
        };
        let mut players = PlayerInfos::default();
        players.update(play::PLAYER_INFO_ADD, &[entry(1, "Ann"), entry(2, "Bob")]);
        let mut s = HudTextState::default();
        let refresh = |s: &mut HudTextState, players: &PlayerInfos, scores: &Scoreboard| {
            let changed = s.refresh_lists("Kai", true, true, players, &teams, scores);
            (changed, s.players.clone().unwrap().1)
        };
        let same = |new: &ListedPlayer, old: &ListedPlayer| {
            let score = |p: &ListedPlayer| p.score.clone().unwrap().1;
            [
                Arc::ptr_eq(&new.name, &old.name),
                Arc::ptr_eq(&new.skin, &old.skin),
                Arc::ptr_eq(&score(new), &score(old)),
            ]
        };
        let (_, first) = refresh(&mut s, &players, &scores);
        // One before them, one with another score, and one whose latency is another.
        players.update(play::PLAYER_INFO_ADD, &[entry(3, "Aaa")]);
        scores.set_score("Bob", "o", 2, None, None);
        let ping = play::PlayerInfoEntry {
            uuid: 1,
            latency: Some(80),
            ..Default::default()
        };
        players.update(0, std::slice::from_ref(&ping));
        let (changed, second) = refresh(&mut s, &players, &scores);
        assert!(changed);
        assert_eq!(second.players[1].latency, 80);
        assert_eq!(same(&second.players[1], &first.players[0]), [true; 3]);
        assert_eq!(
            same(&second.players[2], &first.players[1]),
            [true, true, false]
        );
        // The same said again.
        players.update(0, &[ping]);
        let (changed, again) = refresh(&mut s, &players, &scores);
        assert!(!changed && Arc::ptr_eq(&again, &second));
        // Another header leaves the rest; the same one is no change.
        s.set_tab_list(text("Top"), text("End"));
        let (changed, headed) = refresh(&mut s, &players, &scores);
        assert!(changed);
        assert_eq!(same(&headed.players[1], &second.players[1]), [true; 3]);
        s.set_tab_list(text("Top"), text("Other"));
        let (changed, footed) = refresh(&mut s, &players, &scores);
        assert!(changed && footed.footer.as_deref() == Some(&text("Other")));
        let header = |l: &PlayerList| l.header.clone().unwrap();
        assert!(Arc::ptr_eq(&header(&footed), &header(&headed)));
        s.set_tab_list(text("Top"), text("Other"));
        let (changed, last) = refresh(&mut s, &players, &scores);
        assert!(!changed && Arc::ptr_eq(&last, &footed));
    }

    #[test]
    fn the_selected_items_name_shows_while_it_is_highlighted() {
        let mut s = HudTextState::default();
        let stack = Stack {
            identity: 1,
            item: 1,
            count: 1,
            c: Arc::new(crate::item::Components {
                custom_name: Some(Arc::new(text("Mine"))),
                ..Default::default()
            }),
            ..Stack::empty()
        };
        s.select(&stack);
        let mut out = HudTexts::default();
        let mut fill = |s: &mut HudTextState, highlight| {
            s.fill(
                &mut out,
                highlight,
                "Kai",
                false,
                false,
                &PlayerInfos::default(),
                &Teams::default(),
                &Scoreboard::default(),
            );
            out.selected.clone().map(|(t, left)| (plain(&t), left))
        };
        assert_eq!(fill(&mut s, 40), Some(("Mine".to_owned(), 40)));
        assert_eq!(fill(&mut s, 0), None);
        s.select(&Stack::empty());
        assert_eq!(fill(&mut s, 40), None);
    }
}
