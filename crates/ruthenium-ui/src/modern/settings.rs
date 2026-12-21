//! The Settings screen: settings in grouped glass cards, one row each with a label, a
//! line saying what it does, and a control on the right: a switch, a slider over fixed
//! steps, or a segmented choice. Done at the bottom.
//!
//! Rows take focus like buttons (Up/Down, Tab); Left/Right change the focused setting,
//! Enter/Space flip a switch or step a choice. A click flips a switch anywhere on its
//! row and picks the segment under the pointer; a slider follows the pointer from the
//! moment it goes down on its track.
//!
//! With many sections the screen has one page for each, and a carousel of their names at
//! the top: at most five whole ones show, the next ones fade away beyond them. The wheel
//! over it scrolls it, a click (or Left/Right with it focused) turns to a section; its
//! highlight glides there and the pages fade into each other.
//!
//! Key bindings have rows of their own: the key on a pill (in brackets, with a line
//! saying what else is on it, when another binding shares it; "Press a key" while the
//! next press is awaited), and a Reset pill while the key is not the default. A click on
//! the row (or Enter) asks for a new key, the Reset pill (or Delete) takes the default
//! back. Headings split such rows into cards, and a row may hold a button instead, or a
//! colour's swatch (a click on the row, or Enter, asks for a colour picker).
//!
//! In a grid ([`SettingsScreen::set_grid`], the Options window's pane) each row is a slab
//! of its own, two side by side where there is the room, under the page's title and the
//! headings; a row shows only its label until the pointer rests on it (or it has the
//! focus), when the line about it is typed out under the label. A slider's
//! value stands in a box there. With [`SettingsScreen::set_typed_values`] (in a grid or
//! not) a click on a slider's value lets the player type one.
//!
//! The screen keeps layout, values, scrolling, focus and motion; the client keeps the
//! settings themselves, applies each [`SettingsEvent::Changed`] and saves, and takes
//! the keys pressed while a row awaits one.

use super::form::TextField;
use super::{
    Action, Button, ButtonLook, ButtonStates, Ease, FAINT, Key, Rect, SOFT, ShapeList, Text,
    UiScale, WHITE_TEXT, draw_button, draw_focus_ring, mix, px_rect,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, Line, TextList, TextStyle, Weight};

/// What a setting's control is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlSpec {
    /// On (1) or off (0).
    Switch,
    /// A slider over these steps, the step's label beside it.
    Slider(Vec<String>),
    /// One of these, side by side.
    Choice(Vec<String>),
    /// A key binding: its key's name, whether another binding shares the key, and
    /// whether it can be reset (it is not on its default).
    Key {
        key: String,
        conflict: bool,
        reset: bool,
    },
    /// A heading over the rows after it (the label); not a setting.
    Heading,
    /// A button with this label, and whether it can be pressed.
    Button { label: String, enabled: bool },
    /// A colour (the value: `0xAARRGGBB`), shown as a swatch; a click on the row (or
    /// Enter) presses it, for a colour picker.
    Colour,
    /// One of these, side by side as a choice's are, each a tile with its picture: the
    /// units it fills about a middle one, as a shape on the HUD does. The chosen one's
    /// name is the row's line under its label.
    Pictures(Vec<(String, Vec<[i32; 2]>)>),
}

/// Performance impact of a video/quality setting, shown in a hover tooltip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Impact {
    Low,
    Moderate,
    High,
}

impl Impact {
    pub fn label(self) -> &'static str {
        match self {
            Impact::Low => "Low impact",
            Impact::Moderate => "Moderate impact",
            Impact::High => "High impact",
        }
    }

    fn colors(self) -> ([f32; 4], [f32; 4]) {
        match self {
            Impact::Low => ([0.38, 0.90, 0.60, 1.0], [0.16, 0.58, 0.36, 0.28]),
            Impact::Moderate => ([1.00, 0.80, 0.32, 1.0], [0.88, 0.60, 0.14, 0.28]),
            Impact::High => ([1.00, 0.46, 0.48, 1.0], [0.88, 0.22, 0.28, 0.30]),
        }
    }
}

/// Hover tooltip shown when the pointer rests on a setting row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingTooltip {
    pub impact: Impact,
    /// Short explanation of what the setting affects and why it costs performance.
    pub text: String,
}

/// One setting as the screen starts with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingSpec {
    pub label: String,
    /// A short line under the label.
    pub detail: String,
    pub control: ControlSpec,
    /// The switch's state (0 or 1), the slider's step, the choice's index or the colour.
    pub value: usize,
    /// Optional performance-impact hover tooltip (shown on quality settings).
    pub tooltip: Option<SettingTooltip>,
}

/// When a row shows: while row `on` (counted as [`SettingsEvent::Changed`] counts
/// them) shows and has one of `values`; see [`SettingsScreen::set_conditions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowWhen {
    pub row: usize,
    pub on: usize,
    pub values: Vec<usize>,
}

impl RowWhen {
    /// The same conditions on rows `by` further on (a page with rows of its own first).
    pub fn shifted(conditions: &[RowWhen], by: usize) -> Vec<RowWhen> {
        conditions
            .iter()
            .map(|c| RowWhen {
                row: c.row + by,
                on: c.on + by,
                values: c.values.clone(),
            })
            .collect()
    }
}

/// A titled group of settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSpec {
    pub title: String,
    pub settings: Vec<SettingSpec>,
}

/// What the player did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    /// Setting `setting` (counted over every section, in order) now has `value`.
    Changed { setting: usize, value: usize },
    /// A key binding's row asks for a new key, or a button was pressed.
    Pressed { setting: usize },
    /// A key binding's Reset.
    Reset { setting: usize },
    /// Done, or Escape.
    Done,
}

const WIDTH: f32 = 620.0;
const TOP: f32 = 104.0;
const ROW_H: f32 = 68.0;
const PAD: f32 = 22.0;
const CARD_RADIUS: f32 = 20.0;
const HEADER_H: f32 = 34.0;
const SECTION_GAP: f32 = 22.0;
const BUTTON_W: f32 = 240.0;
const BUTTON_H: f32 = 44.0;
const FOOTER_MARGIN: f32 = 30.0;
/// Room between the cards and Done.
const FOOTER_GAP: f32 = 24.0;
/// Space kept between the text and the control.
const CONTROL_GAP: f32 = 18.0;

const SWITCH_W: f32 = 50.0;
const SWITCH_H: f32 = 30.0;
const KNOB_INSET: f32 = 3.0;
const TRACK_W: f32 = 190.0;
const TRACK_H: f32 = 6.0;
const SLIDER_KNOB: f32 = 22.0;
const VALUE_W: f32 = 84.0;
/// A slider's value box's height, where the value can be typed (not in a grid).
const VALUE_BOX_H: f32 = 32.0;
/// How far beside the track a press still grabs the slider.
const GRAB: f32 = 14.0;
const SEGMENT_H: f32 = 34.0;
const SEGMENT_MIN: f32 = 64.0;
const SEGMENT_PAD: f32 = 28.0;
/// A pictured choice's tiles: their width, the room about a picture in one, and the
/// most a picture's unit takes.
const PICTURE_W: f32 = 46.0;
const PICTURE_PAD: f32 = 3.0;
const PICTURE_UNIT: f32 = 4.0;
/// Key binding rows: their height, the key's pill, the Reset pill and the gap between,
/// and a button row's pill.
const KEY_ROW_H: f32 = 56.0;
const KEY_W: f32 = 172.0;
const KEY_H: f32 = 36.0;
const RESET_W: f32 = 76.0;
const RESET_H: f32 = 32.0;
const KEY_GAP: f32 = 10.0;
const ACTION_W: f32 = 150.0;
/// A colour row's swatch.
const SWATCH_W: f32 = 64.0;
const SWATCH_H: f32 = 32.0;
const SWATCH_RADIUS: f32 = 10.0;
/// A heading between cards.
const HEADING_H: f32 = 46.0;
/// What a row awaiting a key says.
const CAPTURE: &str = "Press a key";
const CAPTURE_DETAIL: &str = "A key or a mouse button; Esc leaves it unbound";

/// Units per wheel notch, the scroll glide and how far the edges fade (as the lists).
const WHEEL_STEP: f32 = 64.0;
const SCROLL_TAU: f32 = 0.07;
const FADE: f32 = 28.0;
/// The carousel: where it is, its buttons, how much of the next ones shows on either side,
/// and how many whole ones show at most.
const TITLE_Y: f32 = 26.0;
const TABS_Y: f32 = 78.0;
const TAB_W: f32 = 128.0;
const TAB_H: f32 = 42.0;
const TAB_GAP: f32 = 10.0;
const TAB_PITCH: f32 = TAB_W + TAB_GAP;
const TAB_PEEK: f32 = 64.0;
const TABS_SHOWN: usize = 5;
/// Room between the carousel and the cards.
const TABS_SPACE: f32 = 24.0;
const TAB_SCROLL_TAU: f32 = 0.09;
const TAB_GLIDE_TAU: f32 = 0.065;
/// Seconds a page takes to come and to go, and how far the last has to have gone before
/// the next comes.
const PAGE_IN: f32 = 0.16;
const PAGE_OUT: f32 = 0.09;
const PAGE_AFTER: f32 = 0.4;
/// What a section without settings says.
const NOTHING: &str = "Nothing here yet";

/// Time constant of a switch's knob, a choice's highlight and a slider's knob and fill.
const SLIDE_TAU: f32 = 0.08;

/// A grid's rows ([`SettingsScreen::set_grid`]): their heights (a key binding's, a
/// heading's), the gap between them, their corners and padding; two columns from this
/// width on; the page's title over them, and the room a heading has over it after rows.
const GRID_ROW_H: f32 = 74.0;
const GRID_KEY_H: f32 = 56.0;
const GRID_HEADING_H: f32 = 40.0;
const GRID_HEADING_GAP: f32 = 12.0;
const GRID_GAP: f32 = 10.0;
const GRID_RADIUS: f32 = 12.0;
const GRID_PAD: f32 = 16.0;
const GRID_TWO: f32 = 960.0;
const GRID_TITLE_H: f32 = 66.0;
const GRID_BOTTOM: f32 = 24.0;
/// A grid's controls: the switch, the slider's track and its value's box, a choice's
/// segments (as wide as their words and this much more), a key's pill and Reset.
pub(super) const GRID_SWITCH_W: f32 = 50.0;
pub(super) const GRID_SWITCH_H: f32 = 28.0;
const GRID_TRACK_W: f32 = 170.0;
const GRID_TRACK_MIN: f32 = 100.0;
const GRID_TRACK_H: f32 = 4.0;
const GRID_KNOB: f32 = 18.0;
const GRID_BOX_W: f32 = 96.0;
const GRID_BOX_H: f32 = 32.0;
const GRID_BOX_GAP: f32 = 14.0;
const GRID_SEG_H: f32 = 34.0;
const GRID_SEG_PAD: f32 = 26.0;
const GRID_SEG_INSET: f32 = 3.0;
const GRID_KEY_W: f32 = 132.0;
const GRID_KEY_PILL_H: f32 = 32.0;
const GRID_RESET_W: f32 = 64.0;
const GRID_ACTION_MIN: f32 = 110.0;
/// A slider with no more steps than this has a tick under each.
const GRID_TICKS: usize = 13;
/// How far a page glides as it comes and goes (UI units).
const GRID_GLIDE: f32 = 10.0;
/// A row's line about it: how long the pointer rests before it opens, characters a
/// second, how long the line takes to fade as it closes; its lines at most, and their
/// spacing.
const OPEN_WAIT: f32 = 0.07;
const TYPE_RATE: f32 = 340.0;
const INK_OUT: f32 = 0.11;
const OPEN_LINES: usize = 1;
const OPEN_LINE: f32 = 15.5;
/// Hover impact tooltip sizing and timing (UI units, seconds).
const TIP_MAX_W: f32 = 280.0;
const TIP_PAD: f32 = 12.0;
const TIP_BADGE_H: f32 = 22.0;
const TIP_BADGE_PAD: f32 = 9.0;
const TIP_DOT: f32 = 6.0;
const TIP_LINE: f32 = 16.5;
const TIP_GAP: f32 = 8.0;
const TIP_RADIUS: f32 = 12.0;
const TIP_DELAY: f32 = 0.08;
const TIP_FADE: f32 = 0.10;
/// How far right of (or left of), under and over the pointer it stands.
const TIP_BESIDE: f32 = 12.0;
const TIP_UNDER: f32 = 18.0;
const TIP_OVER: f32 = 8.0;
/// (Opaque: nothing under it shows through.)
const TIP_FILL: [f32; 4] = [0.06, 0.07, 0.14, 1.0];
const TIP_RING: [f32; 4] = [1.0, 1.0, 1.0, 0.16];
const TIP_BODY: [f32; 4] = [0.93, 0.94, 0.98, 0.90];

/// The logo's crimson and orange: a grid's switches, filled tracks and caret.
pub(super) const CRIMSON: [f32; 4] = [0.812, 0.157, 0.275, 1.0];
pub(super) const ORANGE: [f32; 4] = [1.0, 0.627, 0.353, 1.0];
const GRID_SLAB: [f32; 4] = [1.0, 1.0, 1.0, 0.04];
const GRID_SLAB_LIT: [f32; 4] = [1.0, 1.0, 1.0, 0.075];
const GRID_RING: [f32; 4] = [1.0, 1.0, 1.0, 0.06];
const GRID_OFF: [f32; 4] = [1.0, 1.0, 1.0, 0.14];
const GRID_FIELD: [f32; 4] = [1.0, 1.0, 1.0, 0.07];
const GRID_FIELD_LIT: [f32; 4] = [1.0, 1.0, 1.0, 0.11];
const GRID_FIELD_RING: [f32; 4] = [1.0, 1.0, 1.0, 0.08];
const GRID_SEG_ON: [f32; 4] = [1.0, 1.0, 1.0, 0.16];
const GRID_TICK: [f32; 4] = [1.0, 1.0, 1.0, 0.22];
pub(super) const HEADING_INK: [f32; 4] = [1.0, 0.745, 0.588, 0.72];
const EDIT_RING: [f32; 4] = [1.0, 0.706, 0.51, 0.6];
const EDIT_SELECTION: [f32; 4] = [1.0, 0.63, 0.35, 0.3];
/// A key shared with another binding, in a grid: its words and its pill's ring.
const KEY_CLASH_TEXT: [f32; 4] = [1.0, 0.706, 0.659, 1.0];
const KEY_CLASH_RING: [f32; 4] = [1.0, 0.353, 0.353, 0.55];
/// The most characters typed into a value's box.
const TYPED_MAX: usize = 16;

pub(super) const CARD_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.035];
const CARD_FLAT: [f32; 4] = [0.85, 0.88, 1.0, 0.05];
const ROW_HOVER: [f32; 4] = [0.92, 0.94, 1.0, 0.05];
const TAB_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.04];
const TAB_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.12];
pub(super) const HAIRLINE: [f32; 4] = [0.85, 0.88, 1.0, 0.09];
pub(super) const ACCENT: [f32; 4] = [0.45, 0.62, 1.0, 0.92];
pub(super) const TRACK_OFF: [f32; 4] = [0.75, 0.8, 1.0, 0.16];
pub(super) const KNOB: [f32; 4] = [0.97, 0.98, 1.0, 1.0];
pub(super) const SEGMENT_ON: [f32; 4] = [0.88, 0.92, 1.0, 0.24];
const SEGMENT_HOVER: [f32; 4] = [0.88, 0.92, 1.0, 0.07];
/// A key shared with another binding: its pill and text.
const CONFLICT: [f32; 4] = [1.0, 0.78, 0.3, 0.22];
pub(super) const CONFLICT_TEXT: [f32; 4] = [1.0, 0.86, 0.55, 1.0];
/// A row awaiting a key: its pill and ring.
const CAPTURE_FILL: [f32; 4] = [0.45, 0.62, 1.0, 0.3];

#[derive(Debug, Clone)]
enum Control {
    Switch,
    Slider(Vec<Text>),
    Choice(Vec<Text>),
    Key {
        key: Text,
        conflict: bool,
        reset: bool,
    },
    Heading,
    Button {
        label: Text,
        enabled: bool,
    },
    Colour,
}

impl Control {
    fn steps(&self) -> usize {
        match self {
            Control::Switch => 2,
            Control::Slider(t) | Control::Choice(t) => t.len().max(1),
            Control::Key { .. } | Control::Heading | Control::Button { .. } => 1,
            Control::Colour => u32::MAX as usize + 1,
        }
    }

    fn new(spec: &ControlSpec, fonts: &Fonts, s: &UiScale) -> Control {
        let texts = |t: &[String]| {
            t.iter()
                .map(|l| Text::new(fonts, l, s, 14.5, Weight::MEDIUM, 0.0))
                .collect()
        };
        match spec {
            ControlSpec::Switch => Control::Switch,
            ControlSpec::Slider(l) => Control::Slider(texts(l)),
            ControlSpec::Choice(l) => Control::Choice(texts(l)),
            ControlSpec::Pictures(p) => {
                let names: Vec<String> = p.iter().map(|(n, _)| n.clone()).collect();
                Control::Choice(texts(&names))
            }
            ControlSpec::Key {
                key,
                conflict,
                reset,
            } => {
                // A key shared with another binding is in brackets, as vanilla marks it.
                let shown = if *conflict {
                    format!("[ {key} ]")
                } else {
                    key.clone()
                };
                Control::Key {
                    key: Text::new(fonts, &shown, s, 15.0, Weight::SEMIBOLD, 0.0),
                    conflict: *conflict,
                    reset: *reset,
                }
            }
            ControlSpec::Heading => Control::Heading,
            ControlSpec::Button { label, enabled } => Control::Button {
                label: Text::new(fonts, label, s, 15.0, Weight::SEMIBOLD, 0.01),
                enabled: *enabled,
            },
            ControlSpec::Colour => Control::Colour,
        }
    }

    /// The row's height.
    fn height(&self) -> f32 {
        match self {
            Control::Key { .. } => KEY_ROW_H,
            Control::Heading => HEADING_H,
            _ => ROW_H,
        }
    }

    /// Whether the row takes the pointer and the focus.
    fn selectable(&self) -> bool {
        match self {
            Control::Heading => false,
            Control::Button { enabled, .. } => *enabled,
            _ => true,
        }
    }
}

#[derive(Debug, Clone)]
struct RowTooltip {
    impact: Impact,
    badge: Text,
    lines: Vec<Text>,
}

