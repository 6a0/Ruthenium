//! The Resource Packs screen (vanilla's `PackSelectionScreen`, laid out as it is): the
//! title, the line saying packs can be dropped on the window, the search field; the
//! packs not in use (Available) on the left and those in use (Selected, the highest
//! first) on the right, as glass rows with the pack's icon, name and description; Open
//! Pack Folder and Done below.
//!
//! A row the pointer is on shows its arrows over the icon (`TransferableSelectionList`):
//! one to take an available pack into use, and on a selected one an arrow back out (the
//! icon's left half) and up and down (its right quarters). The keys do the same: Enter
//! takes the row's pack in or out, Shift with Up or Down moves it.
//!
//! The screen keeps layout, shaped text, scrolling, selection and hover; the client keeps
//! the packs (the selection model) and hands the lists over as [`PackRowView`]s whenever
//! they change, and answers the [`PacksEvent`]s.

use ruthenium_protocol::text::{Style, StyledText};

use super::list::ScrollList;
use super::search::SearchField;
use super::{
    Action, Button, ButtonStates, Ease, FAINT, Key, Rect, SOFT, ShapeList, Text, UiScale,
    WHITE_TEXT, draw_button, draw_focus_ring, mix,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};

/// What may be done with a row's pack (`PackSelectionModel.Entry`'s `can*`), and
/// whether its arrows show at all (`showHoverOverlay`: not on a pack that is both
/// required and fixed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Moves {
    pub overlay: bool,
    pub select: bool,
    pub unselect: bool,
    pub up: bool,
    pub down: bool,
}

/// One pack as a list shows it.
#[derive(Debug, Clone, Copy)]
pub struct PackRowView<'a> {
    pub title: &'a StyledText,
    pub description: &'a StyledText,
    /// What shows instead while the pointer is on it: an incompatible pack's
    /// "Incompatible" and why.
    pub hover: Option<(&'a StyledText, &'a StyledText)>,
    /// The icon's texture index, once uploaded.
    pub icon: Option<u32>,
    /// Its pack format is not the game's (the row is tinted red, as vanilla fills it).
    pub incompatible: bool,
    pub moves: Moves,
}

/// The two lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Available = 0,
    Selected = 1,
}

/// What the client is asked to do; rows by their place in the list as it was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacksEvent {
    /// Take the available pack into use (`handlePackSelection`: the client asks first
    /// for an incompatible one).
    Select(usize),
    /// Stop using the selected pack.
    Unselect(usize),
    MoveUp(usize),
    MoveDown(usize),
    /// The search's words changed.
    Search,
    OpenFolder,
    /// Done, or Escape (`onClose`: the model is committed).
    Done,
}

/// Button indices, in tab order.
pub const OPEN_FOLDER: usize = 0;
pub const DONE: usize = 1;

/// Vanilla's English for its components (`resourcePack.title`, `pack.dropInfo`,
/// `pack.available.title`, `pack.selected.title`, `pack.openFolder`, `gui.done`,
/// `gui.packSelection.search`, `pack.folderInfo`).
const TITLE: &str = "Select Resource Packs";
const DROP_INFO: &str = "Drag and drop files into this window to add packs";
const AVAILABLE: &str = "Available";
const SELECTED: &str = "Selected";
const SEARCH: &str = "Search...";
const FOLDER_INFO: &str = "(Place pack files here)";

const LIST_WIDTH: f32 = 440.0;
/// Between the two lists (vanilla's 30 at its scale).
const LIST_GAP: f32 = 36.0;
const ROW_H: f32 = 76.0;
const ROW_GAP: f32 = 8.0;
const ROW_RADIUS: f32 = 18.0;
const PAD: f32 = 11.0;
const ICON: f32 = 54.0;
const ICON_RADIUS: f32 = 12.0;
const TEXT_X: f32 = PAD + ICON + 14.0;
const TITLE_SIZE: f32 = 16.0;
const DESCRIPTION_SIZE: f32 = 13.5;
const DESCRIPTION_LINE: f32 = 17.5;
const SEARCH_W: f32 = 380.0;
const SEARCH_H: f32 = 36.0;
const BUTTON_W: f32 = 240.0;
const BUTTON_H: f32 = 44.0;
const BUTTON_GAP: f32 = 12.0;
const FOOTER_MARGIN: f32 = 30.0;
const TOP: f32 = 24.0;
/// Inside a window's pane: the search's top, the lists' top, and between the lists.
const FRAMED_SEARCH_Y: f32 = 12.0;
const FRAMED_LISTS_Y: f32 = 110.0;
const FRAMED_GAP: f32 = 24.0;

const ROW_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.03];
const ROW_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.08];
const ROW_SELECTED: [f32; 4] = [0.80, 0.86, 1.0, 0.14];
/// An incompatible pack's row (vanilla fills it dark red).
const ROW_INCOMPATIBLE: [f32; 4] = [1.0, 0.32, 0.32, 0.16];
const ICON_TINT: [f32; 4] = [0.75, 0.8, 1.0, 0.10];
/// Over the icon while the arrows show, and an arrow at rest and lit.
const VEIL: [f32; 4] = [0.04, 0.05, 0.10, 0.55];
const ARROW: [f32; 4] = [0.9, 0.92, 1.0, 0.75];
const ARROW_LIT: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const ARROW_GROUND: [f32; 4] = [0.85, 0.9, 1.0, 0.16];
/// A description's own colour where it gives none (vanilla's gray, `-8355712`).
const DESCRIPTION: [f32; 4] = [0.75, 0.78, 0.9, 0.72];
const TIP_TINT: [f32; 4] = [0.80, 0.86, 1.0, 0.10];

/// A run of text in one style.
#[derive(Debug, Clone)]
struct Run {
    text: Text,
    color: [f32; 4],
    underline: bool,
    strike: bool,
}

