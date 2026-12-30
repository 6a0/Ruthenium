//! The server list (Multiplayer): saved servers as glass rows with their icon, name,
//! message of the day, player count and latency, in a scrolling list; under them a row
//! saying the local network is being scanned (or a button that starts it, where the
//! player is to ask for it), and the games found there; the buttons below. Hovering a player count shows who is online, as the server tells.
//!
//! A message of the day is broken into lines by the width of its column, as vanilla's
//! `font.split` does, and its first two show; its words are measured as they are drawn,
//! a word set in a fallback font as that font sets it. Obfuscated text (`§k`) in a
//! message, a player count or a name in the player sample changes as it is drawn: every
//! frame as vanilla's does, or three times a second with Reduce Motion on.
//!
//! The pointer on a saved server's row shows over its icon what a click there does
//! (`OnlineServerEntry`): join on the right half, move the server up or down the list on
//! the left quarters; Shift with Up or Down moves the selected one. A moved row slides to
//! its new place.
//!
//! The screen keeps layout, shaped text, scrolling, selection and hover; the client keeps
//! the servers and their ping results and hands them over as [`RowView`]s whenever they
//! change.

use ruthenium_protocol::text::{Style, StyledText};

use super::list::ScrollList;
use super::{
    Action, Button, ButtonLook, ButtonStates, Ease, FAINT, Rect, SOFT, ShapeList, Text, UiScale,
    WHITE_TEXT, draw_button, draw_focus_ring, mix,
};
use crate::Clip;
use crate::split::measure_split_lines;
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight, fallback};

/// How a server's ping is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
    /// Waiting for the status or the pong.
    Pinging,
    /// Answered, in this many milliseconds.
    Latency(u64),
    /// Answered, but hung up before the time could be taken.
    Untimed,
    /// Answered, but plays another version.
    Incompatible,
    Failed,
}

/// One server as the list shows it.
#[derive(Debug, Clone, Copy)]
pub struct RowView<'a> {
    pub name: &'a str,
    /// Message of the day (at most two lines show), or why the ping failed.
    pub motd: &'a StyledText,
    /// Right-hand line: the player count, or the server's version when incompatible.
    pub status: &'a StyledText,
    /// Shown over the player count: the server's sample of who is online.
    pub players: &'a [StyledText],
    pub ping: Ping,
    /// The favicon's texture index, once uploaded.
    pub icon: Option<u32>,
}

/// A game found on the local network, as the list shows it.
#[derive(Debug, Clone, Copy)]
pub struct LanView<'a> {
    /// Its message (legacy `§` codes apply).
    pub motd: &'a StyledText,
    pub address: &'a str,
}

/// What a row of the list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// A saved server, by its place in the list.
    Saved(usize),
    /// The line saying the local network is being scanned (`LANHeader`), or the button
    /// that starts it.
    Scanning,
    /// A game on the local network, by its place among them.
    Lan(usize),
}

/// Button indices, in tab order.
pub const JOIN: usize = 0;
pub const DIRECT: usize = 1;
pub const ADD: usize = 2;
pub const EDIT: usize = 3;
pub const DELETE: usize = 4;
pub const REFRESH: usize = 5;
pub const BACK: usize = 6;

const LIST_WIDTH: f32 = 760.0;
const ROW_H: f32 = 84.0;
const ROW_GAP: f32 = 10.0;
const ROW_RADIUS: f32 = 20.0;
const PAD: f32 = 12.0;
const ICON: f32 = 60.0;
const ICON_RADIUS: f32 = 14.0;
const TEXT_X: f32 = PAD + ICON + 16.0;
/// Room kept on the right of a row for the latency, bars and player count.
const RIGHT: f32 = 128.0;
const BUTTON_H: f32 = 44.0;
const BUTTON_GAP: f32 = 12.0;
const FOOTER_MARGIN: f32 = 30.0;

/// Vanilla's `lanServer.scanning` and `lanServer.title`.
const SCANNING: &str = "Scanning for games on your local network";
const LAN_TITLE: &str = "LAN World";
/// In the scanning line's place until the player asks for it, and what is said under it
/// where the system then asks in turn (the Windows firewall, macOS's Local Network).
const LOOK: &str = "Look for LAN Games";
const LOOK_NOTE: &str = if cfg!(windows) {
    "Windows may ask you to allow it"
} else if cfg!(target_os = "macos") {
    "macOS may ask you to allow it"
} else {
    ""
};
const LOOK_W: f32 = 230.0;
const LOOK_H: f32 = 42.0;
/// The player count's tooltip: its padding, line height and gap from the list.
const TIP_PAD: f32 = 12.0;
const TIP_LINE: f32 = 19.0;
const TIP_GAP: f32 = 14.0;
const TIP_TINT: [f32; 4] = [0.80, 0.86, 1.0, 0.10];

const ROW_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.03];
const ROW_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.08];
const ROW_SELECTED: [f32; 4] = [0.80, 0.86, 1.0, 0.14];
const MOTD_DEFAULT: [f32; 4] = [0.82, 0.85, 0.95, 0.78];
const BAR_OFF: [f32; 4] = [1.0, 1.0, 1.0, 0.14];
const BAR_GOOD: [f32; 4] = [0.45, 0.95, 0.62, 0.95];
const BAR_FAIR: [f32; 4] = [1.0, 0.84, 0.38, 0.95];
const BAR_POOR: [f32; 4] = [1.0, 0.48, 0.42, 0.95];
const BAR_FAILED: [f32; 4] = [1.0, 0.45, 0.45, 0.35];
/// The message's size, and from its baseline to the next line's.
const MOTD_SIZE: f32 = 14.5;
const MOTD_LINE: f32 = 19.0;
/// The most lines of a message that show (`OnlineServerEntry.extractContent`).
const MOTD_LINES: usize = 2;
/// The time constant of a moved row's slide to its new place (seconds).
const SLIDE_TAU: f32 = 0.08;
/// Over the icon while the pointer is on the row, and a mark at rest and lit (as the
/// Resource Packs screen draws its arrows).
const VEIL: [f32; 4] = [0.04, 0.05, 0.10, 0.55];
const MARK: [f32; 4] = [0.9, 0.92, 1.0, 0.75];
const MARK_LIT: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const MARK_GROUND: [f32; 4] = [0.85, 0.9, 1.0, 0.16];

/// A run of message text in one style.
#[derive(Debug, Clone)]
struct Run {
    text: Text,
    color: [f32; 4],
    underline: bool,
    strike: bool,
}

/// What a row's message lines were made from: they are made again only when one of
/// these changes.
#[derive(Debug, Clone, PartialEq)]
struct MotdKey {
    motd: StyledText,
    /// The column's width (UI units), the pixels to a unit, the fallback fonts' revision.
    max: f32,
    px: f32,
    fonts: u32,
}

#[derive(Debug, Clone)]
struct Row {
    name: Text,
    initial: Text,
    motd: Vec<Vec<Run>>,
    motd_key: Option<MotdKey>,
    status: Vec<Run>,
    players: Vec<Vec<Run>>,
    latency: Option<Text>,
    ping: Ping,
    icon: Option<u32>,
    hover: Ease,
    selected: Ease,
    /// How far from its place the row is drawn (UI units), sliding there after a move.
    slide: f32,
}

/// What a click on a saved server's icon does (`OnlineServerEntry.mouseClicked`), and on
/// which server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconHit {
    /// The right half: join it.
    Join(usize),
    /// The upper left quarter, on all but the first: swap it with the one above.
    Up(usize),
    /// The lower left quarter, on all but the last: swap it with the one below.
    Down(usize),
}

/// The part of an icon at `icon` (UI units) that `(x, y)` is on, for saved server `k`
/// of `n` (`SelectableEntry.mouseOverRightHalf`, `mouseOverTopLeftQuarter`,
/// `mouseOverBottomLeftQuarter`).
fn icon_part(icon: Rect, k: usize, n: usize, x: f32, y: f32) -> Option<IconHit> {
    if !icon.contains(x, y) {
        return None;
    }
    let half = 0.5 * icon.w;
    if x - icon.x >= half {
        Some(IconHit::Join(k))
    } else if y - icon.y < 0.5 * icon.h {
        (k > 0).then_some(IconHit::Up(k))
    } else {
        (k + 1 < n).then_some(IconHit::Down(k))
    }
}

/// Where a row's icon is.
fn icon_rect(r: Rect) -> Rect {
    Rect {
        x: r.x + PAD,
        y: r.y + PAD,
        w: ICON,
        h: ICON,
    }
}

/// The message column's width in a row `w` wide whose player count is `status_w` wide:
/// it stops short of the right-hand column and of the player count.
fn motd_width(w: f32, status_w: f32) -> f32 {
    ((w - RIGHT).min(w - PAD - 6.0 - status_w - 12.0) - TEXT_X).max(40.0)
}

/// A game on the local network's row.
#[derive(Debug, Clone)]
struct LanRow {
    motd: Vec<Run>,
    address: Text,
    hover: Ease,
    selected: Ease,
}

/// A text colour for the dark glass: span colours as they are, dark ones lifted so they
/// stay readable.
fn span_color(style: &Style, default: [f32; 4]) -> [f32; 4] {
    let Some(rgb) = style.color else {
        return default;
    };
    let c = [
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
        1.0,
    ];
    let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let lift = (0.35 - luma).max(0.0);
    mix(c, [1.0; 4], lift)
}

