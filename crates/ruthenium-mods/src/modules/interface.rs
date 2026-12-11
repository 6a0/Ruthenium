//! The game's own HUD parts as modules: the chat, the boss bars, the player list and the
//! sidebar.
//!
//! The editor moves and sizes them as any module, but what shows is the game's own part:
//! each says where and how in the frame's [`HudParts`] ([`HudModule::place_part`]), and
//! the HUD lays the part out as vanilla does and moves it there
//! ([`ruthenium_ui::hud::PartPlace`]). Each is as large as the part was last drawn
//! ([`crate::HudCtx::hud_parts`]); in the editor, a part that shows nothing shows a
//! sketch of itself instead. Each starts where the game puts its part, and while it is
//! there, as large, the part is drawn exactly where the game draws it.
//!
//! They are on from the start, so that the game looks as it does until one is moved or
//! one of its settings is changed; turned off, the part is not drawn at all
//! ([`HudModule::interface_hide_part`]). The chat's history still shows while the chat
//! is open (T), where the game puts it: that is where the player reads and types.

use ruthenium_ui::hud::{
    BossPart, ChatPart, ChatStamps, HudParts, ListPart, ListPing, PartPlace, SidebarPart,
};
use ruthenium_ui::modern::Symbol;

use crate::module::{
    Category, GLYPH_HEIGHT, HudCtx, HudModule, Kind, LINE_HEIGHT, Painter, SettingDef,
};
use crate::place::{Anchor, Placement};
use crate::profile::Profile;

const WHITE: u32 = 0xFFFF_FFFF;
/// `ChatFormatting.GRAY` and `YELLOW`.
const GREY: u32 = 0xFFAA_AAAA;
const YELLOW: u32 = 0xFFFF_FF55;

#[derive(Debug)]
pub(crate) struct Chat;

/// Its settings, in order.
const CHAT_STAMPS: usize = 0;
const CHAT_STACK: usize = 1;
const CHAT_HISTORY: usize = 2;
const CHAT_BACKGROUND: usize = 3;

/// The messages each History keeps.
const CHAT_KEPT: [usize; 3] = [100, 500, 1000];
/// A Background setting's choices, and the ground's strength each gives (`None`: as the
/// game's options have it).
const GROUND_CHOICES: &[(&str, &str)] = &[
    ("options", "As Options"),
    ("off", "Off"),
    ("quarter", "25%"),
    ("half", "50%"),
    ("three_quarters", "75%"),
    ("full", "100%"),
];
const CHAT_GROUNDS: [Option<f32>; 6] = [
    None,
    Some(0.0),
    Some(0.25),
    Some(0.5),
    Some(0.75),
    Some(1.0),
];
/// The chat's room as the game's options start (`ChatComponent`: 320 wide and its ground
/// 12 more, ten lines of 9): its size before it is first drawn.
const CHAT_BOX: [f32; 2] = [332.0, 90.0];
/// What the editor shows in a chat that shows nothing, the newest last.
const CHAT_SAMPLE: [(&str, u32); 4] = [
    ("<Steve> Anyone up for a duel?", WHITE),
    ("Alex joined the game", YELLOW),
    ("<Alex> Sure, at spawn", WHITE),
    ("<Steve> gg", WHITE),
];

/// How many messages the chat keeps and whether repeats in a row are stacked: as the
/// Chat module says while it is on, else as the game keeps them (100, not stacked).
/// (Not hidden with the HUD: the history stays when the HUD is.)
pub fn chat_keep(profile: &Profile) -> (usize, bool) {
    let Some(i) = crate::module::by_id(Chat.id()) else {
        return (CHAT_KEPT[0], false);
    };
    let state = profile.state(i);
    let value = |k: usize| state.values.get(k).copied().unwrap_or(0);
    if !state.enabled {
        return (CHAT_KEPT[0], false);
    }
    let kept = CHAT_KEPT[value(CHAT_HISTORY).min(CHAT_KEPT.len() - 1)];
    (kept, value(CHAT_STACK) != 0)
}