#[derive(Debug, Clone)]
struct Row {
    title: Vec<Run>,
    description: Vec<Vec<Run>>,
    hover: Option<(Vec<Run>, Vec<Vec<Run>>)>,
    initial: Text,
    icon: Option<u32>,
    incompatible: bool,
    moves: Moves,
    lit: Ease,
    selected: Ease,
}

/// Which arrow over a row's icon a point is on (`mouseOverIcon`, `mouseOverLeftHalf`,
/// `mouseOverTopRightQuarter`, `mouseOverBottomRightQuarter`), as vanilla looks: take
/// in over the whole icon, else out over its left half, up and down over its right
/// quarters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrow {
    Select,
    Unselect,
    Up,
    Down,
}

fn arrow_at(moves: Moves, icon: Rect, x: f32, y: f32) -> Option<Arrow> {
    if !moves.overlay || !icon.contains(x, y) {
        return None;
    }
    let (rx, ry) = (x - icon.x, y - icon.y);
    let half = 0.5 * icon.w;
    if moves.select {
        return Some(Arrow::Select);
    }
    if moves.unselect && rx < half {
        return Some(Arrow::Unselect);
    }
    if moves.up && rx > half && ry < 0.5 * icon.h {
        return Some(Arrow::Up);
    }
    if moves.down && rx > half && ry > 0.5 * icon.h {
        return Some(Arrow::Down);
    }
    None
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
    mix(c, [1.0; 4], (0.35 - luma).max(0.0))
}

fn weight(style: &Style, plain: Weight) -> Weight {
    if style.bold { Weight::EXTRABOLD } else { plain }
}

/// One line of `t` (its newlines become spaces) in runs.
fn line_runs(
    fonts: &Fonts,
    s: &UiScale,
    t: &StyledText,
    size: f32,
    plain: Weight,
    default: [f32; 4],
) -> Vec<Run> {
    t.spans
        .iter()
        .filter(|sp| !sp.text.is_empty())
        .map(|sp| Run {
            text: Text::obf_new(
                fonts,
                &sp.text.replace('\n', " "),
                s,
                size,
                weight(&sp.style, plain),
                sp.style.obfuscated,
            ),
            color: span_color(&sp.style, default),
            underline: sp.style.underlined,
            strike: sp.style.strikethrough,
        })
        .collect()
}

/// `t` in at most `rows` lines no wider than `max` UI units (`MultiLineTextWidget`
/// with its rows limited): broken at its newlines and after spaces, a word wider than a
/// line cut where it has to be; what is left over doesn't show.
fn wrapped_runs(
    fonts: &Fonts,
    s: &UiScale,
    t: &StyledText,
    max: f32,
    rows: usize,
) -> Vec<Vec<Run>> {
    let mut lines: Vec<Vec<Run>> = vec![Vec::new()];
    let mut width = 0.0f32;
    // Pieces: words with the spaces after them, in their span's style.
    'spans: for sp in &t.spans {
        let w = weight(&sp.style, Weight::REGULAR);
        let style = TextStyle {
            size: DESCRIPTION_SIZE * s.px,
            weight: w,
            tracking: 0.0,
        };
        for (k, part) in sp.text.split('\n').enumerate() {
            if k > 0 {
                if lines.len() == rows {
                    break 'spans;
                }
                lines.push(Vec::new());
                width = 0.0;
            }
            let pieces = super::form::wrap_to(fonts, part, style, max * s.px);
            for (j, piece) in pieces.iter().enumerate() {
                // (The first piece of a part may join the line it is on.)
                let mut words: Vec<&str> = if j == 0 {
                    piece.split_inclusive(' ').collect()
                } else {
                    vec![piece.as_str()]
                };
                if j > 0 {
                    if lines.len() == rows {
                        break 'spans;
                    }
                    lines.push(Vec::new());
                    width = 0.0;
                }
                while !words.is_empty() {
                    let take = words.len();
                    let joined: String = words[..take].concat();
                    let obf = sp.style.obfuscated;
                    let shaped = Text::obf_new(fonts, &joined, s, DESCRIPTION_SIZE, w, obf);
                    let wide = shaped.width(s);
                    if width + wide <= max + 0.5 || width == 0.0 {
                        width += wide;
                        lines.last_mut().expect("a line").push(Run {
                            text: shaped,
                            color: span_color(&sp.style, DESCRIPTION),
                            underline: sp.style.underlined,
                            strike: sp.style.strikethrough,
                        });
                        words.clear();
                    } else {
                        // Some of the words fit on this line: the rest go on the next.
                        let mut fit = 0;
                        let mut used = 0.0;
                        for (i, word) in words.iter().enumerate() {
                            let ww = Text::new(fonts, word, s, DESCRIPTION_SIZE, w, 0.0).width(s);
                            if width + used + ww > max + 0.5 {
                                break;
                            }
                            used += ww;
                            fit = i + 1;
                        }
                        if fit > 0 {
                            let text = Text::obf_new(
                                fonts,
                                &words[..fit].concat(),
                                s,
                                DESCRIPTION_SIZE,
                                w,
                                sp.style.obfuscated,
                            );
                            lines.last_mut().expect("a line").push(Run {
                                text,
                                color: span_color(&sp.style, DESCRIPTION),
                                underline: sp.style.underlined,
                                strike: sp.style.strikethrough,
                            });
                        }
                        words.drain(..fit);
                        if lines.len() == rows {
                            break 'spans;
                        }
                        lines.push(Vec::new());
                        width = 0.0;
                    }
                }
            }
        }
    }
    lines.retain(|l| !l.is_empty());
    lines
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
        for (on, at) in [(r.underline, y + 1.5), (r.strike, y - 0.45 * cap)] {
            if on {
                let line = Rect {
                    x,
                    y: at,
                    w,
                    h: thickness,
                };
                shapes.rounded(s, line, 0.0, r.color);
            }
        }
        x += w;
    }
}