fn runs(fonts: &Fonts, scale: &UiScale, t: &StyledText, size: f32, default: [f32; 4]) -> Vec<Run> {
    t.spans
        .iter()
        .filter(|s| !s.text.is_empty())
        .map(|s| Run {
            text: Text::obf_new(
                fonts,
                &s.text,
                scale,
                size,
                weight(&s.style),
                s.style.obfuscated,
            ),
            color: span_color(&s.style, default),
            underline: s.style.underlined,
            strike: s.style.strikethrough,
        })
        .collect()
}

fn weight(style: &Style) -> Weight {
    if style.bold {
        Weight::EXTRABOLD
    } else {
        Weight::REGULAR
    }
}

/// Characters in runs of one style each.
fn char_runs(
    fonts: &Fonts,
    scale: &UiScale,
    chars: &[(char, Style)],
    size: f32,
    default: [f32; 4],
) -> Vec<Run> {
    chars
        .chunk_by(|a, b| a.1 == b.1)
        .map(|run| {
            let style = run[0].1;
            let text: String = run.iter().map(|c| c.0).collect();
            Run {
                text: Text::obf_new(fonts, &text, scale, size, weight(&style), style.obfuscated),
                color: span_color(&style, default),
                underline: style.underlined,
                strike: style.strikethrough,
            }
        })
        .collect()
}

/// How a message's characters in `style` are set, at `px` pixels to the UI unit.
fn motd_style(style: &Style, px: f32) -> TextStyle {
    TextStyle {
        size: MOTD_SIZE * px,
        weight: weight(style),
        tracking: 0.0,
    }
}

/// Into `out`, the advances (UI units) of at least the first `n` characters of `rest`
/// (or up to its first newline, or all) as a line of a message from `rest`'s start sets
/// them: in runs of one style, as [`char_runs`] draws it, and whole words, so a word is
/// set in the font it is drawn in.
fn measure_motd(fonts: &Fonts, px: f32, rest: &[(char, Style)], n: usize, out: &mut Vec<f32>) {
    out.clear();
    let mut end = n.min(rest.len());
    while end < rest.len() && !rest[end].0.is_whitespace() {
        end += 1;
    }
    let newline = rest[..end].iter().position(|c| c.0 == '\n');
    let mut text = String::new();
    for run in rest[..newline.unwrap_or(end)].chunk_by(|a, b| a.1 == b.1) {
        text.clear();
        text.extend(run.iter().map(|c| c.0));
        let from = out.len();
        fonts.measure_advances(&text, motd_style(&run[0].1, px), out);
        for a in &mut out[from..] {
            *a /= px;
        }
    }
    // The newline ends the line: the splitter sees it, with nothing measured after.
    if newline.is_some() {
        out.push(0.0);
    }
}

/// How wide (UI units) [`char_runs`] draws a line of a message.
fn drawn_width(fonts: &Fonts, px: f32, line: &[(char, Style)]) -> f32 {
    line.chunk_by(|a, b| a.1 == b.1)
        .map(|run| {
            let text: String = run.iter().map(|c| c.0).collect();
            fonts.shape(&text, motd_style(&run[0].1, px)).width / px
        })
        .sum()
}

/// `color` with its alpha times `k`.
fn fade(color: [f32; 4], k: f32) -> [f32; 4] {
    [color[0], color[1], color[2], color[3] * k]
}

fn runs_width(runs: &[Run], scale: &UiScale) -> f32 {
    runs.iter().map(|r| r.text.width(scale)).sum()
}