impl HudModule for Chat {
    fn id(&self) -> &'static str {
        "chat"
    }
    fn name(&self) -> &'static str {
        "Chat"
    }
    fn about(&self) -> &'static str {
        "The game's chat where you put it, with timestamps and repeats stacked"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::Chat
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn interface_hide_part(&self, parts: &mut HudParts) {
        parts.off.chat = true;
    }
    /// Where the game puts it: from the left edge, the bottom of its lowest line 40
    /// units over the screen's (`ChatComponent.BOTTOM_MARGIN`,
    /// `ChatComponent.java:47`, `:148`).
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::BottomLeft, 0.0, -40.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 4] = [
            SettingDef::choice(
                "timestamps",
                "Timestamps",
                "The time each message came, before it",
                &[
                    ("off", "Off"),
                    ("minutes", "HH:MM"),
                    ("seconds", "HH:MM:SS"),
                ],
            ),
            SettingDef::switch(
                "stack",
                "Stack Repeats",
                "A repeat right after itself counts on it: (x3)",
                false,
            ),
            SettingDef::choice(
                "history",
                "History",
                "Messages kept to scroll back through",
                &[("100", "100"), ("500", "500"), ("1000", "1000")],
            ),
            SettingDef::choice(
                "background",
                "Background",
                "Instead of the Text Background Opacity option",
                GROUND_CHOICES,
            ),
        ];
        &SETTINGS
    }
    fn place_part(
        &self,
        cx: &HudCtx<'_>,
        values: &[usize],
        place: Option<PartPlace>,
        parts: &mut HudParts,
    ) {
        let value = |k: usize| values.get(k).copied().unwrap_or(0);
        parts.chat = Some(ChatPart {
            place,
            stamps: match value(CHAT_STAMPS) {
                0 => ChatStamps::Off,
                1 => ChatStamps::Minutes,
                _ => ChatStamps::Seconds,
            },
            utc_offset: cx.utc_offset,
            background: CHAT_GROUNDS[value(CHAT_BACKGROUND).min(CHAT_GROUNDS.len() - 1)],
            lines: CHAT_KEPT[value(CHAT_HISTORY).min(CHAT_KEPT.len() - 1)],
        });
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        let size = cx.hud_parts.chat.unwrap_or(CHAT_BOX);
        if cx.preview && !cx.hud_parts.chat_lines {
            chat_sketch(values, size, p);
        }
        Some(size)
    }
}

/// A few lines in the chat's manner at the bottom of its room, with its stamps and a
/// stacked count as its settings say.
fn chat_sketch(values: &[usize], [w, h]: [f32; 2], p: &mut Painter<'_>) {
    let value = |k: usize| values.get(k).copied().unwrap_or(0);
    // (As Options: the option's own start, a half: `ARGB.black(0.5)`.)
    let ground = CHAT_GROUNDS[value(CHAT_BACKGROUND).min(CHAT_GROUNDS.len() - 1)].unwrap_or(0.5);
    let ground = ((ground * 255.0) as u32) << 24;
    let stamp = match value(CHAT_STAMPS) {
        0 => "",
        1 => "[12:34]",
        _ => "[12:34:56]",
    };
    let indent = if stamp.is_empty() {
        0.0
    } else {
        p.width(&format!("{stamp} "))
    };
    let lines = ((h / LINE_HEIGHT) as usize).min(CHAT_SAMPLE.len());
    for (i, (text, colour)) in CHAT_SAMPLE.iter().rev().take(lines).enumerate() {
        let bottom = h - i as f32 * LINE_HEIGHT;
        if ground >> 24 != 0 {
            p.fill(0.0, bottom - LINE_HEIGHT, w, LINE_HEIGHT, ground);
        }
        let y = bottom - GLYPH_HEIGHT;
        if !stamp.is_empty() {
            p.text(format_args!("{stamp}"), 4.0, y, GREY, true);
        }
        p.text(format_args!("{text}"), 4.0 + indent, y, *colour, true);
        if i == 0 && value(CHAT_STACK) != 0 {
            let x = 4.0 + indent + p.width(text);
            p.text(format_args!(" (x3)"), x, y, GREY, true);
        }
    }
}

#[derive(Debug)]
pub(crate) struct BossBar;

/// The bar's size (`BossHealthOverlay.BAR_WIDTH`, `BAR_HEIGHT`).
const BAR: [f32; 2] = [182.0, 5.0];

impl HudModule for BossBar {
    fn id(&self) -> &'static str {
        "boss_bar"
    }
    fn name(&self) -> &'static str {
        "Boss Bar"
    }
    fn about(&self) -> &'static str {
        "The bars of bosses and events where you put them"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::BossBar
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn interface_hide_part(&self, parts: &mut HudParts) {
        parts.off.bosses = true;
    }
    /// Where the game puts them: in the middle, the first name's top 3 units down (its
    /// bar at 12, `BossHealthOverlay.java:63`, the name a line over it, `:72`).
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Top, 0.0, 3.0)
    }
    fn place_part(
        &self,
        _cx: &HudCtx<'_>,
        _values: &[usize],
        place: Option<PartPlace>,
        parts: &mut HudParts,
    ) {
        parts.bosses = Some(BossPart { place });
    }
    fn draw(&self, cx: &HudCtx<'_>, _: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        if let Some(size) = cx.hud_parts.bosses {
            return Some(size);
        }
        if !cx.preview {
            return None;
        }
        // An ender dragon's: a name over a pink bar, most of it full.
        let name = "Ender Dragon";
        let x = (0.5 * (BAR[0] - p.width(name))).floor();
        p.text(format_args!("{name}"), x, 0.0, WHITE, true);
        let y = LINE_HEIGHT;
        p.fill(0.0, y, BAR[0], BAR[1], 0xFF4C_1044);
        p.fill(0.0, y, (0.7 * BAR[0]).round(), BAR[1], 0xFFE8_3CC8);
        Some([BAR[0], LINE_HEIGHT + BAR[1]])
    }
}