impl RowTooltip {
    fn new(spec: &SettingTooltip, fonts: &Fonts, s: &UiScale) -> Self {
        let badge = Text::new(fonts, spec.impact.label(), s, 11.5, Weight::EXTRABOLD, 0.03);
        let style = TextStyle {
            size: 13.0 * s.px,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let lines = super::form::wrap_to(fonts, &spec.text, style, TIP_MAX_W * s.px)
            .into_iter()
            .map(|line| Text::new(fonts, &line, s, 13.0, Weight::REGULAR, 0.0))
            .collect();
        Self {
            impact: spec.impact,
            badge,
            lines,
        }
    }
}

#[derive(Debug, Clone)]
struct Row {
    label: Text,
    detail: Text,
    control: Control,
    value: usize,
    /// Where the knob or highlight shows, in steps (eased towards `value`).
    shown: Ease,
    /// Its page, its top in the page's content (UI units, before scrolling) and its
    /// height.
    page: usize,
    y: f32,
    h: f32,
    /// The card's first and last row.
    first: bool,
    last: bool,
    /// Its control stands under its words (a narrow screen).
    stacked: bool,
    /// The detail's lines after the first, where it is too long for its row (a narrow
    /// screen).
    more: Vec<Text>,
    /// Its conditions do not hold ([`SettingsScreen::set_conditions`]): it takes no room
    /// and does not show.
    hidden: bool,
    /// Its left and its width in the area (a grid's column; the whole area otherwise).
    x: f32,
    w: f32,
    /// In a grid: the line about it, wrapped; how much of it shows, how many of its
    /// glyphs are typed, and how long the pointer has rested on it.
    lines: Vec<Text>,
    ink: f32,
    typed: f32,
    wait: f32,
    /// Words after its label (the section a search found it in).
    tag: Option<Text>,
    /// A choice's pictures, one a segment ([`ControlSpec::Pictures`]); none for words.
    pictures: Vec<Vec<[i32; 2]>>,
    /// Optional shaped hover tooltip showing performance impact.
    tooltip: Option<RowTooltip>,
}

/// Draws a choice's pictures in its tiles `segs`, the chosen one's (`value`) brighter:
/// all at one size, the largest that lets the widest fit, each unit a square of whole
/// pixels about the tile's middle pixel.
fn draw_pictures(
    shapes: &mut ShapeList,
    s: &UiScale,
    segs: &[Rect],
    pictures: &[Vec<[i32; 2]>],
    value: usize,
) {
    let reach = pictures
        .iter()
        .flatten()
        .map(|[x, y]| x.abs().max(y.abs()))
        .max()
        .unwrap_or(0);
    let Some(tile) = segs.first() else { return };
    let room = (tile.w.min(tile.h) - 2.0 * PICTURE_PAD) * s.px;
    let unit = (room / (2 * reach + 1) as f32)
        .min(PICTURE_UNIT * s.px)
        .floor()
        .max(1.0);
    for (k, (g, units)) in segs.iter().zip(pictures).enumerate() {
        let c = if k == value { WHITE_TEXT } else { SOFT };
        // The middle unit's top left, on a whole pixel.
        let (mx, my) = (
            ((g.x + 0.5 * g.w) * s.px - 0.5 * unit).round(),
            ((g.y + 0.5 * g.h) * s.px - 0.5 * unit).round(),
        );
        // Each row's runs of units, one rectangle each.
        let mut n = 0;
        while n < units.len() {
            let [x0, y] = units[n];
            let mut x1 = x0;
            n += 1;
            while n < units.len() && units[n] == [x1 + 1, y] {
                x1 += 1;
                n += 1;
            }
            let r = Rect {
                x: (mx + x0 as f32 * unit) / s.px,
                y: (my + y as f32 * unit) / s.px,
                w: (x1 - x0 + 1) as f32 * unit / s.px,
                h: unit / s.px,
            };
            shapes.rounded(s, r, 0.0, c);
        }
    }
}

/// The pictures of a control's choices, if it has them.
fn pictures_of(spec: &ControlSpec) -> Vec<Vec<[i32; 2]>> {
    match spec {
        ControlSpec::Pictures(p) => p.iter().map(|(_, units)| units.clone()).collect(),
        _ => Vec::new(),
    }
}

/// What a value's box has typed into it.
#[derive(Debug, Clone)]
struct ValueEdit {
    row: usize,
    field: TextField,
    /// The words shaped, the caret's place and the selection's ends (pixels).
    shaped: Text,
    caret: f32,
    selection: (f32, f32),
}

/// A key for a value's box being typed into ([`SettingsScreen::edit_key`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Erase,
    Delete,
    Left,
    Right,
    Home,
    End,
    SelectAll,
    /// Enter: the value typed is set.
    Commit,
    /// Escape: it is left as it was.
    Cancel,
}

/// The step of `words` (a slider's) that `typed` names: the one whose words it is (or
/// starts, case aside), else the one nearest the number typed. A step's number is the
/// first in its words; one without (Normal, Unlimited, OFF) stands between its
/// neighbours' as its place does, or as far past the last as the steps go.
pub fn step_for(words: &[String], typed: &str) -> Option<usize> {
    let typed = typed.trim();
    if typed.is_empty() || words.is_empty() {
        return None;
    }
    let lower = typed.to_lowercase();
    if let Some(i) = words.iter().position(|w| w.to_lowercase() == lower) {
        return Some(i);
    }
    let number = first_number(typed);
    if number.is_none()
        && let Some(i) = words
            .iter()
            .position(|w| w.to_lowercase().starts_with(&lower))
    {
        return Some(i);
    }
    let number = number?;
    let mut values: Vec<Option<f64>> = words.iter().map(|w| first_number(w)).collect();
    let known: Vec<usize> = (0..values.len()).filter(|&i| values[i].is_some()).collect();
    if known.is_empty() {
        return None;
    }
    for i in 0..values.len() {
        if values[i].is_some() {
            continue;
        }
        let before = known.iter().rev().find(|&&k| k < i).copied();
        let after = known.iter().find(|&&k| k > i).copied();
        let at = |k: usize| values[k].expect("known");
        values[i] = Some(match (before, after) {
            (Some(a), Some(b)) => at(a) + (at(b) - at(a)) * (i - a) as f64 / (b - a) as f64,
            (Some(a), None) => {
                let step = known
                    .iter()
                    .rev()
                    .nth(1)
                    .map_or(1.0, |&p| (at(a) - at(p)) / (a - p) as f64);
                at(a) + step * (i - a) as f64
            }
            (None, Some(b)) => {
                let step = known
                    .get(1)
                    .map_or(1.0, |&n| (at(n) - at(b)) / (n - b) as f64);
                at(b) - step * (b - i) as f64
            }
            (None, None) => unreachable!("some are known"),
        });
    }
    (0..values.len()).min_by(|&a, &b| {
        let d = |i: usize| (values[i].expect("all known") - number).abs();
        d(a).total_cmp(&d(b))
    })
}