/// Where the keys go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Search,
    List(Side),
    Buttons,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct PacksScreen {
    pub scale: UiScale,
    pub buttons: Vec<Button>,
    pub states: ButtonStates,
    lists: [ScrollList; 2],
    rows: [Vec<Row>; 2],
    search: SearchField,
    search_lit: Ease,
    labels: Vec<Text>,
    title: Text,
    drop_info: Text,
    headers: [Text; 2],
    folder_info: Text,
    /// The arrows: `›`, `‹`, `ˆ`, `ˇ`.
    arrows: [Text; 4],
    focus: Focus,
    /// Where the pointer is (UI units).
    pointer: Option<(f32, f32)>,
    /// How long the pointer has been on Open Pack Folder (its tooltip).
    folder_hover: f32,
    /// Seconds the screen has been updated for: with Reduce Motion, obfuscated text in
    /// the packs' names and descriptions changes by it.
    obf_time: f64,
    /// Inside a window's pane (see [`Self::set_frame`]): where, and the line about
    /// dropping files.
    frame: Option<Rect>,
    drop_line: Rect,
}

impl PacksScreen {
    pub fn new(scale: UiScale, fonts: &Fonts) -> PacksScreen {
        let entries = [
            ("Open Pack Folder", Action::Settings),
            ("Done", Action::Back),
        ];
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let zero = Rect {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        };
        let mut screen = PacksScreen {
            scale,
            buttons: entries
                .iter()
                .map(|&(label, action)| Button {
                    rect: zero,
                    label,
                    action,
                })
                .collect(),
            states: ButtonStates::new(entries.len()),
            lists: [
                ScrollList::new(ROW_H, ROW_GAP),
                ScrollList::new(ROW_H, ROW_GAP),
            ],
            rows: [Vec::new(), Vec::new()],
            search: SearchField::new(scale, fonts, SEARCH),
            search_lit: Ease::default(),
            labels: Vec::new(),
            title: blank(),
            drop_info: blank(),
            headers: [blank(), blank()],
            folder_info: blank(),
            arrows: [blank(), blank(), blank(), blank()],
            // (`setInitialFocus`: the search.)
            focus: Focus::Search,
            pointer: None,
            folder_hover: 0.0,
            obf_time: 0.0,
            frame: None,
            drop_line: zero,
        };
        screen.layout(scale, fonts);
        screen
    }