#[derive(Debug)]
pub(crate) struct PlayerList;

/// Its settings, in order.
const LIST_PING: usize = 0;
const LIST_HEADS: usize = 1;
const LIST_ROWS: usize = 2;

/// The game's rows to a column (`PlayerTabOverlay.java:141`).
const LIST_ROWS_VANILLA: i32 = 20;
const LIST_ROWS_KIND: Kind = Kind::Slider {
    min: 5,
    max: 80,
    step: 5,
    suffix: "",
};
/// What the editor shows in a list that is not up: names and latencies.
const LIST_SAMPLE: [(&str, i32); 4] = [("Steve", 24), ("Alex", 87), ("Notch", 212), ("jeb_", 455)];
/// The list's grounds (`PlayerTabOverlay.java:191`, `:192`), and a face's colour in
/// the sketch.
const LIST_GROUND: u32 = 0x8000_0000;
const LIST_SLOT: u32 = 0x20FF_FFFF;
const LIST_FACE: u32 = 0xFFB0_7A56;

impl HudModule for PlayerList {
    fn id(&self) -> &'static str {
        "player_list"
    }
    fn name(&self) -> &'static str {
        "Player List"
    }
    fn about(&self) -> &'static str {
        "The players (Tab) where you put them, with their ping in milliseconds"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::PlayerList
    }
    fn default_enabled(&self) -> bool {
        true
    }
    fn interface_hide_part(&self, parts: &mut HudParts) {
        parts.off.list = true;
    }
    /// Where the game puts it: in the middle, its ground from 9 units down (the first
    /// line at 10, `PlayerTabOverlay.java:159`, the ground a unit over it, `:180`).
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Top, 0.0, 9.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 3] = [
            SettingDef::choice(
                "ping",
                "Ping",
                "The game's bars, or each latency in milliseconds",
                &[("bars", "Bars"), ("number", "Number"), ("both", "Both")],
            ),
            SettingDef::switch(
                "heads",
                "Heads",
                "Players' faces, where the server checks accounts",
                true,
            ),
            SettingDef {
                key: "rows",
                label: "Rows",
                detail: "Players in a column before the next (the game's: 20)",
                kind: LIST_ROWS_KIND,
                default: 3,
            },
        ];
        &SETTINGS
    }
    fn place_part(
        &self,
        _cx: &HudCtx<'_>,
        values: &[usize],
        place: Option<PartPlace>,
        parts: &mut HudParts,
    ) {
        let value = |k: usize| values.get(k).copied().unwrap_or(0);
        parts.list = Some(ListPart {
            place,
            ping: list_ping(value(LIST_PING)),
            heads: values.get(LIST_HEADS).is_none_or(|v| *v != 0),
            rows: values
                .get(LIST_ROWS)
                .map_or(LIST_ROWS_VANILLA, |v| list_rows(*v)),
        });
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        if let Some(size) = cx.hud_parts.list {
            return Some(size);
        }
        cx.preview.then(|| list_sketch(values, p))
    }
}

fn list_ping(value: usize) -> ListPing {
    match value {
        0 => ListPing::Bars,
        1 => ListPing::Number,
        _ => ListPing::Both,
    }
}

/// The rows a column the Rows setting's value gives.
fn list_rows(value: usize) -> i32 {
    match LIST_ROWS_KIND {
        Kind::Slider { min, max, step, .. } => (min + value as i32 * step).clamp(min, max),
        _ => LIST_ROWS_VANILLA,
    }
}

/// How many bars a latency shows, and its colour as a number
/// (`PlayerTabOverlay.extractPingIcon`'s steps; as the HUD writes it).
fn list_latency(latency: i32) -> (usize, u32) {
    match latency {
        ..0 => (0, 0xFFFF_5555),
        0..150 => (5, 0xFF55_FF55),
        150..300 => (4, 0xFFFF_FF55),
        300..600 => (3, 0xFFFF_AA00),
        600..1000 => (2, 0xFFFF_5555),
        _ => (1, 0xFFAA_0000),
    }
}