/// The first number in `words` (`-` and a decimal point taken in), if any.
fn first_number(words: &str) -> Option<f64> {
    let start = words.find(|c: char| c.is_ascii_digit())?;
    let negative = words[..start].ends_with('-');
    let digits: String = words[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let v: f64 = digits.trim_end_matches('.').parse().ok()?;
    Some(if negative { -v } else { v })
}

/// The first `n` glyphs of `line`, and where the next would start (pixels).
fn line_prefix(line: &Line, n: usize) -> (Line, f32) {
    let n = n.min(line.glyphs.len());
    let end = line.glyphs.get(n).map_or(line.width, |g| g.x);
    let prefix = Line {
        size: line.size,
        glyphs: line.glyphs[..n].to_vec(),
        width: end,
        obf: Vec::new(),
    };
    (prefix, end)
}

#[derive(Debug, Clone)]
struct Header {
    text: Text,
    y: f32,
}

/// In a narrow screen ([`SettingsScreen::set_narrow`]), a slider, and a choice whose
/// row has no room for the words beside it, stand under the label on a band of their
/// own (this high, this far over the row's bottom), the row that much taller; and a
/// detail line too long for its row goes on over more lines (at most `DETAIL_LINES`),
/// this far apart.
const BAND_H: f32 = 42.0;
const BAND_BOTTOM: f32 = 8.0;
const STACK_H: f32 = 40.0;
const DETAIL_LINE: f32 = 18.0;
const DETAIL_LINES: usize = 3;
/// How far a narrow screen's words fade out where a control cuts them short.
const WORDS_FADE: f32 = 20.0;

/// Rows that show together: one section's, or all of them.
#[derive(Debug, Clone, Copy, Default)]
struct Page {
    content_h: f32,
    scroll: f32,
    scroll_target: f32,
    /// How far it has come, from 0 to 1.
    shown: f32,
}

/// The carousel of the sections' names.
#[derive(Debug, Clone)]
struct Tabs {
    labels: Vec<Text>,
    states: ButtonStates,
    /// Where it shows, the fading ends included (UI units), and the whole buttons in it.
    view: Rect,
    whole: usize,
    /// How far it is scrolled, in UI units, and is to be: what the wheel asked for, and
    /// the button nearest to that.
    scroll: f32,
    wish: f32,
    /// Where the highlight is, in buttons.
    glide: f32,
}

impl Tabs {
    /// How far it can scroll.
    fn max(&self) -> f32 {
        self.labels.len().saturating_sub(self.whole) as f32 * TAB_PITCH
    }

    fn target(&self) -> f32 {
        (self.wish / TAB_PITCH).round() * TAB_PITCH
    }

    /// Scrolls so that button `i` is in the middle, as far as there are others.
    fn reveal(&mut self, i: usize) {
        let first = i as f32 - 0.5 * (self.whole as f32 - 1.0);
        self.wish = (first * TAB_PITCH).clamp(0.0, self.max());
    }

    /// Button `i`, or the place `i` buttons along, as it shows now (UI units).
    fn rect(&self, i: f32) -> Rect {
        Rect {
            x: self.view.x + TAB_PEEK + i * TAB_PITCH - self.scroll,
            y: self.view.y,
            w: TAB_W,
            h: TAB_H,
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if !self.view.contains(x, y) {
            return None;
        }
        (0..self.labels.len()).find(|&i| self.rect(i as f32).contains(x, y))
    }

    fn update(&mut self, dt: f32, selected: usize, still: bool) {
        let (scroll, glide) = (self.target(), selected as f32);
        self.scroll += (scroll - self.scroll) * (1.0 - (-dt / TAB_SCROLL_TAU).exp());
        self.glide += (glide - self.glide) * (1.0 - (-dt / TAB_GLIDE_TAU).exp());
        if still || (self.scroll - scroll).abs() < 0.05 {
            self.scroll = scroll;
        }
        if still || (self.glide - glide).abs() < 0.001 {
            self.glide = glide;
        }
        self.states.update(dt);
    }
}

/// Draws a toggle switch in the Options style: frosted off-track, crimson-to-orange
/// gradient fill as it turns on, and a white round knob.
pub(super) fn draw_grid_switch(shapes: &mut ShapeList, s: &UiScale, sw: Rect, shown: f32) {
    shapes.rounded(s, sw, 0.5 * sw.h, GRID_OFF);
    if shown > 0.0 {
        let (mut a, mut b) = (CRIMSON, ORANGE);
        (a[3], b[3]) = (shown, shown);
        shapes.gradient(s, sw, 0.5 * sw.h, a, b, false);
    }
    let d = sw.h - 2.0 * KNOB_INSET;
    let knob = Rect {
        x: sw.x + KNOB_INSET + shown * (sw.w - 2.0 * KNOB_INSET - d),
        y: sw.y + KNOB_INSET,
        w: d,
        h: d,
    };
    shapes.rounded(s, knob, 0.5 * d, KNOB);
}

/// Slow at both ends.
pub(super) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SettingsScreen {
    pub scale: UiScale,
    pub sections: Vec<SectionSpec>,
    /// Rows, then Done.
    pub states: ButtonStates,
    done: Button,
    done_label: Text,
    /// What the screen is called.
    name: String,
    title: Text,
    headers: Vec<Header>,
    rows: Vec<Row>,
    /// Where the cards show (UI units).
    area: Rect,
    /// One page for all sections, or one each with the carousel; and the one that shows.
    pages: Vec<Page>,
    page: usize,
    tabs: Option<Tabs>,
    nothing: Text,
    /// The slider being dragged.
    dragging: Option<usize>,
    /// The key binding row awaiting a key, and whether the press under way began on a
    /// Reset pill.
    capturing: Option<usize>,
    reset_down: bool,
    reset_label: Text,
    capture_label: Text,
    capture_detail: Text,
    pointer: Option<(f32, f32)>,
    still: bool,
    /// Where the rows show when the screen is a part of another ([`Self::framed`]):
    /// it has no title and no Done then.
    frame: Option<Rect>,
    /// Laid out for a narrow frame: see [`Self::set_narrow`].
    narrow: bool,
    /// When rows show: see [`Self::set_conditions`].
    conditions: Vec<RowWhen>,
    /// A page a section, with or without the carousel.
    paged: bool,
    /// Rows as slabs in columns: see [`Self::set_grid`]; how many columns.
    grid: bool,
    columns: usize,
    /// In a grid, each page's title and the line beside it; a screen of one page has
    /// `title` for it.
    titles: Vec<Option<(Text, Text)>>,
    page_title: Option<(String, String)>,
    /// The way the last turn went (1 on, -1 back): the pages glide that way.
    turned: f32,
    /// A click on a slider's value lets the player type one: see
    /// [`Self::set_typed_values`]; the box being typed into.
    typed_values: bool,
    editing: Option<ValueEdit>,
    /// The row the pointer is over.
    hovered: Option<usize>,
    /// Row whose hover tooltip is currently showing or fading out, its dwell timer, and opacity.
    tip_row: Option<usize>,
    tip_wait: f32,
    tip_alpha: f32,
    /// Where the pointer was when it last rested on the row: the tooltip stands by it,
    /// and stays there as it fades.
    tip_at: Option<(f32, f32)>,
    /// A click anywhere on a switch's row flips it (else only on the switch).
    switch_on_row: bool,
    /// What a page without rows says, if not [`NOTHING`].
    nothing_words: Option<String>,
    /// The words after the rows' labels: see [`Self::set_tags`].
    tags: Vec<Option<String>>,
    /// What was typed into a value's box is to be shaped again ([`Self::prepare`]).
    edit_stale: bool,
}

impl SettingsScreen {
    /// A screen called `name` with these settings.
    pub fn new(
        scale: UiScale,
        fonts: &Fonts,
        name: &str,
        sections: Vec<SectionSpec>,
    ) -> SettingsScreen {
        SettingsScreen::with(scale, fonts, name, sections, (false, false), None)
    }

    /// Only the rows, scrolling in `frame` (UI units): a part of another screen, which
    /// has the title and the way out. A section without a title has no header.
    pub fn framed(
        scale: UiScale,
        fonts: &Fonts,
        frame: Rect,
        sections: Vec<SectionSpec>,
    ) -> SettingsScreen {
        SettingsScreen::with(scale, fonts, "", sections, (false, false), Some(frame))
    }

    /// Framed, with a page for each section and no carousel: the owner turns the pages
    /// ([`Self::turn_to`]).
    pub fn framed_paged(
        scale: UiScale,
        fonts: &Fonts,
        frame: Rect,
        sections: Vec<SectionSpec>,
    ) -> SettingsScreen {
        SettingsScreen::with(scale, fonts, "", sections, (true, false), Some(frame))
    }

    /// Lays the rows out for a narrow frame (a side panel's): a slider, and a choice
    /// with no room beside its words, stands on a band under them, as wide as the row;
    /// words a control cuts short fade out.
    pub fn set_narrow(&mut self, on: bool, fonts: &Fonts) {
        if self.narrow != on {
            self.narrow = on;
            self.layout(self.scale, fonts);
        }
    }

    /// Where a framed screen's rows show from the next [`Self::layout`] on.
    pub fn set_frame(&mut self, frame: Rect) {
        self.frame = Some(frame);
    }

    /// The frame it is laid out in, if it was given one.
    pub fn frame(&self) -> Option<Rect> {
        self.frame
    }

    /// The page that shows fades in again (the screen came back into view).
    pub fn fade_in(&mut self) {
        if !self.still {
            self.pages[self.page].shown = 0.0;
        }
    }

    /// The same with a page for each section, and the carousel of their names.
    pub fn paged(
        scale: UiScale,
        fonts: &Fonts,
        name: &str,
        sections: Vec<SectionSpec>,
    ) -> SettingsScreen {
        SettingsScreen::with(scale, fonts, name, sections, (true, true), None)
    }

    fn with(
        scale: UiScale,
        fonts: &Fonts,
        name: &str,
        sections: Vec<SectionSpec>,
        (paged, carousel): (bool, bool),
        frame: Option<Rect>,
    ) -> SettingsScreen {
        let n: usize = sections.iter().map(|s| s.settings.len()).sum();
        let pages = if paged { sections.len().max(1) } else { 1 };
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let mut screen = SettingsScreen {
            scale,
            // The rows, Done, and the carousel.
            states: ButtonStates::new(n + 1 + usize::from(carousel)),
            done: Button {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                label: "Done",
                action: Action::Back,
            },
            done_label: blank(),
            name: name.to_owned(),
            title: blank(),
            headers: Vec::new(),
            rows: Vec::new(),
            area: Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            },
            pages: vec![Page::default(); pages],
            page: 0,
            tabs: carousel.then(|| Tabs {
                labels: Vec::new(),
                states: ButtonStates::new(pages),
                view: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                whole: 1,
                scroll: 0.0,
                wish: 0.0,
                glide: 0.0,
            }),
            nothing: blank(),
            dragging: None,
            capturing: None,
            reset_down: false,
            reset_label: blank(),
            capture_label: blank(),
            capture_detail: blank(),
            pointer: None,
            still: false,
            frame,
            narrow: false,
            conditions: Vec::new(),
            paged,
            grid: false,
            columns: 1,
            titles: Vec::new(),
            page_title: None,
            turned: 1.0,
            typed_values: false,
            editing: None,
            hovered: None,
            tip_row: None,
            tip_wait: 0.0,
            tip_alpha: 0.0,
            tip_at: None,
            switch_on_row: true,
            nothing_words: None,
            tags: Vec::new(),
            edit_stale: false,
            sections,
        };
        screen.pages[0].shown = 1.0;
        screen.layout(scale, fonts);
        screen.enable_rows();
        for r in &mut screen.rows {
            r.shown.value = r.value as f32;
        }
        screen
    }

    /// How tall the rows of the page that shows are, all of them (UI units).
    pub fn content_height(&self) -> f32 {
        self.pages[self.page].content_h
    }

    /// How many settings it shows (Done is control number `len()`).
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Lays the screen out for `scale`, keeping values, focus and scrolling.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let s = &scale;
        let w = WIDTH.min(scale.width - 48.0).max(360.0);
        let cx = 0.5 * scale.width;
        let y0 = scale.height - FOOTER_MARGIN - BUTTON_H;
        self.done.rect = Rect {
            x: cx - 0.5 * BUTTON_W,
            y: y0,
            w: BUTTON_W,
            h: BUTTON_H,
        };
        self.done_label = Text::new(
            fonts,
            &crate::lang::label("Done"),
            s,
            16.0,
            Weight::SEMIBOLD,
            0.01,
        );
        let size = if self.tabs.is_some() { 24.0 } else { 28.0 };
        self.title = Text::new(fonts, &self.name, s, size, Weight::SEMIBOLD, 0.01);
        self.nothing = Text::new(fonts, NOTHING, s, 16.0, Weight::MEDIUM, 0.0);
        self.reset_label = Text::new(fonts, "Reset", s, 14.0, Weight::SEMIBOLD, 0.01);
        self.capture_label = Text::new(fonts, CAPTURE, s, 15.0, Weight::SEMIBOLD, 0.0);
        self.capture_detail = Text::new(fonts, CAPTURE_DETAIL, s, 13.5, Weight::REGULAR, 0.0);
        let mut top = TOP;
        if let Some(tabs) = &mut self.tabs {
            top = TABS_Y + TAB_H + TABS_SPACE;
            tabs.labels = self
                .sections
                .iter()
                .map(|t| {
                    // A longer name (another language's) is set smaller to fit.
                    let label = Text::new(fonts, &t.title, s, 15.5, Weight::SEMIBOLD, 0.01);
                    let w = label.width(s);
                    if w <= TAB_W - 20.0 {
                        return label;
                    }
                    let size = (15.5 * (TAB_W - 21.0) / w).max(9.0);
                    Text::new(fonts, &t.title, s, size, Weight::SEMIBOLD, 0.0)
                })
                .collect();
            let room = scale.width - 2.0 * TAB_PEEK + TAB_GAP;
            tabs.whole = ((room / TAB_PITCH) as usize)
                .clamp(1, TABS_SHOWN)
                .min(tabs.labels.len().max(1));
            let view_w = tabs.whole as f32 * TAB_PITCH - TAB_GAP + 2.0 * TAB_PEEK;
            tabs.view = Rect {
                x: cx - 0.5 * view_w,
                y: TABS_Y,
                w: view_w,
                h: TAB_H,
            };
            tabs.reveal(self.page);
            tabs.scroll = tabs.target();
        }
        self.area = Rect {
            x: cx - 0.5 * w,
            y: top,
            w,
            h: (y0 - FOOTER_GAP - top).max(ROW_H),
        };
        if let Some(frame) = self.frame {
            self.area = frame;
            self.columns = if self.grid && frame.w >= GRID_TWO {
                2
            } else {
                1
            };
            self.done.rect = Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            };
            // (Done is the last control.)
            self.states.set_enabled(self.states.len() - 1, false);
        }
        let old = std::mem::take(&mut self.rows);
        self.headers.clear();
        let sections = std::mem::take(&mut self.sections);
        let grid = self.grid;
        for (k, section) in sections.iter().enumerate() {
            let page = if self.paged { k } else { 0 };
            if !self.paged && !section.title.is_empty() {
                self.headers.push(Header {
                    text: Text::new(
                        fonts,
                        &section.title.to_uppercase(),
                        s,
                        12.0,
                        Weight::EXTRABOLD,
                        0.08,
                    ),
                    y: 0.0,
                });
            }
            for spec in &section.settings {
                let i = self.rows.len();
                let control = Control::new(&spec.control, fonts, s);
                let (value, shown) = old
                    .get(i)
                    .map_or((spec.value, Ease::default()), |r| (r.value, r.shown));
                // A heading ends the card before it and begins the next.
                let heading = matches!(control, Control::Heading);
                let label = if heading {
                    Text::new(
                        fonts,
                        &spec.label.to_uppercase(),
                        s,
                        12.0,
                        Weight::EXTRABOLD,
                        0.08,
                    )
                } else if grid {
                    Text::new(fonts, &spec.label, s, 15.5, Weight::SEMIBOLD, 0.0)
                } else {
                    Text::new(fonts, &spec.label, s, 17.0, Weight::SEMIBOLD, 0.0)
                };
                let detail = Text::new(fonts, &spec.detail, s, 13.5, Weight::REGULAR, 0.0);
                let words = label.width(s).max(detail.width(s));
                let stacked = self.narrow
                    && match &control {
                        Control::Slider(_) => true,
                        Control::Choice(l) => {
                            let wide = Rect {
                                w: self.area.w,
                                ..self.area
                            };
                            let pictured = matches!(spec.control, ControlSpec::Pictures(_));
                            let left = self
                                .segments(wide, l, pictured)
                                .first()
                                .map_or(0.0, |g| g.x);
                            words > left - CONTROL_GAP - (wide.x + PAD)
                        }
                        _ => false,
                    };
                let h = if grid {
                    match control {
                        Control::Heading => GRID_HEADING_H,
                        Control::Key { .. } => GRID_KEY_H,
                        _ => GRID_ROW_H,
                    }
                } else if stacked {
                    ROW_H + STACK_H
                } else {
                    control.height()
                };
                let tag = self
                    .tags
                    .get(i)
                    .cloned()
                    .flatten()
                    .map(|t| Text::new(fonts, &t, s, 12.0, Weight::EXTRABOLD, 0.02));
                let (ink, typed) = old.get(i).map_or((0.0, 0.0), |r| (r.ink, r.typed));
                self.rows.push(Row {
                    label,
                    detail,
                    value: value.min(control.steps() - 1),
                    control,
                    shown,
                    page,
                    // (Stacked below, with the rows that show.)
                    y: 0.0,
                    h,
                    first: false,
                    last: false,
                    stacked,
                    more: Vec::new(),
                    hidden: false,
                    x: 0.0,
                    w: 0.0,
                    lines: Vec::new(),
                    ink,
                    typed,
                    wait: 0.0,
                    tag,
                    pictures: pictures_of(&spec.control),
                    tooltip: spec.tooltip.as_ref().map(|t| RowTooltip::new(t, fonts, s)),
                });
                self.wrap_detail(i, &spec.detail, fonts);
            }
        }
        self.titles = if !grid {
            Vec::new()
        } else if self.paged {
            sections
                .iter()
                .map(|sec| {
                    (!sec.title.is_empty()).then(|| Self::title_texts(fonts, s, &sec.title, ""))
                })
                .collect()
        } else {
            vec![
                self.page_title
                    .as_ref()
                    .map(|(t, sub)| Self::title_texts(fonts, s, t, sub)),
            ]
        };
        if let Some(words) = &self.nothing_words {
            self.nothing = Text::new(fonts, words, s, 15.0, Weight::MEDIUM, 0.0);
        }
        self.sections = sections;
        self.hide_rows();
        self.stack();
        if grid {
            for i in 0..self.rows.len() {
                self.wrap_lines(i, fonts);
            }
        }
        for page in 0..self.pages.len() {
            self.clamp_scroll(page);
            self.pages[page].scroll = self.pages[page].scroll_target;
        }
    }

    /// A grid page's title and the line beside it.
    fn title_texts(fonts: &Fonts, s: &UiScale, title: &str, sub: &str) -> (Text, Text) {
        (
            Text::new(fonts, title, s, 28.0, Weight::EXTRABOLD, 0.01),
            Text::new(fonts, sub, s, 14.0, Weight::MEDIUM, 0.0),
        )
    }

    /// Whether page `page` has a title at its top (in a grid).
    fn has_title(&self, page: usize) -> bool {
        self.titles.get(page).is_some_and(Option::is_some)
    }

    /// In a grid, row `i`'s line about it wrapped to the room beside its control, in at
    /// most [`OPEN_LINES`] lines (the last cut short with an ellipsis).
    fn wrap_lines(&mut self, i: usize, fonts: &Fonts) {
        let Some(spec) = self.spec_of(i).cloned() else {
            return;
        };
        let row = &self.rows[i];
        if matches!(row.control, Control::Heading) {
            self.rows[i].lines.clear();
            return;
        }
        let s = self.scale;
        let r = Rect {
            x: self.area.x + row.x,
            y: 0.0,
            w: row.w,
            h: row.h,
        };
        let room = (self.line_right(i, r) - (r.x + GRID_PAD)).max(40.0);
        let style = TextStyle {
            size: 12.5 * s.px,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        let mut lines = super::form::wrap_to(fonts, &spec.detail, style, room * s.px);
        if lines.len() > OPEN_LINES {
            lines.truncate(OPEN_LINES);
            let last = lines.last_mut().expect("a line");
            while !last.is_empty()
                && fonts.shape_kept(&format!("{last}\u{2026}"), style).width > room * s.px
            {
                last.pop();
            }
            last.push('\u{2026}');
        }
        self.rows[i].lines = lines
            .iter()
            .filter(|l| !l.is_empty())
            .map(|l| Text::new(fonts, l, &s, 12.5, Weight::REGULAR, 0.0))
            .collect();
    }

    /// Setting `i`'s spec as the screen was given it.
    fn spec_of(&self, i: usize) -> Option<&SettingSpec> {
        self.sections.iter().flat_map(|s| &s.settings).nth(i)
    }

    /// Puts the rows that show one under another on their pages, each titled section's
    /// header over its rows, and marks each card's first and last row (a heading ends one
    /// card and begins the next). A hidden row takes no room.
    fn stack(&mut self) {
        if self.grid {
            self.stack_grid();
            return;
        }
        let paged = self.paged;
        let (mut y, mut i, mut header) = (0.0, 0, 0);
        for k in 0..self.sections.len() {
            let page = if paged { k } else { 0 };
            if paged {
                y = 0.0;
            } else if k > 0 {
                y += SECTION_GAP;
            }
            if !paged && !self.sections[k].title.is_empty() {
                if let Some(h) = self.headers.get_mut(header) {
                    h.y = y;
                }
                header += 1;
                y += HEADER_H;
            }
            let end = (i + self.sections[k].settings.len()).min(self.rows.len());
            let mut card: Option<usize> = None;
            for j in i..end {
                let r = &mut self.rows[j];
                (r.y, r.first, r.last) = (y, false, false);
                (r.x, r.w) = (0.0, self.area.w);
                if r.hidden {
                    continue;
                }
                y += r.h;
                if matches!(r.control, Control::Heading) {
                    if let Some(last) = card.take() {
                        self.rows[last].last = true;
                    }
                    continue;
                }
                r.first = card.is_none();
                card = Some(j);
            }
            if let Some(last) = card {
                self.rows[last].last = true;
            }
            i = end;
            self.pages[page].content_h = y;
        }
    }

    /// The grid's [`Self::stack`]: slabs in rows of [`Self::columns`], under the page's
    /// title; a heading begins a line of its own, across the area.
    fn stack_grid(&mut self) {
        let cols = self.columns.max(1);
        let col_w = (self.area.w - GRID_GAP * (cols - 1) as f32) / cols as f32;
        let (mut y, mut i, mut header) = (0.0, 0, 0);
        for k in 0..self.sections.len() {
            let page = if self.paged { k } else { 0 };
            if self.paged || k == 0 {
                y = if self.has_title(page) {
                    GRID_TITLE_H
                } else {
                    0.0
                };
            } else {
                y += SECTION_GAP;
            }
            if !self.paged && !self.sections[k].title.is_empty() {
                if let Some(h) = self.headers.get_mut(header) {
                    h.y = y;
                }
                header += 1;
                y += HEADER_H;
            }
            let end = (i + self.sections[k].settings.len()).min(self.rows.len());
            let (mut col, mut line_h, mut first) = (0usize, 0.0f32, true);
            for j in i..end {
                let r = &mut self.rows[j];
                (r.first, r.last) = (true, true);
                if r.hidden {
                    (r.x, r.y, r.w) = (0.0, y, col_w);
                    continue;
                }
                if matches!(r.control, Control::Heading) {
                    if col > 0 {
                        y += line_h + GRID_GAP;
                        (col, line_h) = (0, 0.0);
                    }
                    if !first {
                        y += GRID_HEADING_GAP;
                    }
                    (r.x, r.y, r.w) = (0.0, y, self.area.w);
                    y += r.h;
                    first = false;
                    continue;
                }
                (r.x, r.y, r.w) = (col as f32 * (col_w + GRID_GAP), y, col_w);
                line_h = line_h.max(r.h);
                (col, first) = (col + 1, false);
                if col == cols {
                    y += line_h + GRID_GAP;
                    (col, line_h) = (0, 0.0);
                }
            }
            if col > 0 {
                y += line_h + GRID_GAP;
            }
            i = end;
            self.pages[page].content_h = y + GRID_BOTTOM;
        }
    }

    /// Hides the rows whose conditions ([`Self::set_conditions`]) do not hold now: a row
    /// with a condition shows while the row it names shows and has one of its values.
    /// Whether any row came or went.
    fn hide_rows(&mut self) -> bool {
        let mut changed = false;
        // (A condition on a row with a condition of its own may need a second look.)
        for _ in 0..=self.rows.len() {
            let mut again = false;
            for i in 0..self.rows.len() {
                let hidden = self.conditions.iter().any(|c| {
                    c.row == i
                        && self
                            .rows
                            .get(c.on)
                            .is_none_or(|on| on.hidden || !c.values.contains(&on.value))
                });
                if self.rows[i].hidden != hidden {
                    self.rows[i].hidden = hidden;
                    again = true;
                }
            }
            changed |= again;
            if !again {
                break;
            }
        }
        changed
    }

    /// The rows that show may have changed with a value: they are stacked again, and
    /// one that went gives up the focus and the pointer.
    fn rows_changed(&mut self) {
        if self.hide_rows() {
            self.restack();
        }
    }

    /// The rows stacked again after rows came or went (see [`Self::stack`]); one that
    /// went gives up the focus and a drag.
    fn restack(&mut self) {
        self.stack();
        self.enable_rows();
        for page in 0..self.pages.len() {
            self.clamp_scroll(page);
        }
        if self.focused().is_some_and(|f| self.rows[f].hidden) {
            let visible = self.states.focus_visible();
            self.states.set_focus(None, visible);
        }
        if self.dragging.is_some_and(|d| self.rows[d].hidden) {
            self.dragging = None;
        }
    }

    /// Rows that show only while other rows have some values (a module's setting that
    /// means something in one of its modes): from now on, each row of `conditions`
    /// shows only while its row `on` shows and has one of its `values` (a row with
    /// several conditions, while all of them hold). Hidden rows take no room, the focus
    /// or the pointer; they show again as the values change.
    pub fn set_conditions(&mut self, conditions: Vec<RowWhen>) {
        self.conditions = conditions;
        self.hide_rows();
        self.restack();
    }

    /// Whether row `i` shows (its conditions hold; see [`Self::set_conditions`]).
    pub fn row_shown(&self, i: usize) -> bool {
        self.rows.get(i).is_some_and(|r| !r.hidden)
    }

    /// In a narrow screen, row `i`'s detail goes on over more lines where it is too long
    /// for the room beside the control (or the whole row, over a band), and the row
    /// grows by them.
    fn wrap_detail(&mut self, i: usize, detail: &str, fonts: &Fonts) {
        let row = &self.rows[i];
        if !self.narrow || matches!(row.control, Control::Heading | Control::Key { .. }) {
            return;
        }
        let s = &self.scale;
        let r = Rect {
            h: row.h,
            ..self.area
        };
        let room = self.control_left(i, r) - CONTROL_GAP - (r.x + PAD);
        if row.detail.width(s) <= room {
            return;
        }
        let line = |t: &str| Text::new(fonts, t, s, 13.5, Weight::REGULAR, 0.0);
        let mut lines: Vec<String> = vec![String::new()];
        for word in detail.split_whitespace() {
            let full = lines.len() == DETAIL_LINES;
            let last = lines.last_mut().expect("a line");
            let longer = if last.is_empty() {
                word.to_owned()
            } else {
                format!("{last} {word}")
            };
            if last.is_empty() || full || line(&longer).width(s) <= room {
                *last = longer;
            } else {
                lines.push(word.to_owned());
            }
        }
        let mut lines = lines.iter().map(|l| line(l));
        let row = &mut self.rows[i];
        row.detail = lines.next().unwrap_or_else(|| line(""));
        row.more = lines.collect();
        row.h += DETAIL_LINE * row.more.len() as f32;
    }

    /// Only the rows of the page that shows take the pointer and the focus, and of those
    /// not headings nor buttons that cannot be pressed.
    fn enable_rows(&mut self) {
        for i in 0..self.rows.len() {
            let r = &self.rows[i];
            self.states.set_enabled(
                i,
                r.page == self.page && r.control.selectable() && !r.hidden,
            );
        }
    }

    /// Shows setting `i` as `spec` says now (a key binding changed), keeping its place.
    pub fn set_spec(&mut self, i: usize, spec: &SettingSpec, fonts: &Fonts) {
        let s = self.scale;
        let Some(r) = self.rows.get_mut(i) else {
            return;
        };
        let control = Control::new(&spec.control, fonts, &s);
        // (A narrow screen's row keeps its height: its detail is not wrapped again.)
        let narrow =
            self.narrow && std::mem::discriminant(&control) == std::mem::discriminant(&r.control);
        let grid = self.grid;
        let same = std::mem::discriminant(&control) == std::mem::discriminant(&r.control);
        if (if grid { !same } else { control.height() != r.h }) && !narrow {
            return;
        }
        if matches!(control, Control::Heading) {
            let caps = spec.label.to_uppercase();
            r.label = Text::new(fonts, &caps, &s, 12.0, Weight::EXTRABOLD, 0.08);
            return;
        }
        let size = if grid { 15.5 } else { 17.0 };
        r.label = Text::new(fonts, &spec.label, &s, size, Weight::SEMIBOLD, 0.0);
        if !narrow {
            r.detail = Text::new(fonts, &spec.detail, &s, 13.5, Weight::REGULAR, 0.0);
        }
        r.value = spec.value.min(control.steps() - 1);
        r.control = control;
        r.pictures = pictures_of(&spec.control);
        r.tooltip = spec.tooltip.as_ref().map(|t| RowTooltip::new(t, fonts, &s));
        // (A grid's line about it is the spec's now: a key's "Also used by".)
        if grid {
            if let Some(k) = self.flat_section(i) {
                let (sec, at) = k;
                self.sections[sec].settings[at] = spec.clone();
            }
            self.wrap_lines(i, fonts);
        }
        self.enable_rows();
        self.rows_changed();
    }

    /// Setting `i`'s section and its place there.
    fn flat_section(&self, i: usize) -> Option<(usize, usize)> {
        let mut left = i;
        for (k, sec) in self.sections.iter().enumerate() {
            if left < sec.settings.len() {
                return Some((k, left));
            }
            left -= sec.settings.len();
        }
        None
    }

    /// Shows key binding row `i` awaiting a key (or none).
    pub fn set_capturing(&mut self, i: Option<usize>) {
        self.capturing = i.filter(|&i| matches!(self.rows[i].control, Control::Key { .. }));
        if let Some(i) = self.capturing {
            self.reveal(i);
        }
    }

    /// The key binding row awaiting a key.
    pub fn capturing(&self) -> Option<usize> {
        self.capturing
    }

    /// The setting with the focus.
    pub fn focused(&self) -> Option<usize> {
        self.states.focused().filter(|&i| i < self.rows.len())
    }

    /// The page that shows.
    pub fn page(&self) -> usize {
        self.page
    }

    /// The page setting `i` is on.
    pub fn row_page(&self, i: usize) -> Option<usize> {
        self.rows.get(i).map(|r| r.page)
    }

    /// How many pages there are.
    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    /// Turns to page `to`.
    pub fn turn_to(&mut self, to: usize) {
        if to >= self.pages.len() {
            return;
        }
        if let Some(tabs) = &mut self.tabs {
            tabs.reveal(to);
        }
        if to == self.page {
            return;
        }
        self.turned = if to > self.page { 1.0 } else { -1.0 };
        self.page = to;
        self.dragging = None;
        self.editing = None;
        // What had the focus on the page before has it no more.
        if self.states.focused().is_some_and(|f| f < self.rows.len()) {
            self.states.set_focus(None, false);
        }
        self.states.hover(None);
        self.enable_rows();
    }

    /// Turns `by` pages on, as far as there are any.
    pub fn turn(&mut self, by: isize) {
        let last = self.pages.len() as isize - 1;
        self.turn_to((self.page as isize + by).clamp(0, last) as usize);
    }

    /// The control number of the carousel.
    fn carousel(&self) -> usize {
        self.rows.len() + 1
    }

    /// Reduced motion: knobs, highlights and scrolling jump instead of sliding.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.still = on;
        self.states.set_reduce_motion(on);
        if let Some(tabs) = &mut self.tabs {
            tabs.states.set_reduce_motion(on);
        }
    }

    /// Setting `i`'s value.
    pub fn value(&self, i: usize) -> Option<usize> {
        self.rows.get(i).map(|r| r.value)
    }

    /// Row `i`'s pictures, one a choice (none for words).
    pub fn pictures(&self, i: usize) -> &[Vec<[i32; 2]>] {
        self.rows.get(i).map_or(&[], |r| &r.pictures)
    }

    /// Shows a value changed elsewhere (F3, F11, the window manager).
    pub fn set_value(&mut self, i: usize, value: usize) {
        if let Some(r) = self.rows.get_mut(i) {
            r.value = value.min(r.control.steps() - 1);
            self.rows_changed();
        }
    }

    fn max_scroll(&self, page: usize) -> f32 {
        (self.pages[page].content_h - self.area.h).max(0.0)
    }

    fn clamp_scroll(&mut self, page: usize) {
        let max = self.max_scroll(page);
        let target = &mut self.pages[page].scroll_target;
        *target = target.clamp(0.0, max);
    }

    /// The wheel turned `notches` (positive scrolls up, or the carousel to the left).
    pub fn wheel(&mut self, notches: f32) {
        if let (Some(tabs), Some((x, y))) = (&mut self.tabs, self.pointer)
            && tabs.view.contains(x, y)
        {
            tabs.wish = (tabs.wish - notches * TAB_PITCH).clamp(0.0, tabs.max());
            return;
        }
        self.pages[self.page].scroll_target -= notches * WHEEL_STEP;
        self.clamp_scroll(self.page);
    }

    /// Row `i` where it shows now (UI units).
    pub fn row_rect(&self, i: usize) -> Rect {
        let r = &self.rows[i];
        Rect {
            x: self.area.x + r.x,
            y: self.area.y + r.y - self.pages[r.page].scroll + self.glide(r.page),
            w: r.w,
            h: r.h,
        }
    }

    /// How far page `page` stands off its place as it comes or goes (a grid's).
    fn glide(&self, page: usize) -> f32 {
        if !self.grid {
            return 0.0;
        }
        let away = 1.0 - smooth(self.pages[page].shown);
        let way = if page == self.page { 1.0 } else { -1.0 };
        way * self.turned * GRID_GLIDE * away
    }

    /// Scrolls so that row `i` shows whole, its section's header or the heading over it
    /// too when it is first.
    fn reveal(&mut self, i: usize) {
        let Some(r) = self.rows.get(i) else { return };
        let header = if self.grid {
            // The heading over it too, or the page's title when it comes first.
            let before = (0..i).rev().find(|&j| !self.rows[j].hidden);
            match before {
                Some(j) if self.rows[j].page != r.page => r.y,
                None => r.y,
                Some(j) if matches!(self.rows[j].control, Control::Heading) => r.y - self.rows[j].y,
                Some(_) => 0.0,
            }
        } else if !r.first {
            0.0
        } else if i > 0 && matches!(self.rows[i - 1].control, Control::Heading) {
            self.rows[i - 1].h
        } else if !self.paged {
            HEADER_H
        } else {
            0.0
        };
        let (page, top, bottom) = (r.page, r.y - header, r.y + r.h);
        let target = &mut self.pages[page].scroll_target;
        if top < *target {
            *target = top;
        } else if bottom > *target + self.area.h {
            *target = bottom - self.area.h;
        }
        self.clamp_scroll(page);
    }

    /// The control at `(x, y)` (UI units): a row, or Done (`len()`).
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if self.done.rect.contains(x, y) {
            return Some(self.rows.len());
        }
        if !self.area.contains(x, y) {
            return None;
        }
        (0..self.rows.len()).find(|&i| {
            let r = &self.rows[i];
            r.page == self.page
                && !r.hidden
                && !matches!(r.control, Control::Heading)
                && self.row_rect(i).contains(x, y)
        })
    }

    /// A key binding row's Reset pill.
    fn reset_rect(&self, r: Rect) -> Rect {
        if self.grid {
            return Rect {
                x: r.x + r.w - GRID_PAD - GRID_RESET_W,
                y: r.y + 0.5 * (r.h - GRID_KEY_PILL_H),
                w: GRID_RESET_W,
                h: GRID_KEY_PILL_H,
            };
        }
        Rect {
            x: r.x + r.w - PAD - RESET_W,
            y: r.y + 0.5 * (r.h - RESET_H),
            w: RESET_W,
            h: RESET_H,
        }
    }

    /// A key binding row's key pill.
    fn key_rect(&self, r: Rect) -> Rect {
        if self.grid {
            return Rect {
                x: r.x + r.w - GRID_PAD - GRID_RESET_W - 8.0 - GRID_KEY_W,
                y: r.y + 0.5 * (r.h - GRID_KEY_PILL_H),
                w: GRID_KEY_W,
                h: GRID_KEY_PILL_H,
            };
        }
        Rect {
            x: r.x + r.w - PAD - RESET_W - KEY_GAP - KEY_W,
            y: r.y + 0.5 * (r.h - KEY_H),
            w: KEY_W,
            h: KEY_H,
        }
    }

    /// A colour row's swatch.
    fn swatch_rect(&self, r: Rect) -> Rect {
        let pad = if self.grid { GRID_PAD } else { PAD };
        Rect {
            x: r.x + r.w - pad - SWATCH_W,
            y: r.y + 0.5 * (r.h - SWATCH_H),
            w: SWATCH_W,
            h: SWATCH_H,
        }
    }

    /// Row `i`'s button, the row being at `r`.
    fn action_rect(&self, i: usize, r: Rect) -> Rect {
        if self.grid {
            let s = &self.scale;
            let w = match &self.rows[i].control {
                Control::Button { label, .. } => (label.width(s) + 36.0).max(GRID_ACTION_MIN),
                _ => GRID_ACTION_MIN,
            };
            return Rect {
                x: r.x + r.w - GRID_PAD - w,
                y: r.y + 0.5 * (r.h - KEY_H),
                w,
                h: KEY_H,
            };
        }
        Rect {
            x: r.x + r.w - PAD - ACTION_W,
            y: r.y + 0.5 * (r.h - KEY_H),
            w: ACTION_W,
            h: KEY_H,
        }
    }

    /// Whether row `i` has a Reset pill and `(x, y)` is on it.
    fn on_reset(&self, i: usize, x: f32, y: f32) -> bool {
        matches!(self.rows[i].control, Control::Key { reset: true, .. })
            && self.reset_rect(self.row_rect(i)).contains(x, y)
    }

    fn switch_rect(&self, r: Rect) -> Rect {
        if self.grid {
            return Rect {
                x: r.x + r.w - GRID_PAD - GRID_SWITCH_W,
                y: r.y + 0.5 * (r.h - GRID_SWITCH_H),
                w: GRID_SWITCH_W,
                h: GRID_SWITCH_H,
            };
        }
        Rect {
            x: r.x + r.w - PAD - SWITCH_W,
            y: r.y + 0.5 * (r.h - SWITCH_H),
            w: SWITCH_W,
            h: SWITCH_H,
        }
    }

    /// Row `i`'s slider track, the row being at `r`: on the right of the row, or across
    /// its band.
    fn track_rect(&self, i: usize, r: Rect) -> Rect {
        if self.grid {
            // (Shorter beside a long name, down to GRID_TRACK_MIN.)
            let row = &self.rows[i];
            let s = &self.scale;
            let tag = row.tag.as_ref().map_or(0.0, |t| 8.0 + t.width(s));
            let words = r.x + GRID_PAD + row.label.width(s) + tag + CONTROL_GAP;
            let right = r.x + r.w - GRID_PAD - GRID_BOX_W - GRID_BOX_GAP;
            let w = (right - words - 0.5 * SLIDER_KNOB - 1.0).clamp(GRID_TRACK_MIN, GRID_TRACK_W);
            return Rect {
                x: right - w,
                y: r.y + 0.5 * (r.h - GRID_TRACK_H),
                w,
                h: GRID_TRACK_H,
            };
        }
        if self.rows[i].stacked {
            let b = self.band(i, r);
            let x = b.x + PAD + 0.5 * SLIDER_KNOB;
            return Rect {
                x,
                y: b.y + 0.5 * (b.h - TRACK_H),
                w: (b.x + b.w - PAD - VALUE_W - 16.0 - x).max(1.0),
                h: TRACK_H,
            };
        }
        Rect {
            x: r.x + r.w - PAD - VALUE_W - 16.0 - TRACK_W,
            y: r.y + 0.5 * (r.h - TRACK_H),
            w: TRACK_W,
            h: TRACK_H,
        }
    }

    /// Row `i`'s slider's value box, the row being at `r`: a grid's, or where the value's
    /// words stand beside the track.
    pub(super) fn value_rect(&self, i: usize, r: Rect) -> Rect {
        if self.grid {
            return Rect {
                x: r.x + r.w - GRID_PAD - GRID_BOX_W,
                y: r.y + 0.5 * (r.h - GRID_BOX_H),
                w: GRID_BOX_W,
                h: GRID_BOX_H,
            };
        }
        let b = self.band(i, r);
        Rect {
            x: b.x + b.w - PAD - VALUE_W,
            y: b.y + 0.5 * (b.h - VALUE_BOX_H),
            w: VALUE_W,
            h: VALUE_BOX_H,
        }
    }

    /// Where row `i`'s control stands, the row being at `r`: the row, or its band
    /// under the words.
    fn band(&self, i: usize, r: Rect) -> Rect {
        if !self.rows[i].stacked {
            return r;
        }
        Rect {
            x: r.x,
            y: r.y + r.h - BAND_BOTTOM - BAND_H,
            w: r.w,
            h: BAND_H,
        }
    }

    /// The segments of row `i`'s choice, the row being at `r`: on its band they share
    /// its width.
    fn row_segments(&self, i: usize, r: Rect, labels: &[Text]) -> Vec<Rect> {
        let pictured = !self.rows[i].pictures.is_empty();
        let mut segs = self.segments(self.band(i, r), labels, pictured);
        if self.rows[i].stacked && !labels.is_empty() {
            let b = self.band(i, r);
            let w = ((b.w - 2.0 * PAD) / labels.len() as f32).max(segs[0].w);
            for (k, g) in segs.iter_mut().enumerate() {
                g.x = b.x + PAD + k as f32 * w;
                g.w = w;
            }
        }
        segs
    }

    /// The segments of a choice in row `r` (`pictured`: tiles of one width).
    fn segments(&self, r: Rect, labels: &[Text], pictured: bool) -> Vec<Rect> {
        let s = &self.scale;
        let width = |t: &Text, pad: f32| {
            if pictured {
                PICTURE_W
            } else {
                t.width(s) + pad
            }
        };
        if self.grid {
            // Each as wide as its words, side by side in a well, at the right.
            let widths: Vec<f32> = labels.iter().map(|t| width(t, GRID_SEG_PAD)).collect();
            let total: f32 = widths.iter().sum();
            let mut x = r.x + r.w - GRID_PAD - GRID_SEG_INSET - total;
            let y = r.y + 0.5 * (r.h - GRID_SEG_H) + GRID_SEG_INSET;
            return widths
                .iter()
                .map(|&w| {
                    let g = Rect {
                        x,
                        y,
                        w,
                        h: GRID_SEG_H - 2.0 * GRID_SEG_INSET,
                    };
                    x += w;
                    g
                })
                .collect();
        }
        let w = if pictured {
            PICTURE_W
        } else {
            labels
                .iter()
                .map(|t| width(t, SEGMENT_PAD))
                .fold(SEGMENT_MIN, f32::max)
        };
        let n = labels.len() as f32;
        let x0 = r.x + r.w - PAD - n * w;
        (0..labels.len())
            .map(|k| Rect {
                x: x0 + k as f32 * w,
                y: r.y + 0.5 * (r.h - SEGMENT_H),
                w,
                h: SEGMENT_H,
            })
            .collect()
    }

    /// Where row `i`'s control starts (UI units).
    fn control_left(&self, i: usize, r: Rect) -> f32 {
        match &self.rows[i].control {
            Control::Switch => self.switch_rect(r).x,
            // (Under the words: they have the row.)
            _ if self.rows[i].stacked => r.x + r.w - PAD + CONTROL_GAP,
            Control::Slider(_) => self.track_rect(i, r).x - 0.5 * SLIDER_KNOB,
            Control::Choice(l) => self
                .row_segments(i, r, l)
                .first()
                .map_or(r.x + r.w, |s| s.x),
            Control::Key { .. } => self.key_rect(r).x,
            Control::Button { .. } => self.action_rect(i, r).x,
            Control::Colour => self.swatch_rect(r).x,
            Control::Heading => r.x + r.w,
        }
    }

    /// The names of the sections and settings whose words do not fit beside their controls
    /// or in their buttons.
    pub fn cut_off(&self) -> Vec<&str> {
        let s = &self.scale;
        let rows = self.rows.iter().enumerate().filter(|(i, row)| {
            let r = self.row_rect(*i);
            if self.grid {
                // (Its line about it is wrapped to the room, and typed when open.)
                let room = self.control_left(*i, r) - CONTROL_GAP - (r.x + GRID_PAD);
                let tag = row.tag.as_ref().map_or(0.0, |t| 8.0 + t.width(s));
                return !matches!(row.control, Control::Heading) && row.label.width(s) + tag > room;
            }
            let room = self.control_left(*i, r) - CONTROL_GAP - (r.x + PAD);
            let more = row.more.iter().map(|t| t.width(s));
            more.fold(row.label.width(s).max(row.detail.width(s)), f32::max) > room
        });
        let names = self.sections.iter().flat_map(|t| &t.settings);
        let names: Vec<&str> = names.map(|t| t.label.as_str()).collect();
        let tabs = self.tabs.iter().flat_map(|t| &t.labels).enumerate();
        let tabs = tabs.filter(|(_, label)| label.width(s) > TAB_W - 20.0);
        rows.map(|(i, _)| names[i])
            .chain(tabs.map(|(i, _)| self.sections[i].title.as_str()))
            .collect()
    }

    /// The slider step nearest `x` on row `i`'s track.
    fn step_at(&self, i: usize, x: f32) -> usize {
        let n = self.rows[i].control.steps();
        let t = self.track_rect(i, self.row_rect(i));
        let f = ((x - t.x) / t.w).clamp(0.0, 1.0);
        ((f * (n - 1) as f32).round() as usize).min(n - 1)
    }

    /// Sets row `i` to `value`: the event, if it changed.
    fn change(&mut self, i: usize, value: usize) -> Option<SettingsEvent> {
        let r = self.rows.get_mut(i)?;
        let value = value.min(r.control.steps() - 1);
        if r.value == value {
            return None;
        }
        r.value = value;
        self.rows_changed();
        Some(SettingsEvent::Changed { setting: i, value })
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`); a slider being
    /// dragged follows it.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> Option<SettingsEvent> {
        self.pointer = at;
        let hit = at.and_then(|(x, y)| self.hit(x, y));
        self.hovered = hit.filter(|&i| i < self.rows.len());
        self.states.hover(hit);
        if let Some(tabs) = &mut self.tabs {
            let over = at.and_then(|(x, y)| tabs.hit(x, y));
            tabs.states.hover(over);
        }
        let (i, (x, _)) = (self.dragging?, at?);
        let step = self.step_at(i, x);
        self.change(i, step)
    }

    /// The left button went down at `(x, y)`: a slider's track grabs it; a value's box
    /// takes typing ([`Self::set_typed_values`]), and a click elsewhere sets what was
    /// typed into one.
    pub fn mouse_down(&mut self, x: f32, y: f32) -> Option<SettingsEvent> {
        let hit = self.hit(x, y);
        let on_box = hit.filter(|&i| {
            self.typed_values
                && i < self.rows.len()
                && matches!(self.rows[i].control, Control::Slider(_))
                && self.value_rect(i, self.row_rect(i)).contains(x, y)
        });
        if let Some(e) = self.editing.as_ref().map(|e| e.row) {
            if on_box == Some(e) {
                return None;
            }
            let changed = self.commit();
            if on_box.is_none() {
                self.states.mouse_down(hit);
                return changed;
            }
        }
        if let Some(i) = on_box {
            self.states.mouse_down(hit);
            self.begin_edit(i);
            return None;
        }
        self.states.mouse_down(hit);
        if let Some(tabs) = &mut self.tabs {
            let over = tabs.hit(x, y);
            tabs.states.mouse_down(over);
        }
        let i = hit.filter(|&i| i < self.rows.len())?;
        self.reset_down = self.on_reset(i, x, y);
        if !matches!(self.rows[i].control, Control::Slider(_)) {
            return None;
        }
        let t = self.track_rect(i, self.row_rect(i));
        if x < t.x - GRAB || x > t.x + t.w + GRAB {
            return None;
        }
        self.dragging = Some(i);
        let step = self.step_at(i, x);
        self.change(i, step)
    }

    /// The left button went up at `(x, y)`: flips a switch, picks a segment, or Done.
    pub fn mouse_up(&mut self, x: f32, y: f32) -> Option<SettingsEvent> {
        let hit = self.hit(x, y);
        let released = self.states.mouse_up(hit);
        let turned = self.tabs.as_mut().and_then(|tabs| {
            let over = tabs.hit(x, y);
            tabs.states.mouse_up(over)
        });
        if let Some(to) = turned {
            self.turn_to(to);
            return None;
        }
        if self.dragging.take().is_some() {
            return None;
        }
        let i = released?;
        if i == self.rows.len() {
            return Some(SettingsEvent::Done);
        }
        let r = self.row_rect(i);
        match &self.rows[i].control {
            Control::Switch if !self.switch_on_row && !self.switch_rect(r).contains(x, y) => None,
            Control::Switch => {
                let v = 1 - self.rows[i].value.min(1);
                self.change(i, v)
            }
            Control::Choice(l) => {
                let k = self
                    .row_segments(i, r, l)
                    .iter()
                    .position(|s| s.contains(x, y))?;
                self.change(i, k)
            }
            Control::Slider(_) | Control::Heading => None,
            // A press that began on the Reset pill resets only if it ends there.
            Control::Key { .. } => {
                match (std::mem::take(&mut self.reset_down), self.on_reset(i, x, y)) {
                    (true, true) => Some(SettingsEvent::Reset { setting: i }),
                    (true, false) => None,
                    (false, _) => Some(SettingsEvent::Pressed { setting: i }),
                }
            }
            Control::Button { enabled, .. } => (*enabled && self.action_rect(i, r).contains(x, y))
                .then_some(SettingsEvent::Pressed { setting: i }),
            Control::Colour => Some(SettingsEvent::Pressed { setting: i }),
        }
    }

    /// A key went down or up: moves focus, or acts on the focused control.
    pub fn key(&mut self, key: Key, down: bool) -> Option<SettingsEvent> {
        let i = self.states.key(key, down);
        if let Some(f) = self.states.focused().filter(|_| key != Key::Activate) {
            self.reveal(f);
        }
        let i = i?;
        if i == self.rows.len() {
            return Some(SettingsEvent::Done);
        }
        let row = self.rows.get(i)?;
        match row.control {
            Control::Switch => self.change(i, 1 - row.value.min(1)),
            Control::Choice(_) => self.change(i, (row.value + 1) % row.control.steps()),
            Control::Slider(_) | Control::Heading => None,
            Control::Key { .. } | Control::Button { .. } | Control::Colour => {
                Some(SettingsEvent::Pressed { setting: i })
            }
        }
    }

    /// Delete or Backspace: the focused key binding back to its default, if it is not.
    pub fn reset_focused(&mut self) -> Option<SettingsEvent> {
        let i = self.focused()?;
        matches!(self.rows[i].control, Control::Key { reset: true, .. })
            .then_some(SettingsEvent::Reset { setting: i })
    }

    /// Left (-1) or Right (+1) on the focused setting.
    pub fn adjust(&mut self, delta: isize) -> Option<SettingsEvent> {
        if self.tabs.is_some() && self.states.focused() == Some(self.carousel()) {
            self.states.set_focus(Some(self.carousel()), true);
            self.turn(delta);
            return None;
        }
        let i = self.states.focused().filter(|&i| i < self.rows.len())?;
        self.states.set_focus(Some(i), true);
        self.reveal(i);
        let row = &self.rows[i];
        if !matches!(
            row.control,
            Control::Switch | Control::Slider(_) | Control::Choice(_)
        ) {
            return None;
        }
        let n = row.control.steps() as isize;
        let next = (row.value as isize + delta).clamp(0, n - 1) as usize;
        self.change(i, next)
    }

    /// Focuses setting `i` with its ring showing (or nothing), scrolling it into view.
    pub fn focus(&mut self, i: Option<usize>) {
        let i = i.filter(|&i| self.rows.get(i).is_none_or(|r| !r.hidden));
        if let Some(page) = i.and_then(|i| self.rows.get(i)).map(|r| r.page) {
            self.turn_to(page);
        }
        self.states.set_focus(i, true);
        if let Some(i) = i {
            self.reveal(i);
        }
    }

    /// The first or last enabled row on the current page.
    pub fn edge_row(&self, first: bool) -> Option<usize> {
        let mut enabled = (0..self.rows.len()).filter(|&i| self.states.enabled(i));
        if first {
            enabled.next()
        } else {
            enabled.next_back()
        }
    }

    /// The next or previous enabled row after `from` on the current page, without wrapping.
    pub fn step_row(&self, from: usize, forwards: bool) -> Option<usize> {
        if forwards {
            (from + 1..self.rows.len()).find(|&i| self.states.enabled(i))
        } else {
            (0..from).rev().find(|&i| self.states.enabled(i))
        }
    }

    /// Whether a slider is being dragged.
    pub fn dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// Lays the rows out as slabs in columns (two where the frame is wide enough), each
    /// row's line about it typed out as the pointer rests on it, under each page's title.
    pub fn set_grid(&mut self, on: bool, fonts: &Fonts) {
        if self.grid != on {
            self.grid = on;
            self.layout(self.scale, fonts);
        }
    }

    /// Whether the rows are laid out as a grid.
    pub fn grid(&self) -> bool {
        self.grid
    }

    /// A click on a slider's value lets the player type one (drawn in a box).
    pub fn set_typed_values(&mut self, on: bool) {
        self.typed_values = on;
        if !on {
            self.editing = None;
        }
    }

    /// A one-page grid's title over its rows, and the line beside it.
    pub fn set_title(&mut self, title: &str, sub: &str, fonts: &Fonts) {
        self.page_title = Some((title.to_owned(), sub.to_owned()));
        self.layout(self.scale, fonts);
    }

    /// What a page without rows says.
    pub fn set_nothing(&mut self, words: &str, fonts: &Fonts) {
        self.nothing_words = Some(words.to_owned());
        self.nothing = Text::new(fonts, words, &self.scale, 15.0, Weight::MEDIUM, 0.0);
    }

    /// Words after the rows' labels, in order (a search's: the section each was found
    /// in). A click on them is [`Self::tag_hit`]'s.
    pub fn set_tags(&mut self, tags: Vec<Option<String>>, fonts: &Fonts) {
        self.tags = tags;
        self.layout(self.scale, fonts);
    }

    /// Whether a click anywhere on a switch's row flips it (it does at first); else only
    /// a click on the switch does.
    pub fn set_switch_on_row(&mut self, on: bool) {
        self.switch_on_row = on;
    }

    /// Where row `i`'s label starts and how it stands (its baseline), as it shows now.
    pub(super) fn label_at(&self, i: usize, r: Rect) -> (f32, f32) {
        let row = &self.rows[i];
        let middle = r.y + 0.5 * r.h + 0.5 * row.label.cap / self.scale.px;
        (r.x + GRID_PAD, middle)
    }

    /// The row whose tag (see [`Self::set_tags`]) is at `(x, y)`.
    pub fn tag_hit(&self, x: f32, y: f32) -> Option<usize> {
        let s = &self.scale;
        let i = self.hit(x, y).filter(|&i| i < self.rows.len())?;
        let tag = self.rows[i].tag.as_ref()?;
        let r = self.row_rect(i);
        let (lx, base) = self.label_at(i, r);
        let x0 = lx + self.rows[i].label.width(s) + 8.0;
        let over = Rect {
            x: x0 - 4.0,
            y: base - 16.0,
            w: tag.width(s) + 8.0,
            h: 22.0,
        };
        over.contains(x, y).then_some(i)
    }

    /// The row whose words (not its control) are at `(x, y)`.
    pub fn words_hit(&self, x: f32, y: f32) -> Option<usize> {
        let i = self.hit(x, y).filter(|&i| i < self.rows.len())?;
        let r = self.row_rect(i);
        (x < self.control_left(i, r) - 0.5 * CONTROL_GAP).then_some(i)
    }

    /// Where the line about row `i` stops (the row being at `r`): short of its control,
    /// or for a slider, of its value's box (the line runs under the track and knob,
    /// which stand above it).
    fn line_right(&self, i: usize, r: Rect) -> f32 {
        match self.rows[i].control {
            Control::Slider(_) if self.grid => self.value_rect(i, r).x - CONTROL_GAP,
            _ => self.control_left(i, r) - CONTROL_GAP,
        }
    }

    /// How much of row `i`'s line about it shows, the glyphs typed of it, and how many
    /// it has.
    #[cfg(test)]
    pub(super) fn open_state(&self, i: usize) -> (f32, f32, usize) {
        let r = &self.rows[i];
        (
            r.ink,
            r.typed,
            r.lines.iter().map(|l| l.line.glyphs.len()).sum(),
        )
    }

    /// Whether a value's box is being typed into.
    pub fn editing(&self) -> bool {
        self.editing.is_some()
    }

    /// The row whose value's box is being typed into.
    pub fn editing_row(&self) -> Option<usize> {
        self.editing.as_ref().map(|e| e.row)
    }

    /// Row `i`'s value's box takes typing, its value's words selected.
    fn begin_edit(&mut self, i: usize) {
        let Control::Slider(_) = &self.rows[i].control else {
            return;
        };
        let words = self
            .slider_words(i)
            .and_then(|w| w.get(self.rows[i].value).cloned())
            .unwrap_or_default();
        let mut field = TextField::new(&words, TYPED_MAX);
        field.select_all();
        self.editing = Some(ValueEdit {
            row: i,
            field,
            shaped: self.nothing.clone(),
            caret: 0.0,
            selection: (0.0, 0.0),
        });
        self.edit_stale = true;
    }

    /// Shapes what was typed into a value's box, if that is to be done.
    pub fn prepare(&mut self, fonts: &Fonts) {
        if self.edit_stale {
            self.reshape(fonts);
        }
    }

    /// Typed text into the value's box being typed into.
    pub fn type_text(&mut self, text: &str, fonts: &Fonts) {
        let Some(e) = &mut self.editing else { return };
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        e.field.insert(&text);
        self.reshape(fonts);
    }

    /// A key for the value's box being typed into: Enter sets what was typed (the event,
    /// if the value changed), Escape leaves the value as it was.
    pub fn edit_key(&mut self, key: EditKey, word: bool, fonts: &Fonts) -> Option<SettingsEvent> {
        let e = self.editing.as_mut()?;
        match key {
            EditKey::Erase => e.field.backspace(word),
            EditKey::Delete => e.field.delete(word),
            EditKey::Left => e.field.step(false, word, false),
            EditKey::Right => e.field.step(true, word, false),
            EditKey::Home => e.field.home(false),
            EditKey::End => e.field.end(false),
            EditKey::SelectAll => e.field.select_all(),
            EditKey::Commit => return self.commit(),
            EditKey::Cancel => {
                self.editing = None;
                return None;
            }
        }
        self.reshape(fonts);
        None
    }

    /// Shapes the words typed into the value's box again, with the caret's and the
    /// selection's places.
    fn reshape(&mut self, fonts: &Fonts) {
        let s = self.scale;
        let Some(e) = &mut self.editing else { return };
        let value = e.field.value().to_owned();
        e.shaped = Text::new(fonts, &value, &s, 14.5, Weight::MEDIUM, 0.0);
        let style = TextStyle {
            size: 14.5 * s.px,
            weight: Weight::MEDIUM,
            tracking: 0.0,
        };
        let at = |i: usize| fonts.shape(&value[..i], style).width / s.px;
        e.caret = at(e.field.caret());
        let sel = e.field.selection();
        e.selection = (at(sel.start), at(sel.end));
        self.edit_stale = false;
    }

    /// Sets what was typed into the value's box: the step whose words it names, or the
    /// one nearest the number typed.
    fn commit(&mut self) -> Option<SettingsEvent> {
        let e = self.editing.take()?;
        let words = self.slider_words(e.row)?;
        let step = step_for(&words, e.field.value())?;
        self.change(e.row, step)
    }

    /// Sets what was typed into a value's box, as Enter does (a click elsewhere in the
    /// window).
    pub fn commit_edit(&mut self) -> Option<SettingsEvent> {
        self.commit()
    }

    /// The words of slider `i`'s steps, as it was given them.
    fn slider_words(&self, i: usize) -> Option<Vec<String>> {
        match &self.spec_of(i)?.control {
            ControlSpec::Slider(words) => Some(words.clone()),
            _ => None,
        }
    }

    /// Drops a press or a drag (the window lost focus).
    pub fn cancel(&mut self) {
        self.states.cancel();
        if let Some(tabs) = &mut self.tabs {
            tabs.states.cancel();
        }
        self.dragging = None;
        self.reset_down = false;
        self.hovered = None;
        self.tip_wait = 0.0;
        self.tip_alpha = 0.0;
    }

    /// Advances scrolling and the controls' motion by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        let k = 1.0 - (-dt / SCROLL_TAU).exp();
        for p in &mut self.pages {
            p.scroll += (p.scroll_target - p.scroll) * k;
            if self.still || (p.scroll - p.scroll_target).abs() < 0.05 {
                p.scroll = p.scroll_target;
            }
        }
        // The page that showed goes first, and the next comes once it has nearly gone.
        let mut left = 0.0f32;
        for (i, p) in self.pages.iter_mut().enumerate() {
            if i != self.page {
                p.shown = (p.shown - dt / PAGE_OUT).max(0.0);
                left = left.max(p.shown);
            }
        }
        if left < PAGE_AFTER {
            let p = &mut self.pages[self.page];
            p.shown = (p.shown + dt / PAGE_IN).min(1.0);
        }
        if let Some(tabs) = &mut self.tabs {
            tabs.update(dt, self.page, self.still);
        }
        if self.grid {
            self.open_rows(dt);
        }
        self.step_tooltip(dt);
        for r in &mut self.rows {
            // (A colour does not slide from one to the next.)
            if matches!(r.control, Control::Colour) {
                continue;
            }
            let target = r.value as f32;
            // (A slider glides to its step as the pointer drags it, as a switch's knob.)
            if self.still {
                r.shown.value = target;
            } else {
                r.shown.step(target, dt, SLIDE_TAU, SLIDE_TAU);
                if (r.shown.value - target).abs() < 0.01 {
                    r.shown.value = target;
                }
            }
        }
        self.states.update(dt);
    }

    /// Steps the hover tooltip's dwell timer and fade opacity.
    fn step_tooltip(&mut self, dt: f32) {
        let active = self.hovered.filter(|&i| {
            self.dragging.is_none()
                && self.editing.is_none()
                && self.capturing.is_none()
                && self
                    .rows
                    .get(i)
                    .is_some_and(|r| r.page == self.page && !r.hidden && r.tooltip.is_some())
        });
        match active {
            Some(i) => {
                if self.tip_row != Some(i) {
                    self.tip_row = Some(i);
                    self.tip_wait = 0.0;
                }
                self.tip_at = self.pointer.or(self.tip_at);
                self.tip_wait += dt;
                if self.still {
                    self.tip_alpha = 1.0;
                } else if self.tip_wait >= TIP_DELAY {
                    self.tip_alpha = (self.tip_alpha + dt / TIP_FADE).min(1.0);
                }
            }
            None => {
                self.tip_wait = 0.0;
                if self.still {
                    self.tip_alpha = 0.0;
                } else {
                    self.tip_alpha = (self.tip_alpha - dt / TIP_FADE).max(0.0);
                }
                if self.tip_alpha == 0.0 {
                    self.tip_row = None;
                }
            }
        }
    }

    /// In a grid, opens the row the pointer rests on, or that has the focus (or awaits a
    /// key), and closes the others: the line under its label is typed out.
    fn open_rows(&mut self, dt: f32) {
        let focused = self
            .states
            .focused()
            .filter(|_| self.states.focus_visible());
        let (hovered, capturing, still) = (self.hovered, self.capturing, self.still);
        for (i, r) in self.rows.iter_mut().enumerate() {
            let has_words = !r.lines.is_empty() || capturing == Some(i);
            let open = has_words
                && r.page == self.page
                && !r.hidden
                && (hovered == Some(i) || focused == Some(i) || capturing == Some(i));
            let glyphs: usize = if capturing == Some(i) {
                self.capture_detail.line.glyphs.len()
            } else {
                r.lines.iter().map(|l| l.line.glyphs.len()).sum()
            };
            if open {
                r.wait += dt;
                if r.wait < OPEN_WAIT && !still {
                    continue;
                }
                r.ink = 1.0;
                r.typed = if still {
                    glyphs as f32
                } else {
                    (r.typed + dt * TYPE_RATE).min(glyphs as f32)
                };
            } else {
                r.wait = 0.0;
                if still {
                    (r.ink, r.typed) = (0.0, 0.0);
                    continue;
                }
                r.ink = (r.ink - dt / INK_OUT).max(0.0);
                if r.ink == 0.0 {
                    r.typed = 0.0;
                }
            }
        }
    }

    /// The clip for a page's cards, fading an edge while there is more beyond it.
    fn clip(&self, page: usize) -> Clip {
        let s = &self.scale;
        let p = &self.pages[page];
        Clip {
            rect: px_rect(s, self.area.outset(8.0)),
            fade_top: p.scroll.min(FADE) * s.px,
            fade_bottom: (self.max_scroll(page) - p.scroll).clamp(0.0, FADE) * s.px,
            opacity: smooth(p.shown),
            ..Clip::NONE
        }
    }

    /// Draws the carousel: its buttons, the highlight on the one whose page shows, the
    /// names; both ends fade away.
    fn draw_tabs(
        &self,
        tabs: &Tabs,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
    ) {
        let s = &self.scale;
        // (The focus ring and the glass's edge reach a little over the buttons.)
        let mut clip = Clip::rect(px_rect(s, tabs.view));
        clip.rect[1] -= 12.0 * s.px;
        clip.rect[3] += 12.0 * s.px;
        (clip.fade_left, clip.fade_right) = (TAB_PEEK * s.px, TAB_PEEK * s.px);
        shapes.set_clip(clip);
        text.set_clip(clip);
        let seen = |r: &Rect| r.x + r.w > tabs.view.x && r.x < tabs.view.x + tabs.view.w;
        for i in 0..tabs.labels.len() {
            let r = tabs.rect(i as f32);
            if seen(&r) {
                let look = tabs.states.look(i);
                let r = r.scaled(look.size());
                shapes.glass_pill(s, r, mix(TAB_TINT, TAB_HOVER, look.hover), 0.6);
            }
        }
        let on = tabs.rect(tabs.glide).outset(-3.0);
        shapes.rounded(s, on, 0.5 * on.h, SEGMENT_ON);
        let focus = self.states.look(self.carousel()).focus;
        draw_focus_ring(shapes, s, on, 0.5 * on.h, focus);
        if let Some(atlas) = atlas {
            for (i, label) in tabs.labels.iter().enumerate() {
                let r = tabs.rect(i as f32);
                if seen(&r) {
                    // As the highlight comes, the name lights up.
                    let near = (1.0 - (tabs.glide - i as f32).abs()).max(0.0);
                    let lit = near.max(0.6 * tabs.states.look(i).hover);
                    label.centred(text, atlas, s, r, mix(SOFT, WHITE_TEXT, lit));
                }
            }
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
    }

    /// Adds the screen's shapes and text.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        if let Some(atlas) = atlas.filter(|_| self.frame.is_none()) {
            let title = Rect {
                x: 0.0,
                y: if self.tabs.is_some() { TITLE_Y } else { 36.0 },
                w: s.width,
                h: 40.0,
            };
            self.title.centred(text, atlas, s, title, WHITE_TEXT);
        }
        if let Some(tabs) = &self.tabs {
            self.draw_tabs(tabs, shapes, text, atlas);
        }
        for page in 0..self.pages.len() {
            if self.pages[page].shown > 0.0 {
                self.draw_page(page, shapes, text, atlas);
            }
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
        if self.frame.is_none() {
            let n = self.rows.len();
            draw_button(
                shapes,
                text,
                atlas,
                s,
                self.done.rect,
                &self.done_label,
                self.states.look(n),
                self.states.enabled(n),
            );
        }
        self.draw_tooltip(shapes, text, atlas);
    }

    /// Where a tooltip of `w` x `h` stands for a pointer at `(px, py)`: under it to the
    /// right; to the left where the right has no room, and over it where there is none
    /// under it.
    fn tooltip_place(&self, (px, py): (f32, f32), w: f32, h: f32) -> Rect {
        const EDGE: f32 = 8.0;
        let s = &self.scale;
        let right = px + TIP_BESIDE;
        let x = if right + w <= s.width - EDGE {
            right
        } else {
            (px - TIP_BESIDE - w).max(EDGE)
        };
        let under = py + TIP_UNDER;
        let y = if under + h <= s.height - EDGE {
            under
        } else {
            (py - TIP_OVER - h).max(EDGE)
        };
        Rect { x, y, w, h }
    }

    /// The tooltip by the pointer that tells a setting's performance impact.
    fn draw_tooltip(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
    ) {
        let alpha = smooth(self.tip_alpha);
        if alpha <= 0.0 {
            return;
        }
        let (Some(i), Some(at), Some(atlas)) = (self.tip_row, self.tip_at, atlas) else {
            return;
        };
        let Some(row) = self.rows.get(i) else {
            return;
        };
        if row.page != self.page || row.hidden {
            return;
        }
        let Some(tip) = &row.tooltip else {
            return;
        };
        let r = self.row_rect(i);
        if r.y + r.h < self.area.y || r.y > self.area.y + self.area.h {
            return;
        }
        let s = &self.scale;
        let badge_w = TIP_BADGE_PAD + TIP_DOT + 6.0 + tip.badge.width(s) + TIP_BADGE_PAD;
        let text_w = tip.lines.iter().map(|l| l.width(s)).fold(0.0f32, f32::max);
        let w = badge_w.max(text_w) + 2.0 * TIP_PAD;
        let body_h = if tip.lines.is_empty() {
            0.0
        } else {
            TIP_GAP + tip.lines.len() as f32 * TIP_LINE - 3.0
        };
        let h = TIP_PAD + TIP_BADGE_H + body_h + TIP_PAD;
        let box_rect = self.tooltip_place(at, w, h);
        let Rect { x, y, .. } = box_rect;
        // (Text is drawn after every shape: what is under the tooltip would show on it.)
        text.cover(px_rect(s, box_rect), alpha);
        let mut fill = TIP_FILL;
        fill[3] *= alpha;
        shapes.rounded(s, box_rect, TIP_RADIUS, fill);
        let mut ring = TIP_RING;
        ring[3] *= alpha;
        shapes.ring(s, box_rect, TIP_RADIUS, 1.0, ring);

        let (mut fg, mut bg) = tip.impact.colors();
        fg[3] *= alpha;
        bg[3] *= alpha;
        let pill = Rect {
            x: x + TIP_PAD,
            y: y + TIP_PAD,
            w: badge_w,
            h: TIP_BADGE_H,
        };
        shapes.rounded(s, pill, 0.5 * pill.h, bg);
        let dot = Rect {
            x: pill.x + TIP_BADGE_PAD,
            y: pill.y + 0.5 * (pill.h - TIP_DOT),
            w: TIP_DOT,
            h: TIP_DOT,
        };
        shapes.rounded(s, dot, 0.5 * TIP_DOT, fg);
        let badge_box = Rect {
            x: dot.x + TIP_DOT + 6.0,
            y: pill.y,
            w: pill.w - (dot.x + TIP_DOT + 6.0 - pill.x),
            h: pill.h,
        };
        tip.badge.left_in(text, atlas, s, badge_box, fg);

        let mut body = TIP_BODY;
        body[3] *= alpha;
        let first_base = pill.y + pill.h + TIP_GAP + 11.0;
        for (k, line) in tip.lines.iter().enumerate() {
            line.draw_at(
                text,
                atlas,
                s,
                x + TIP_PAD,
                first_base + k as f32 * TIP_LINE,
                body,
            );
        }
    }

    /// A grid's page: its title, the headings and the rows' slabs.
    fn draw_grid_page(
        &self,
        page: usize,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
    ) {
        let s = &self.scale;
        let clip = self.clip(page);
        shapes.set_clip(clip);
        text.set_clip(clip);
        let top = self.area.y - self.pages[page].scroll + self.glide(page);
        let visible =
            |y: f32, h: f32| y + h >= self.area.y - 8.0 && y <= self.area.y + self.area.h + 8.0;
        if let (Some(atlas), Some(Some((title, sub)))) = (atlas, self.titles.get(page)) {
            let base = top + 38.0;
            title.draw_at(text, atlas, s, self.area.x + 2.0, base, WHITE_TEXT);
            let x = self.area.x + 2.0 + title.width(s) + 14.0;
            sub.draw_at(text, atlas, s, x, base, FAINT);
        }
        if let Some(atlas) = atlas {
            for h in &self.headers {
                let y = top + h.y;
                if visible(y, HEADER_H) {
                    let x = self.area.x + 2.0;
                    h.text
                        .draw_at(text, atlas, s, x, y + HEADER_H - 12.0, HEADING_INK);
                }
            }
        }
        let mut empty = true;
        for i in 0..self.rows.len() {
            if self.rows[i].page != page || self.rows[i].hidden {
                continue;
            }
            empty = false;
            let r = self.row_rect(i);
            if visible(r.y, r.h) {
                self.draw_grid_row(shapes, text, atlas, i, r, clip);
            }
        }
        if let Some(atlas) = atlas.filter(|_| empty) {
            let y = top
                + if self.has_title(page) {
                    GRID_TITLE_H
                } else {
                    0.0
                };
            self.nothing
                .draw_at(text, atlas, s, self.area.x + 4.0, y + 24.0, SOFT);
        }
    }

    /// A grid's row: its slab, its control, its label and the line about it under it, as
    /// far as it is typed.
    #[allow(clippy::too_many_arguments)]
    fn draw_grid_row(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        i: usize,
        r: Rect,
        clip: Clip,
    ) {
        let s = &self.scale;
        let row = &self.rows[i];
        if matches!(row.control, Control::Heading) {
            if let Some(atlas) = atlas {
                row.label
                    .draw_at(text, atlas, s, r.x + 2.0, r.y + r.h - 12.0, HEADING_INK);
            }
            return;
        }
        let look = self.states.look(i);
        let lit = look.hover.max(0.5 * look.focus);
        shapes.rounded(s, r, GRID_RADIUS, mix(GRID_SLAB, GRID_SLAB_LIT, lit));
        shapes.ring(s, r, GRID_RADIUS, 1.0, GRID_RING);
        draw_focus_ring(shapes, s, r, GRID_RADIUS, look.focus);
        let shown = row.shown.value;
        match &row.control {
            Control::Switch => {
                draw_grid_switch(shapes, s, self.switch_rect(r), shown);
            }
            Control::Slider(labels) => {
                let t = self.track_rect(i, r);
                let n = labels.len().max(2);
                let f = (shown / (n - 1) as f32).clamp(0.0, 1.0);
                shapes.rounded(s, t, 0.5 * t.h, GRID_OFF);
                if f > 0.0 {
                    let fill = Rect { w: t.w * f, ..t };
                    shapes.gradient(s, fill, 0.5 * t.h, CRIMSON, ORANGE, false);
                }
                if labels.len() <= GRID_TICKS {
                    for k in 0..labels.len() {
                        let x = t.x + t.w * k as f32 / (n - 1) as f32;
                        let tick = Rect {
                            x: x - 1.0,
                            y: t.y + t.h + 3.0,
                            w: 2.0,
                            h: 5.0,
                        };
                        shapes.rounded(s, tick, 1.0, GRID_TICK);
                    }
                }
                let grow = if look.still {
                    0.0
                } else {
                    0.15 * look.hover.max(look.press)
                };
                let d = GRID_KNOB * (1.0 + grow);
                let knob = Rect {
                    x: t.x + t.w * f - 0.5 * d,
                    y: t.y + 0.5 * t.h - 0.5 * d,
                    w: d,
                    h: d,
                };
                shapes.rounded(s, knob, 0.5 * d, KNOB);
                self.draw_value_box(shapes, text, atlas, i, r, labels);
            }
            Control::Key {
                key,
                conflict,
                reset,
            } => self.draw_grid_key(shapes, text, atlas, i, r, key, *conflict, *reset),
            Control::Button { label, enabled } => {
                super::hub::draw_slab_button(
                    shapes,
                    text,
                    atlas,
                    s,
                    self.action_rect(i, r),
                    label,
                    ButtonLook { focus: 0.0, ..look },
                    *enabled,
                );
            }
            Control::Heading => {}
            Control::Colour => {
                let colour = row.value as u32;
                let r = self.swatch_rect(r);
                super::colour_picker::swatch(shapes, s, r, SWATCH_RADIUS, colour);
            }
            Control::Choice(labels) => {
                let segs = self.row_segments(i, r, labels);
                if let (Some(a), Some(b)) = (segs.first(), segs.last()) {
                    let well = Rect {
                        x: a.x - GRID_SEG_INSET,
                        y: a.y - GRID_SEG_INSET,
                        w: b.x + b.w - a.x + 2.0 * GRID_SEG_INSET,
                        h: GRID_SEG_H,
                    };
                    shapes.rounded(s, well, 11.0, GRID_FIELD);
                    shapes.ring(s, well, 11.0, 1.0, GRID_FIELD_RING);
                    let hovered = self
                        .pointer
                        .filter(|_| look.hover > 0.0)
                        .and_then(|(x, y)| segs.iter().position(|g| g.contains(x, y)));
                    if let Some(h) = hovered.filter(|&h| h != row.value) {
                        let mut c = SEGMENT_HOVER;
                        c[3] *= look.hover;
                        shapes.rounded(s, segs[h], 8.0, c);
                    }
                    // The highlight glides from segment to segment, taking each's width.
                    let k0 = (shown.floor() as usize).min(segs.len() - 1);
                    let k1 = (k0 + 1).min(segs.len() - 1);
                    let t = shown - k0 as f32;
                    let on = Rect {
                        x: segs[k0].x + (segs[k1].x - segs[k0].x) * t,
                        w: segs[k0].w + (segs[k1].w - segs[k0].w) * t,
                        ..segs[k0]
                    };
                    shapes.rounded(s, on, 8.0, GRID_SEG_ON);
                    if !row.pictures.is_empty() {
                        draw_pictures(shapes, s, &segs, &row.pictures, row.value);
                    } else if let Some(atlas) = atlas {
                        for (k, (g, t)) in segs.iter().zip(labels).enumerate() {
                            let c = if k == row.value { WHITE_TEXT } else { SOFT };
                            t.centred(text, atlas, s, *g, c);
                        }
                    }
                }
            }
        }
        let Some(atlas) = atlas else { return };
        // The words stop short of the control, fading.
        let right = self.control_left(i, r) - CONTROL_GAP;
        text.set_clip(Clip {
            rect: [clip.rect[0], clip.rect[1], right * s.px, clip.rect[3]],
            fade_right: WORDS_FADE * s.px,
            ..clip
        });
        let (x, base) = self.label_at(i, r);
        row.label.draw_at(text, atlas, s, x, base, WHITE_TEXT);
        if let Some(tag) = &row.tag {
            let tx = x + row.label.width(s) + 8.0;
            tag.draw_at(text, atlas, s, tx, base, HEADING_INK);
        }
        if row.ink > 0.0 {
            text.set_clip(Clip {
                rect: [
                    clip.rect[0],
                    clip.rect[1],
                    self.line_right(i, r) * s.px,
                    clip.rect[3],
                ],
                fade_right: WORDS_FADE * s.px,
                ..clip
            });
            let capture = [self.capture_detail.clone()];
            let lines: &[Text] = if self.capturing == Some(i) {
                &capture
            } else {
                &row.lines
            };
            let mut left = row.typed as usize;
            let total: usize = lines.iter().map(|l| l.line.glyphs.len()).sum();
            let mut ink = SOFT;
            ink[3] *= row.ink;
            for (k, l) in lines.iter().enumerate() {
                let n = left.min(l.line.glyphs.len());
                left -= n;
                let y = base + 18.0 + k as f32 * OPEN_LINE;
                let (shown, end) = line_prefix(&l.line, n);
                text.line(atlas, &shown, x * s.px, y * s.px, ink);
                // The caret, at the end of what is typed so far.
                let typing = (row.typed as usize) < total;
                if typing && (n < l.line.glyphs.len() || left == 0) {
                    let caret = Rect {
                        x: x + end / s.px + 1.0,
                        y: y - 1.0,
                        w: 6.0,
                        h: 2.0,
                    };
                    shapes.gradient(s, caret, 1.0, CRIMSON, ORANGE, false);
                    break;
                }
                if left == 0 {
                    break;
                }
            }
        }
        text.set_clip(clip);
    }

    /// A grid slider's value in its box; typed into, the words, the selection and the
    /// caret.
    fn draw_value_box(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        i: usize,
        r: Rect,
        labels: &[Text],
    ) {
        let s = &self.scale;
        let b = self.value_rect(i, r);
        let editing = self.editing.as_ref().filter(|e| e.row == i);
        let over = self.typed_values
            && self.pointer.is_some_and(|(x, y)| b.contains(x, y))
            && self.hovered == Some(i);
        let lit = if editing.is_some() || over { 1.0 } else { 0.0 };
        shapes.rounded(s, b, 9.0, mix(GRID_FIELD, GRID_FIELD_LIT, lit));
        let ring = if editing.is_some() {
            EDIT_RING
        } else {
            GRID_FIELD_RING
        };
        shapes.ring(s, b, 9.0, 1.0, ring);
        let Some(atlas) = atlas else { return };
        if let Some(e) = editing {
            let w = e.shaped.width(s);
            let x0 = b.x + 0.5 * (b.w - w);
            if e.selection.1 > e.selection.0 {
                let sel = Rect {
                    x: x0 + e.selection.0,
                    y: b.y + 7.0,
                    w: e.selection.1 - e.selection.0,
                    h: b.h - 14.0,
                };
                shapes.rounded(s, sel, 2.0, EDIT_SELECTION);
            }
            let base = b.y + 0.5 * b.h + 0.5 * e.shaped.cap / s.px;
            e.shaped.draw_at(text, atlas, s, x0, base, WHITE_TEXT);
            let caret = Rect {
                x: x0 + e.caret,
                y: b.y + 8.0,
                w: 1.5,
                h: b.h - 16.0,
            };
            shapes.rounded(s, caret, 0.5, WHITE_TEXT);
            return;
        }
        if let Some(v) = labels.get(self.rows[i].value) {
            let k = ((b.w - 12.0) / v.width(s).max(1.0)).min(1.0);
            v.centred_scaled(text, atlas, s, b, k, WHITE_TEXT);
        }
    }

    /// A grid key binding's pill (awaiting a key, shared with another binding, or as it
    /// is) and Reset while it is not the default.
    #[allow(clippy::too_many_arguments)]
    fn draw_grid_key(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        i: usize,
        r: Rect,
        key: &Text,
        conflict: bool,
        reset: bool,
    ) {
        let s = &self.scale;
        let look = self.states.look(i);
        let pill = self.key_rect(r);
        let capturing = self.capturing == Some(i);
        let over_reset = reset
            && self
                .pointer
                .is_some_and(|(x, y)| self.reset_rect(r).contains(x, y));
        let lit = if over_reset { 0.0 } else { look.hover };
        shapes.rounded(s, pill, 8.0, mix(GRID_FIELD, GRID_FIELD_LIT, lit));
        let ring = if capturing {
            EDIT_RING
        } else if conflict {
            KEY_CLASH_RING
        } else {
            GRID_FIELD_RING
        };
        shapes.ring(s, pill, 8.0, 1.0, ring);
        if let Some(atlas) = atlas {
            let (label, colour) = if capturing {
                (&self.capture_label, WHITE_TEXT)
            } else if conflict {
                (key, KEY_CLASH_TEXT)
            } else {
                (key, WHITE_TEXT)
            };
            let k = ((pill.w - 14.0) / label.width(s).max(1.0)).min(1.0);
            label.centred_scaled(text, atlas, s, pill, k, colour);
        }
        if reset {
            let look = ButtonLook {
                hover: if over_reset { look.hover } else { 0.0 },
                press: if self.reset_down { look.press } else { 0.0 },
                focus: 0.0,
                ..look
            };
            super::hub::draw_slab_button(
                shapes,
                text,
                atlas,
                s,
                self.reset_rect(r),
                &self.reset_label,
                look,
                true,
            );
        }
    }

    /// Headers, one glass card under each section's rows, and the rows.
    fn draw_page(
        &self,
        page: usize,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
    ) {
        if self.grid {
            self.draw_grid_page(page, shapes, text, atlas);
            return;
        }
        let s = &self.scale;
        let clip = self.clip(page);
        shapes.set_clip(clip);
        text.set_clip(clip);
        let top = self.area.y - self.pages[page].scroll;
        let visible =
            |y: f32, h: f32| y + h >= self.area.y - 8.0 && y <= self.area.y + self.area.h + 8.0;
        if let Some(atlas) = atlas {
            for h in &self.headers {
                let y = top + h.y;
                if visible(y, HEADER_H) {
                    h.text.draw_at(
                        text,
                        atlas,
                        s,
                        self.area.x + 6.0,
                        y + HEADER_H - 12.0,
                        FAINT,
                    );
                }
            }
        }
        let mut first = None;
        for (i, row) in self.rows.iter().enumerate() {
            if row.page != page || row.hidden {
                continue;
            }
            if matches!(row.control, Control::Heading) {
                continue;
            }
            let start = *first.get_or_insert(i);
            if row.last {
                first = None;
                let card = Rect {
                    x: self.area.x,
                    y: top + self.rows[start].y,
                    w: self.area.w,
                    h: row.y + row.h - self.rows[start].y,
                };
                // (In a narrow screen the card stands on a panel's glass of its own: it is
                // flat there, glass on glass showing the bright world through again.)
                if visible(card.y, card.h) && self.narrow {
                    shapes.rounded(s, card, CARD_RADIUS, CARD_FLAT);
                } else if visible(card.y, card.h) {
                    shapes.glass_rect(s, card, CARD_RADIUS, CARD_TINT, 0.55);
                }
            }
        }
        let mut empty = true;
        for i in 0..self.rows.len() {
            if self.rows[i].page != page || self.rows[i].hidden {
                continue;
            }
            empty = false;
            let r = self.row_rect(i);
            if visible(r.y, r.h) {
                self.draw_row(shapes, text, atlas, i, r, clip);
            }
        }
        if let Some(atlas) = atlas.filter(|_| empty) {
            let line = Rect {
                h: ROW_H,
                ..self.area
            };
            self.nothing.centred(text, atlas, s, line, SOFT);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        i: usize,
        r: Rect,
        clip: Clip,
    ) {
        let s = &self.scale;
        let row = &self.rows[i];
        if matches!(row.control, Control::Heading) {
            if let Some(atlas) = atlas {
                row.label
                    .draw_at(text, atlas, s, r.x + 6.0, r.y + r.h - 12.0, FAINT);
            }
            return;
        }
        let look = self.states.look(i);
        let inner = r.outset(-4.0);
        if look.hover > 0.0 {
            let mut c = ROW_HOVER;
            c[3] *= look.hover;
            shapes.rounded(s, inner, CARD_RADIUS - 4.0, c);
        }
        if !row.last {
            let line = Rect {
                x: r.x + PAD,
                y: r.y + r.h - 0.5,
                w: r.w - 2.0 * PAD,
                h: 1.0,
            };
            shapes.rounded(s, line, 0.0, HAIRLINE);
        }
        draw_focus_ring(shapes, s, inner, CARD_RADIUS - 4.0, look.focus);
        let shown = row.shown.value;
        match &row.control {
            Control::Switch => {
                draw_grid_switch(shapes, s, self.switch_rect(r), shown);
            }
            Control::Slider(labels) => {
                let raw = self.track_rect(i, r);
                let t = Rect {
                    y: raw.y + 0.5 * (raw.h - GRID_TRACK_H),
                    h: GRID_TRACK_H,
                    ..raw
                };
                let n = labels.len().max(2);
                let f = (shown / (n - 1) as f32).clamp(0.0, 1.0);
                shapes.rounded(s, t, 0.5 * t.h, GRID_OFF);
                if f > 0.0 {
                    let fill = Rect { w: t.w * f, ..t };
                    shapes.gradient(s, fill, 0.5 * t.h, CRIMSON, ORANGE, false);
                }
                if labels.len() <= GRID_TICKS {
                    for k in 0..labels.len() {
                        let x = t.x + t.w * k as f32 / (n - 1) as f32;
                        let tick = Rect {
                            x: x - 1.0,
                            y: t.y + t.h + 3.0,
                            w: 2.0,
                            h: 5.0,
                        };
                        shapes.rounded(s, tick, 1.0, GRID_TICK);
                    }
                }
                let grow = if look.still {
                    0.0
                } else {
                    0.15 * look.hover.max(look.press)
                };
                let d = GRID_KNOB * (1.0 + grow);
                let knob = Rect {
                    x: t.x + t.w * f - 0.5 * d,
                    y: t.y + 0.5 * t.h - 0.5 * d,
                    w: d,
                    h: d,
                };
                shapes.rounded(s, knob, 0.5 * d, KNOB);
                if self.typed_values {
                    self.draw_value_box(shapes, text, atlas, i, r, labels);
                } else if let Some(atlas) = atlas
                    && let Some(v) = labels.get(row.value)
                {
                    let right = r.x + r.w - PAD;
                    let line = Rect {
                        x: right - v.width(s),
                        ..self.band(i, r)
                    };
                    v.left_in(text, atlas, s, line, SOFT);
                }
            }
            Control::Key {
                key,
                conflict,
                reset,
            } => self.draw_key(shapes, text, atlas, i, r, key, *conflict, *reset),
            Control::Button { label, enabled } => {
                draw_button(
                    shapes,
                    text,
                    atlas,
                    s,
                    self.action_rect(i, r),
                    label,
                    look,
                    *enabled,
                );
            }
            Control::Heading => {}
            Control::Colour => {
                let colour = row.value as u32;
                let r = self.swatch_rect(r);
                super::colour_picker::swatch(shapes, s, r, SWATCH_RADIUS, colour);
            }
            Control::Choice(labels) => {
                let segs = self.row_segments(i, r, labels);
                if let (Some(a), Some(b)) = (segs.first(), segs.last()) {
                    let all = Rect {
                        w: b.x + b.w - a.x,
                        ..*a
                    };
                    shapes.rounded(s, all, 11.0, GRID_FIELD);
                    shapes.ring(s, all, 11.0, 1.0, GRID_FIELD_RING);
                    let hovered = self
                        .pointer
                        .filter(|_| look.hover > 0.0)
                        .and_then(|(x, y)| segs.iter().position(|g| g.contains(x, y)));
                    if let Some(h) = hovered.filter(|&h| h != row.value) {
                        let mut c = SEGMENT_HOVER;
                        c[3] *= look.hover;
                        let g = segs[h].outset(-3.0);
                        shapes.rounded(s, g, 8.0, c);
                    }
                    let on = Rect {
                        x: a.x + shown * a.w,
                        ..*a
                    }
                    .outset(-3.0);
                    shapes.rounded(s, on, 8.0, GRID_SEG_ON);
                    if !row.pictures.is_empty() {
                        draw_pictures(shapes, s, &segs, &row.pictures, row.value);
                    } else if let Some(atlas) = atlas {
                        for (k, (g, t)) in segs.iter().zip(labels).enumerate() {
                            let c = if k == row.value { WHITE_TEXT } else { SOFT };
                            t.centred(text, atlas, s, *g, c);
                        }
                    }
                }
            }
        }
        let Some(atlas) = atlas else { return };
        // Text stops short of the control.
        let right = self.control_left(i, r) - CONTROL_GAP;
        text.set_clip(Clip {
            rect: [clip.rect[0], clip.rect[1], right * s.px, clip.rect[3]],
            fade_right: if self.narrow {
                WORDS_FADE * s.px
            } else {
                clip.fade_right
            },
            ..clip
        });
        let x = r.x + PAD;
        if matches!(row.control, Control::Key { .. }) {
            // The detail line says what else is on the key, or how to give one.
            let detail = if self.capturing == Some(i) {
                Some(&self.capture_detail)
            } else {
                Some(&row.detail).filter(|d| d.line.width > 0.0)
            };
            match detail {
                Some(d) => {
                    row.label.draw_at(text, atlas, s, x, r.y + 25.0, WHITE_TEXT);
                    let colour = match row.control {
                        Control::Key { conflict: true, .. } if self.capturing != Some(i) => {
                            CONFLICT_TEXT
                        }
                        _ => SOFT,
                    };
                    d.draw_at(text, atlas, s, x, r.y + 44.0, colour);
                }
                None => row
                    .label
                    .left_in(text, atlas, s, Rect { x, ..r }, WHITE_TEXT),
            }
        } else if row.detail.line.width > 0.0 || !row.more.is_empty() {
            row.label.draw_at(text, atlas, s, x, r.y + 30.0, WHITE_TEXT);
            row.detail.draw_at(text, atlas, s, x, r.y + 51.0, SOFT);
            for (k, more) in row.more.iter().enumerate() {
                let y = r.y + 51.0 + DETAIL_LINE * (k + 1) as f32;
                more.draw_at(text, atlas, s, x, y, SOFT);
            }
        } else {
            let label_band = Rect {
                x,
                h: if row.stacked {
                    self.band(i, r).y - r.y
                } else {
                    r.h
                },
                ..r
            };
            row.label.left_in(text, atlas, s, label_band, WHITE_TEXT);
        }
        text.set_clip(clip);
    }

    /// A key binding's pills: its key (awaiting one, shared, or as it is), and Reset
    /// while it is not the default.
    #[allow(clippy::too_many_arguments)]
    fn draw_key(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        i: usize,
        r: Rect,
        key: &Text,
        conflict: bool,
        reset: bool,
    ) {
        let s = &self.scale;
        let look = self.states.look(i);
        let pill = self.key_rect(r);
        let capturing = self.capturing == Some(i);
        let over_reset = reset
            && self
                .pointer
                .is_some_and(|(x, y)| self.reset_rect(r).contains(x, y));
        let lit = if over_reset { 0.0 } else { look.hover };
        let tint = if capturing {
            CAPTURE_FILL
        } else if conflict {
            CONFLICT
        } else {
            mix(TAB_TINT, TAB_HOVER, lit)
        };
        shapes.glass_pill(s, pill, tint, 0.6 + 0.3 * lit);
        if capturing {
            shapes.pill_ring(s, pill.outset(3.0), 2.0, ACCENT);
        }
        if let Some(atlas) = atlas {
            let (label, colour) = if capturing {
                (&self.capture_label, WHITE_TEXT)
            } else if conflict {
                (key, CONFLICT_TEXT)
            } else {
                (key, WHITE_TEXT)
            };
            label.centred(text, atlas, s, pill, colour);
        }
        if reset {
            let look = ButtonLook {
                hover: if over_reset { look.hover } else { 0.0 },
                press: if self.reset_down { look.press } else { 0.0 },
                ..look
            };
            draw_button(
                shapes,
                text,
                atlas,
                s,
                self.reset_rect(r),
                &self.reset_label,
                ButtonLook { focus: 0.0, ..look },
                true,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modern::WEIGHTS;

    fn sections() -> Vec<SectionSpec> {
        let setting = |label: &str, control, value| SettingSpec {
            label: label.into(),
            detail: "What it does".into(),
            control,
            value,
            tooltip: None,
        };
        let steps = |n: usize| (0..n).map(|i| format!("{i}")).collect::<Vec<_>>();
        vec![
            SectionSpec {
                title: "Display".into(),
                settings: vec![
                    setting("VSync", ControlSpec::Switch, 1),
                    setting("Max Frame Rate", ControlSpec::Slider(steps(26)), 25),
                ],
            },
            SectionSpec {
                title: "Interface".into(),
                settings: vec![
                    setting("Menu Size", ControlSpec::Choice(steps(4)), 1),
                    setting("Reduce Motion", ControlSpec::Switch, 0),
                ],
            },
        ]
    }

    fn screen(w: u32, h: u32) -> SettingsScreen {
        let fonts = Fonts::new(&WEIGHTS);
        SettingsScreen::new(UiScale::new(w, h), &fonts, "Settings", sections())
    }

    fn centre(r: Rect) -> (f32, f32) {
        (r.x + 0.5 * r.w, r.y + 0.5 * r.h)
    }

    /// A pictured choice is a row of tiles of one width; a click on one picks it; each
    /// picture is drawn about its tile's middle in whole pixels, the chosen one brighter;
    /// a new spec brings new pictures.
    #[test]
    fn a_pictured_choice_is_tiles_with_their_pictures() {
        let fonts = Fonts::new(&WEIGHTS);
        let dot = vec![[0, 0]];
        let bar = vec![[-1, 0], [0, 0], [1, 0]];
        let spec = |value, second: &Vec<[i32; 2]>| SettingSpec {
            label: "Shape".into(),
            detail: "Dot".into(),
            control: ControlSpec::Pictures(vec![
                ("Dot".into(), dot.clone()),
                ("Bar".into(), second.clone()),
            ]),
            value,
            tooltip: None,
        };
        let sections = vec![SectionSpec {
            title: String::new(),
            settings: vec![spec(0, &bar)],
        }];
        let s = UiScale::new(1600, 900);
        let mut sc = SettingsScreen::new(s, &fonts, "Settings", sections);
        let r = sc.row_rect(0);
        let Control::Choice(l) = &sc.rows[0].control else {
            panic!("a choice")
        };
        let segs = sc.row_segments(0, r, l);
        assert!(segs.iter().all(|g| g.w == PICTURE_W) && segs.len() == 2);
        let (x, y) = centre(segs[1]);
        sc.mouse_down(x, y);
        assert_eq!(
            sc.mouse_up(x, y),
            Some(SettingsEvent::Changed {
                setting: 0,
                value: 1
            })
        );
        // Drawn: the dot one square, the bar one rectangle three units wide, brighter.
        let mut shapes = ShapeList::new();
        draw_pictures(&mut shapes, &s, &segs, &sc.rows[0].pictures, 1);
        let drawn = shapes.shapes();
        assert_eq!(drawn.len(), 2);
        let w = |k: usize| drawn[k].rect[2] - drawn[k].rect[0];
        assert!((w(1) - 3.0 * w(0)).abs() < 1e-2, "{} {}", w(0), w(1));
        assert_eq!((drawn[0].fill, drawn[1].fill), (SOFT, WHITE_TEXT));
        // The unit is whole pixels, at most PICTURE_UNIT units.
        let unit = w(0);
        assert!((unit - unit.round()).abs() < 1e-2, "{unit}");
        assert!(unit <= PICTURE_UNIT * s.px + 1e-3);
        // The client's new pictures replace the old.
        sc.set_spec(0, &spec(1, &dot), &fonts);
        assert_eq!(sc.rows[0].pictures, [dot.clone(), dot]);
    }

    #[test]
    fn clicks_flip_switches_pick_segments_and_drag_sliders() {
        let mut sc = screen(1600, 900);
        assert_eq!(sc.len(), 4);
        // A click anywhere on a switch's row flips it.
        let (x, y) = centre(sc.row_rect(0));
        assert_eq!(sc.mouse_down(x, y), None);
        assert_eq!(
            sc.mouse_up(x, y),
            Some(SettingsEvent::Changed {
                setting: 0,
                value: 0
            })
        );
        // Released off the row it went down on: nothing.
        sc.mouse_down(x, y);
        let (_, y3) = centre(sc.row_rect(3));
        assert_eq!(sc.mouse_up(x, y3), None);
        // The third segment.
        let r = sc.row_rect(2);
        let Control::Choice(l) = &sc.rows[2].control else {
            panic!()
        };
        let (sx, sy) = centre(sc.segments(r, l, false)[2]);
        sc.mouse_down(sx, sy);
        assert_eq!(
            sc.mouse_up(sx, sy),
            Some(SettingsEvent::Changed {
                setting: 2,
                value: 2
            })
        );
        // The slider follows the pointer from its track; the left end is step 0.
        let t = sc.track_rect(1, sc.row_rect(1));
        let ty = t.y + 1.0;
        assert_eq!(
            sc.mouse_down(t.x + t.w, ty),
            None,
            "already at the last step"
        );
        assert_eq!(
            sc.pointer(Some((t.x - 40.0, ty + 30.0))),
            Some(SettingsEvent::Changed {
                setting: 1,
                value: 0
            })
        );
        assert_eq!(
            sc.pointer(Some((t.x + 0.5 * t.w, ty))),
            Some(SettingsEvent::Changed {
                setting: 1,
                value: 13
            })
        );
        assert_eq!(sc.mouse_up(t.x + 0.5 * t.w, ty), None);
        assert_eq!(sc.pointer(Some((t.x, ty))), None, "the drag ended");
        // Done.
        let (dx, dy) = centre(sc.done.rect);
        sc.mouse_down(dx, dy);
        assert_eq!(sc.mouse_up(dx, dy), Some(SettingsEvent::Done));
    }

    #[test]
    fn a_dragged_slider_glides_to_its_step_and_a_typed_value_is_set_outside_a_grid() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut sc = screen(1600, 900);
        // Dragged to its left end, the value is there at once and the knob glides.
        let t = sc.track_rect(1, sc.row_rect(1));
        let ty = t.y + 1.0;
        sc.mouse_down(t.x + t.w, ty);
        sc.pointer(Some((t.x, ty)));
        assert_eq!(sc.value(1), Some(0));
        sc.update(0.016);
        let mid = sc.rows[1].shown.value;
        assert!(mid > 0.0 && mid < 25.0, "{mid}");
        for _ in 0..60 {
            sc.update(0.016);
        }
        assert_eq!(sc.rows[1].shown.value, 0.0);
        sc.mouse_up(t.x, ty);
        // Not typed unless asked for: a click on the value is a click on the row.
        let b = sc.value_rect(1, sc.row_rect(1));
        let (bx, by) = centre(b);
        assert!(b.x > t.x + t.w, "{b:?} {t:?}");
        sc.mouse_down(bx, by);
        sc.mouse_up(bx, by);
        assert!(!sc.editing());
        // Asked for: the value's box takes typing; Enter sets the step it names.
        sc.set_typed_values(true);
        sc.mouse_down(bx, by);
        sc.mouse_up(bx, by);
        assert_eq!(sc.editing_row(), Some(1));
        sc.edit_key(EditKey::SelectAll, false, &fonts);
        sc.type_text("12", &fonts);
        assert_eq!(
            sc.edit_key(EditKey::Commit, false, &fonts),
            Some(SettingsEvent::Changed {
                setting: 1,
                value: 12
            })
        );
        assert!(!sc.editing());
        // It glides there too.
        sc.update(0.016);
        assert!(sc.rows[1].shown.value < 12.0);
        // Escape leaves the value as it was; a click elsewhere sets what was typed.
        sc.mouse_down(bx, by);
        sc.type_text("3", &fonts);
        assert_eq!(sc.edit_key(EditKey::Cancel, false, &fonts), None);
        assert_eq!(sc.value(1), Some(12));
        sc.mouse_down(bx, by);
        sc.edit_key(EditKey::SelectAll, false, &fonts);
        sc.type_text("3", &fonts);
        let (x0, y0) = centre(sc.row_rect(0));
        assert_eq!(
            sc.mouse_down(x0, y0),
            Some(SettingsEvent::Changed {
                setting: 1,
                value: 3
            })
        );
        // The box is drawn where the value's words were.
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        sc.draw(&mut shapes, &mut text, None);
        let px = sc.scale.px;
        assert!(shapes.shapes().iter().any(|s| {
            let [x0, y0, x1, y1] = s.rect;
            (x0 - b.x * px).abs() < 0.5 && (x1 - (b.x + b.w) * px).abs() < 0.5 && y0 < y1
        }));
    }

    #[test]
    fn rows_with_conditions_show_only_while_they_hold() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut sc = screen(1600, 900);
        let full = sc.content_height();
        let (y2, h1) = (sc.row_rect(2).y, sc.row_rect(1).h);
        let at = |sc: &SettingsScreen, i: usize| centre(sc.row_rect(i));
        // The frame rate while VSync is on; Reduce Motion with the two largest sizes.
        let when = |row, on, values: &[usize]| RowWhen {
            row,
            on,
            values: values.to_vec(),
        };
        sc.set_conditions(vec![when(1, 0, &[1]), when(3, 2, &[2, 3])]);
        assert!(sc.row_shown(1) && !sc.row_shown(3));
        assert_eq!(sc.content_height(), full - sc.rows[3].h);
        // The second card is the one row: its first and its last.
        assert!(sc.rows[2].first && sc.rows[2].last && !sc.rows[3].last);
        // A hidden row takes neither the pointer nor the focus: Tab goes past it to Done.
        let (x3, y3) = at(&sc, 2);
        assert_eq!(sc.hit(x3, y3 + sc.rows[2].h), None);
        sc.focus(Some(3));
        assert_eq!(sc.focused(), None);
        sc.focus(Some(2));
        sc.key(Key::Next, true);
        assert_eq!(sc.states.focused(), Some(sc.len()));
        // VSync off: the frame rate goes and what is under it moves up.
        let (x0, y0) = at(&sc, 0);
        sc.mouse_down(x0, y0);
        sc.mouse_up(x0, y0);
        assert!(!sc.row_shown(1));
        assert_eq!(sc.row_rect(2).y, y2 - h1);
        assert!(sc.rows[0].first && sc.rows[0].last);
        // The largest size: Reduce Motion comes, the card's last row now.
        assert_eq!(
            sc.change(2, 3),
            Some(SettingsEvent::Changed {
                setting: 2,
                value: 3
            })
        );
        assert!(sc.row_shown(3) && sc.rows[3].last && !sc.rows[2].last);
        // A row whose row is hidden is hidden, whatever that row's value.
        sc.set_conditions(vec![when(1, 0, &[1]), when(3, 1, &[25])]);
        assert!(!sc.row_shown(3));
        sc.set_value(0, 1);
        assert!(sc.row_shown(1) && sc.row_shown(3));
        // A new layout keeps them as they are.
        sc.set_value(0, 0);
        sc.layout(UiScale::new(1280, 720), &fonts);
        assert!(!sc.row_shown(1) && !sc.row_shown(3) && sc.row_shown(2));
        // Shifted past a row of the page's own.
        let moved = RowWhen::shifted(&[when(1, 0, &[1])], 1);
        assert_eq!(moved, [when(2, 1, &[1])]);
    }

    #[test]
    fn keyboard_moves_focus_and_changes_values() {
        let mut sc = screen(1600, 900);
        assert_eq!(sc.adjust(1), None, "nothing focused");
        sc.key(Key::Next, true);
        // Enter flips the switch on release.
        assert_eq!(sc.key(Key::Activate, true), None);
        assert_eq!(
            sc.key(Key::Activate, false),
            Some(SettingsEvent::Changed {
                setting: 0,
                value: 0
            })
        );
        assert_eq!(
            sc.adjust(1),
            Some(SettingsEvent::Changed {
                setting: 0,
                value: 1
            })
        );
        assert_eq!(sc.adjust(1), None, "already on");
        sc.key(Key::Next, true);
        assert_eq!(
            sc.adjust(-1),
            Some(SettingsEvent::Changed {
                setting: 1,
                value: 24
            })
        );
        // A choice steps round with Enter.
        sc.key(Key::Next, true);
        sc.set_value(2, 3);
        sc.key(Key::Activate, true);
        assert_eq!(
            sc.key(Key::Activate, false),
            Some(SettingsEvent::Changed {
                setting: 2,
                value: 0
            })
        );
        // Past the last setting: Done.
        sc.key(Key::Next, true);
        sc.key(Key::Next, true);
        sc.key(Key::Activate, true);
        assert_eq!(sc.key(Key::Activate, false), Some(SettingsEvent::Done));
    }

    #[test]
    fn short_windows_scroll_to_the_focused_setting() {
        let mut sc = screen(640, 360);
        assert!(sc.max_scroll(0) > 0.0);
        for _ in 0..4 {
            sc.key(Key::Next, true);
        }
        sc.set_reduce_motion(true);
        sc.update(0.016);
        let r = sc.row_rect(3);
        assert!(r.y + r.h <= sc.area.y + sc.area.h + 0.01);
        assert!(sc.area.y + sc.area.h < sc.done.rect.y);
        // Back to the top shows the first header too.
        sc.key(Key::Next, true);
        sc.key(Key::Next, true);
        sc.update(0.016);
        assert_eq!(sc.pages[0].scroll, 0.0);
        // Text never runs under a control.
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        sc.draw(&mut shapes, &mut text, None);
        assert!(shapes.shapes().iter().filter(|s| s.glass).count() >= 2);
    }

    #[test]
    fn values_survive_a_new_layout_and_knobs_slide() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut sc = screen(1600, 900);
        let (x, y) = centre(sc.row_rect(3));
        sc.mouse_down(x, y);
        sc.mouse_up(x, y);
        sc.update(0.016);
        let mid = sc.rows[3].shown.value;
        assert!(mid > 0.0 && mid < 1.0, "{mid}");
        sc.layout(UiScale::new(1280, 720), &fonts);
        assert_eq!(sc.value(3), Some(1));
        for _ in 0..60 {
            sc.update(0.016);
        }
        assert_eq!(sc.rows[3].shown.value, 1.0);
        // Reduced motion: straight there.
        sc.set_reduce_motion(true);
        sc.set_value(3, 0);
        sc.update(0.016);
        assert_eq!(sc.rows[3].shown.value, 0.0);
    }

    /// Two headings over key binding rows, and a button.
    fn keys_screen(w: u32, h: u32) -> SettingsScreen {
        let fonts = Fonts::new(&WEIGHTS);
        let key = |label: &str, key: &str, conflict, reset| SettingSpec {
            label: label.into(),
            detail: if conflict {
                "Also used by Jump".into()
            } else {
                String::new()
            },
            control: ControlSpec::Key {
                key: key.into(),
                conflict,
                reset,
            },
            value: 0,
            tooltip: None,
        };
        let heading = |label: &str| SettingSpec {
            label: label.into(),
            detail: String::new(),
            control: ControlSpec::Heading,
            value: 0,
            tooltip: None,
        };
        let settings = vec![
            SettingSpec {
                label: "Key Binds".into(),
                detail: "Reset them all".into(),
                control: ControlSpec::Button {
                    label: "Reset Keys".into(),
                    enabled: false,
                },
                value: 0,
                tooltip: None,
            },
            heading("Movement"),
            key("Jump", "Space", false, false),
            key("Sneak", "W", true, true),
            heading("Gameplay"),
            key("Attack", "Left Button", false, false),
        ];
        let sections = vec![SectionSpec {
            title: "Controls".into(),
            settings,
        }];
        SettingsScreen::paged(UiScale::new(w, h), &fonts, "MC Options", sections)
    }

    #[test]
    fn key_rows_ask_for_keys_and_reset_from_their_pill() {
        let mut sc = keys_screen(1600, 900);
        let click = |sc: &mut SettingsScreen, (x, y): (f32, f32)| {
            sc.mouse_down(x, y);
            sc.mouse_up(x, y)
        };
        // A click on the row asks for a key.
        let jump = sc.row_rect(2);
        assert_eq!(
            click(&mut sc, centre(jump)),
            Some(SettingsEvent::Pressed { setting: 2 })
        );
        assert_eq!(
            {
                let at = centre(sc.key_rect(jump));
                click(&mut sc, at)
            },
            Some(SettingsEvent::Pressed { setting: 2 })
        );
        // Its Reset only where there is one: elsewhere the same place asks for a key.
        let sneak = sc.row_rect(3);
        let reset = centre(sc.reset_rect(sneak));
        assert_eq!(
            click(&mut sc, reset),
            Some(SettingsEvent::Reset { setting: 3 })
        );
        let no_reset = centre(sc.reset_rect(jump));
        assert_eq!(
            click(&mut sc, no_reset),
            Some(SettingsEvent::Pressed { setting: 2 })
        );
        // Down on Reset, up off it: nothing.
        sc.mouse_down(reset.0, reset.1);
        assert_eq!(sc.mouse_up(sneak.x + 30.0, reset.1), None);
        // Headings are not hit, nor focused.
        assert_eq!(sc.hit(sc.area.x + 20.0, sc.row_rect(1).y + 20.0), None);
        let mut order = Vec::new();
        sc.states.set_focus(None, false);
        for _ in 0..4 {
            sc.key(Key::Next, true);
            order.push(sc.states.focused().unwrap());
        }
        // (Reset Keys can't be pressed: nothing differs.)
        assert_eq!(order, [2, 3, 5, sc.len()]);
        // Enter asks; Left and Right do nothing; Delete resets where it can.
        sc.focus(Some(3));
        sc.key(Key::Activate, true);
        assert_eq!(
            sc.key(Key::Activate, false),
            Some(SettingsEvent::Pressed { setting: 3 })
        );
        assert_eq!(sc.adjust(1), None);
        assert_eq!(
            sc.reset_focused(),
            Some(SettingsEvent::Reset { setting: 3 })
        );
        sc.focus(Some(2));
        assert_eq!(sc.reset_focused(), None);
    }

    #[test]
    fn rows_show_what_they_await_and_change_in_place() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut sc = keys_screen(1600, 900);
        sc.set_capturing(Some(5));
        assert_eq!(sc.capturing(), Some(5));
        sc.set_capturing(Some(1));
        assert_eq!(sc.capturing(), None, "a heading awaits nothing");
        // A button that can be pressed again, and a key changed: in place.
        let y = sc.rows[5].y;
        sc.set_spec(
            0,
            &SettingSpec {
                label: "Key Binds".into(),
                detail: "1 key differs".into(),
                control: ControlSpec::Button {
                    label: "Reset Keys".into(),
                    enabled: true,
                },
                value: 0,
                tooltip: None,
            },
            &fonts,
        );
        assert!(sc.states.enabled(0));
        let (bx, by) = centre(sc.action_rect(0, sc.row_rect(0)));
        sc.mouse_down(bx, by);
        assert_eq!(
            sc.mouse_up(bx, by),
            Some(SettingsEvent::Pressed { setting: 0 })
        );
        // (Off the pill, a button row does nothing.)
        let r = sc.row_rect(0);
        sc.mouse_down(r.x + 30.0, by);
        assert_eq!(sc.mouse_up(r.x + 30.0, by), None);
        assert_eq!(sc.rows[5].y, y);
        // Cards end at headings: three cards, the headings outside them.
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        sc.set_capturing(Some(3));
        sc.draw(&mut shapes, &mut text, None);
        let cards: Vec<_> = shapes
            .shapes()
            .iter()
            .filter(|s| s.glass && s.clip.opacity > 0.0)
            .collect();
        // Cards, the key and Reset pills, the button, the carousel: more than the rows.
        assert!(cards.len() > 6, "{}", cards.len());
        assert_eq!(sc.rows.iter().filter(|r| r.first).count(), 3);
        assert_eq!(sc.rows.iter().filter(|r| r.last).count(), 3);
        assert!(!sc.rows[1].first && !sc.rows[1].last);
        // Key rows are lower than others.
        assert!(sc.rows[2].h < sc.rows[0].h);
    }

    /// Nine pages: the first has two settings, the second one, the others none.
    fn paged(w: u32, h: u32) -> SettingsScreen {
        let fonts = Fonts::new(&WEIGHTS);
        let mut all = sections();
        all[1].settings.truncate(1);
        for name in [
            "Online",
            "Resources",
            "Access",
            "Sound",
            "Chat",
            "Skin",
            "Lang",
        ] {
            all.push(SectionSpec {
                title: name.into(),
                settings: Vec::new(),
            });
        }
        SettingsScreen::paged(UiScale::new(w, h), &fonts, "MC Options", all)
    }

    fn settle(sc: &mut SettingsScreen) {
        for _ in 0..200 {
            sc.update(0.01);
        }
    }

    /// The buttons of the carousel that show whole, between its fading ends.
    fn whole(sc: &SettingsScreen) -> Vec<usize> {
        let t = sc.tabs.as_ref().unwrap();
        let (left, right) = (t.view.x + TAB_PEEK, t.view.x + t.view.w - TAB_PEEK);
        (0..t.labels.len())
            .filter(|&i| {
                let r = t.rect(i as f32);
                r.x >= left - 0.01 && r.x + r.w <= right + 0.01
            })
            .collect()
    }

    #[test]
    fn at_most_five_whole_buttons_show_and_the_chosen_one_is_in_the_middle() {
        let mut sc = paged(1600, 900);
        assert_eq!(whole(&sc), [0, 1, 2, 3, 4]);
        let view = sc.tabs.as_ref().unwrap().view;
        assert_eq!(view.x + 0.5 * view.w, 800.0);
        // The cards begin under it.
        assert!(sc.area.y > view.y + view.h);
        for (page, want) in [
            (2, [0, 1, 2, 3, 4]),
            (3, [1, 2, 3, 4, 5]),
            (6, [4, 5, 6, 7, 8]),
            (8, [4, 5, 6, 7, 8]),
        ] {
            sc.turn_to(page);
            settle(&mut sc);
            assert_eq!(whole(&sc), want, "{page}");
            assert_eq!(sc.tabs.as_ref().unwrap().glide, page as f32);
        }
        // A page there is not is not turned to, nor beyond the ends.
        sc.turn_to(9);
        assert_eq!(sc.page(), 8);
        sc.turn_to(7);
        sc.turn(3);
        assert_eq!(sc.page(), 8);
        sc.turn(-20);
        assert_eq!(sc.page(), 0);
        // A narrow window shows fewer, and few pages take no scrolling.
        assert!(whole(&paged(480, 480)).len() < 5);
        let fonts = Fonts::new(&WEIGHTS);
        let few = SettingsScreen::paged(UiScale::new(1600, 900), &fonts, "x", sections());
        let t = few.tabs.as_ref().unwrap();
        assert_eq!((t.whole, t.max()), (2, 0.0));
        assert_eq!(t.view.x + 0.5 * t.view.w, 800.0);
    }

    #[test]
    fn the_carousel_scrolls_smoothly_and_rests_on_whole_buttons() {
        let mut sc = paged(1600, 900);
        let view = sc.tabs.as_ref().unwrap().view;
        sc.pointer(Some(centre(view)));
        sc.wheel(-1.0);
        let scroll = |sc: &SettingsScreen| sc.tabs.as_ref().unwrap().scroll;
        let mut last = 0.0;
        for _ in 0..30 {
            sc.update(0.004);
            let now = scroll(&sc);
            assert!(now > last && now - last < 8.0, "{last} {now}");
            last = now;
        }
        settle(&mut sc);
        assert_eq!(scroll(&sc), TAB_PITCH);
        assert_eq!(whole(&sc), [1, 2, 3, 4, 5]);
        // Less than half a button's turn comes back, and it stops at the ends.
        sc.wheel(-0.4);
        settle(&mut sc);
        assert_eq!(scroll(&sc), TAB_PITCH);
        sc.wheel(-50.0);
        settle(&mut sc);
        assert_eq!(whole(&sc), [4, 5, 6, 7, 8]);
        sc.wheel(50.0);
        settle(&mut sc);
        assert_eq!(scroll(&sc), 0.0);
        // It did not turn the page, nor does the wheel off it scroll it.
        assert_eq!(sc.page(), 0);
        sc.pointer(Some(centre(sc.area)));
        sc.wheel(-1.0);
        settle(&mut sc);
        assert_eq!(scroll(&sc), 0.0);
    }

    #[test]
    fn a_click_on_a_name_turns_to_its_page() {
        let mut sc = paged(1600, 900);
        let button =
            |sc: &SettingsScreen, i: usize| centre(sc.tabs.as_ref().unwrap().rect(i as f32));
        // Row 2 is on the second page: not there yet.
        let (x, y) = centre(sc.row_rect(2));
        assert_eq!(sc.hit(x, y), Some(0));
        let (bx, by) = button(&sc, 1);
        assert_eq!(sc.mouse_down(bx, by), None);
        assert_eq!(sc.mouse_up(bx, by), None);
        assert_eq!(sc.page(), 1);
        assert_eq!(sc.hit(x, y), Some(2));
        // Released off it, nothing.
        let (ox, oy) = button(&sc, 3);
        sc.mouse_down(ox, oy);
        sc.mouse_up(bx, by);
        assert_eq!(sc.page(), 1);
        // What is under the fading ends and beyond is clicked only where it shows.
        let t = sc.tabs.as_ref().unwrap();
        assert_eq!(t.hit(t.view.x + t.view.w + 5.0, by), None);
        assert_eq!(t.hit(t.view.x + t.view.w - 1.0, by), Some(5));
    }

    #[test]
    fn pages_fade_into_each_other_and_the_highlight_glides() {
        let mut sc = paged(1600, 900);
        settle(&mut sc);
        sc.turn_to(1);
        sc.update(0.02);
        let shown = |sc: &SettingsScreen| (sc.pages[0].shown, sc.pages[1].shown);
        // The old one goes first.
        assert!(shown(&sc).0 < 1.0 && shown(&sc).0 > 0.0 && shown(&sc).1 == 0.0);
        let glide = sc.tabs.as_ref().unwrap().glide;
        assert!(glide > 0.0 && glide < 1.0, "{glide}");
        let mut last = (shown(&sc), glide);
        for _ in 0..80 {
            sc.update(0.004);
            let g = sc.tabs.as_ref().unwrap().glide;
            let now = (shown(&sc), g);
            assert!(now.0.0 <= last.0.0 && now.0.1 >= last.0.1 && now.1 >= last.1);
            assert!(now.0.1 - last.0.1 < 0.03 && last.0.0 - now.0.0 < 0.05);
            last = now;
        }
        assert_eq!(shown(&sc), (0.0, 1.0));
        // Turned back half way, both go on from where they are.
        sc.turn_to(0);
        sc.update(0.03);
        let before = shown(&sc);
        sc.turn_to(1);
        sc.update(0.0);
        assert_eq!(shown(&sc), before);
        // Faded pages are drawn fainter, and gone ones not at all.
        let drawn = |sc: &SettingsScreen| {
            let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
            sc.draw(&mut shapes, &mut text, None);
            let cards = shapes.shapes().iter().filter(|s| s.glass);
            // (The carousel's own are whole.)
            let faint = cards.clone().filter(|s| s.clip.opacity < 1.0).count();
            let fading = cards.filter(|s| s.clip.fade_left > 0.0).count();
            (faint, fading)
        };
        assert_eq!(drawn(&sc).0, 1);
        settle(&mut sc);
        assert_eq!(drawn(&sc).0, 0);
        // Five and the one that fades; on the right there is one more only.
        assert_eq!(drawn(&sc).1, 6);
        // Reduced motion: no gliding.
        sc.set_reduce_motion(true);
        sc.turn_to(6);
        sc.update(0.001);
        let t = sc.tabs.as_ref().unwrap();
        assert_eq!((t.glide, t.scroll), (6.0, 4.0 * TAB_PITCH));
    }

    #[test]
    fn the_keyboard_turns_pages_and_stays_on_the_one_that_shows() {
        let mut sc = paged(1600, 900);
        // The two rows, Done, the carousel, and round.
        let mut order = Vec::new();
        for _ in 0..5 {
            sc.key(Key::Next, true);
            order.push(sc.states.focused().unwrap());
        }
        let (done, carousel) = (sc.len(), sc.len() + 1);
        assert_eq!(order, [0, 1, done, carousel, 0]);
        // Left and Right with the carousel focused.
        sc.key(Key::Previous, true);
        assert_eq!(sc.adjust(1), None);
        assert_eq!((sc.page(), sc.states.focused()), (1, Some(carousel)));
        sc.key(Key::Next, true);
        assert_eq!(sc.states.focused(), Some(2), "the second page's row");
        // Turning takes the focus from a row that is gone.
        sc.turn(1);
        assert_eq!(sc.states.focused(), None);
        sc.key(Key::Next, true);
        assert_eq!(sc.states.focused(), Some(done), "an empty page has Done");
        assert_eq!(sc.adjust(1), None);
        // Enter on the carousel does nothing.
        sc.key(Key::Next, true);
        sc.key(Key::Activate, true);
        assert_eq!(sc.key(Key::Activate, false), None);
        // Focusing a setting turns to its page.
        sc.focus(Some(0));
        assert_eq!(sc.page(), 0);
        // A new layout stays on the page.
        sc.turn_to(4);
        sc.layout(UiScale::new(1280, 720), &Fonts::new(&WEIGHTS));
        assert_eq!(sc.page(), 4);
        assert_eq!(whole(&sc), [2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_colour_row_shows_its_swatch_and_is_pressed_for_a_picker() {
        let fonts = Fonts::new(&WEIGHTS);
        let translucent = 0x80FF_AA00;
        let spec = vec![SectionSpec {
            title: String::new(),
            settings: vec![SettingSpec {
                label: "Text Colour".into(),
                detail: String::new(),
                control: ControlSpec::Colour,
                value: translucent,
                tooltip: None,
            }],
        }];
        let frame = Rect {
            x: 100.0,
            y: 100.0,
            w: 680.0,
            h: 400.0,
        };
        let mut s = SettingsScreen::framed(UiScale::new(1600, 900), &fonts, frame, spec);
        // The value is the colour, whole.
        assert_eq!(s.value(0), Some(translucent));
        s.set_value(0, 0xFFFF_FFFF);
        assert_eq!(s.value(0), Some(0xFFFF_FFFF));
        s.set_value(0, translucent);
        // Left and Right change nothing; Enter, and a click on the row, ask for a picker.
        s.focus(Some(0));
        assert_eq!(s.adjust(1), None);
        s.key(Key::Activate, true);
        let pressed = Some(SettingsEvent::Pressed { setting: 0 });
        assert_eq!(s.key(Key::Activate, false), pressed);
        let (x, y) = (frame.x + 30.0, frame.y + 30.0);
        s.pointer(Some((x, y)));
        assert_eq!(s.mouse_down(x, y), None);
        assert_eq!(s.mouse_up(x, y), pressed);
        assert_eq!(s.value(0), Some(translucent));
        // Its swatch at the row's right: a checkerboard (it is not opaque), the colour,
        // an edge.
        s.update(1.0);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        s.draw(&mut shapes, &mut text, None);
        let all = shapes.shapes();
        let fill = super::super::colour_picker::rgba(translucent as u32);
        let at = all.iter().position(|sh| sh.fill == fill).unwrap();
        assert!(matches!(
            all[at - 1].paint,
            Some(super::super::Paint::Checker(..))
        ));
        assert_eq!(all[at + 1].rect, all[at].rect);
        let right = (frame.x + frame.w - PAD) * s.scale.px;
        assert!((all[at].rect[2] - right).abs() < 1e-3);
        assert!(s.cut_off().is_empty());
    }

    #[test]
    fn row_labels_without_detail_are_vertically_centred() {
        use crate::text::GlyphAtlas;
        let fonts = Fonts::new(&WEIGHTS);
        let scale = UiScale::new(1600, 900);
        let steps: Vec<String> = (0..5).map(|k| format!("{k}")).collect();
        let spec = vec![SectionSpec {
            title: String::new(),
            settings: vec![
                SettingSpec {
                    label: "AA".into(),
                    detail: String::new(),
                    control: ControlSpec::Switch,
                    value: 0,
                    tooltip: None,
                },
                SettingSpec {
                    label: "AA".into(),
                    detail: "With detail".into(),
                    control: ControlSpec::Switch,
                    value: 0,
                    tooltip: None,
                },
                SettingSpec {
                    label: "AA".into(),
                    detail: String::new(),
                    control: ControlSpec::Slider(steps.clone()),
                    value: 2,
                    tooltip: None,
                },
                SettingSpec {
                    label: "AA".into(),
                    detail: "Slider detail".into(),
                    control: ControlSpec::Slider(steps),
                    value: 2,
                    tooltip: None,
                },
            ],
        }];
        let mut atlas = GlyphAtlas::new(512);
        let sample = Text::new(&fonts, "AA", &scale, 17.0, Weight::SEMIBOLD, 0.0);
        let keys: Vec<_> = sample.line.glyphs.iter().map(|g| g.key()).collect();
        assert!(atlas.add_many(&fonts, &keys));

        // Helper: draw one row's label alone to get its exact glyph Y top (`rect[1]`)
        // at a given baseline in UI units.
        let glyph_top_for_baseline = |baseline_y: f32| -> f32 {
            let mut tl = TextList::new();
            sample.draw_at(&mut tl, &atlas, &scale, 0.0, baseline_y, WHITE_TEXT);
            tl.quads()[0].rect[1]
        };
        let label_top_in_row = |sc: &SettingsScreen, row_idx: usize| -> f32 {
            let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
            sc.draw(&mut shapes, &mut text, Some(&atlas));
            let r = sc.row_rect(row_idx);
            let y0 = r.y * sc.scale.px;
            let y1 = (r.y + r.h) * sc.scale.px;
            let x_expected = (r.x + PAD) * sc.scale.px;
            text.quads()
                .iter()
                .find(|q| {
                    q.color == WHITE_TEXT
                        && q.rect[1] >= y0 - 1.0
                        && q.rect[3] <= y1 + 1.0
                        && (q.rect[0] - x_expected).abs() < 4.0
                })
                .expect("row label glyph")
                .rect[1]
        };

        // Normal (wide) mode: unstacked rows centre in the full row when detail is empty,
        // and stay at r.y + 30.0 when detail is present.
        let frame = Rect {
            x: 100.0,
            y: 100.0,
            w: 620.0,
            h: 500.0,
        };
        let sc = SettingsScreen::framed(scale, &fonts, frame, spec.clone());
        let r0 = sc.row_rect(0);
        let r1 = sc.row_rect(1);
        let r2 = sc.row_rect(2);
        let r3 = sc.row_rect(3);
        let cap_ui = sample.cap / scale.px;
        let want_centred =
            |box_y: f32, box_h: f32| glyph_top_for_baseline(box_y + 0.5 * box_h + 0.5 * cap_ui);
        assert!((label_top_in_row(&sc, 0) - want_centred(r0.y, r0.h)).abs() < 1e-3);
        assert!((label_top_in_row(&sc, 1) - glyph_top_for_baseline(r1.y + 30.0)).abs() < 1e-3);
        assert!((label_top_in_row(&sc, 2) - want_centred(r2.y, r2.h)).abs() < 1e-3);
        assert!((label_top_in_row(&sc, 3) - glyph_top_for_baseline(r3.y + 30.0)).abs() < 1e-3);
        // Centred single-line label sits lower than a two-line row's top-aligned label.
        assert!(
            label_top_in_row(&sc, 0) - r0.y * scale.px > label_top_in_row(&sc, 1) - r1.y * scale.px
        );

        // Narrow mode: switch (unstacked) centres in full row; slider (stacked) centres
        // in the label band above its control band; rows with detail stay at r.y + 30.0.
        let narrow_frame = Rect {
            x: 100.0,
            y: 100.0,
            w: 320.0,
            h: 600.0,
        };
        let mut sc_narrow = SettingsScreen::framed(scale, &fonts, narrow_frame, spec);
        sc_narrow.set_narrow(true, &fonts);
        assert!(!sc_narrow.rows[0].stacked && sc_narrow.rows[2].stacked);
        let nr0 = sc_narrow.row_rect(0);
        let nr1 = sc_narrow.row_rect(1);
        let nr2 = sc_narrow.row_rect(2);
        let nr3 = sc_narrow.row_rect(3);
        let band2_h = sc_narrow.band(2, nr2).y - nr2.y;
        assert!((band2_h - (nr2.h - BAND_BOTTOM - BAND_H)).abs() < 1e-3);
        assert!((label_top_in_row(&sc_narrow, 0) - want_centred(nr0.y, nr0.h)).abs() < 1e-3);
        assert!(
            (label_top_in_row(&sc_narrow, 1) - glyph_top_for_baseline(nr1.y + 30.0)).abs() < 1e-3
        );
        assert!((label_top_in_row(&sc_narrow, 2) - want_centred(nr2.y, band2_h)).abs() < 1e-3);
        assert!(
            (label_top_in_row(&sc_narrow, 3) - glyph_top_for_baseline(nr3.y + 30.0)).abs() < 1e-3
        );
    }

    #[test]
    fn hover_tooltip_shows_impact_badge_and_hides_on_leave() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut atlas = GlyphAtlas::new(512);
        let scale = UiScale::new(1280, 720);
        let sections = vec![SectionSpec {
            title: "Video".into(),
            settings: vec![
                SettingSpec {
                    label: "Render Distance".into(),
                    detail: "How far around you the world is drawn".into(),
                    control: ControlSpec::Slider(vec!["8".into(), "12".into(), "16".into()]),
                    value: 1,
                    tooltip: Some(SettingTooltip {
                        impact: Impact::High,
                        text: "Draws exponentially more terrain chunks and uses more VRAM.".into(),
                    }),
                },
                SettingSpec {
                    label: "Plain Row".into(),
                    detail: String::new(),
                    control: ControlSpec::Switch,
                    value: 0,
                    tooltip: None,
                },
            ],
        }];
        let mut sc = SettingsScreen::new(scale, &fonts, "Video Settings", sections);
        let tip = sc.rows[0].tooltip.as_ref().expect("tooltip built");
        let keys: Vec<_> = tip
            .badge
            .line
            .glyphs
            .iter()
            .chain(tip.lines.iter().flat_map(|l| l.line.glyphs.iter()))
            .map(|g| g.key())
            .collect();
        assert!(atlas.add_many(&fonts, &keys));
        let r0 = sc.row_rect(0);
        let r1 = sc.row_rect(1);

        let count_draw = |sc: &SettingsScreen| {
            let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
            sc.draw(&mut shapes, &mut text, Some(&atlas));
            (shapes.shapes().len(), text.quads().len())
        };
        let (base_shapes, base_glyphs) = count_draw(&sc);

        // Hover over row 0: tooltip waits for TIP_DELAY, then fades in and emits card + badge + text.
        sc.pointer(Some((r0.x + 20.0, r0.y + 0.5 * r0.h)));
        sc.update(0.02);
        assert_eq!(sc.tip_alpha, 0.0);
        sc.update(0.20);
        assert!(sc.tip_alpha > 0.9, "alpha={}", sc.tip_alpha);
        let (tip_shapes, tip_glyphs) = count_draw(&sc);
        assert!(tip_shapes > base_shapes, "expected tooltip shapes");
        assert!(tip_glyphs > base_glyphs, "expected tooltip glyphs");

        // It stands under the pointer to its right, opaque, and follows it.
        let card = |sc: &SettingsScreen| {
            let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
            sc.draw(&mut shapes, &mut text, Some(&atlas));
            let px = sc.scale.px;
            let fill = shapes.shapes().iter().find(|s| s.fill == TIP_FILL);
            fill.expect("an opaque card").rect.map(|v| v / px)
        };
        for dx in [20.0, 60.0] {
            let (px, py) = (r0.x + dx, r0.y + 0.5 * r0.h);
            sc.pointer(Some((px, py)));
            sc.update(0.02);
            let [x, y, ..] = card(&sc);
            assert!((x - px - TIP_BESIDE).abs() < 0.1 && (y - py - TIP_UNDER).abs() < 0.1);
        }
        // Near the right edge it is left of the pointer, near the bottom over it, and
        // on the screen wherever the pointer is.
        let (w, h) = (sc.scale.width, sc.scale.height);
        let near = sc.tooltip_place((w - 30.0, 100.0), 200.0, 80.0);
        assert_eq!(
            (near.x, near.y),
            (w - 30.0 - TIP_BESIDE - 200.0, 100.0 + TIP_UNDER)
        );
        let low = sc.tooltip_place((100.0, h - 30.0), 200.0, 80.0);
        assert_eq!(
            (low.x, low.y),
            (100.0 + TIP_BESIDE, h - 30.0 - TIP_OVER - 80.0)
        );

        // Moving to a row without a tooltip fades it back out.
        sc.pointer(Some((r1.x + 20.0, r1.y + 0.5 * r1.h)));
        sc.update(0.20);
        assert_eq!(sc.tip_alpha, 0.0);
        assert_eq!(sc.tip_row, None);
    }
}