/// Draws runs with the baseline's left end at `(x, y)` (UI units).
fn draw_runs(
    shapes: &mut ShapeList,
    text: &mut TextList,
    atlas: &GlyphAtlas,
    s: &UiScale,
    runs: &[Run],
    mut x: f32,
    y: f32,
) {
    for r in runs {
        let w = r.text.width(s);
        r.text.draw_at(text, atlas, s, x, y, r.color);
        let cap = r.text.cap / s.px;
        let thickness = (cap * 0.09).max(1.0);
        if r.underline {
            shapes.rounded(
                s,
                Rect {
                    x,
                    y: y + 1.5,
                    w,
                    h: thickness,
                },
                0.0,
                r.color,
            );
        }
        if r.strike {
            let mid = y - 0.45 * cap;
            shapes.rounded(
                s,
                Rect {
                    x,
                    y: mid,
                    w,
                    h: thickness,
                },
                0.0,
                r.color,
            );
        }
        x += w;
    }
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct ServerListScreen {
    pub scale: UiScale,
    pub buttons: Vec<Button>,
    pub states: ButtonStates,
    /// The rows' area, scrolling and selection.
    pub list: ScrollList,
    labels: Vec<Text>,
    title: Text,
    empty: [Text; 2],
    rows: Vec<Row>,
    lan: Vec<LanRow>,
    /// The scanning line, and the LAN rows' title.
    scanning: Text,
    /// Whether the local network is being scanned; the button that starts it, else.
    looking: bool,
    look: [Text; 2],
    look_hover: Ease,
    lan_title: Text,
    lan_tile: Text,
    /// Where the pointer is (UI units).
    pointer: Option<(f32, f32)>,
    /// The marks over a hovered icon: join, up, down.
    marks: [Text; 3],
    /// How many messages have been broken into lines (tests).
    #[cfg(test)]
    motd_splits: usize,
}

/// The button that starts the search of the local network, and the note under it.
fn look_texts(fonts: &Fonts, scale: &UiScale) -> [Text; 2] {
    [
        Text::new(fonts, LOOK, scale, 16.0, Weight::SEMIBOLD, 0.01),
        Text::new(fonts, LOOK_NOTE, scale, 13.0, Weight::REGULAR, 0.0),
    ]
}

/// The marks over a hovered icon: `›` (join), `ˆ` and `ˇ` (move up and down).
fn marks(fonts: &Fonts, scale: &UiScale) -> [Text; 3] {
    ["\u{203a}", "\u{02c6}", "\u{02c7}"]
        .map(|m| Text::new(fonts, m, scale, 34.0, Weight::EXTRABOLD, 0.0).ink_centred(fonts))
}

impl ServerListScreen {
    pub fn new(scale: UiScale, fonts: &Fonts) -> ServerListScreen {
        let entries = [
            ("Join Server", Action::Join),
            ("Direct Connection", Action::DirectConnect),
            ("Add Server", Action::AddServer),
            ("Edit", Action::EditServer),
            ("Delete", Action::DeleteServer),
            ("Refresh", Action::Refresh),
            ("Back", Action::Back),
        ];
        let mut screen = ServerListScreen {
            scale,
            buttons: entries
                .iter()
                .map(|&(label, action)| Button {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    },
                    label,
                    action,
                })
                .collect(),
            states: ButtonStates::new(entries.len()),
            list: ScrollList::new(ROW_H, ROW_GAP),
            labels: Vec::new(),
            title: Text::new(fonts, "Multiplayer", &scale, 28.0, Weight::SEMIBOLD, 0.01),
            empty: [
                Text::new(fonts, "No servers yet", &scale, 20.0, Weight::SEMIBOLD, 0.0),
                Text::new(
                    fonts,
                    "Add one, or connect directly.",
                    &scale,
                    15.0,
                    Weight::REGULAR,
                    0.0,
                ),
            ],
            rows: Vec::new(),
            lan: Vec::new(),
            scanning: Text::new(
                fonts,
                &crate::lang::tr("lanServer.scanning", SCANNING),
                &scale,
                14.0,
                Weight::MEDIUM,
                0.0,
            ),
            looking: true,
            look: look_texts(fonts, &scale),
            look_hover: Ease::default(),
            lan_title: Text::new(
                fonts,
                &crate::lang::tr("lanServer.title", LAN_TITLE),
                &scale,
                17.0,
                Weight::SEMIBOLD,
                0.0,
            ),
            lan_tile: Text::new(fonts, "LAN", &scale, 15.0, Weight::EXTRABOLD, 0.04),
            pointer: None,
            marks: marks(fonts, &scale),
            #[cfg(test)]
            motd_splits: 0,
        };
        screen.layout(scale, fonts);
        screen
    }

    /// Lays the screen out for `scale`, keeping rows, selection and scrolling; their text
    /// is shaped again by the next [`Self::set_rows`].
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let w = LIST_WIDTH.min(scale.width - 64.0).max(320.0);
        let cx = 0.5 * scale.width;
        let footer = 2.0 * BUTTON_H + BUTTON_GAP;
        let bottom = scale.height - FOOTER_MARGIN - footer - 26.0;
        self.list.set_area(Rect {
            x: cx - 0.5 * w,
            y: 104.0,
            w,
            h: (bottom - 104.0).max(ROW_H),
        });
        // Top row: three buttons; bottom row: four, both as wide as the list allows.
        let row_w = w.min(690.0);
        let top_w = (row_w - 2.0 * BUTTON_GAP) / 3.0;
        let bottom_w = (row_w - 3.0 * BUTTON_GAP) / 4.0;
        let y0 = scale.height - FOOTER_MARGIN - footer;
        let x0 = cx - 0.5 * row_w;
        for (i, b) in self.buttons.iter_mut().enumerate() {
            b.rect = if i < 3 {
                Rect {
                    x: x0 + i as f32 * (top_w + BUTTON_GAP),
                    y: y0,
                    w: top_w,
                    h: BUTTON_H,
                }
            } else {
                let j = (i - 3) as f32;
                Rect {
                    x: x0 + j * (bottom_w + BUTTON_GAP),
                    y: y0 + BUTTON_H + BUTTON_GAP,
                    w: bottom_w,
                    h: BUTTON_H,
                }
            };
        }
        self.labels = self
            .buttons
            .iter()
            .map(|b| {
                Text::new(
                    fonts,
                    &crate::lang::label(b.label),
                    &scale,
                    16.0,
                    Weight::SEMIBOLD,
                    0.01,
                )
            })
            .collect();
        self.title = Text::new(
            fonts,
            &crate::lang::label("Multiplayer"),
            &scale,
            28.0,
            Weight::SEMIBOLD,
            0.01,
        );
        self.scanning = Text::new(
            fonts,
            &crate::lang::tr("lanServer.scanning", SCANNING),
            &scale,
            14.0,
            Weight::MEDIUM,
            0.0,
        );
        self.lan_title = Text::new(
            fonts,
            &crate::lang::tr("lanServer.title", LAN_TITLE),
            &scale,
            17.0,
            Weight::SEMIBOLD,
            0.0,
        );
        self.lan_tile = Text::new(fonts, "LAN", &scale, 15.0, Weight::EXTRABOLD, 0.04);
        self.marks = marks(fonts, &scale);
        self.look = look_texts(fonts, &scale);
        self.empty = [
            Text::new(fonts, "No servers yet", &scale, 20.0, Weight::SEMIBOLD, 0.0),
            Text::new(
                fonts,
                "Add one, or connect directly.",
                &scale,
                15.0,
                Weight::REGULAR,
                0.0,
            ),
        ];
    }

    /// Replaces the rows (same order as before, or the selection is the caller's to fix).
    /// A message is broken into lines by the width of its column in this layout.
    pub fn set_rows(&mut self, fonts: &Fonts, views: &[RowView<'_>]) {
        let s = self.scale;
        let mut old = std::mem::take(&mut self.rows);
        let revision = fallback::revision();
        let mut rows = Vec::with_capacity(views.len());
        for (i, v) in views.iter().enumerate() {
            let initial: String = v
                .name
                .chars()
                .find(|c| !c.is_whitespace())
                .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
            let (hover, selected, slide) = old
                .get(i)
                .map_or((Ease::default(), Ease::default(), 0.0), |r| {
                    (r.hover, r.selected, r.slide)
                });
            let status = runs(fonts, &s, v.status, 14.0, FAINT);
            let column = motd_width(self.list.area.w, runs_width(&status, &s));
            // The message is broken into lines again only if it or its column changed.
            let same = |k: &MotdKey| {
                k.motd == *v.motd && k.max == column && k.px == s.px && k.fonts == revision
            };
            let kept = old
                .get_mut(i)
                .filter(|r| r.motd_key.as_ref().is_some_and(same))
                .map(|r| (std::mem::take(&mut r.motd), r.motd_key.take()));
            let (motd, motd_key) = kept.unwrap_or_else(|| {
                #[cfg(test)]
                {
                    self.motd_splits += 1;
                }
                let key = MotdKey {
                    motd: v.motd.clone(),
                    max: column,
                    px: s.px,
                    fonts: revision,
                };
                (self.motd_lines(fonts, v.motd, column), Some(key))
            });
            rows.push(Row {
                name: Text::new(fonts, v.name, &s, 17.0, Weight::SEMIBOLD, 0.0),
                initial: Text::new(fonts, &initial, &s, 26.0, Weight::EXTRABOLD, 0.0),
                motd,
                motd_key,
                status,
                players: v
                    .players
                    .iter()
                    .map(|p| runs(fonts, &s, p, 14.0, SOFT))
                    .collect(),
                latency: match v.ping {
                    Ping::Latency(ms) => Some(Text::new(
                        fonts,
                        &format!("{ms} ms"),
                        &s,
                        12.5,
                        Weight::MEDIUM,
                        0.0,
                    )),
                    _ => None,
                },
                ping: v.ping,
                icon: v.icon,
                hover,
                selected,
                slide,
            });
        }
        self.rows = rows;
        self.list.set_len(self.len());
    }

    /// The first lines of a message no wider than `max` (UI units) in the list's font:
    /// vanilla's `font.split(motd, width)` (OnlineServerEntry, ServerSelectionList.java:307),
    /// of which two show. Breaks keep each character's style, colours and all. The
    /// characters are measured as [`char_runs`] draws them (a word set in a fallback font
    /// measured in it), and no line is drawn wider than `max`.
    fn motd_lines(&self, fonts: &Fonts, motd: &StyledText, max: f32) -> Vec<Vec<Run>> {
        self.motd_split(fonts, motd, max)
            .iter()
            .map(|line| char_runs(fonts, &self.scale, line, MOTD_SIZE, MOTD_DEFAULT))
            .collect()
    }

    /// [`Self::motd_lines`]' characters.
    fn motd_split(&self, fonts: &Fonts, motd: &StyledText, max: f32) -> Vec<Vec<(char, Style)>> {
        let chars: Vec<(char, Style)> = motd
            .spans
            .iter()
            .flat_map(|sp| sp.text.chars().map(move |c| (c, sp.style)))
            .collect();
        let px = self.scale.px;
        let lines = measure_split_lines(
            &chars,
            max,
            MOTD_LINES,
            |rest, n, out| measure_motd(fonts, px, rest, n, out),
            |line| drawn_width(fonts, px, line),
        );
        lines.into_iter().map(|(line, _)| line).collect()
    }

    /// Replaces the games found on the local network (in the order they were found).
    pub fn set_lan(&mut self, fonts: &Fonts, views: &[LanView<'_>]) {
        let s = self.scale;
        let old = std::mem::take(&mut self.lan);
        self.lan = views
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let (hover, selected) = old
                    .get(i)
                    .map_or_else(Default::default, |r| (r.hover, r.selected));
                LanRow {
                    motd: v
                        .motd
                        .lines()
                        .first()
                        .map(|l| runs(fonts, &s, l, MOTD_SIZE, MOTD_DEFAULT))
                        .unwrap_or_default(),
                    address: Text::new(fonts, v.address, &s, 13.5, Weight::REGULAR, 0.0),
                    hover,
                    selected,
                }
            })
            .collect();
        self.list.set_len(self.len());
    }

    /// Whether the local network is being scanned: the line says so, or is the button that
    /// starts it.
    pub fn set_looking(&mut self, on: bool) {
        self.looking = on;
    }

    pub fn looking(&self) -> bool {
        self.looking
    }

    /// Where the button that starts the search is, while there is one: the whole height
    /// of its row taken with the note.
    fn look_rect(&self) -> Option<Rect> {
        if self.looking {
            return None;
        }
        let r = self.list.row_rect(self.list_index(Entry::Scanning)?);
        let note = if LOOK_NOTE.is_empty() { 0.0 } else { 26.0 };
        Some(Rect {
            x: r.x + 0.5 * (r.w - LOOK_W),
            y: r.y + 0.5 * (r.h - LOOK_H - note),
            w: LOOK_W,
            h: LOOK_H,
        })
    }

    /// Whether `(x, y)` (UI units) is on the button that starts the search.
    pub fn hit_look(&self, x: f32, y: f32) -> bool {
        self.list.area.contains(x, y) && self.look_rect().is_some_and(|r| r.contains(x, y))
    }

    /// Rows in the list: the saved servers, the scanning line, the LAN games.
    fn len(&self) -> usize {
        self.rows.len() + 1 + self.lan.len()
    }

    /// What row `i` is.
    pub fn entry(&self, i: usize) -> Option<Entry> {
        let saved = self.rows.len();
        match i {
            _ if i < saved => Some(Entry::Saved(i)),
            _ if i == saved => Some(Entry::Scanning),
            _ if i - saved - 1 < self.lan.len() => Some(Entry::Lan(i - saved - 1)),
            _ => None,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.list.selected()
    }

    /// The saved servers whose rows show where scrolling is going, from the top.
    pub fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.rows.len()).filter(|&i| self.list.shows(self.list.target_row_rect(i), 0.0))
    }

    /// What the selected row is.
    pub fn selected_entry(&self) -> Option<Entry> {
        self.entry(self.list.selected()?)
    }

    /// Selects a row (or none) and scrolls it into view.
    pub fn select(&mut self, i: Option<usize>) {
        self.list.select(i);
    }

    /// Moves the selection by `delta` rows (from none: the first or last row).
    pub fn move_selection(&mut self, delta: isize) {
        self.list.move_selection(delta);
    }

    /// The wheel turned `notches` (positive scrolls up).
    pub fn wheel(&mut self, notches: f32) {
        self.list.wheel(notches);
    }

    /// The button at `(x, y)` (UI units), if any.
    pub fn hit_button(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|b| b.rect.contains(x, y))
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`).
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        self.pointer = at;
        self.list.pointer(at);
        self.states
            .hover(at.and_then(|(x, y)| self.hit_button(x, y)));
    }

    /// The left button went down at `(x, y)` at `time` seconds: selects the row under
    /// it, and returns true for the second click of a double click on the same row.
    pub fn click_row(&mut self, x: f32, y: f32, time: f64) -> bool {
        self.list.click_row(x, y, time)
    }

    /// What a click at `(x, y)` (UI units) on a saved server's icon does, if it is on
    /// one (`OnlineServerEntry.mouseClicked`, ServerSelectionList.java:491).
    pub fn icon_hit(&self, x: f32, y: f32) -> Option<IconHit> {
        let i = self.list.hit_row(x, y)?;
        let Entry::Saved(k) = self.entry(i)? else {
            return None;
        };
        icon_part(icon_rect(self.list.row_rect(i)), k, self.rows.len(), x, y)
    }

    /// Saved server `from`'s row and its neighbour `to`'s change places
    /// (`ServerSelectionList.swap`): each slides from where it was (it jumps with
    /// reduced motion), and `to` is selected and scrolled into view, as vanilla's
    /// `AbstractSelectionList.swap` scrolls to it and the moved entry keeps or takes the
    /// focus. The caller swaps the servers themselves.
    pub fn move_row(&mut self, from: usize, to: usize) {
        let n = self.rows.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.rows.swap(from, to);
        if self.list.reduce_motion() {
            self.rows[from].slide = 0.0;
            self.rows[to].slide = 0.0;
        } else {
            let step = (ROW_H + ROW_GAP) * (to as f32 - from as f32);
            self.rows[to].slide -= step;
            self.rows[from].slide += step;
        }
        self.list.select(Some(to));
    }

    /// Advances scrolling and the rows' motion by `dt` seconds; enables the buttons that
    /// need a selection.
    pub fn update(&mut self, dt: f32) {
        self.list.update(dt);
        let still = self.list.reduce_motion();
        let k = (-dt.max(0.0) / SLIDE_TAU).exp();
        for row in &mut self.rows {
            row.slide *= k;
            if still || row.slide.abs() < 0.05 {
                row.slide = 0.0;
            }
        }
        let lan_start = self.rows.len() + 1;
        let motion = self
            .rows
            .iter_mut()
            .map(|r| (&mut r.hover, &mut r.selected))
            .enumerate()
            .chain(
                self.lan
                    .iter_mut()
                    .map(|r| (&mut r.hover, &mut r.selected))
                    .enumerate()
                    .map(|(i, m)| (lan_start + i, m)),
            );
        for (i, (hover, selected)) in motion {
            let lit = f32::from(u8::from(self.list.hovered() == Some(i)));
            hover.step(lit, dt, 0.06, 0.15);
            let sel = f32::from(u8::from(self.list.selected() == Some(i)));
            selected.step(sel, dt, 0.05, 0.12);
        }
        let on_look = self.pointer.is_some_and(|(x, y)| self.hit_look(x, y));
        self.look_hover
            .step(f32::from(u8::from(on_look)), dt, 0.06, 0.15);
        // `JoinMultiplayerScreen.onSelectedChange`: any server joins; only saved ones edit.
        let entry = self.selected_entry();
        let saved = matches!(entry, Some(Entry::Saved(_)));
        self.states
            .set_enabled(JOIN, saved || matches!(entry, Some(Entry::Lan(_))));
        for b in [EDIT, DELETE] {
            self.states.set_enabled(b, saved);
        }
        self.states.update(dt);
    }

    /// Adds the screen's shapes and text; `time` (seconds) animates pinging rows.
    pub fn draw(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        time: f64,
    ) {
        let s = &self.scale;
        if self.list.reduce_motion() {
            text.obf_reduce_motion(time);
        }
        if let Some(atlas) = atlas {
            let title = Rect {
                x: 0.0,
                y: 36.0,
                w: s.width,
                h: 40.0,
            };
            self.title.centred(text, atlas, s, title, WHITE_TEXT);
            if self.rows.is_empty() && self.lan.is_empty() {
                let area = self.list.area;
                let mid = area.y + 0.4 * area.h;
                let r0 = Rect {
                    x: area.x,
                    y: mid - 30.0,
                    w: area.w,
                    h: 30.0,
                };
                let r1 = Rect {
                    x: area.x,
                    y: mid + 4.0,
                    w: area.w,
                    h: 24.0,
                };
                self.empty[0].centred(text, atlas, s, r0, SOFT);
                self.empty[1].centred(text, atlas, s, r1, FAINT);
            }
        }
        // Rows, clipped to the list (with room for the selection ring), fading at an edge
        // only while there is more to scroll to beyond it.
        let clip = self.list.clip(s, 8.0);
        shapes.set_clip(clip);
        text.set_clip(clip);
        // A moved row still sliding goes over the rows it passes, which fade as it covers
        // them (text is drawn over every shape, so they would show through).
        let slid = |k: usize| {
            let mut r = self.list.row_rect(k);
            r.y += self.rows[k].slide;
            r
        };
        let on_top = self
            .selected()
            .filter(|&k| k < self.rows.len() && self.rows[k].slide != 0.0)
            .map(|k| (k, slid(k)));
        for i in 0..self.len() {
            let r = match self.entry(i) {
                Some(Entry::Saved(k)) => slid(k),
                _ => self.list.row_rect(i),
            };
            if !self.list.shows(r, 8.0) {
                continue;
            }
            match self.entry(i) {
                Some(Entry::Saved(k)) if on_top.is_some_and(|(t, _)| t == k) => {}
                Some(Entry::Saved(k)) => {
                    let (from_shape, from_glyph) = (shapes.shapes().len(), text.quads().len());
                    self.draw_row(shapes, text, atlas, &self.rows[k], r, i, time, clip);
                    if let Some((_, top)) = on_top {
                        let covered = (1.0 - (r.y - top.y).abs() / ROW_H).clamp(0.0, 1.0);
                        if covered > 0.0 {
                            shapes.fade_from(from_shape, 1.0 - covered);
                            text.fade_from(from_glyph, 1.0 - covered);
                        }
                    }
                }
                Some(Entry::Scanning) => self.draw_scanning(shapes, text, atlas, r, time),
                Some(Entry::Lan(k)) => self.draw_lan(shapes, text, atlas, &self.lan[k], r),
                None => {}
            }
        }
        if let Some((k, r)) = on_top {
            self.draw_row(shapes, text, atlas, &self.rows[k], r, k, time, clip);
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
        if let Some(atlas) = atlas {
            self.draw_players(shapes, text, atlas);
        }
        for (i, (b, label)) in self.buttons.iter().zip(&self.labels).enumerate() {
            draw_button(
                shapes,
                text,
                atlas,
                s,
                b.rect,
                label,
                self.states.look(i),
                self.states.enabled(i),
            );
        }
    }

    /// The scanning line: faint, centred, with three dots that come and go
    /// (`LoadingDotsWidget`).
    fn draw_scanning(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        r: Rect,
        time: f64,
    ) {
        let s = &self.scale;
        let selected = self.list.selected() == self.list_index(Entry::Scanning);
        if let Some(b) = self.look_rect() {
            let look = ButtonLook {
                hover: self.look_hover.value,
                focus: f32::from(u8::from(selected)),
                still: self.list.reduce_motion(),
                ..ButtonLook::default()
            };
            draw_button(shapes, text, atlas, s, b, &self.look[0], look, true);
            if let Some(atlas) = atlas {
                let note = Rect {
                    x: r.x,
                    y: b.y + b.h + 8.0,
                    w: r.w,
                    h: 18.0,
                };
                self.look[1].centred(text, atlas, s, note, FAINT);
            }
            return;
        }
        draw_focus_ring(shapes, s, r, ROW_RADIUS, f32::from(u8::from(selected)));
        let w = self.scanning.width(s);
        let dots = 3.0 * 9.0;
        let x = r.x + 0.5 * (r.w - w - dots);
        let mid = r.y + 0.5 * r.h;
        for k in 0..3 {
            let phase = time as f32 * 4.0 - k as f32 * 0.8;
            let a = 0.15 + 0.5 * (0.5 + 0.5 * phase.sin());
            let d = Rect {
                x: x + w + 8.0 + k as f32 * 9.0,
                y: mid - 2.5,
                w: 5.0,
                h: 5.0,
            };
            shapes.rounded(s, d, 2.5, [0.85, 0.87, 1.0, a]);
        }
        if let Some(atlas) = atlas {
            self.scanning
                .left_in(text, atlas, s, Rect { x, ..r }, FAINT);
        }
    }

    /// A LAN game's row: a tile, "LAN World", its message and its address.
    fn draw_lan(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        row: &LanRow,
        r: Rect,
    ) {
        let s = &self.scale;
        let tint = mix(
            mix(ROW_TINT, ROW_HOVER, row.hover.value),
            ROW_SELECTED,
            row.selected.value,
        );
        let lit = row.hover.value.max(row.selected.value);
        shapes.glass_rect(s, r, ROW_RADIUS, tint, 0.55 + 0.3 * lit);
        draw_focus_ring(shapes, s, r, ROW_RADIUS, row.selected.value);
        let icon = Rect {
            x: r.x + PAD,
            y: r.y + PAD,
            w: ICON,
            h: ICON,
        };
        shapes.rounded(s, icon, ICON_RADIUS, [0.45, 0.62, 1.0, 0.16]);
        let Some(atlas) = atlas else { return };
        self.lan_tile
            .centred(text, atlas, s, icon, [0.9, 0.92, 1.0, 0.7]);
        let x = r.x + TEXT_X;
        self.lan_title
            .draw_at(text, atlas, s, x, r.y + 31.0, WHITE_TEXT);
        let clip = text.clip();
        let right = (r.x + r.w - PAD) * s.px;
        text.set_clip(Clip {
            rect: [
                clip.rect[0],
                clip.rect[1],
                right.min(clip.rect[2]),
                clip.rect[3],
            ],
            ..clip
        });
        draw_runs(shapes, text, atlas, s, &row.motd, x, r.y + 54.0);
        row.address.draw_at(text, atlas, s, x, r.y + 73.0, FAINT);
        text.set_clip(clip);
    }

    /// The list index of `entry`.
    fn list_index(&self, entry: Entry) -> Option<usize> {
        match entry {
            Entry::Saved(i) => (i < self.rows.len()).then_some(i),
            Entry::Scanning => Some(self.rows.len()),
            Entry::Lan(i) => (i < self.lan.len()).then_some(self.rows.len() + 1 + i),
        }
    }

    /// The player count of saved server `k` (in row rect `r`): where it is drawn.
    fn status_rect(&self, row: &Row, r: Rect) -> Rect {
        let w = runs_width(&row.status, &self.scale);
        Rect {
            x: r.x + r.w - PAD - 6.0 - w,
            y: r.y + 40.0,
            w,
            h: 19.0,
        }
    }

    /// Who is online, beside the list, while the pointer is on a player count
    /// (`OnlineServerEntry`'s players tooltip). It stands outside the list so no other
    /// text is under it.
    fn draw_players(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: &GlyphAtlas) {
        let s = &self.scale;
        let Some((px, py)) = self.pointer else {
            return;
        };
        let area = self.list.area;
        if !area.contains(px, py) {
            return;
        }
        let hit = (0..self.rows.len()).find_map(|k| {
            let r = self.list.row_rect(k);
            let row = &self.rows[k];
            (!row.players.is_empty() && self.status_rect(row, r).contains(px, py))
                .then_some((row, r))
        });
        let Some((row, r)) = hit else {
            return;
        };
        let w = row
            .players
            .iter()
            .map(|l| runs_width(l, s))
            .fold(0.0, f32::max)
            + 2.0 * TIP_PAD;
        let h = row.players.len() as f32 * TIP_LINE + 2.0 * TIP_PAD - 4.0;
        let right = area.x + area.w + TIP_GAP;
        let x = if right + w <= s.width - 8.0 {
            right
        } else {
            (area.x - TIP_GAP - w).max(8.0)
        };
        let y = r.y.min(s.height - 8.0 - h).max(8.0);
        let tip = Rect { x, y, w, h };
        shapes.glass_rect(s, tip, 14.0, TIP_TINT, 0.6);
        for (i, line) in row.players.iter().enumerate() {
            let base = y + TIP_PAD + 10.0 + i as f32 * TIP_LINE;
            draw_runs(shapes, text, atlas, s, line, x + TIP_PAD, base);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        row: &Row,
        r: Rect,
        index: usize,
        time: f64,
        clip: Clip,
    ) {
        let s = &self.scale;
        let tint = mix(
            mix(ROW_TINT, ROW_HOVER, row.hover.value),
            ROW_SELECTED,
            row.selected.value,
        );
        shapes.glass_rect(
            s,
            r,
            ROW_RADIUS,
            tint,
            0.55 + 0.3 * row.hover.value.max(row.selected.value),
        );
        draw_focus_ring(shapes, s, r, ROW_RADIUS, row.selected.value);
        // Icon, or a tile with the name's first letter.
        let icon = icon_rect(r);
        match row.icon {
            Some(t) => shapes.image_rounded(s, icon, ICON_RADIUS, t),
            None => shapes.rounded(s, icon, ICON_RADIUS, [0.75, 0.8, 1.0, 0.10]),
        }
        // While the pointer is on the row, what a click on the icon does: join on its
        // right half, move up and down on its left quarters (`OnlineServerEntry`, while
        // `hovered`), the part under the pointer lit.
        let shown = row.hover.value;
        let n = self.rows.len();
        let (hw, hh) = (0.5 * icon.w, 0.5 * icon.h);
        let mut marks: Vec<(usize, Rect, bool)> = Vec::new();
        if shown > 0.0 {
            let under = self
                .pointer
                .and_then(|(x, y)| icon_part(icon, index, n, x, y));
            shapes.rounded(s, icon, ICON_RADIUS, fade(VEIL, shown));
            let join = Rect {
                x: icon.x + hw,
                w: hw,
                ..icon
            };
            marks.push((0, join, under == Some(IconHit::Join(index))));
            if index > 0 {
                let q = Rect {
                    w: hw,
                    h: hh,
                    ..icon
                };
                marks.push((1, q, under == Some(IconHit::Up(index))));
            }
            if index + 1 < n {
                let q = Rect {
                    y: icon.y + hh,
                    w: hw,
                    h: hh,
                    ..icon
                };
                marks.push((2, q, under == Some(IconHit::Down(index))));
            }
            for &(_, area, on) in &marks {
                if on {
                    shapes.rounded(s, area.outset(-2.0), 8.0, fade(MARK_GROUND, shown));
                }
            }
        }
        // Signal bars, top right.
        let bars_right = r.x + r.w - PAD - 6.0;
        let bars_left = bars_right - (5.0 * 4.0 + 4.0 * 2.5);
        let base = r.y + 31.0;
        let lit = match row.ping {
            Ping::Latency(ms) => match ms {
                0..150 => 5,
                150..300 => 4,
                300..600 => 3,
                600..1000 => 2,
                _ => 1,
            },
            _ => 0,
        };
        for b in 0..5 {
            let h = 5.0 + 2.5 * b as f32;
            let bar = Rect {
                x: bars_left + b as f32 * 6.5,
                y: base - h,
                w: 4.0,
                h,
            };
            let color = match row.ping {
                Ping::Latency(_) if b < lit => match lit {
                    4 | 5 => BAR_GOOD,
                    3 => BAR_FAIR,
                    _ => BAR_POOR,
                },
                Ping::Pinging => {
                    // A wave running across the bars, offset per row as vanilla does.
                    let phase = time as f32 * 5.0 - b as f32 * 0.9 + index as f32 * 1.7;
                    let wave = 0.5 + 0.5 * phase.sin();
                    [1.0, 1.0, 1.0, 0.12 + 0.5 * wave * wave]
                }
                Ping::Failed | Ping::Incompatible => BAR_FAILED,
                Ping::Latency(_) | Ping::Untimed => BAR_OFF,
            };
            shapes.rounded(s, bar, 1.5, color);
        }
        let Some(atlas) = atlas else { return };
        if row.icon.is_none() && shown < 1.0 {
            row.initial.centred(
                text,
                atlas,
                s,
                icon,
                fade([0.9, 0.92, 1.0, 0.55], 1.0 - shown),
            );
        }
        for &(k, area, on) in &marks {
            let size = if k == 0 { 0.9 } else { 0.75 };
            let color = fade(if on { MARK_LIT } else { MARK }, shown);
            self.marks[k].centred_scaled(text, atlas, s, area, size, color);
        }
        let x = r.x + TEXT_X;
        // The name and message stop short of the right-hand column.
        let column = |right: f32| Clip {
            rect: [clip.rect[0], clip.rect[1], right * s.px, clip.rect[3]],
            ..clip
        };
        let mut name_right = bars_left - 8.0;
        if let Some(l) = &row.latency {
            let lx = bars_left - 8.0 - l.width(s);
            l.draw_at(text, atlas, s, lx, base, FAINT);
            name_right = lx - 10.0;
        }
        text.set_clip(column(name_right));
        row.name.draw_at(text, atlas, s, x, base, WHITE_TEXT);
        let status_w = runs_width(&row.status, s);
        let status_x = r.x + r.w - PAD - 6.0 - status_w;
        let motd_right = x + motd_width(r.w, status_w);
        text.set_clip(column(motd_right));
        shapes.set_clip(column(motd_right));
        for (k, line) in row.motd.iter().enumerate() {
            draw_runs(
                shapes,
                text,
                atlas,
                s,
                line,
                x,
                r.y + 54.0 + MOTD_LINE * k as f32,
            );
        }
        text.set_clip(clip);
        shapes.set_clip(clip);
        draw_runs(shapes, text, atlas, s, &row.status, status_x, r.y + 54.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::WEIGHTS;

    fn rows(n: usize) -> (Vec<StyledText>, StyledText) {
        let motd: Vec<StyledText> = (0..n)
            .map(|i| StyledText::literal(&format!("§aServer {i}\n§7second line"), Style::default()))
            .collect();
        (motd, StyledText::literal("3 / 100", Style::default()))
    }

    fn row<'a>(motd: &'a StyledText, status: &'a StyledText) -> RowView<'a> {
        RowView {
            name: "x",
            motd,
            status,
            players: &[],
            ping: Ping::Latency(20),
            icon: None,
        }
    }

    fn plain(line: &[(char, Style)]) -> String {
        line.iter().map(|c| c.0).collect()
    }

    /// A message is broken by its column's width in the list's font, at most two lines
    /// show, a newline breaks a line, and the colours go on across a break.
    #[test]
    fn messages_break_into_two_lines_by_their_columns_width() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let s = screen.scale;
        let text = format!("Hi §6{}", "golden words ".repeat(30));
        let long = StyledText::literal(&text, Style::default());
        let status = StyledText::literal("3 / 100", Style::default());
        let wide_status = StyledText::literal("123456789012 / 123456789012", Style::default());
        let lines = StyledText::literal("§afirst\n§bsecond\nthird", Style::default());
        screen.set_rows(
            &fonts,
            &[
                row(&long, &status),
                row(&long, &wide_status),
                row(&lines, &status),
            ],
        );
        let area_w = screen.list.area.w;
        for (k, r) in screen.rows.iter().take(2).enumerate() {
            let column = motd_width(area_w, runs_width(&r.status, &s));
            assert_eq!(r.motd.len(), 2, "{k}");
            for line in &r.motd {
                let w = runs_width(line, &s);
                assert!(
                    w <= column + 1.0 && w > 0.75 * column,
                    "{k}: {w} in {column}"
                );
            }
        }
        let narrow = motd_width(area_w, runs_width(&screen.rows[1].status, &s));
        let column = motd_width(area_w, runs_width(&screen.rows[0].status, &s));
        assert!(narrow < column - 40.0);
        let split = screen.motd_split(&fonts, &long, column);
        let narrower = screen.motd_split(&fonts, &long, narrow);
        assert!(plain(&narrower[0]).len() < plain(&split[0]).len());
        // The lines are the message's start, the space at the break left out; the second
        // is gold, as the words were before the break.
        let joined = format!("{} {}", plain(&split[0]), plain(&split[1]));
        assert!(text.replace("§6", "").starts_with(&joined), "{joined:?}");
        assert!(split[1].iter().all(|c| c.1.color == Some(0xFFAA00)));
        assert_eq!(split[0][0].1.color, None);
        // Newlines: the first two lines, in their own colours.
        let r = &screen.rows[2];
        assert_eq!(r.motd.len(), 2);
        let split = screen.motd_split(&fonts, &lines, column);
        assert_eq!([plain(&split[0]), plain(&split[1])], ["first", "second"]);
        assert_eq!(split[1][0].1.color, Some(0x55FFFF));
        // A message that fits is one line.
        let short = StyledText::literal("Hello", Style::default());
        assert_eq!(screen.motd_split(&fonts, &short, column).len(), 1);
    }

    fn screen_with(n: usize, fonts: &Fonts) -> ServerListScreen {
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), fonts);
        let (motd, status) = rows(n);
        let views: Vec<RowView> = motd.iter().map(|m| row(m, &status)).collect();
        screen.set_rows(fonts, &views);
        screen
    }

    /// A moved row and its neighbour slide from where they were to their new places
    /// (at once with reduced motion); the moved one is selected and scrolled to, as
    /// `AbstractSelectionList.swap` does.
    #[test]
    fn moved_rows_slide_to_their_places_and_the_selection_follows() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = screen_with(20, &fonts);
        let step = ROW_H + ROW_GAP;
        screen.select(Some(1));
        screen.update(1.0);
        screen.move_row(1, 2);
        assert_eq!(screen.selected(), Some(2));
        assert_eq!((screen.rows[2].slide, screen.rows[1].slide), (-step, step));
        // The selection's look went with the row.
        assert_eq!(screen.rows[2].selected.value, 1.0);
        screen.update(0.02);
        assert!(screen.rows[2].slide < 0.0 && screen.rows[2].slide > -step);
        // The row it passes fades where it is covered; the moved one is drawn last.
        let faded = |screen: &ServerListScreen| {
            let mut shapes = ShapeList::new();
            let mut text = TextList::new();
            screen.draw(&mut shapes, &mut text, None, 0.0);
            shapes
                .shapes()
                .iter()
                .filter(|s| s.clip.opacity < 1.0)
                .count()
        };
        assert!(faded(&screen) > 0);
        screen.update(1.0);
        assert_eq!(faded(&screen), 0);
        assert_eq!((screen.rows[2].slide, screen.rows[1].slide), (0.0, 0.0));
        // Out of the list's end: scrolled to.
        screen.select(Some(18));
        screen.update(1.0);
        screen.wheel(100.0);
        screen.update(1.0);
        screen.move_row(18, 19);
        screen.update(1.0);
        let last = screen.list.row_rect(19);
        let area = screen.list.area;
        assert!(last.y + last.h <= area.y + area.h + 0.01 && last.y >= area.y);
        // Rows that are set again keep their slide.
        screen.move_row(19, 18);
        let (motd, status) = rows(20);
        let views: Vec<RowView> = motd.iter().map(|m| row(m, &status)).collect();
        screen.set_rows(&fonts, &views);
        assert_eq!(screen.rows[18].slide, step);
        // Reduced motion: no slide.
        screen.list.set_reduce_motion(true);
        screen.move_row(3, 4);
        assert_eq!((screen.rows[3].slide, screen.rows[4].slide), (0.0, 0.0));
        // Nothing moves past the saved servers.
        screen.move_row(19, 20);
        assert_eq!(screen.selected(), Some(4));
    }

    /// The icon's parts act where vanilla's do: join over its right half, up over its
    /// upper left quarter (not on the first server), down over its lower left (not on
    /// the last); the scanning line and LAN games have none.
    #[test]
    fn the_icon_joins_on_its_right_half_and_moves_on_its_left_quarters() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = screen_with(3, &fonts);
        let lan_motd = StyledText::literal("A world", Style::default());
        screen.set_lan(
            &fonts,
            &[LanView {
                motd: &lan_motd,
                address: "192.168.1.5:25565",
            }],
        );
        let at = |screen: &ServerListScreen, i: usize, fx: f32, fy: f32| {
            let icon = icon_rect(screen.list.row_rect(i));
            screen.icon_hit(icon.x + fx * icon.w, icon.y + fy * icon.h)
        };
        assert_eq!(at(&screen, 1, 0.75, 0.25), Some(IconHit::Join(1)));
        assert_eq!(at(&screen, 1, 0.75, 0.9), Some(IconHit::Join(1)));
        assert_eq!(at(&screen, 1, 0.25, 0.25), Some(IconHit::Up(1)));
        assert_eq!(at(&screen, 1, 0.25, 0.75), Some(IconHit::Down(1)));
        assert_eq!(at(&screen, 0, 0.25, 0.25), None);
        assert_eq!(at(&screen, 0, 0.25, 0.75), Some(IconHit::Down(0)));
        assert_eq!(at(&screen, 2, 0.25, 0.75), None);
        assert_eq!(at(&screen, 2, 0.25, 0.25), Some(IconHit::Up(2)));
        assert_eq!(at(&screen, 1, 1.2, 0.5), None, "beside the icon");
        assert_eq!(at(&screen, 3, 0.75, 0.5), None, "the scanning line");
        assert_eq!(at(&screen, 4, 0.75, 0.5), None, "a LAN game");
    }

    /// The marks show over the icon only while the pointer is on the row: a veil, and
    /// on a middle row all three marks; the one under the pointer is lit.
    #[test]
    fn the_icons_marks_show_while_the_pointer_is_on_the_row() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = screen_with(3, &fonts);
        let mut atlas = GlyphAtlas::new(2048);
        let mut draw = |screen: &ServerListScreen| {
            let mut shapes = ShapeList::new();
            let mut text = TextList::new();
            screen.draw(&mut shapes, &mut text, Some(&atlas), 0.0);
            let missing = text.take_missing();
            if !missing.is_empty() {
                atlas.add_many(&fonts, &missing);
                text.clear();
                shapes.clear();
                screen.draw(&mut shapes, &mut text, Some(&atlas), 0.0);
            }
            (shapes.shapes().len(), text.quads().len())
        };
        let r = screen.list.row_rect(1);
        screen.pointer(Some((r.x + 0.5 * r.w, r.y + 0.5 * r.h)));
        screen.update(1.0);
        let on = draw(&screen);
        let icon = icon_rect(r);
        screen.pointer(Some((icon.x + 5.0, icon.y + 5.0)));
        screen.update(1.0);
        let lit = draw(&screen);
        screen.pointer(None);
        screen.update(1.0);
        let off = draw(&screen);
        // A veil; the marks in place of the initial.
        assert_eq!(on.0, off.0 + 1);
        assert_eq!(on.1, off.1 + 3 - 1);
        // The up mark's ground.
        assert_eq!(lit.0, on.0 + 1);
    }

    #[test]
    fn rows_scroll_and_select() {
        let fonts = Fonts::new(&WEIGHTS);
        let s = UiScale::new(1600, 900);
        let mut screen = ServerListScreen::new(s, &fonts);
        let (motd, status) = rows(20);
        let views: Vec<RowView> = motd
            .iter()
            .map(|m| RowView {
                name: "A server",
                motd: m,
                status: &status,
                players: &[],
                ping: Ping::Latency(40),
                icon: None,
            })
            .collect();
        screen.set_rows(&fonts, &views);
        assert!(screen.list.max_scroll() > 0.0);
        let shown: Vec<usize> = screen.visible().collect();
        assert!(shown.len() > 3 && shown.len() < 15, "{shown:?}");
        assert!(shown.iter().copied().eq(0..shown.len()), "{shown:?}");
        // Selecting the last row scrolls it into view (and `visible` already points there
        // while the glide is under way).
        screen.select(Some(19));
        assert_eq!(screen.visible().last(), Some(19));
        assert!(screen.visible().all(|i| i > 3));
        screen.update(1.0);
        assert_eq!(screen.visible().last(), Some(19));
        assert!(screen.visible().all(|i| i > 3));
        let last = screen.list.row_rect(19);
        let area = screen.list.area;
        assert!(last.y + last.h <= area.y + area.h + 0.01);
        assert!(screen.list.hit_row(last.x + 10.0, last.y + 10.0) == Some(19));
        // Keyboard moves clamp (at the scanning line, last); the wheel scrolls back up.
        screen.move_selection(5);
        assert_eq!(screen.selected(), Some(20));
        assert_eq!(screen.selected_entry(), Some(Entry::Scanning));
        screen.wheel(100.0);
        screen.update(1.0);
        assert_eq!(screen.list.row_rect(0).y, area.y);
        // Join, Edit and Delete need a selection.
        screen.select(None);
        screen.update(0.0);
        assert!(!screen.states.enabled(JOIN) && screen.states.enabled(ADD));
    }

    #[test]
    fn lan_games_follow_the_scanning_line() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let (motd, status) = rows(2);
        let views: Vec<RowView> = motd
            .iter()
            .map(|m| RowView {
                name: "x",
                motd: m,
                status: &status,
                players: &[],
                ping: Ping::Pinging,
                icon: None,
            })
            .collect();
        screen.set_rows(&fonts, &views);
        let lan_motd = StyledText::literal("§aA ʟᴀɴ world", Style::default());
        screen.set_lan(
            &fonts,
            &[LanView {
                motd: &lan_motd,
                address: "192.168.1.5:25565",
            }],
        );
        assert_eq!(screen.list.len(), 4);
        assert_eq!(screen.entry(1), Some(Entry::Saved(1)));
        assert_eq!(screen.entry(2), Some(Entry::Scanning));
        assert_eq!(screen.entry(3), Some(Entry::Lan(0)));
        assert_eq!(screen.entry(4), None);
        // Saved servers join, edit and delete; LAN games only join; the line nothing.
        for (i, join, edit) in [(0, true, true), (2, false, false), (3, true, false)] {
            screen.select(Some(i));
            screen.update(0.0);
            assert_eq!(screen.states.enabled(JOIN), join, "{i}");
            assert_eq!(screen.states.enabled(EDIT), edit, "{i}");
            assert_eq!(screen.states.enabled(DELETE), edit, "{i}");
        }
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        let mut atlas = GlyphAtlas::new(1024);
        screen.draw(&mut shapes, &mut text, Some(&atlas), 0.0);
        // The atlas had none of the glyphs: every one asked for, the LAN row's too.
        let missing = text.take_missing();
        assert!(missing.len() > 20, "{}", missing.len());
        atlas.add_many(&fonts, &missing);
        text.clear();
        screen.draw(&mut shapes, &mut text, Some(&atlas), 0.0);
        assert!(text.take_missing().is_empty());
        // The address line is drawn in the LAN row.
        let lan = screen.list.row_rect(3);
        let s = screen.scale;
        assert!(text.quads().iter().any(|q| {
            let y = q.rect[3] / s.px;
            y > lan.y + 60.0 && y < lan.y + lan.h
        }));
    }

    /// Until the player asks, a button stands in the scanning line's place: only there is
    /// it pressed, and not where the list is scrolled away from it.
    #[test]
    fn a_button_starts_the_search_of_the_local_network() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = screen_with(20, &fonts);
        screen.select(Some(20));
        screen.update(1.0);
        let r = screen.list.row_rect(20);
        let (x, y) = (r.x + 0.5 * r.w, r.y + 0.4 * r.h);
        assert!(!screen.hit_look(x, y), "it is being scanned");
        screen.set_looking(false);
        assert!(screen.hit_look(x, y));
        assert!(!screen.hit_look(r.x + 5.0, y), "beside the button");
        assert_eq!(screen.selected_entry(), Some(Entry::Scanning));
        assert!(!screen.states.enabled(JOIN));
        screen.wheel(100.0);
        screen.update(1.0);
        let b = screen.look_rect().unwrap();
        assert!(!screen.hit_look(b.x + 5.0, b.y + 5.0), "scrolled away");
    }

    #[test]
    fn the_player_count_shows_who_is_online() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let motd = StyledText::literal("Hello", Style::default());
        let status = StyledText::literal("2 / 20", Style::default());
        let players = [
            StyledText::literal("§cᴀʟᴇx", Style::default()),
            StyledText::literal("Steve", Style::default()),
        ];
        screen.set_rows(
            &fonts,
            &[RowView {
                name: "x",
                motd: &motd,
                status: &status,
                players: &players,
                ping: Ping::Latency(20),
                icon: None,
            }],
        );
        let mut atlas = GlyphAtlas::new(2048);
        atlas.add_text(&fonts, Weight::REGULAR, "2 / 20 ᴀʟᴇx Steve Hello x");
        atlas.add_text(&fonts, Weight::SEMIBOLD, "x");
        let draw = |screen: &ServerListScreen| {
            let mut shapes = ShapeList::new();
            let mut text = TextList::new();
            screen.draw(&mut shapes, &mut text, Some(&atlas), 0.0);
            (shapes.shapes().len(), text.quads().len())
        };
        let r = screen.list.row_rect(0);
        let at = screen.status_rect(&screen.rows[0], r);
        screen.pointer(Some((at.x + 2.0, at.y + 0.5 * at.h)));
        let (shapes_on, glyphs_on) = draw(&screen);
        screen.pointer(Some((r.x + 5.0, r.y + 5.0)));
        let (shapes_off, glyphs_off) = draw(&screen);
        // A panel, and the two names' glyphs.
        assert_eq!(shapes_on, shapes_off + 1);
        assert_eq!(glyphs_on - glyphs_off, "ᴀʟᴇxSteve".chars().count());
    }

    #[test]
    fn double_click_joins() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let (motd, status) = rows(2);
        let views: Vec<RowView> = motd
            .iter()
            .map(|m| RowView {
                name: "x",
                motd: m,
                status: &status,
                players: &[],
                ping: Ping::Pinging,
                icon: None,
            })
            .collect();
        screen.set_rows(&fonts, &views);
        let r = screen.list.row_rect(1);
        let (x, y) = (r.x + 5.0, r.y + 5.0);
        assert!(!screen.click_row(x, y, 10.0));
        assert!(screen.click_row(x, y, 10.2));
        assert!(!screen.click_row(x, y, 10.3), "a third click starts over");
        assert!(!screen.click_row(x, y, 11.0));
        assert_eq!(screen.selected(), Some(1));
    }

    #[test]
    fn draws_rows_inside_the_list() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let (motd, status) = rows(3);
        let views: Vec<RowView> = motd
            .iter()
            .map(|m| RowView {
                name: "x",
                motd: m,
                status: &status,
                players: &[],
                ping: Ping::Latency(500),
                icon: Some(7),
            })
            .collect();
        screen.set_rows(&fonts, &views);
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        screen.draw(&mut shapes, &mut text, None, 0.0);
        let images: Vec<_> = shapes
            .shapes()
            .iter()
            .filter(|s| s.image.is_some())
            .collect();
        assert_eq!(images.len(), 3);
        assert!(images.iter().all(|s| s.clip.rect[1] < s.rect[1]));
        // Buttons come last and are not clipped.
        assert_eq!(shapes.shapes().last().unwrap().clip, Clip::NONE);
    }
    /// The old measure: each character alone, in the font that has it.
    fn split_alone(
        screen: &ServerListScreen,
        fonts: &Fonts,
        motd: &StyledText,
        max: f32,
    ) -> Vec<Vec<(char, Style)>> {
        let chars: Vec<(char, Style)> = motd
            .spans
            .iter()
            .flat_map(|sp| sp.text.chars().map(move |c| (c, sp.style)))
            .collect();
        let px = screen.scale.px;
        crate::split::split_lines(&chars, max, MOTD_LINES, |c, style| {
            drawn_width(fonts, px, &[(c, *style)])
        })
        .into_iter()
        .map(|l| l.0)
        .collect()
    }

    /// Plain text in Nunito breaks where it did when each character was measured alone,
    /// but where the kerning inside the words decides whether the last one fits: then
    /// the line is the one that is drawn no wider than the column.
    #[test]
    fn plain_messages_break_as_before() {
        let fonts = Fonts::new(&WEIGHTS);
        let screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let texts = [
            format!("Hi §6{}", "golden words ".repeat(30)),
            "The quick brown fox jumps over the lazy dog. ".repeat(4),
            "§lBold words §rand plain ones, §ofifty-fifty§r: 12,345 players!".repeat(2),
            "Supercalifragilisticexpialidocious-and-then-some-more-letters".into(),
            "§aA world\n§bwith lines".into(),
        ];
        let px = screen.scale.px;
        let alone_sum = |line: &[(char, Style)]| -> f32 {
            line.iter().map(|c| drawn_width(&fonts, px, &[*c])).sum()
        };
        let (mut cases, mut kerned) = (0, 0);
        for text in &texts {
            let motd = StyledText::literal(text, Style::default());
            for k in 0..60 {
                let max = 120.0 + 7.3 * k as f32;
                let new = screen.motd_split(&fonts, &motd, max);
                let old = split_alone(&screen, &fonts, &motd, max);
                cases += 1;
                let Some(i) = (0..new.len().max(old.len())).find(|&i| new.get(i) != old.get(i))
                else {
                    continue;
                };
                kerned += 1;
                let (a, b) = (&old[i], &new[i]);
                let shown = |l: &[(char, Style)]| l.iter().map(|c| c.0).collect::<String>();
                let at = format!("{text:?} at {max}: {:?} / {:?}", shown(a), shown(b));
                if b.len() > a.len() {
                    // A word more fits, kerned, than its letters alone said.
                    assert!(drawn_width(&fonts, px, b) <= max, "{at}");
                    assert!(alone_sum(b) > max, "{at}");
                } else {
                    // The line measured alone was drawn wider than the column.
                    assert!(drawn_width(&fonts, px, a) > max, "{at}");
                }
            }
        }
        assert!(kerned * 20 < cases, "{kerned} of {cases}");
    }

    /// Small capitals, CJK, emoji and marks, each word set in the font that draws it:
    /// every line is drawn no wider than its column, and is as full as it can be.
    #[test]
    fn messages_are_measured_as_they_are_drawn() {
        let fonts = Fonts::new(&WEIGHTS);
        use crate::text::Coverage;
        let Some(system) = fallback::system().filter(|s| s.covering('\u{1D00}').is_some()) else {
            eprintln!("no system font with small capitals; skipped");
            return;
        };
        let screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let px = screen.scale.px;
        let mut texts = vec![
            "§bᴀʟᴇx ᴀɴᴅ ꜰʀɪᴇɴᴅꜱ §lᴘʟᴀʏ ʜᴇʀᴇ§r ".repeat(5),
            "Welcome to ᴀʟᴇx's 😀 world! ".repeat(5),
            "e\u{301}te\u{301} ca\u{300}fe\u{301} na\u{308}ive ".repeat(8),
        ];
        if system.covering('日').is_some() {
            texts.push("日本語のサーバーへようこそ。".repeat(6));
            texts.push("Welcome 日本語 😀 ᴀʟᴇx! サーバー ".repeat(4));
        }
        let mut differs = 0;
        for text in &texts {
            let motd = StyledText::literal(text, Style::default());
            let chars: Vec<(char, Style)> = motd
                .spans
                .iter()
                .flat_map(|sp| sp.text.chars().map(move |c| (c, sp.style)))
                .collect();
            for k in 0..30 {
                let max = 150.0 + 11.1 * k as f32;
                let lines = screen.motd_split(&fonts, &motd, max);
                differs += usize::from(lines != split_alone(&screen, &fonts, &motd, max));
                let mut at = 0;
                for (i, line) in lines.iter().enumerate() {
                    let w = drawn_width(&fonts, px, line);
                    assert!(w <= max + 1e-3, "{text:?}: {w} in {max}");
                    assert_eq!(&chars[at..at + line.len()], &line[..]);
                    at += line.len();
                    // Full: with what follows up to the next line's first space, or its
                    // first character, it would be too wide.
                    let Some(next) = lines.get(i + 1) else {
                        break;
                    };
                    let spaced = chars.get(at).is_some_and(|c| c.0 == ' ');
                    at += usize::from(spaced);
                    let word = if spaced {
                        next.iter().position(|c| c.0 == ' ').unwrap_or(next.len())
                    } else {
                        1
                    };
                    let more = &chars[at - line.len() - usize::from(spaced)..at + word];
                    assert!(
                        drawn_width(&fonts, px, more) > max - 1e-3,
                        "{text:?} at {max}: {:?} could take more",
                        line.iter().map(|c| c.0).collect::<String>()
                    );
                }
            }
        }
        // (Measured alone, many of these break elsewhere.)
        assert!(differs > 0);
    }

    /// A message is broken into lines again only when it, its column or the fonts change.
    #[test]
    fn messages_are_split_again_only_when_they_change() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = screen_with(3, &fonts);
        assert_eq!(screen.motd_splits, 3);
        let (motd, status) = rows(3);
        let mut views: Vec<RowView> = motd.iter().map(|m| row(m, &status)).collect();
        let lines = screen.rows[1].motd.len();
        screen.set_rows(&fonts, &views);
        assert_eq!(screen.motd_splits, 3);
        assert_eq!(screen.rows[1].motd.len(), lines);
        let changed = StyledText::literal("§cSomething else", Style::default());
        views[1].motd = &changed;
        screen.set_rows(&fonts, &views);
        assert_eq!(screen.motd_splits, 4);
        // A wider player count narrows the column.
        let wide = StyledText::literal("123456789012 / 123456789012", Style::default());
        views[2].status = &wide;
        screen.set_rows(&fonts, &views);
        assert_eq!(screen.motd_splits, 5);
        screen.layout(UiScale::new(1280, 720), &fonts);
        screen.set_rows(&fonts, &views);
        assert_eq!(screen.motd_splits, 8);
    }

    /// Obfuscated text in a message, a player count and the player sample changes from
    /// frame to frame and stays where it is; with Reduce Motion, three times a second.
    #[test]
    fn obfuscated_text_changes_as_it_is_drawn_and_stays_in_place() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = ServerListScreen::new(UiScale::new(1600, 900), &fonts);
        let motd = StyledText::literal("Hello §kSecret words§r here", Style::default());
        let plain = StyledText::literal("Hello Secret words here", Style::default());
        let status = StyledText::literal("§k12§r / 20", Style::default());
        let players = [StyledText::literal("§kHidden", Style::default())];
        let view = |motd| RowView {
            name: "x",
            motd,
            status: &status,
            players: &players,
            ping: Ping::Latency(20),
            icon: None,
        };
        screen.set_rows(&fonts, &[view(&plain)]);
        let plain_w = runs_width(&screen.rows[0].motd[0], &screen.scale);
        screen.set_rows(&fonts, &[view(&motd)]);
        let row = &screen.rows[0];
        assert_eq!(runs_width(&row.motd[0], &screen.scale), plain_w);
        let obf: Vec<usize> = row.motd[0].iter().map(|r| r.text.line.obf.len()).collect();
        assert_eq!(obf, [0, "Secretwords".len(), 0]);
        assert_eq!(row.status[0].text.line.obf.len(), 2);
        assert_eq!(row.players[0][0].text.line.obf.len(), 6);
        // The player sample shows.
        let r = screen.list.row_rect(0);
        let at = screen.status_rect(&screen.rows[0], r);
        screen.pointer(Some((at.x + 2.0, at.y + 0.5 * at.h)));
        let mut atlas = GlyphAtlas::new(2048);
        let mut text = TextList::new();
        let frame = |text: &mut TextList, atlas: &GlyphAtlas, screen: &ServerListScreen, time| {
            text.clear();
            screen.draw(&mut ShapeList::new(), text, Some(atlas), time);
            text.quads()
                .iter()
                .map(|q| (q.rect, q.uv))
                .collect::<Vec<_>>()
        };
        for _ in 0..4 {
            frame(&mut text, &atlas, &screen, 0.0);
            atlas.add_many(&fonts, &text.take_missing());
        }
        let a = frame(&mut text, &atlas, &screen, 0.0);
        assert!(text.take_missing().is_empty());
        let b = frame(&mut text, &atlas, &screen, 0.0);
        assert_eq!(a.len(), b.len());
        let changed = a.iter().zip(&b).filter(|(x, y)| x != y).count();
        // Of the 19 obfuscated glyphs most change; nothing else does.
        assert!(changed > 8, "{changed}");
        let same: Vec<_> = a.iter().filter(|q| b.contains(q)).collect();
        assert!(same.len() >= a.len() - 19, "{} of {}", same.len(), a.len());
        // Reduce Motion: the same within a third of a second, others after it.
        screen.list.set_reduce_motion(true);
        let c = frame(&mut text, &atlas, &screen, 10.0);
        assert_eq!(frame(&mut text, &atlas, &screen, 10.2), c);
        assert_ne!(frame(&mut text, &atlas, &screen, 10.4), c);
    }
    /// A stretch of a message is measured in whole words, as they are set, and ends at a
    /// newline.
    #[test]
    fn a_stretch_is_measured_in_whole_words() {
        let fonts = Fonts::new(&WEIGHTS);
        let px = 1.5;
        let chars =
            |s: &str| -> Vec<(char, Style)> { s.chars().map(|c| (c, Style::default())).collect() };
        let text = chars("ab ᴀʟᴇxᴀɴᴅ cd ef");
        let mut all = Vec::new();
        measure_motd(&fonts, px, &text, text.len(), &mut all);
        assert_eq!(all.len(), text.len());
        let mut part = Vec::new();
        measure_motd(&fonts, px, &text, 4, &mut part);
        assert_eq!(part.len(), "ab ᴀʟᴇxᴀɴᴅ".chars().count());
        assert_eq!(part[..], all[..part.len()]);
        let sum: f32 = all.iter().sum();
        assert!((sum - drawn_width(&fonts, px, &text)).abs() < 1e-3);
        measure_motd(&fonts, px, &chars("ab\ncd"), 10, &mut part);
        assert_eq!(part.len(), 3);
        assert_eq!(part[2], 0.0);
    }
}