/// A short list in the game's manner, as the settings would show it; its size.
fn list_sketch(values: &[usize], p: &mut Painter<'_>) -> [f32; 2] {
    let value = |k: usize| values.get(k).copied().unwrap_or(0);
    let ping = list_ping(value(LIST_PING));
    let heads = values.get(LIST_HEADS).is_none_or(|v| *v != 0);
    let per_column = values
        .get(LIST_ROWS)
        .map_or(LIST_ROWS_VANILLA, |v| list_rows(*v));
    let face = if heads { 9.0 } else { 0.0 };
    let name_width = LIST_SAMPLE
        .iter()
        .map(|(n, _)| p.width(n))
        .fold(0.0, f32::max);
    let number_width = LIST_SAMPLE
        .iter()
        .map(|(_, l)| p.width(&l.to_string()))
        .fold(0.0, f32::max);
    let ping_width = match ping {
        ListPing::Bars => 13.0,
        ListPing::Number => number_width + 3.0,
        ListPing::Both => number_width + 14.0,
    };
    let slot = face + name_width + ping_width;
    let count = LIST_SAMPLE.len() as i32;
    let rows = count.min(per_column.max(1));
    let columns = (count + rows - 1) / rows;
    let all = slot * columns as f32 + (columns - 1) as f32 * 5.0;
    let size = [all + 2.0, rows as f32 * LINE_HEIGHT + 1.0];
    p.fill(0.0, 0.0, size[0], size[1], LIST_GROUND);
    for (i, (name, latency)) in LIST_SAMPLE.iter().enumerate() {
        let (column, row) = (i as i32 / rows, i as i32 % rows);
        let left = 1.0 + column as f32 * (slot + 5.0);
        let top = 1.0 + row as f32 * LINE_HEIGHT;
        p.fill(left, top, slot, GLYPH_HEIGHT, LIST_SLOT);
        if heads {
            p.fill(left, top, GLYPH_HEIGHT, GLYPH_HEIGHT, LIST_FACE);
        }
        p.text(format_args!("{name}"), left + face, top, WHITE, true);
        let (bars, colour) = list_latency(*latency);
        if ping != ListPing::Number {
            // Five bars, rising to the right, those of the latency lit.
            let x = left + slot - 11.0;
            for k in 0..5 {
                let h = 2.0 + k as f32 * 1.5;
                let lit = if k < bars { 0xFF00_FF21 } else { 0xFF5B_5B5B };
                p.fill(x + 2.0 * k as f32, top + 8.0 - h, 1.0, h, lit);
            }
        }
        if ping != ListPing::Bars {
            let text = latency.to_string();
            let right = left + slot - if ping == ListPing::Both { 12.0 } else { 1.0 };
            p.text(
                format_args!("{text}"),
                right - p.width(&text),
                top,
                colour,
                true,
            );
        }
    }
    size
}

#[derive(Debug)]
pub(crate) struct Scoreboard;

/// Its settings, in order.
const BOARD_NUMBERS: usize = 0;
const BOARD_TITLE: usize = 1;
const BOARD_BACKGROUND: usize = 2;
const BOARD_SHADOW: usize = 3;

/// What the editor shows in a sidebar that is not up: a title, and names with their
/// scores, the highest first (as the game sorts them).
const BOARD_TITLE_SAMPLE: &str = "Kills";
const BOARD_SAMPLE: [(&str, &str); 4] = [
    ("Steve", "12"),
    ("Alex", "9"),
    ("Notch", "4"),
    ("jeb_", "1"),
];
/// A score's colour (`StyledFormat.SIDEBAR_DEFAULT`: `ChatFormatting.RED`).
const RED: u32 = 0xFFFF_5555;

impl HudModule for Scoreboard {
    fn id(&self) -> &'static str {
        "scoreboard"
    }
    fn name(&self) -> &'static str {
        "Scoreboard"
    }
    fn about(&self) -> &'static str {
        "The sidebar's scores where you put them, with or without the red numbers"
    }
    fn category(&self) -> Category {
        Category::Interface
    }
    fn symbol(&self) -> Symbol {
        Symbol::Scoreboard
    }
    fn default_enabled(&self) -> bool {
        true
    }
    /// At the right, a unit from the edge (`Hud.displayScoreboardSidebar`,
    /// `Hud.java:711`), with the middle of a titled sidebar of four lines. The game's
    /// own sidebar stands as high as its lines make it (its lines' bottom a third of
    /// their height under the screen's middle): until the module is moved it is where
    /// the game drew it ([`HudModule::interface_part_origin`]).
    fn default_placement(&self) -> Placement {
        Placement::new(Anchor::Right, -1.0, -11.0)
    }
    fn settings(&self) -> &'static [SettingDef] {
        const SETTINGS: [SettingDef; 4] = [
            SettingDef::switch(
                "numbers",
                "Score Numbers",
                "The red numbers at the right (words a server writes there stay)",
                true,
            ),
            SettingDef::switch(
                "title",
                "Title",
                "The objective's name over the scores",
                true,
            ),
            SettingDef::choice(
                "background",
                "Background",
                "Instead of the game's 30% (40% under the title)",
                GROUND_CHOICES,
            ),
            SettingDef::switch(
                "shadow",
                "Text Shadow",
                "Words with a shadow, as the chat's",
                false,
            ),
        ];
        &SETTINGS
    }
    fn interface_hide_part(&self, parts: &mut HudParts) {
        parts.off.sidebar = true;
    }
    fn interface_part_origin(&self, cx: &HudCtx<'_>) -> Option<[f32; 2]> {
        cx.hud_parts.sidebar.map(|[x, y, ..]| [x, y])
    }
    fn place_part(
        &self,
        _cx: &HudCtx<'_>,
        values: &[usize],
        place: Option<PartPlace>,
        parts: &mut HudParts,
    ) {
        let on = |k: usize| values.get(k).is_none_or(|v| *v != 0);
        let ground = values.get(BOARD_BACKGROUND).copied().unwrap_or(0);
        parts.sidebar = Some(SidebarPart {
            place,
            numbers: on(BOARD_NUMBERS),
            title: on(BOARD_TITLE),
            background: CHAT_GROUNDS[ground.min(CHAT_GROUNDS.len() - 1)],
            shadow: values.get(BOARD_SHADOW).is_some_and(|v| *v != 0),
        });
    }
    fn draw(&self, cx: &HudCtx<'_>, values: &[usize], p: &mut Painter<'_>) -> Option<[f32; 2]> {
        if let Some([_, _, w, h]) = cx.hud_parts.sidebar {
            return Some([w, h]);
        }
        cx.preview.then(|| board_sketch(values, p))
    }
}