    /// Lays the screen out for `scale`, keeping rows, selection and scrolling; their text
    /// is shaped again by the next [`Self::set_rows`].
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        if let Some(frame) = self.frame {
            self.layout_framed(scale, fonts, frame);
        } else {
            self.layout_screen(scale, fonts);
        }
        self.layout_words(scale, fonts);
    }

    /// Puts the screen inside `frame` (UI units), a window's pane under its title: no
    /// title of its own, the search beside the pane's, the lists filling the width, the
    /// buttons at the bottom; or back on the whole screen (`None`).
    pub fn set_frame(&mut self, frame: Option<Rect>, fonts: &Fonts) {
        if self.frame != frame {
            // (In a pane the search waits for a click: the window has the keys first.)
            if self.frame.is_none() && frame.is_some() && self.focus == Focus::Search {
                self.focus = Focus::List(Side::Available);
            }
            self.frame = frame;
            self.layout(self.scale, fonts);
        }
    }

    pub fn frame(&self) -> Option<Rect> {
        self.frame
    }

    /// See [`Self::set_frame`]: the search at the right of the pane's title line.
    fn layout_framed(&mut self, scale: UiScale, fonts: &Fonts, a: Rect) {
        let sw = SEARCH_W.min(0.45 * a.w);
        let search = Rect {
            x: a.x + a.w - sw - 2.0,
            y: a.y + FRAMED_SEARCH_Y,
            w: sw,
            h: SEARCH_H,
        };
        self.search.layout(scale, fonts, search, SEARCH);
        let top = a.y + FRAMED_LISTS_Y;
        let y0 = a.y + a.h - BUTTON_H - 6.0;
        self.drop_line = Rect {
            x: a.x,
            y: y0 - 36.0,
            w: a.w,
            h: 24.0,
        };
        let h = (self.drop_line.y - 8.0 - top).max(ROW_H);
        let w = (0.5 * (a.w - FRAMED_GAP)).max(1.0);
        for (k, list) in self.lists.iter_mut().enumerate() {
            list.set_area(Rect {
                x: a.x + k as f32 * (w + FRAMED_GAP),
                y: top,
                w,
                h,
            });
        }
        let cx = a.x + 0.5 * a.w;
        let bw = BUTTON_W.min(0.5 * (a.w - BUTTON_GAP));
        for (i, b) in self.buttons.iter_mut().enumerate() {
            b.rect = Rect {
                x: cx - bw - 0.5 * BUTTON_GAP + i as f32 * (bw + BUTTON_GAP),
                y: y0,
                w: bw,
                h: BUTTON_H,
            };
        }
    }

    /// The screen of its own: the title, search and lists down the middle.
    fn layout_screen(&mut self, scale: UiScale, fonts: &Fonts) {
        let cx = 0.5 * scale.width;
        let w = LIST_WIDTH
            .min(0.5 * (scale.width - LIST_GAP) - 32.0)
            .max(220.0);
        let search = Rect {
            x: cx - 0.5 * SEARCH_W.min(scale.width - 64.0),
            y: TOP + 70.0,
            w: SEARCH_W.min(scale.width - 64.0),
            h: SEARCH_H,
        };
        self.search.layout(scale, fonts, search, SEARCH);
        let top = search.y + search.h + 46.0;
        let y0 = scale.height - FOOTER_MARGIN - BUTTON_H;
        let h = (y0 - 24.0 - top).max(ROW_H);
        self.lists[0].set_area(Rect {
            x: cx - 0.5 * LIST_GAP - w,
            y: top,
            w,
            h,
        });
        self.lists[1].set_area(Rect {
            x: cx + 0.5 * LIST_GAP,
            y: top,
            w,
            h,
        });
        self.drop_line = Rect {
            x: 0.0,
            y: TOP + 38.0,
            w: scale.width,
            h: 22.0,
        };
        let bw = BUTTON_W.min(0.5 * (scale.width - 64.0 - BUTTON_GAP));
        for (i, b) in self.buttons.iter_mut().enumerate() {
            b.rect = Rect {
                x: cx - bw - 0.5 * BUTTON_GAP + i as f32 * (bw + BUTTON_GAP),
                y: y0,
                w: bw,
                h: BUTTON_H,
            };
        }
    }

    /// The words that don't move with the packs: the buttons', the title, headers.
    fn layout_words(&mut self, scale: UiScale, fonts: &Fonts) {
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
        self.title = Text::new(fonts, TITLE, &scale, 28.0, Weight::SEMIBOLD, 0.01);
        self.drop_info = Text::new(fonts, DROP_INFO, &scale, 14.5, Weight::REGULAR, 0.0);
        self.headers = [
            Text::new(fonts, AVAILABLE, &scale, 16.0, Weight::SEMIBOLD, 0.02),
            Text::new(fonts, SELECTED, &scale, 16.0, Weight::SEMIBOLD, 0.02),
        ];
        self.folder_info = Text::new(fonts, FOLDER_INFO, &scale, 14.0, Weight::MEDIUM, 0.0);
        self.arrows = ["\u{203a}", "\u{2039}", "\u{02c6}", "\u{02c7}"]
            .map(|a| Text::new(fonts, a, &scale, 34.0, Weight::EXTRABOLD, 0.0).ink_centred(fonts));
    }

    /// Replaces a list's rows; `keep` is the row to select afterwards (the pack that
    /// just moved, as vanilla's `transferredEntry` keeps its focus), else the
    /// selection stays on the same place.
    pub fn set_rows(
        &mut self,
        fonts: &Fonts,
        side: Side,
        views: &[PackRowView<'_>],
        keep: Option<usize>,
    ) {
        let s = self.scale;
        let max = self.lists[side as usize].area.w - TEXT_X - PAD - 6.0;
        let old = std::mem::take(&mut self.rows[side as usize]);
        self.rows[side as usize] = views
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let initial: String = v
                    .title
                    .plain()
                    .chars()
                    .find(|c| !c.is_whitespace())
                    .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
                let (lit, selected) = old
                    .get(i)
                    .map_or_else(Default::default, |r| (r.lit, r.selected));
                Row {
                    title: line_runs(fonts, &s, v.title, TITLE_SIZE, Weight::SEMIBOLD, WHITE_TEXT),
                    description: wrapped_runs(fonts, &s, v.description, max, 2),
                    hover: v.hover.map(|(t, d)| {
                        (
                            line_runs(fonts, &s, t, TITLE_SIZE, Weight::SEMIBOLD, WHITE_TEXT),
                            wrapped_runs(fonts, &s, d, max, 2),
                        )
                    }),
                    initial: Text::new(fonts, &initial, &s, 24.0, Weight::EXTRABOLD, 0.0),
                    icon: v.icon,
                    incompatible: v.incompatible,
                    moves: v.moves,
                    lit,
                    selected,
                }
            })
            .collect();
        let list = &mut self.lists[side as usize];
        list.set_len(views.len());
        if let Some(k) = keep {
            list.select(Some(k));
            self.focus = Focus::List(side);
        }
    }

    /// Each row's icon (in row order; `None`: not on the GPU, the initial shows).
    pub fn set_icons(&mut self, side: Side, icons: impl IntoIterator<Item = Option<u32>>) {
        for (row, icon) in self.rows[side as usize].iter_mut().zip(icons) {
            row.icon = icon;
        }
    }

    /// Whether row `i` of a list shows, or is about to: it is no more than two rows out
    /// of view.
    pub fn row_near(&self, side: Side, i: usize) -> bool {
        let l = &self.lists[side as usize];
        l.shows(l.row_rect(i), 2.0 * ROW_H)
    }

    /// The search's words.
    pub fn search(&self) -> &str {
        self.search.value()
    }

    /// The selected row of a list.
    pub fn selected(&self, side: Side) -> Option<usize> {
        self.lists[side as usize].selected()
    }

    /// The keys go to the search.
    pub fn focus_search(&mut self) {
        self.focus = Focus::Search;
    }

    /// Whether the keys go to the search (it takes typed text).
    pub fn searching(&self) -> bool {
        self.focus == Focus::Search
    }

    /// Typed text, for the search.
    pub fn text_input(&mut self, typed: &str, fonts: &Fonts) -> Option<PacksEvent> {
        if self.focus != Focus::Search {
            return None;
        }
        let changed = self.search.edit(|f| f.insert(typed));
        self.search.prepare(fonts);
        changed.then_some(PacksEvent::Search)
    }

    /// Edits the search (Backspace and the like) while it has the keys.
    pub fn edit_search(
        &mut self,
        fonts: &Fonts,
        edit: impl FnOnce(&mut super::TextField),
    ) -> Option<PacksEvent> {
        if self.focus != Focus::Search {
            return None;
        }
        let changed = self.search.edit(edit);
        self.search.prepare(fonts);
        changed.then_some(PacksEvent::Search)
    }

    /// The wheel turned `notches` over the list under the pointer.
    pub fn wheel(&mut self, notches: f32) {
        if let Some((x, y)) = self.pointer
            && let Some(l) = self.lists.iter_mut().find(|l| l.area.contains(x, y))
        {
            l.wheel(notches);
        }
    }

    /// The button at `(x, y)` (UI units), if any.
    pub fn hit_button(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|b| b.rect.contains(x, y))
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`).
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        self.pointer = at;
        for l in &mut self.lists {
            l.pointer(at);
        }
        self.states
            .hover(at.and_then(|(x, y)| self.hit_button(x, y)));
    }

    fn icon_rect(r: Rect) -> Rect {
        Rect {
            x: r.x + PAD,
            y: r.y + 0.5 * (r.h - ICON),
            w: ICON,
            h: ICON,
        }
    }

    /// The left button went down (`down`) or up at `(x, y)`: a row's arrow acts as it
    /// goes down (`mouseClicked`), a button as it comes up.
    pub fn mouse(&mut self, down: bool, x: f32, y: f32) -> Option<PacksEvent> {
        if !down {
            let hit = self.hit_button(x, y);
            return match self.states.mouse_up(hit)? {
                OPEN_FOLDER => Some(PacksEvent::OpenFolder),
                _ => Some(PacksEvent::Done),
            };
        }
        let hit = self.hit_button(x, y);
        self.states.mouse_down(hit);
        if hit.is_some() {
            self.focus = Focus::Buttons;
            return None;
        }
        if self.search.rect().contains(x, y) {
            self.focus = Focus::Search;
            if self.search.clear_rect().contains(x, y) && !self.search.value().is_empty() {
                self.search.edit(|f| {
                    f.select_all();
                    f.insert("");
                });
                return Some(PacksEvent::Search);
            }
            self.search.place_caret(x, false);
            return None;
        }
        for side in [Side::Available, Side::Selected] {
            let list = &mut self.lists[side as usize];
            let Some(i) = list.hit_row(x, y) else {
                continue;
            };
            list.select(Some(i));
            self.focus = Focus::List(side);
            let row = &self.rows[side as usize][i];
            let icon = Self::icon_rect(list.row_rect(i));
            return arrow_at(row.moves, icon, x, y).map(|a| match a {
                Arrow::Select => PacksEvent::Select(i),
                Arrow::Unselect => PacksEvent::Unselect(i),
                Arrow::Up => PacksEvent::MoveUp(i),
                Arrow::Down => PacksEvent::MoveDown(i),
            });
        }
        None
    }

    /// A key went down: `shift` held. Escape is Done; Tab moves between the search,
    /// the lists and the buttons; Up and Down move in a list (with Shift: move its pack),
    /// Left and Right between the lists; Enter takes a pack in or out, or presses a
    /// button.
    pub fn key(&mut self, key: PacksKey, down: bool, shift: bool) -> Option<PacksEvent> {
        if key == PacksKey::Back {
            return down.then_some(PacksEvent::Done);
        }
        if self.focus == Focus::Buttons {
            let k = match key {
                PacksKey::Next | PacksKey::Right => Some(Key::Next),
                PacksKey::Previous | PacksKey::Left => Some(Key::Previous),
                PacksKey::Activate => Some(Key::Activate),
                _ => None,
            };
            if let Some(k) = k {
                let at_end = match k {
                    Key::Next => self.states.focused() == Some(DONE),
                    Key::Previous => self.states.focused() == Some(OPEN_FOLDER),
                    _ => false,
                };
                if !(at_end && down && matches!(key, PacksKey::Next | PacksKey::Previous)) {
                    return match self.states.key(k, down)? {
                        OPEN_FOLDER => Some(PacksEvent::OpenFolder),
                        _ => Some(PacksEvent::Done),
                    };
                }
            }
        }
        if !down {
            return None;
        }
        match key {
            PacksKey::Next | PacksKey::Previous => {
                let order = [
                    Focus::Search,
                    Focus::List(Side::Available),
                    Focus::List(Side::Selected),
                    Focus::Buttons,
                ];
                let at = order.iter().position(|f| *f == self.focus).unwrap_or(0);
                let next = if key == PacksKey::Next {
                    at + 1
                } else {
                    at + 3
                } % 4;
                self.focus = order[next];
                if let Focus::List(side) = self.focus
                    && self.lists[side as usize].selected().is_none()
                {
                    self.lists[side as usize].move_selection(1);
                }
                let button = match (self.focus, key) {
                    (Focus::Buttons, PacksKey::Next) => Some(OPEN_FOLDER),
                    (Focus::Buttons, _) => Some(DONE),
                    _ => None,
                };
                self.states.set_focus(button, true);
                None
            }
            _ => {
                let Focus::List(side) = self.focus else {
                    return None;
                };
                let list = &mut self.lists[side as usize];
                let selected = list.selected();
                match key {
                    PacksKey::Up | PacksKey::Down if shift => {
                        let i = selected?;
                        let moves = self.rows[side as usize].get(i)?.moves;
                        match key {
                            PacksKey::Up if moves.up => Some(PacksEvent::MoveUp(i)),
                            PacksKey::Down if moves.down => Some(PacksEvent::MoveDown(i)),
                            _ => None,
                        }
                    }
                    PacksKey::Up => {
                        list.move_selection(-1);
                        None
                    }
                    PacksKey::Down => {
                        list.move_selection(1);
                        None
                    }
                    PacksKey::Left | PacksKey::Right => {
                        let to = if key == PacksKey::Left {
                            Side::Available
                        } else {
                            Side::Selected
                        };
                        self.focus = Focus::List(to);
                        let l = &mut self.lists[to as usize];
                        if l.selected().is_none() {
                            l.move_selection(1);
                        }
                        None
                    }
                    PacksKey::Activate => {
                        // (`keyboardSelection`.)
                        let i = selected?;
                        let moves = self.rows[side as usize].get(i)?.moves;
                        if moves.select {
                            Some(PacksEvent::Select(i))
                        } else if moves.unselect {
                            Some(PacksEvent::Unselect(i))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
        }
    }

    /// Advances scrolling and the rows' motion by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        self.obf_time += f64::from(dt.max(0.0));
        for (side, list) in self.lists.iter_mut().enumerate() {
            list.update(dt);
            let focused = self.focus
                == Focus::List(if side == 0 {
                    Side::Available
                } else {
                    Side::Selected
                });
            for (i, r) in self.rows[side].iter_mut().enumerate() {
                let lit = f32::from(u8::from(list.hovered() == Some(i)));
                r.lit.step(lit, dt, 0.06, 0.15);
                let sel = f32::from(u8::from(focused && list.selected() == Some(i)));
                r.selected.step(sel, dt, 0.05, 0.12);
            }
        }
        let on_search = self
            .pointer
            .is_some_and(|(x, y)| self.search.rect().contains(x, y));
        self.search_lit
            .step(f32::from(u8::from(on_search)), dt, 0.06, 0.15);
        self.search.update(dt);
        let on_folder = self
            .pointer
            .is_some_and(|(x, y)| self.buttons[OPEN_FOLDER].rect.contains(x, y));
        self.folder_hover = if on_folder {
            self.folder_hover + dt
        } else {
            0.0
        };
        if self.focus != Focus::Buttons {
            self.states.set_focus(None, false);
        }
        self.states.update(dt);
    }

    /// Adds the screen's shapes and text.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        if self.states.still {
            text.obf_reduce_motion(self.obf_time);
        }
        if let Some(atlas) = atlas {
            let line = |y: f32, h: f32| Rect {
                x: 0.0,
                y,
                w: s.width,
                h,
            };
            if self.frame.is_none() {
                self.title
                    .centred(text, atlas, s, line(TOP, 34.0), WHITE_TEXT);
            }
            self.drop_info
                .centred(text, atlas, s, self.drop_line, FAINT);
            for (header, list) in self.headers.iter().zip(&self.lists) {
                let r = Rect {
                    y: list.area.y - 34.0,
                    h: 24.0,
                    ..list.area
                };
                header.centred(text, atlas, s, r, SOFT);
            }
        }
        self.search.draw(
            shapes,
            text,
            atlas,
            self.focus == Focus::Search,
            self.search_lit.value,
            0.0,
        );
        for side in 0..2 {
            let list = &self.lists[side];
            let clip = list.clip(s, 8.0);
            shapes.set_clip(clip);
            text.set_clip(clip);
            for (i, row) in self.rows[side].iter().enumerate() {
                let r = list.row_rect(i);
                if list.shows(r, 8.0) {
                    self.draw_row(shapes, text, atlas, row, r, clip);
                }
            }
            shapes.set_clip(Clip::NONE);
            text.set_clip(Clip::NONE);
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
        // Open Pack Folder's tooltip (`pack.folderInfo`), once the pointer rests on it.
        if self.folder_hover > 0.4
            && let (Some(atlas), Some((px, py))) = (atlas, self.pointer)
        {
            let w = self.folder_info.width(s) + 24.0;
            let tip = Rect {
                x: (px + 12.0).min(s.width - w - 8.0),
                y: (py - 44.0).max(8.0),
                w,
                h: 32.0,
            };
            shapes.glass_rect(s, tip, 12.0, TIP_TINT, 0.6);
            self.folder_info.centred(text, atlas, s, tip, SOFT);
        }
    }

    fn draw_row(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        row: &Row,
        r: Rect,
        clip: Clip,
    ) {
        let s = &self.scale;
        let rest = if row.incompatible {
            ROW_INCOMPATIBLE
        } else {
            ROW_TINT
        };
        let tint = mix(
            mix(rest, ROW_HOVER, row.lit.value * 0.6),
            ROW_SELECTED,
            row.selected.value * 0.7,
        );
        let lit = row.lit.value.max(row.selected.value);
        shapes.glass_rect(s, r, ROW_RADIUS, tint, 0.55 + 0.3 * lit);
        draw_focus_ring(shapes, s, r, ROW_RADIUS, row.selected.value);
        let icon = Self::icon_rect(r);
        match row.icon {
            Some(t) => shapes.image_rounded(s, icon, ICON_RADIUS, t),
            None => shapes.rounded(s, icon, ICON_RADIUS, ICON_TINT),
        }
        // The arrows, while the pointer is on the row (or it has the keys).
        let pointer = self.pointer.filter(|&(x, y)| r.contains(x, y));
        let overlay = row.moves.overlay && (pointer.is_some() || row.selected.value > 0.5);
        let under = pointer.and_then(|(x, y)| arrow_at(row.moves, icon, x, y));
        let mut marks: Vec<(usize, Rect, bool)> = Vec::new();
        if overlay {
            shapes.rounded(s, icon, ICON_RADIUS, VEIL);
            let (hw, hh) = (0.5 * icon.w, 0.5 * icon.h);
            if row.moves.select {
                marks.push((0, icon, under == Some(Arrow::Select)));
            } else {
                if row.moves.unselect {
                    let left = Rect { w: hw, ..icon };
                    marks.push((1, left, under == Some(Arrow::Unselect)));
                }
                if row.moves.up {
                    let q = Rect {
                        x: icon.x + hw,
                        w: hw,
                        h: hh,
                        ..icon
                    };
                    marks.push((2, q, under == Some(Arrow::Up)));
                }
                if row.moves.down {
                    let q = Rect {
                        x: icon.x + hw,
                        y: icon.y + hh,
                        w: hw,
                        h: hh,
                    };
                    marks.push((3, q, under == Some(Arrow::Down)));
                }
            }
            for &(k, area, on) in &marks {
                if on {
                    if k == 0 {
                        shapes.rounded(s, area, ICON_RADIUS, ARROW_GROUND);
                    } else {
                        shapes.rounded(s, area.outset(-2.0), ICON_RADIUS - 2.0, ARROW_GROUND);
                    }
                }
            }
        }
        let Some(atlas) = atlas else { return };
        if row.icon.is_none() && !overlay {
            row.initial
                .centred(text, atlas, s, icon, [0.9, 0.92, 1.0, 0.55]);
        }
        for &(k, area, on) in &marks {
            let size = if k == 0 { 1.0 } else { 0.75 };
            let mark = &self.arrows[k];
            mark.centred_scaled(
                text,
                atlas,
                s,
                area,
                size,
                if on { ARROW_LIT } else { ARROW },
            );
        }
        // The name and description: an incompatible pack's warning while the pointer is
        // on it (or it has the keys).
        let (title, description) = match &row.hover {
            Some((t, d)) if overlay => (t, d),
            _ => (&row.title, &row.description),
        };
        let x = r.x + TEXT_X;
        let right = (r.x + r.w - PAD) * s.px;
        let column = Clip {
            rect: [
                clip.rect[0],
                clip.rect[1],
                right.min(clip.rect[2]),
                clip.rect[3],
            ],
            ..clip
        };
        text.set_clip(column);
        shapes.set_clip(column);
        let lines = description.len() as f32;
        let top = r.y + 0.5 * (r.h - (20.0 + DESCRIPTION_LINE * lines)) + 14.0;
        draw_runs(shapes, text, atlas, s, title, x, top);
        for (k, line) in description.iter().enumerate() {
            draw_runs(
                shapes,
                text,
                atlas,
                s,
                line,
                x,
                top + 20.0 + DESCRIPTION_LINE * k as f32,
            );
        }
        text.set_clip(clip);
        shapes.set_clip(clip);
    }
}

/// Keys the screen understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacksKey {
    Back,
    Next,
    Previous,
    Up,
    Down,
    Left,
    Right,
    Activate,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::WEIGHTS;

    fn plain(s: &str) -> StyledText {
        StyledText::literal(s, Style::default())
    }

    fn screen(rows: [usize; 2]) -> (PacksScreen, Fonts) {
        let fonts = Fonts::new(&WEIGHTS);
        let mut screen = PacksScreen::new(UiScale::new(1600, 900), &fonts);
        let title = plain("Pack");
        let description = plain(
            "A pack made for testing, with a description long enough to wrap onto a second line and then some more that won't show at all",
        );
        for (side, n) in [Side::Available, Side::Selected].into_iter().zip(rows) {
            let views: Vec<PackRowView> = (0..n)
                .map(|i| PackRowView {
                    title: &title,
                    description: &description,
                    hover: None,
                    icon: None,
                    incompatible: false,
                    moves: Moves {
                        overlay: true,
                        select: side == Side::Available,
                        unselect: side == Side::Selected,
                        up: side == Side::Selected && i > 0,
                        down: side == Side::Selected && i + 1 < n,
                    },
                })
                .collect();
            screen.set_rows(&fonts, side, &views, None);
        }
        (screen, fonts)
    }

    /// The icon's arrows act where vanilla's do: the whole icon takes a pack in, its left
    /// half takes one out, its right quarters move it.
    #[test]
    fn the_arrows_are_where_vanillas_are() {
        let (mut screen, _) = screen([2, 3]);
        let r = screen.lists[0].row_rect(1);
        let icon = PacksScreen::icon_rect(r);
        assert_eq!(
            screen.mouse(true, icon.x + icon.w - 2.0, icon.y + 2.0),
            Some(PacksEvent::Select(1))
        );
        // Off the icon: only selected.
        assert_eq!(screen.mouse(true, r.x + r.w - 20.0, r.y + 20.0), None);
        assert_eq!(screen.selected(Side::Available), Some(1));
        let r = screen.lists[1].row_rect(1);
        let icon = PacksScreen::icon_rect(r);
        let (left, right) = (icon.x + 4.0, icon.x + icon.w - 4.0);
        let (top, bottom) = (icon.y + 4.0, icon.y + icon.h - 4.0);
        assert_eq!(screen.mouse(true, left, top), Some(PacksEvent::Unselect(1)));
        assert_eq!(screen.mouse(true, right, top), Some(PacksEvent::MoveUp(1)));
        assert_eq!(
            screen.mouse(true, right, bottom),
            Some(PacksEvent::MoveDown(1))
        );
        // The first can't go up, the last not down.
        let icon = PacksScreen::icon_rect(screen.lists[1].row_rect(0));
        assert_eq!(
            screen.mouse(true, icon.x + icon.w - 4.0, icon.y + 4.0),
            None
        );
        let icon = PacksScreen::icon_rect(screen.lists[1].row_rect(2));
        assert_eq!(
            screen.mouse(true, icon.x + icon.w - 4.0, icon.y + icon.h - 4.0),
            None
        );
        // No arrows on a required, fixed pack.
        let moves = Moves {
            overlay: false,
            unselect: true,
            ..Moves::default()
        };
        assert_eq!(arrow_at(moves, icon, icon.x + 2.0, icon.y + 2.0), None);
    }

    #[test]
    fn the_keys_move_and_take_packs() {
        let (mut screen, fonts) = screen([2, 3]);
        assert!(screen.searching());
        assert_eq!(screen.text_input("x", &fonts), Some(PacksEvent::Search));
        assert_eq!(screen.search(), "x");
        assert_eq!(screen.key(PacksKey::Next, true, false), None);
        assert_eq!(screen.selected(Side::Available), Some(0));
        assert_eq!(
            screen.text_input("y", &fonts),
            None,
            "the list has the keys"
        );
        assert_eq!(
            screen.key(PacksKey::Activate, true, false),
            Some(PacksEvent::Select(0))
        );
        assert_eq!(screen.key(PacksKey::Right, true, false), None);
        assert_eq!(screen.selected(Side::Selected), Some(0));
        assert_eq!(
            screen.key(PacksKey::Up, true, true),
            None,
            "the first can't go up"
        );
        assert_eq!(
            screen.key(PacksKey::Down, true, true),
            Some(PacksEvent::MoveDown(0))
        );
        assert_eq!(screen.key(PacksKey::Down, true, false), None);
        assert_eq!(
            screen.key(PacksKey::Up, true, true),
            Some(PacksEvent::MoveUp(1))
        );
        assert_eq!(
            screen.key(PacksKey::Activate, true, false),
            Some(PacksEvent::Unselect(1))
        );
        // Into the buttons: Enter presses the focused one.
        screen.key(PacksKey::Next, true, false);
        assert_eq!(screen.key(PacksKey::Activate, true, false), None);
        assert_eq!(
            screen.key(PacksKey::Activate, false, false),
            Some(PacksEvent::OpenFolder)
        );
        assert_eq!(
            screen.key(PacksKey::Back, true, false),
            Some(PacksEvent::Done)
        );
    }

    #[test]
    fn descriptions_wrap_to_two_lines_and_the_rest_goes() {
        let (screen, fonts) = screen([1, 0]);
        let row = &screen.rows[0][0];
        assert_eq!(row.description.len(), 2);
        let max = screen.lists[0].area.w - TEXT_X - PAD - 6.0;
        for line in &row.description {
            let w: f32 = line.iter().map(|r| r.text.width(&screen.scale)).sum();
            assert!(w <= max + 0.5, "{w} > {max}");
        }
        let s = screen.scale;
        let two = wrapped_runs(&fonts, &s, &plain("one\ntwo\nthree"), 300.0, 2);
        assert_eq!(two.len(), 2);
        let one = wrapped_runs(&fonts, &s, &plain("short"), 300.0, 2);
        assert_eq!(one.len(), 1);
        assert!(wrapped_runs(&fonts, &s, &plain(""), 300.0, 2).is_empty());
    }

    #[test]
    fn rows_draw_in_their_lists_above_the_buttons() {
        let (mut screen, _) = screen([2, 3]);
        for l in &screen.lists {
            assert!(l.area.y + l.area.h < screen.buttons[DONE].rect.y);
            assert!(l.area.y > screen.search.rect().y + screen.search.rect().h);
        }
        assert!(screen.lists[0].area.x + screen.lists[0].area.w < screen.lists[1].area.x);
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        screen.update(0.1);
        screen.draw(&mut shapes, &mut text, None);
        // The search, five rows and two buttons are glass.
        let glass = shapes.shapes().iter().filter(|s| s.glass).count();
        assert_eq!(glass, 1 + 5 + 2);
        screen.set_icons(Side::Selected, [Some(7), None, Some(9)]);
        shapes.clear();
        screen.draw(&mut shapes, &mut text, None);
        let icons: Vec<u32> = shapes
            .shapes()
            .iter()
            .filter_map(|s| s.image.map(|i| i.texture))
            .collect();
        assert_eq!(icons, [7, 9]);
    }
    /// Obfuscated text in a pack's name and description changes as it is drawn; with
    /// Reduce Motion, three times a second.
    #[test]
    fn obfuscated_names_and_descriptions_change_as_they_are_drawn() {
        let fonts = Fonts::new(&WEIGHTS);
        let s = UiScale::new(1600, 900);
        let name = line_runs(
            &fonts,
            &s,
            &plain("§kSecret§r pack"),
            16.0,
            Weight::SEMIBOLD,
            [1.0; 4],
        );
        assert_eq!(name[0].text.line.obf.len(), 6);
        assert!(name[1].text.line.obf.is_empty());
        let long = plain(&format!("§k{}", "hidden words ".repeat(8)));
        let lines = wrapped_runs(&fonts, &s, &long, 300.0, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().flatten().all(|r| !r.text.line.obf.is_empty()));
        let mut screen = PacksScreen::new(s, &fonts);
        let title = plain("§kSecret pack");
        let view = PackRowView {
            title: &title,
            description: &long,
            hover: None,
            icon: None,
            incompatible: false,
            moves: Moves {
                overlay: true,
                select: true,
                unselect: false,
                up: false,
                down: false,
            },
        };
        screen.set_rows(&fonts, Side::Available, &[view], None);
        let mut atlas = GlyphAtlas::new(2048);
        let mut text = TextList::new();
        let mut frame = |screen: &PacksScreen, atlas: &mut GlyphAtlas| {
            text.clear();
            screen.draw(&mut ShapeList::new(), &mut text, Some(atlas));
            atlas.add_many(&fonts, &text.take_missing());
            text.quads().iter().map(|q| q.uv).collect::<Vec<_>>()
        };
        for _ in 0..4 {
            frame(&screen, &mut atlas);
        }
        let a = frame(&screen, &mut atlas);
        assert_ne!(frame(&screen, &mut atlas), a);
        screen.states.set_reduce_motion(true);
        screen.update(10.0);
        let b = frame(&screen, &mut atlas);
        screen.update(0.2);
        assert_eq!(frame(&screen, &mut atlas), b);
        screen.update(0.2);
        assert_ne!(frame(&screen, &mut atlas), b);
    }

    #[test]
    fn available_icon_hover_overlay_matches_icon_box_and_radius() {
        let (mut screen, _) = screen([1, 0]);
        let icon = PacksScreen::icon_rect(screen.lists[0].row_rect(0));
        screen.pointer(Some((icon.x + 0.5 * icon.w, icon.y + 0.5 * icon.h)));
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        screen.draw(&mut shapes, &mut text, None);
        let expected_rect = super::super::px_rect(&screen.scale, icon);
        let expected_radius = ICON_RADIUS * screen.scale.px;
        let overlay = shapes
            .shapes()
            .iter()
            .find(|s| s.fill == ARROW_GROUND)
            .expect("hover overlay shape");
        assert_eq!(overlay.rect, expected_rect);
        assert!((overlay.radius - expected_radius).abs() < 1e-3);
    }
}