/// A sidebar in the game's manner, as the settings would show it; its size.
fn board_sketch(values: &[usize], p: &mut Painter<'_>) -> [f32; 2] {
    let on = |k: usize| values.get(k).is_none_or(|v| *v != 0);
    let (numbers, titled) = (on(BOARD_NUMBERS), on(BOARD_TITLE));
    let shadow = values.get(BOARD_SHADOW).is_some_and(|v| *v != 0);
    let ground = values.get(BOARD_BACKGROUND).copied().unwrap_or(0);
    let (ground, title_ground) = match CHAT_GROUNDS[ground.min(CHAT_GROUNDS.len() - 1)] {
        None => (0.3, 0.4),
        Some(k) if k > 0.0 => (k, (k + 0.1).min(1.0)),
        Some(_) => (0.0, 0.0),
    };
    let black = |k: f32| ((k * 255.0) as u32) << 24;
    let spacer = p.width(": ");
    let widest = if titled {
        p.width(BOARD_TITLE_SAMPLE)
    } else {
        0.0
    };
    let width = BOARD_SAMPLE.iter().fold(widest, |w, (name, score)| {
        let score = if numbers {
            spacer + p.width(score)
        } else {
            0.0
        };
        w.max(p.width(name) + score)
    });
    let count = BOARD_SAMPLE.len() as f32;
    let (w, header) = (width + 4.0, if titled { LINE_HEIGHT + 1.0 } else { 1.0 });
    let h = header + count * LINE_HEIGHT;
    if titled {
        if title_ground > 0.0 {
            p.fill(0.0, 0.0, w, LINE_HEIGHT, black(title_ground));
        }
        let x = 2.0 + (0.5 * (width - p.width(BOARD_TITLE_SAMPLE))).floor();
        p.text(format_args!("{BOARD_TITLE_SAMPLE}"), x, 1.0, WHITE, shadow);
    }
    if ground > 0.0 {
        p.fill(0.0, header - 1.0, w, h - header + 1.0, black(ground));
    }
    for (i, (name, score)) in BOARD_SAMPLE.iter().enumerate() {
        let y = header + i as f32 * LINE_HEIGHT;
        p.text(format_args!("{name}"), 2.0, y, WHITE, shadow);
        if numbers {
            p.text(format_args!("{score}"), w - p.width(score), y, RED, shadow);
        }
    }
    [w, h]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Layout, View, lay_out};
    use crate::module::tests::Sixes;
    use crate::module::{Gate, KeyNames, MODULES, ServerPolicy, by_id};
    use ruthenium_ui::hud::{HudExtras, PartsOff, PartsShown};

    const VIEW: View = View {
        screen: [480.0, 270.0],
        px: 2.0,
        editing: false,
    };

    /// The frame's parts and layout with `profile`, the parts having been drawn as
    /// `shown` says.
    fn lay(profile: &Profile, shown: PartsShown, view: View) -> (HudExtras, Layout) {
        let names = KeyNames::default();
        let cx = HudCtx {
            hud_parts: shown,
            utc_offset: 3600,
            preview: view.editing,
            ..HudCtx::empty(&names)
        };
        let server = ServerPolicy::default();
        let gate = Gate {
            hud_hidden: false,
            reduced_debug_info: false,
            server: &server,
        };
        let (mut out, mut layout) = (HudExtras::new(), Layout::default());
        lay_out(
            profile,
            &cx,
            &gate,
            view,
            &Sixes,
            None,
            &mut out,
            &mut layout,
        );
        (out, layout)
    }

    fn on(profile: &mut Profile, id: &str) -> usize {
        let i = by_id(id).unwrap();
        profile.state_mut(i).enabled = true;
        i
    }

    #[test]
    fn parts_are_the_games_until_their_module_moves_changes_or_hides_them() {
        let mut p = Profile::default();
        let shown = PartsShown {
            chat: Some([332.0, 90.0]),
            chat_lines: true,
            bosses: Some([182.0, 14.0]),
            list: Some([120.0, 28.0]),
            sidebar: Some([400.0, 98.0, 50.0, 28.0]),
            ..PartsShown::default()
        };
        // On from the start, where they start: the game's place, the module as large as
        // the part.
        let [chat, bosses, list, board] =
            ["chat", "boss_bar", "player_list", "scoreboard"].map(|id| by_id(id).unwrap());
        let (out, layout) = lay(&p, shown, VIEW);
        let part = out.parts.chat.unwrap();
        assert_eq!(part.place, None);
        assert_eq!(
            (part.stamps, part.background, part.lines, part.utc_offset),
            (ChatStamps::Off, None, 100, 3600)
        );
        assert_eq!(out.parts.bosses.unwrap().place, None);
        let l = out.parts.list.unwrap();
        assert_eq!(
            (l.place, l.ping, l.heads, l.rows),
            (None, ListPing::Bars, true, 20)
        );
        let s = out.parts.sidebar.unwrap();
        assert_eq!(
            (s.place, s.numbers, s.title, s.background, s.shadow),
            (None, true, true, None, false)
        );
        assert_eq!(out.parts.off, PartsOff::default());
        assert_eq!(out.parts.px, 2.0);
        // (Nothing of their own is drawn outside the editor.)
        assert!(out.quads().is_empty() && out.texts().is_empty());
        let rect = |l: &Layout, i: usize| l.placed.iter().find(|p| p.module == i).unwrap().rect;
        let r = rect(&layout, chat);
        assert_eq!(
            (r.x, r.y, r.w, r.h),
            (0.0, 270.0 - 40.0 - 90.0, 332.0, 90.0)
        );
        assert_eq!(
            (rect(&layout, bosses).x, rect(&layout, bosses).y),
            (149.0, 3.0)
        );
        assert_eq!((rect(&layout, list).x, rect(&layout, list).y), (180.0, 9.0));
        // The sidebar's module stands where the game drew it.
        let r = rect(&layout, board);
        assert_eq!((r.x, r.y, r.w, r.h), (400.0, 98.0, 50.0, 28.0));
        // Moved and made larger: the placement goes to the HUD as it is.
        p.state_mut(chat).placement = Placement {
            anchor: Anchor::TopRight,
            offset: [-4.0, 4.0],
            scale: 1.5,
        };
        p.state_mut(chat).values = vec![2, 1, 2, 1];
        p.state_mut(list).values = vec![1, 0, 7];
        p.state_mut(board).placement = Placement::new(Anchor::Left, 2.0, 0.0);
        p.state_mut(board).values = vec![0, 0, 3, 1];
        let (out, layout) = lay(&p, shown, VIEW);
        let part = out.parts.chat.unwrap();
        assert_eq!(
            part.place,
            Some(PartPlace {
                unit: [1.0, 0.0],
                offset: [-4.0, 4.0],
                scale: 1.5
            })
        );
        assert_eq!(
            (part.stamps, part.background, part.lines),
            (ChatStamps::Seconds, Some(0.0), 1000)
        );
        // (Wider than the screen: from its left edge.)
        let r = rect(&layout, chat);
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 4.0, 498.0, 135.0));
        let l = out.parts.list.unwrap();
        assert_eq!((l.ping, l.heads, l.rows), (ListPing::Number, false, 40));
        let s = out.parts.sidebar.unwrap();
        assert_eq!(
            (
                s.place.unwrap().unit,
                s.numbers,
                s.title,
                s.background,
                s.shadow
            ),
            ([0.0, 0.5], false, false, Some(0.5), true)
        );
        // Moved, the sidebar's module is where its placement says.
        let r = rect(&layout, board);
        assert_eq!((r.x, r.y), (2.0, 135.0 - 14.0));
        // Turned off: not drawn at all, and nothing else is said of it.
        p.state_mut(chat).enabled = false;
        p.state_mut(board).enabled = false;
        let (out, layout) = lay(&p, shown, VIEW);
        assert_eq!(out.parts.chat, None);
        assert_eq!(out.parts.sidebar, None);
        assert!(out.parts.off.chat && out.parts.off.sidebar);
        assert!(!out.parts.off.bosses && !out.parts.off.list);
        assert!(out.parts.bosses.is_some());
        assert!(
            layout
                .placed
                .iter()
                .all(|q| q.module != chat && q.module != board)
        );
        // Hidden with the HUD, a part stays where its module puts it: what the game
        // still shows of it (an open chat's lines) stands there.
        let names = KeyNames::default();
        let cx = HudCtx {
            hud_parts: shown,
            ..HudCtx::empty(&names)
        };
        let server = ServerPolicy::default();
        let gate = Gate {
            hud_hidden: true,
            reduced_debug_info: false,
            server: &server,
        };
        let (mut out, mut layout) = (HudExtras::new(), Layout::default());
        p.state_mut(bosses).placement = Placement::new(Anchor::Bottom, 0.0, -60.0);
        let placed = lay(&p, shown, VIEW).0.parts.bosses;
        assert!(placed.is_some_and(|b| b.place.is_some()));
        lay_out(&p, &cx, &gate, VIEW, &Sixes, None, &mut out, &mut layout);
        assert!(!out.parts.off.bosses);
        assert_eq!(out.parts.bosses, placed);
        assert!(out.parts.off.chat);
    }

    #[test]
    fn the_parts_settings_come_back_from_the_profiles_file() {
        let mut p = Profile::default();
        let chat = on(&mut p, "chat");
        let bosses = on(&mut p, "boss_bar");
        let list = on(&mut p, "player_list");
        p.state_mut(chat).values = vec![2, 1, 2, 5];
        p.state_mut(bosses).enabled = false;
        p.state_mut(list).values = vec![2, 0, 15];
        p.state_mut(list).placement = Placement {
            anchor: Anchor::Right,
            offset: [-3.0, 12.5],
            scale: 1.25,
        };
        let text = p.to_toml();
        assert!(text.contains("timestamps = \"seconds\""), "{text}");
        assert!(text.contains("history = \"1000\""), "{text}");
        assert!(text.contains("background = \"full\""), "{text}");
        assert!(text.contains("ping = \"both\""), "{text}");
        assert!(text.contains("rows = 80"), "{text}");
        assert_eq!(Profile::parse(&text), Ok(p));
        // What a file says out of range takes the default: the game's 20 rows.
        let odd =
            Profile::parse("schema = 1\n[hud.player_list]\nrows = 90\nping = \"loud\"\n").unwrap();
        assert_eq!(odd.state(list).values, vec![0, 1, 3]);
    }

    #[test]
    fn the_chat_keeps_what_its_module_says_while_it_is_on() {
        let mut p = Profile::default();
        assert_eq!(chat_keep(&p), (100, false));
        let chat = by_id("chat").unwrap();
        p.state_mut(chat).values = vec![0, 1, 1, 0];
        assert_eq!(chat_keep(&p), (500, true), "on from the start");
        p.state_mut(chat).enabled = false;
        assert_eq!(chat_keep(&p), (100, false), "off: the game's");
        p.state_mut(chat).enabled = true;
        assert_eq!(chat_keep(&p), (500, true));
        p.state_mut(chat).values = vec![0, 0, 2, 0];
        assert_eq!(chat_keep(&p), (1000, false));
    }

    #[test]
    fn in_the_editor_a_part_that_shows_nothing_is_sketched() {
        let mut p = Profile::default();
        let editing = View {
            editing: true,
            ..VIEW
        };
        on(&mut p, "chat");
        on(&mut p, "boss_bar");
        on(&mut p, "player_list");
        let nothing = PartsShown {
            chat: Some([332.0, 90.0]),
            ..PartsShown::default()
        };
        let (out, layout) = lay(&p, nothing, editing);
        let said: Vec<&str> = out.texts().iter().map(|t| t.text.as_str()).collect();
        assert!(said.contains(&"<Steve> gg"), "{said:?}");
        assert!(said.contains(&"Ender Dragon"));
        assert!(said.contains(&"Notch"));
        assert!(said.contains(&"Kills"));
        // Every one of them is there to be moved, the list as large as its sketch.
        let placed = |id: &str| {
            layout
                .placed
                .iter()
                .find(|q| q.module == by_id(id).unwrap())
        };
        assert_eq!(placed("boss_bar").unwrap().size, [182.0, 14.0]);
        let list = placed("player_list").unwrap();
        // Four rows of a face, "Steve" and the bars: 9 + 30 + 13 wide, and a unit about.
        assert_eq!(list.size, [9.0 + 30.0 + 13.0 + 2.0, 4.0 * 9.0 + 1.0]);
        // The sidebar's: "Steve: 12" and two units each side; its title and four lines,
        // a unit over them. Where it starts, it stands as a sidebar of four lines would.
        let board = placed("scoreboard").unwrap();
        assert_eq!(board.size, [54.0 + 4.0, 10.0 + 36.0]);
        let vanilla_top = 135.0 - 4.0 * 6.0 - 10.0;
        assert_eq!(
            (board.rect.x, board.rect.y),
            (480.0 - 1.0 - 58.0, vanilla_top)
        );
        // Outside the editor, a part that is not drawn leaves its module out.
        let (_, layout) = lay(&p, nothing, VIEW);
        assert!(
            layout
                .placed
                .iter()
                .all(|q| q.module == by_id("chat").unwrap())
        );
        // A chat that shows lines is not sketched over.
        let lines = PartsShown {
            chat_lines: true,
            ..nothing
        };
        let (out, _) = lay(&p, lines, editing);
        assert!(!out.texts().iter().any(|t| t.text == "<Steve> gg"));
    }

    #[test]
    fn the_chat_sketch_shows_its_stamps_count_and_ground() {
        let names = KeyNames::default();
        let cx = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        let mut out = HudExtras::new();
        let chat = MODULES[by_id("chat").unwrap()];
        let size = chat.draw(
            &cx,
            &[1, 1, 0, 2],
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        assert_eq!(size, Some(CHAT_BOX));
        // The newest lowest, its stamp before it and its count after; a quarter ground.
        let texts = out.texts();
        let stamp_room = 6.0 * "[12:34] ".len() as f32;
        assert_eq!(
            (texts[0].text.as_str(), texts[0].x, texts[0].y),
            ("[12:34]", 4.0, 82.0)
        );
        assert_eq!(
            (texts[1].text.as_str(), texts[1].x),
            ("<Steve> gg", 4.0 + stamp_room)
        );
        assert_eq!(texts[2].text, " (x3)");
        assert_eq!(texts[2].color, GREY);
        assert_eq!(out.quads()[0].rect, [0.0, 81.0, 332.0, 90.0]);
        assert_eq!(out.quads()[0].color, 0x3F00_0000);
        // No ground at all.
        let mut out = HudExtras::new();
        chat.draw(
            &cx,
            &[0, 0, 0, 1],
            &mut Painter {
                measure: &Sixes,
                out: &mut out,
                space: false,
            },
        );
        assert!(out.quads().is_empty());
        assert_eq!(out.texts()[0].x, 4.0);
    }

    #[test]
    fn the_scoreboard_sketch_follows_its_settings() {
        let names = KeyNames::default();
        let cx = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        let board = MODULES[by_id("scoreboard").unwrap()];
        let draw = |values: &[usize]| {
            let mut out = HudExtras::new();
            let size = board.draw(
                &cx,
                values,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            );
            (size.unwrap(), out)
        };
        // As it starts: the title on its ground over the lines' ground, red numbers
        // against the right edge.
        let (size, out) = draw(&[1, 1, 0, 0]);
        assert_eq!(size, [58.0, 46.0]);
        let grounds: Vec<([f32; 4], u32)> = out.quads().iter().map(|q| (q.rect, q.color)).collect();
        assert_eq!(
            grounds,
            [
                ([0.0, 0.0, 58.0, 9.0], 102 << 24),
                ([0.0, 9.0, 58.0, 46.0], 76 << 24)
            ]
        );
        let twelve = out.texts().iter().find(|t| t.text == "12").unwrap();
        assert_eq!((twelve.x, twelve.y, twelve.color), (58.0 - 12.0, 10.0, RED));
        assert!(out.texts().iter().all(|t| !t.shadow));
        // No numbers, no title, no ground, shadowed: as wide as "Notch" and "Steve".
        let (size, out) = draw(&[0, 0, 1, 1]);
        assert_eq!(size, [34.0, 37.0]);
        assert!(out.quads().is_empty());
        let said: Vec<&str> = out.texts().iter().map(|t| t.text.as_str()).collect();
        assert_eq!(said, ["Steve", "Alex", "Notch", "jeb_"]);
        assert_eq!(out.texts()[0].y, 1.0);
        assert!(out.texts().iter().all(|t| t.shadow));
        // Outside the editor, without a sidebar, nothing.
        let mut out = HudExtras::new();
        let plain = HudCtx::empty(&names);
        let p = &mut Painter {
            measure: &Sixes,
            out: &mut out,
            space: false,
        };
        assert_eq!(board.draw(&plain, &[1, 1, 0, 0], p), None);
    }

    #[test]
    fn the_list_sketch_follows_the_ping_heads_and_rows() {
        let names = KeyNames::default();
        let cx = HudCtx {
            preview: true,
            ..HudCtx::empty(&names)
        };
        let list = MODULES[by_id("player_list").unwrap()];
        let draw = |values: &[usize]| {
            let mut out = HudExtras::new();
            let size = list.draw(
                &cx,
                values,
                &mut Painter {
                    measure: &Sixes,
                    out: &mut out,
                    space: false,
                },
            );
            (size.unwrap(), out)
        };
        // Numbers without heads, two rows a column (the slider's least is 5: one column).
        let (size, out) = draw(&[1, 0, 0]);
        let slot = 30.0 + 3.0 * 6.0 + 3.0;
        assert_eq!(size, [slot + 2.0, 4.0 * 9.0 + 1.0]);
        let numbers: Vec<(&str, u32)> = out
            .texts()
            .iter()
            .filter(|t| t.text.chars().all(|c| c.is_ascii_digit()))
            .map(|t| (t.text.as_str(), t.color))
            .collect();
        assert_eq!(
            numbers,
            [
                ("24", 0xFF55_FF55),
                ("87", 0xFF55_FF55),
                ("212", 0xFFFF_FF55),
                ("455", 0xFFFF_AA00)
            ]
        );
        // The name right after the slot's edge, the number against its right edge.
        let steve = out.texts().iter().find(|t| t.text == "Steve").unwrap();
        assert_eq!(steve.x, 1.0);
        let n24 = out.texts().iter().find(|t| t.text == "24").unwrap();
        assert_eq!(n24.x + 12.0, 1.0 + slot - 1.0);
        assert_eq!(list_rows(3), 20);
        assert_eq!(list_rows(15), 80);
        assert_eq!(list_latency(-1).0, 0);
        assert_eq!(list_latency(999).0, 2);
        assert_eq!(list_latency(1000).0, 1);
    }
}
