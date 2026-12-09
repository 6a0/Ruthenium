//! The HUD editor's panel: glass at one side of the window, over the editor, on the side
//! away from what is selected (it changes sides as the selection changes, fading out of
//! one and into the other, never in the middle of a drag), and faded while modules are
//! dragged so that nothing under it is hidden.
//!
//! With nothing selected it lists every module, on and off, under a search field.
//! Typing there (after a click in it, or Ctrl+F) keeps the modules whose name, id,
//! category or settings have the words; the client says which ([`HudPanel::set_found`]).
//! Each row has the module's symbol, name and switch; a click elsewhere on a row selects
//! the module, and so does Enter, for the row lit (the first found, or the one the arrows
//! moved to). Under the list are the editor's grid's switch and size.
//!
//! With one module selected it shows that module: its symbol and name over the rows
//! Ruthenium Options shows for it (its Show switch, then its settings), laid out for a
//! narrow panel ([`SettingsScreen::set_narrow`]). A colour's swatch opens a
//! [`ColourPicker`] beside the panel, in the half of the window away from the module;
//! words are set on a form, as in Ruthenium Options ([`HudPanelEvent::Pressed`]). With
//! several selected it says how many, with buttons that line them up and spread them out,
//! each a flat slab with a picture drawn here of what it does, and its name under the
//! row while the pointer is on it.
//!
//! The button in its corner hides it, and the tab it leaves at the window's edge shows
//! it again. The panel keeps its layout, motion and the search; the client keeps the
//! profile and applies each [`HudPanelEvent`].

use super::colour_picker::{ColourPicker, Part, PickerEvent, PickerKey, remember};
use super::hub::HubKey;
use super::settings::{ACCENT, CONFLICT_TEXT, KNOB, TRACK_OFF, smooth};
use super::symbol::Symbol;
use super::{
    ButtonStates, ControlSpec, Ease, FAINT, Key, Rect, SOFT, SectionSpec, SettingSpec,
    SettingsEvent, SettingsScreen, ShapeList, Text, UiScale, WHITE_TEXT, draw_focus_ring, mix,
    px_rect,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

/// The sizes the grid's lines can be apart, in GUI units.
pub const GRID_SIZES: [u32; 4] = [4, 8, 16, 32];

/// The Grid and Grid Size rows shown in the HUD editor panel and Ruthenium Options'
/// Settings tab (`grid_size`: place in [`GRID_SIZES`]).
pub fn grid_setting_specs(grid: bool, grid_size: usize) -> [SettingSpec; 2] {
    [
        SettingSpec {
            label: "Grid".into(),
            detail: "Drags snap to its lines (G)".into(),
            control: ControlSpec::Switch,
            value: usize::from(grid),
        },
        SettingSpec {
            label: "Grid Size".into(),
            detail: "In GUI pixels".into(),
            control: ControlSpec::Choice(GRID_SIZES.iter().map(u32::to_string).collect()),
            value: grid_size.min(GRID_SIZES.len() - 1),
        },
    ]
}

/// A module as the panel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelModule {
    pub name: String,
    pub symbol: Symbol,
    pub category: String,
    /// What it shows: the Show row's line.
    pub about: String,
    pub enabled: bool,
    /// Why it does not show on this server, if it does not.
    pub note: Option<String>,
    pub settings: Vec<SettingSpec>,
}

/// What the panel starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudPanelSpec {
    pub modules: Vec<PanelModule>,
    /// The colours a colour picker offers first, by name, and those picked last.
    pub colour_presets: Vec<(String, u32)>,
    pub recent_colours: Vec<u32>,
    pub grid: bool,
    /// How far apart the grid's lines are, by the place in [`GRID_SIZES`].
    pub grid_size: usize,
}

/// What a group's buttons do: line the modules up by their left edges, their middles
/// across, their right edges, their tops, their middles down or their bottoms; spread
/// them out across or down with equal gaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrange {
    Left,
    Centre,
    Right,
    Top,
    Middle,
    Bottom,
    Across,
    Down,
}

impl Arrange {
    pub const ALL: [Arrange; 8] = [
        Arrange::Left,
        Arrange::Centre,
        Arrange::Right,
        Arrange::Top,
        Arrange::Middle,
        Arrange::Bottom,
        Arrange::Across,
        Arrange::Down,
    ];

    /// What it does, in words: under the buttons while the pointer is on it.
    pub fn name(self) -> &'static str {
        match self {
            Arrange::Left => "Align left edges",
            Arrange::Centre => "Align centres across",
            Arrange::Right => "Align right edges",
            Arrange::Top => "Align top edges",
            Arrange::Middle => "Align middles down",
            Arrange::Bottom => "Align bottom edges",
            Arrange::Across => "Spread out across, equal gaps",
            Arrange::Down => "Spread out down, equal gaps",
        }
    }

    fn spreads(self) -> bool {
        matches!(self, Arrange::Across | Arrange::Down)
    }
}

/// What the player did on the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudPanelEvent {
    /// The search's words changed: [`HudPanel::set_found`] is to say what they find.
    Search,
    /// Select this module (a row of the list, or Enter in the search).
    Select(usize),
    /// Back to the list: nothing selected.
    Back,
    /// A module's switch.
    Enabled {
        module: usize,
        on: bool,
    },
    /// A module's setting now has `value`.
    Setting {
        module: usize,
        setting: usize,
        value: usize,
    },
    /// A module's setting that is words: a form is to set them.
    Pressed {
        module: usize,
        setting: usize,
    },
    /// A group's button.
    Arrange(Arrange),
    /// The grid's switch, and its size by the place in [`GRID_SIZES`].
    Grid(bool),
    GridSize(usize),
    /// The panel was shown (`true`) or hidden.
    Shown(bool),
    /// A colour picker closed on a colour other than the one it opened with.
    ColourUsed(u32),
    /// Something of the panel's own was pressed (a button's click).
    Turned,
}

/// Which side of the window the panel stands at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// What the panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    List,
    Module(usize),
    /// So many modules, and whether they can be spread out (three or more).
    Group(usize, bool),
}

/// What the button went down on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Search,
    /// A row of the list (its place among those found), or its switch.
    Row(usize),
    Switch(usize),
    Button(usize),
}

const PANEL_W: f32 = 400.0;
/// Between the panel and the window's edges.
const MARGIN: f32 = 16.0;
const PAD: f32 = 16.0;
const RADIUS: f32 = 22.0;
const HEADER_H: f32 = 60.0;
/// The round buttons of the header (hide, back).
const ROUND: f32 = 32.0;
const TITLE_SYMBOL: f32 = 32.0;
const FIELD_H: f32 = 38.0;
const FIELD_PAD: f32 = 14.0;
const CARET_W: f32 = 2.0;
/// The longest search.
const QUERY_MAX: usize = 40;
const ROW_H: f32 = 44.0;
const ROW_SYMBOL: f32 = 26.0;
const SWITCH_W: f32 = 38.0;
const SWITCH_H: f32 = 22.0;
const KNOB_INSET: f32 = 3.0;
/// Around a row's switch, a click is still the switch's.
const SWITCH_GRAB: f32 = 6.0;
/// The rows of a module, and the grid's, stand this far into the panel.
const ROWS_INSET: f32 = 8.0;
const GAP: f32 = 10.0;
/// The tab at the window's edge that shows a hidden panel.
const TAB_W: f32 = 28.0;
const TAB_H: f32 = 64.0;
/// Where the tab stands along the edge when nothing blocks it, and the gap it keeps from
/// modules when it moves clear of them.
const TAB_TOP: f32 = MARGIN + 8.0;
const TAB_GAP: f32 = 6.0;
/// A group's buttons and the line under each row of them.
const ARRANGE_H: f32 = 46.0;
const ARRANGE_GAP: f32 = 6.0;
const ARRANGE_CORNER: f32 = 8.0;
const ICON: f32 = 20.0;
const CAPTION_H: f32 = 30.0;
const HEADING_H: f32 = 30.0;
const LINE: f32 = 22.0;
/// How fast the panel comes and goes.
const SHOW_TAU: f32 = 0.05;
/// How much of the panel shows while modules are dragged, and how fast it fades.
const DRAG_SHOWN: f32 = 0.2;
const FADE_TAU: f32 = 0.06;
const WHEEL_STEP: f32 = 64.0;
const SCROLL_TAU: f32 = 0.07;
const FADE: f32 = 20.0;
const KNOB_TAU: f32 = 0.06;

const PANEL_TINT: [f32; 4] = [0.04, 0.05, 0.10, 0.72];
const FIELD_TINT: [f32; 4] = [0.6, 0.66, 0.85, 0.10];
const FIELD_LIT: [f32; 4] = [0.7, 0.76, 0.95, 0.16];
const ROW_HOVER: [f32; 4] = [0.92, 0.94, 1.0, 0.07];
const ROUND_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.05];
const ROUND_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.16];
/// Group arrange buttons: flat on the panel's dark glass (never glass-on-glass, which
/// would sample the unveiled sky behind the panel again).
const ARRANGE_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.08];
const ARRANGE_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.16];
const ARRANGE_DISABLED: [f32; 4] = [0.85, 0.88, 1.0, 0.03];
const ARRANGE_EDGE: [f32; 4] = [0.85, 0.88, 1.0, 0.12];
const ARRANGE_EDGE_LIT: [f32; 4] = [0.90, 0.93, 1.0, 0.24];
const ARRANGE_EDGE_DISABLED: [f32; 4] = [0.85, 0.88, 1.0, 0.05];
/// How much of a symbol shows while its module is off.
const SYMBOL_OFF: f32 = 0.55;

/// The panel's buttons, as its [`ButtonStates`] counts them: hide, back, the tab, then
/// a group's eight.
const HIDE: usize = 0;
const BACK: usize = 1;
const TAB: usize = 2;
const ARRANGE: usize = 3;

/// A module's row in the list.
#[derive(Debug, Clone)]
struct ListRow {
    name: Text,
    category: Text,
    /// Where its switch's knob is, from off (0) to on (1).
    knob: Ease,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct HudPanel {
    scale: UiScale,
    spec: HudPanelSpec,
    view: View,
    side: Side,
    /// The side it is to stand at: it goes there once it has faded out of the other.
    wanted: Side,
    /// Where what is selected stands (UI units): a colour picker keeps away from it.
    focus: Option<(f32, f32)>,
    hidden: bool,
    /// How much of it shows, from 0 to 1 (it fades out to hide or change sides).
    shown: Ease,
    /// How much of it a drag of modules leaves showing.
    fade: Ease,
    still: bool,
    states: ButtonStates,
    title: Text,
    /// The line under a module's name: what keeps it hidden (`true`), else its category.
    subtitle: Option<(Text, bool)>,
    /// `‹` and `›`.
    chevrons: [Text; 2],
    /// Where the hidden panel's tab stands along its edge (UI units), and the module
    /// boxes it avoids covering.
    tab_y: f32,
    tab_avoid: Vec<Rect>,
    query: String,
    query_text: Text,
    hint: Text,
    nothing: Text,
    /// The search field has the focus: typing goes there.
    searching: bool,
    /// The modules the search finds, in the order they are listed.
    found: Vec<usize>,
    /// The row (among those found) Enter selects.
    lit: usize,
    rows: Vec<ListRow>,
    scroll: f32,
    scroll_target: f32,
    hover: Option<Press>,
    pressed: Option<Press>,
    /// The grid's switch and size, under the list.
    grid_rows: SettingsScreen,
    /// The selected module's rows (its Show switch first), and the colour picker over
    /// one of them.
    detail: Option<SettingsScreen>,
    picker: Option<(usize, ColourPicker)>,
    /// The module's rows have the keys (Enter on a module selected in the editor).
    rows_keys: bool,
    /// Each module's rows that show only while another of its settings has some values
    /// ([`Self::set_module_conditions`]).
    module_conditions: Vec<Vec<super::settings::RowWhen>>,
    headings: [Text; 2],
    captions: Vec<Text>,
    /// Under a group's rows while the pointer is on none of their buttons: what they
    /// do, and why they cannot spread out.
    rests: [Text; 3],
    tips: Vec<Text>,
    pointer: Option<(f32, f32)>,
}

const TIPS: [&str; 3] = [
    "Drag any of them to move them all",
    "Scroll to resize them, R puts them back",
    "Right-click shows or hides them",
];

impl HudPanel {
    /// A panel with `spec`'s modules, listed (`hidden`: only its tab shows).
    pub fn new(scale: UiScale, fonts: &Fonts, spec: HudPanelSpec, hidden: bool) -> HudPanel {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let grid_rows =
            SettingsScreen::framed(scale, fonts, Self::NO_RECT, Self::grid_specs(&spec));
        let mut panel = HudPanel {
            scale,
            view: View::List,
            side: Side::Right,
            wanted: Side::Right,
            focus: None,
            hidden,
            shown: Ease::default(),
            fade: Ease { value: 1.0 },
            still: false,
            states: ButtonStates::new(ARRANGE + Arrange::ALL.len()),
            title: blank(),
            subtitle: None,
            chevrons: [blank(), blank()],
            tab_y: TAB_TOP,
            tab_avoid: Vec::new(),
            query: String::new(),
            query_text: blank(),
            hint: blank(),
            nothing: blank(),
            searching: false,
            found: (0..spec.modules.len()).collect(),
            lit: 0,
            rows: Vec::new(),
            scroll: 0.0,
            scroll_target: 0.0,
            hover: None,
            pressed: None,
            grid_rows,
            detail: None,
            picker: None,
            rows_keys: false,
            module_conditions: Vec::new(),
            headings: [blank(), blank()],
            captions: Vec::new(),
            rests: [blank(), blank(), blank()],
            tips: Vec::new(),
            pointer: None,
            spec,
        };
        panel.grid_rows.set_narrow(true, fonts);
        for r in &mut panel.rows {
            r.knob.value = 0.0;
        }
        panel.layout(scale, fonts);
        for (row, module) in panel.rows.iter_mut().zip(&panel.spec.modules) {
            row.knob.value = f32::from(u8::from(module.enabled));
        }
        panel.enable();
        panel
    }

    const NO_RECT: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };

    fn grid_specs(spec: &HudPanelSpec) -> Vec<SectionSpec> {
        vec![SectionSpec {
            title: String::new(),
            settings: grid_setting_specs(spec.grid, spec.grid_size).into(),
        }]
    }

    /// Lays it out for `scale`, keeping what it shows, the search and the scrolling.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let s = &scale;
        let small = |t: &str, size: f32, weight: Weight| Text::new(fonts, t, s, size, weight, 0.0);
        self.chevrons = ["\u{2039}", "\u{203a}"]
            .map(|c| Text::new(fonts, c, s, 22.0, Weight::SEMIBOLD, 0.0).ink_centred(fonts));
        self.hint = small("Search modules", 15.0, Weight::MEDIUM);
        self.nothing = small("No module has that", 15.0, Weight::MEDIUM);
        self.query_text = small(&self.query, 15.0, Weight::MEDIUM);
        self.rows = self
            .spec
            .modules
            .iter()
            .zip(
                self.rows
                    .iter()
                    .map(|r| r.knob)
                    .chain(std::iter::repeat(Ease::default())),
            )
            .map(|(m, knob)| ListRow {
                name: Text::new(fonts, &m.name, s, 15.0, Weight::SEMIBOLD, 0.0),
                category: small(&m.category, 12.5, Weight::MEDIUM),
                knob,
            })
            .collect();
        self.headings = ["Align", "Spread out"]
            .map(|t| Text::new(fonts, &t.to_uppercase(), s, 12.0, Weight::EXTRABOLD, 0.08));
        self.captions = Arrange::ALL
            .iter()
            .map(|a| small(a.name(), 13.5, Weight::MEDIUM))
            .collect();
        self.rests = [
            "Lines them up on the box round them",
            "Equal gaps between them",
            "Three or more to spread out",
        ]
        .map(|t| small(t, 13.5, Weight::MEDIUM));
        self.tips = TIPS
            .iter()
            .map(|t| small(t, 13.5, Weight::REGULAR))
            .collect();
        self.name_view(fonts);
        self.frame_rows(fonts);
        self.place_tab();
    }

    /// The title and the line under it for what shows.
    fn name_view(&mut self, fonts: &Fonts) {
        let s = &self.scale;
        let title = |t: &str| Text::new(fonts, t, s, 19.0, Weight::SEMIBOLD, 0.0);
        self.subtitle = None;
        self.title = match self.view {
            View::List => title("Modules"),
            View::Group(n, _) => title(&format!("{n} Modules")),
            View::Module(m) => {
                let module = &self.spec.modules[m];
                let line = |t: &str| Text::new(fonts, t, s, 13.0, Weight::MEDIUM, 0.0);
                self.subtitle = Some(match &module.note {
                    Some(note) => (line(note), true),
                    None => (line(&module.category), false),
                });
                title(&module.name)
            }
        };
    }

    /// Puts the rows of a module, the grid's and a colour picker where the panel is now.
    fn frame_rows(&mut self, fonts: &Fonts) {
        let scale = self.scale;
        let r = self.rect();
        let inner = |y: f32, h: f32| Rect {
            x: r.x + ROWS_INSET,
            y,
            w: (r.w - 2.0 * ROWS_INSET).max(1.0),
            h: h.max(1.0),
        };
        self.grid_rows.set_frame(inner(0.0, 1.0));
        self.grid_rows.layout(scale, fonts);
        let h = self.grid_rows.content_height();
        self.grid_rows
            .set_frame(inner(r.y + r.h - ROWS_INSET - h, h));
        self.grid_rows.layout(scale, fonts);
        let body = self.body();
        if let Some(d) = &mut self.detail {
            d.set_frame(inner(body.y, body.h));
            d.layout(scale, fonts);
        }
        let area = self.picker_area();
        if let (View::Module(m), Some((row, picker))) = (self.view, &mut self.picker) {
            let label = &self.spec.modules[m].settings[*row - 1].label;
            picker.layout(scale, fonts, area, label, &self.spec.colour_presets);
        }
    }

    /// Where it stands, whole (UI units).
    pub fn rect(&self) -> Rect {
        let s = &self.scale;
        let w = PANEL_W.min(s.width - 2.0 * MARGIN).max(1.0);
        Rect {
            x: match self.side {
                Side::Left => MARGIN,
                Side::Right => s.width - MARGIN - w,
            },
            y: MARGIN,
            w,
            h: (s.height - 2.0 * MARGIN).max(HEADER_H),
        }
    }

    /// Under the header.
    fn body(&self) -> Rect {
        let r = self.rect();
        Rect {
            y: r.y + HEADER_H,
            h: (r.h - HEADER_H - ROWS_INSET).max(1.0),
            ..r
        }
    }

    /// The header's button that hides the panel.
    pub fn hide_rect(&self) -> Rect {
        let r = self.rect();
        Rect {
            x: r.x + r.w - PAD - ROUND,
            y: r.y + 0.5 * (HEADER_H - ROUND),
            w: ROUND,
            h: ROUND,
        }
    }

    /// The header's way back to the list, over a module.
    pub fn back_rect(&self) -> Rect {
        Rect {
            x: self.rect().x + PAD,
            ..self.hide_rect()
        }
    }

    /// The tab at the window's edge that shows the panel again (its part on the window).
    pub fn tab_rect(&self) -> Rect {
        let s = &self.scale;
        Rect {
            x: match self.side {
                Side::Left => 0.0,
                Side::Right => s.width - TAB_W,
            },
            y: self.tab_y,
            w: TAB_W,
            h: TAB_H,
        }
    }

    /// Keeps the hidden panel's tab clear of `boxes` (modules' rectangles, in UI units)
    /// along its edge.
    pub fn set_tab_avoid(&mut self, boxes: &[Rect]) {
        if self.tab_avoid.as_slice() != boxes {
            self.tab_avoid.clear();
            self.tab_avoid.extend_from_slice(boxes);
            self.place_tab();
        }
    }

    /// Picks `self.tab_y` along the current edge: keeps [`TAB_TOP`] when clear, else the
    /// highest clear spot within the window's margins (with [`TAB_GAP`] breathing room
    /// when one fits, else tight, else minimum overlap).
    fn place_tab(&mut self) {
        let s = &self.scale;
        let max_screen = (s.height - TAB_H).max(0.0);
        let y_lo = MARGIN.min(max_screen);
        let y_hi = (s.height - MARGIN - TAB_H).clamp(y_lo, max_screen);
        let default_y = TAB_TOP.clamp(y_lo, y_hi);
        let tab_x = match self.side {
            Side::Left => 0.0,
            Side::Right => s.width - TAB_W,
        };
        let blocks: Vec<(f32, f32)> = self
            .tab_avoid
            .iter()
            .filter(|r| r.w > 0.0 && r.h > 0.0 && r.x < tab_x + TAB_W && r.x + r.w > tab_x)
            .map(|r| (r.y, r.y + r.h))
            .collect();
        if blocks.is_empty() {
            self.tab_y = default_y;
            return;
        }
        let overlap = |y: f32, pad: f32| -> f32 {
            let (t0, t1) = (y, y + TAB_H);
            blocks
                .iter()
                .map(|&(a, b)| (t1.min(b + pad) - t0.max(a - pad)).max(0.0))
                .sum()
        };
        if overlap(default_y, TAB_GAP) <= 1e-3 {
            self.tab_y = default_y;
            return;
        }
        let mut padded = Vec::with_capacity(blocks.len() * 2 + 3);
        padded.push(y_lo);
        padded.push(default_y);
        padded.push(y_hi);
        for &(a, b) in &blocks {
            padded.push((b + TAB_GAP).clamp(y_lo, y_hi));
            padded.push((a - TAB_GAP - TAB_H).clamp(y_lo, y_hi));
        }
        padded.sort_by(f32::total_cmp);
        if let Some(&y) = padded.iter().find(|&&y| overlap(y, TAB_GAP) <= 1e-3) {
            self.tab_y = y;
            return;
        }
        if overlap(default_y, 0.0) <= 1e-3 {
            self.tab_y = default_y;
            return;
        }
        let mut candidates = Vec::with_capacity(blocks.len() * 4 + 3);
        candidates.push(y_lo);
        candidates.push(default_y);
        candidates.push(y_hi);
        for &(a, b) in &blocks {
            for c in [a - TAB_H, a, b - TAB_H, b] {
                candidates.push(c.clamp(y_lo, y_hi));
            }
        }
        candidates.sort_by(f32::total_cmp);
        let mut best_y = default_y;
        let mut best_ov = overlap(default_y, 0.0);
        for y in candidates {
            let ov = overlap(y, 0.0);
            if ov + 1e-4 < best_ov {
                best_ov = ov;
                best_y = y;
            }
        }
        self.tab_y = best_y;
    }

    pub fn search_rect(&self) -> Rect {
        let (r, body) = (self.rect(), self.body());
        Rect {
            x: r.x + PAD,
            y: body.y,
            w: (r.w - 2.0 * PAD).max(1.0),
            h: FIELD_H,
        }
    }

    /// Where the list's rows show, between the search and the grid.
    fn list_area(&self) -> Rect {
        let (r, field) = (self.rect(), self.search_rect());
        let top = field.y + field.h + GAP;
        let grid = self.grid_rows.content_height();
        let bottom = r.y + r.h - ROWS_INSET - grid - GAP;
        Rect {
            x: r.x + ROWS_INSET,
            y: top,
            w: (r.w - 2.0 * ROWS_INSET).max(1.0),
            h: (bottom - top).max(1.0),
        }
    }

    /// The row of the `k`-th module found, where it shows now.
    pub fn row_rect(&self, k: usize) -> Rect {
        let list = self.list_area();
        Rect {
            y: list.y + k as f32 * ROW_H - self.scroll,
            h: ROW_H,
            ..list
        }
    }

    /// That row's switch.
    pub fn row_switch_rect(&self, k: usize) -> Rect {
        let r = self.row_rect(k);
        Rect {
            x: r.x + r.w - 12.0 - SWITCH_W,
            y: r.y + 0.5 * (ROW_H - SWITCH_H),
            w: SWITCH_W,
            h: SWITCH_H,
        }
    }

    /// A group's button.
    pub fn arrange_rect(&self, a: Arrange) -> Rect {
        let (r, body) = (self.rect(), self.body());
        let i = Arrange::ALL.iter().position(|&b| b == a).unwrap_or(0);
        let (row, place, per) = if a.spreads() {
            (1.0, i - 6, 2.0)
        } else {
            (0.0, i, 6.0)
        };
        let w = (r.w - 2.0 * PAD - (per - 1.0) * ARRANGE_GAP) / per;
        Rect {
            x: r.x + PAD + place as f32 * (w + ARRANGE_GAP),
            y: body.y + HEADING_H + row * (ARRANGE_H + CAPTION_H + HEADING_H),
            w,
            h: ARRANGE_H,
        }
    }

    /// Whether the room beside the panel is wide enough for a colour picker without
    /// overlapping the panel or squeezing the picker's swatches past its card.
    fn picker_fits_beside(&self) -> bool {
        let (s, r) = (&self.scale, self.rect());
        let beside = match self.side {
            Side::Left => s.width - MARGIN - (r.x + r.w + MARGIN),
            Side::Right => (r.x - MARGIN) - MARGIN,
        };
        beside >= ColourPicker::WIDTH
    }

    /// Where a colour picker stands: beside the panel when the window is wide enough,
    /// else across the window (with the panel put away underneath it), in the half of
    /// the window (top or bottom) away from what is selected and kept inside the margins.
    fn picker_area(&self) -> Rect {
        let (s, r) = (&self.scale, self.rect());
        let (x0, x1) = if self.picker_fits_beside() {
            match self.side {
                Side::Left => (r.x + r.w + MARGIN, s.width - MARGIN),
                Side::Right => (MARGIN, r.x - MARGIN),
            }
        } else {
            (MARGIN, s.width - MARGIN)
        };
        let half = 0.5 * s.height;
        let low = self.focus.is_some_and(|(_, y)| y < half);
        let h = ColourPicker::HEIGHT;
        let (y0, y1) = if low {
            let top = half.min((s.height - MARGIN - h).max(MARGIN));
            let bottom = (s.height - MARGIN).max(top + 1.0);
            (top, bottom)
        } else {
            let top = MARGIN.min((s.height - h).max(0.0));
            let bottom = half.max((top + h).min(s.height - MARGIN));
            (top, bottom.max(top + 1.0))
        };
        Rect {
            x: x0,
            y: y0,
            w: (x1 - x0).max(1.0),
            h: (y1 - y0).max(1.0),
        }
    }

    pub fn side(&self) -> Side {
        self.side
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Hides the panel (only its tab shows) or shows it.
    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden {
            self.searching = false;
            self.picker = None;
        }
        self.hidden = hidden;
        self.enable();
    }

    /// What is selected stands about `at` (UI units), or nothing is: the panel goes to
    /// the side away from it, and a colour picker to the half away from it.
    pub fn follow(&mut self, at: Option<(f32, f32)>) {
        self.focus = at;
        if let Some((x, _)) = at {
            self.wanted = if x < 0.5 * self.scale.width {
                Side::Right
            } else {
                Side::Left
            };
        }
    }

    /// What takes the pointer: the hide button while it shows, the way back over a
    /// module, the tab while hidden, a group's buttons (spreading out only with three
    /// or more).
    fn enable(&mut self) {
        let shown = !self.hidden;
        self.states.set_enabled(HIDE, shown);
        self.states
            .set_enabled(BACK, shown && matches!(self.view, View::Module(_)));
        self.states.set_enabled(TAB, self.hidden);
        for (i, a) in Arrange::ALL.iter().enumerate() {
            let on = match self.view {
                View::Group(_, spread) => shown && (spread || !a.spreads()),
                _ => false,
            };
            self.states.set_enabled(ARRANGE + i, on);
        }
    }

    /// Shows the list of every module.
    pub fn show_list(&mut self, fonts: &Fonts) {
        self.rows_keys = false;
        self.view = View::List;
        self.detail = None;
        self.picker = None;
        self.name_view(fonts);
        self.enable();
    }

    /// Rows of a module's that show only while another of its settings has some values:
    /// `conditions[m]` for module `m`, counted by its settings (Show not among them).
    pub fn set_module_conditions(&mut self, conditions: Vec<Vec<super::settings::RowWhen>>) {
        self.module_conditions = conditions;
        if let (Some(c), Some(d)) = (
            self.module().and_then(|m| self.module_conditions.get(m)),
            &mut self.detail,
        ) {
            d.set_conditions(super::settings::RowWhen::shifted(c, 1));
        }
    }

    /// Shows module `m`: its rows, its Show switch first.
    pub fn show_module(&mut self, m: usize, fonts: &Fonts) {
        if m >= self.spec.modules.len() {
            return self.show_list(fonts);
        }
        self.view = View::Module(m);
        self.searching = false;
        self.rows_keys = false;
        self.picker = None;
        let module = &self.spec.modules[m];
        let mut rows = vec![SettingSpec {
            label: "Show".into(),
            detail: module.about.clone(),
            control: ControlSpec::Switch,
            value: usize::from(module.enabled),
        }];
        rows.extend(module.settings.iter().cloned());
        let section = SectionSpec {
            title: String::new(),
            settings: rows,
        };
        let mut screen = SettingsScreen::framed(self.scale, fonts, Self::NO_RECT, vec![section]);
        screen.set_reduce_motion(self.still);
        screen.set_narrow(true, fonts);
        if let Some(c) = self.module_conditions.get(m) {
            screen.set_conditions(super::settings::RowWhen::shifted(c, 1));
        }
        self.detail = Some(screen);
        self.name_view(fonts);
        self.frame_rows(fonts);
        self.enable();
    }

    /// Shows how many modules are selected, and the buttons that line them up and (with
    /// `spread`: three or more) spread them out.
    pub fn show_group(&mut self, count: usize, spread: bool, fonts: &Fonts) {
        self.view = View::Group(count, spread);
        self.searching = false;
        self.rows_keys = false;
        self.detail = None;
        self.picker = None;
        self.name_view(fonts);
        self.enable();
    }

    /// The module that shows, if one does.
    pub fn module(&self) -> Option<usize> {
        match self.view {
            View::Module(m) => Some(m),
            _ => None,
        }
    }

    /// Module `m` is as `module` says now (it changed elsewhere: undone, turned off by
    /// the right button): its row and, while it shows, its rows follow.
    pub fn sync_module(&mut self, m: usize, module: PanelModule, fonts: &Fonts) {
        let Some(known) = self.spec.modules.get_mut(m) else {
            return;
        };
        if *known == module {
            return;
        }
        *known = module;
        let module = &self.spec.modules[m];
        if self.view != View::Module(m) {
            return;
        }
        if let Some(d) = &mut self.detail {
            d.set_value(0, usize::from(module.enabled));
            for (k, setting) in module.settings.iter().enumerate() {
                if matches!(setting.control, ControlSpec::Button { .. }) {
                    d.set_spec(k + 1, setting, fonts);
                } else {
                    d.set_value(k + 1, setting.value);
                }
            }
        }
        // (A colour picker open on a colour that changed shows the change.)
        let area = self.picker_area();
        if let Some((row, picker)) = &mut self.picker
            && let Some(setting) = module.settings.get(*row - 1)
            && picker.colour() != setting.value as u32
        {
            *picker = ColourPicker::new(
                self.scale,
                fonts,
                &setting.label,
                setting.value as u32,
                &self.spec.colour_presets,
                &self.spec.recent_colours,
                area,
            );
            picker.set_reduce_motion(self.still);
        }
    }

    /// Module `m` is on or off now: its switch follows.
    pub fn set_enabled(&mut self, m: usize, on: bool) {
        let Some(module) = self.spec.modules.get_mut(m) else {
            return;
        };
        if module.enabled == on {
            return;
        }
        module.enabled = on;
        if self.view == View::Module(m)
            && let Some(d) = &mut self.detail
        {
            d.set_value(0, usize::from(on));
        }
    }

    /// The grid is on or off, its lines so far apart (by the place in [`GRID_SIZES`]).
    pub fn set_grid(&mut self, on: bool, size: usize) {
        self.spec.grid = on;
        self.spec.grid_size = size;
        self.grid_rows.set_value(0, usize::from(on));
        self.grid_rows.set_value(1, size);
    }

    /// The colours picked last, newest first.
    pub fn set_recent_colours(&mut self, recent: &[u32]) {
        self.spec.recent_colours = recent.to_vec();
    }

    /// The search as typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// What the search finds, in the order to list them.
    pub fn set_found(&mut self, found: Vec<usize>) {
        self.found = found;
        self.found.retain(|&m| m < self.spec.modules.len());
        self.lit = 0;
        self.scroll_target = 0.0;
        self.hover = None;
    }

    pub fn found(&self) -> &[usize] {
        &self.found
    }

    /// Whether the search field has the focus.
    pub fn searching(&self) -> bool {
        self.searching
    }

    /// The search field takes the focus (the list showing, the panel shown).
    pub fn focus_search(&mut self) {
        if self.hidden {
            self.set_hidden(false);
        }
        self.searching = self.view == View::List;
    }

    /// The search field lets go of the focus (a click elsewhere).
    pub fn blur(&mut self) {
        self.searching = false;
        self.unfocus_rows();
    }

    /// The module's rows take the keys, the first one focused (the panel shown); whether
    /// a module's rows show.
    pub fn focus_rows(&mut self) -> bool {
        if !matches!(self.view, View::Module(_)) || self.detail.is_none() {
            return false;
        }
        if self.hidden {
            self.set_hidden(false);
        }
        self.searching = false;
        self.rows_keys = true;
        if let Some(d) = &mut self.detail {
            d.focus(Some(0));
        }
        true
    }

    /// The module's rows let go of the keys.
    fn unfocus_rows(&mut self) {
        if std::mem::take(&mut self.rows_keys)
            && let Some(d) = &mut self.detail
        {
            d.focus(None);
        }
    }

    /// Whether the module's rows have the keys.
    pub fn rows_focused(&self) -> bool {
        self.rows_keys
    }

    /// Whether the keys are the panel's: the search field has the focus, or a colour
    /// picker shows.
    pub fn wants_keys(&self) -> bool {
        self.searching || self.picker.is_some() || self.rows_keys
    }

    /// Whether typed text is wanted (the search, a colour picker's hex field).
    pub fn wants_text(&self) -> bool {
        self.searching || self.picker.as_ref().is_some_and(|p| p.1.wants_text())
    }

    /// Whether `(x, y)` is the panel's: on it, on its tab or on a colour picker.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        if self.picker.is_some() {
            return true;
        }
        if self.hidden {
            return self.tab_rect().contains(x, y);
        }
        self.rect().contains(x, y)
    }

    /// The colour picker that shows, if one does.
    pub fn picker(&self) -> Option<&ColourPicker> {
        self.picker.as_ref().map(|p| &p.1)
    }

    /// The selected module's rows, while they show.
    pub fn rows(&self) -> Option<&SettingsScreen> {
        self.detail.as_ref()
    }

    /// The grid's rows.
    pub fn grid_rows(&self) -> &SettingsScreen {
        &self.grid_rows
    }

    /// Whether a slider, or a colour picker's square or strip, is being dragged.
    pub fn dragging(&self) -> bool {
        self.detail.as_ref().is_some_and(SettingsScreen::dragging)
            || self.picker.as_ref().is_some_and(|p| p.1.dragging())
    }

    /// What is at `(x, y)`.
    fn hit(&self, x: f32, y: f32) -> Option<Press> {
        if self.hidden {
            return self.tab_rect().contains(x, y).then_some(Press::Button(TAB));
        }
        if !self.rect().contains(x, y) {
            return None;
        }
        if self.hide_rect().contains(x, y) {
            return Some(Press::Button(HIDE));
        }
        match self.view {
            View::Module(_) => self
                .back_rect()
                .contains(x, y)
                .then_some(Press::Button(BACK)),
            View::List => {
                if self.search_rect().contains(x, y) {
                    return Some(Press::Search);
                }
                let list = self.list_area();
                if !list.contains(x, y) {
                    return None;
                }
                let k = ((y - list.y + self.scroll) / ROW_H).floor();
                let k = (k >= 0.0)
                    .then_some(k as usize)
                    .filter(|&k| k < self.found.len())?;
                if self.row_switch_rect(k).outset(SWITCH_GRAB).contains(x, y) {
                    Some(Press::Switch(self.found[k]))
                } else {
                    Some(Press::Row(k))
                }
            }
            View::Group(..) => Arrange::ALL
                .iter()
                .enumerate()
                .find(|&(i, a)| {
                    self.states.enabled(ARRANGE + i) && self.arrange_rect(*a).contains(x, y)
                })
                .map(|(i, _)| Press::Button(ARRANGE + i)),
        }
    }

    fn button_of(p: Option<Press>) -> Option<usize> {
        match p {
            Some(Press::Button(i)) => Some(i),
            _ => None,
        }
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`); a slider or a colour
    /// picker's mark being dragged follows it.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> Option<HudPanelEvent> {
        self.pointer = at;
        if let Some((_, picker)) = &mut self.picker {
            self.states.hover(None);
            self.hover = None;
            let e = picker.pointer(at)?;
            return self.picker_event(e);
        }
        self.hover = at.and_then(|(x, y)| self.hit(x, y));
        self.states.hover(Self::button_of(self.hover));
        match self.view {
            View::Module(m) if !self.hidden => {
                let e = self.detail.as_mut()?.pointer(at)?;
                self.rows_event(m, e, None)
            }
            View::List if !self.hidden => {
                let e = self.grid_rows.pointer(at)?;
                Self::grid_event(&mut self.spec, e)
            }
            _ => None,
        }
    }

    /// The left button went down at `(x, y)`, on the panel ([`Self::covers`]).
    pub fn mouse_down(&mut self, x: f32, y: f32) -> Option<HudPanelEvent> {
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.mouse_down(x, y)?;
            return self.picker_event(e);
        }
        let hit = self.hit(x, y);
        self.pressed = hit;
        self.states.mouse_down(Self::button_of(hit));
        if hit == Some(Press::Search) {
            self.searching = true;
        }
        match self.view {
            View::Module(m) if !self.hidden => {
                let e = self.detail.as_mut()?.mouse_down(x, y)?;
                self.rows_event(m, e, None)
            }
            View::List if !self.hidden => {
                let e = self.grid_rows.mouse_down(x, y)?;
                Self::grid_event(&mut self.spec, e)
            }
            _ => None,
        }
    }

    /// The left button went up at `(x, y)`.
    pub fn mouse_up(&mut self, x: f32, y: f32, fonts: &Fonts) -> Option<HudPanelEvent> {
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.mouse_up(x, y)?;
            return self.picker_event(e);
        }
        let hit = self.hit(x, y);
        let pressed = self.pressed.take();
        if let Some(i) = self.states.mouse_up(Self::button_of(hit)) {
            return self.act(i);
        }
        match (pressed, hit) {
            (Some(Press::Row(a)), Some(Press::Row(b))) if a == b => {
                let m = *self.found.get(a)?;
                return Some(HudPanelEvent::Select(m));
            }
            (Some(Press::Switch(a)), Some(Press::Switch(b))) if a == b => {
                let on = !self.spec.modules[a].enabled;
                self.spec.modules[a].enabled = on;
                return Some(HudPanelEvent::Enabled { module: a, on });
            }
            _ => {}
        }
        match self.view {
            View::Module(m) if !self.hidden => {
                let e = self.detail.as_mut()?.mouse_up(x, y)?;
                self.rows_event(m, e, Some(fonts))
            }
            View::List if !self.hidden => {
                let e = self.grid_rows.mouse_up(x, y)?;
                Self::grid_event(&mut self.spec, e)
            }
            _ => None,
        }
    }

    /// Button `i` was pressed.
    fn act(&mut self, i: usize) -> Option<HudPanelEvent> {
        match i {
            HIDE => {
                self.set_hidden(true);
                Some(HudPanelEvent::Shown(false))
            }
            TAB => {
                self.set_hidden(false);
                Some(HudPanelEvent::Shown(true))
            }
            BACK => Some(HudPanelEvent::Back),
            _ => Arrange::ALL
                .get(i - ARRANGE)
                .map(|&a| HudPanelEvent::Arrange(a)),
        }
    }

    /// What an event of a module's rows means; a colour's row pressed opens a colour
    /// picker (`fonts`: when the event can do that).
    fn rows_event(
        &mut self,
        m: usize,
        e: SettingsEvent,
        fonts: Option<&Fonts>,
    ) -> Option<HudPanelEvent> {
        match e {
            SettingsEvent::Changed { setting: 0, value } => {
                let on = value != 0;
                self.spec.modules[m].enabled = on;
                Some(HudPanelEvent::Enabled { module: m, on })
            }
            SettingsEvent::Changed { setting, value } => {
                let k = setting - 1;
                self.spec.modules[m].settings.get_mut(k)?.value = value;
                Some(HudPanelEvent::Setting {
                    module: m,
                    setting: k,
                    value,
                })
            }
            SettingsEvent::Pressed { setting } => {
                let k = setting.checked_sub(1)?;
                match self.spec.modules[m].settings.get(k)?.control {
                    ControlSpec::Button { .. } => Some(HudPanelEvent::Pressed {
                        module: m,
                        setting: k,
                    }),
                    ControlSpec::Colour => {
                        self.open_picker(m, setting, fonts?);
                        Some(HudPanelEvent::Turned)
                    }
                    _ => None,
                }
            }
            SettingsEvent::Reset { .. } | SettingsEvent::Done => None,
        }
    }

    /// What an event of the grid's rows means.
    fn grid_event(spec: &mut HudPanelSpec, e: SettingsEvent) -> Option<HudPanelEvent> {
        match e {
            SettingsEvent::Changed { setting: 0, value } => {
                spec.grid = value != 0;
                Some(HudPanelEvent::Grid(spec.grid))
            }
            SettingsEvent::Changed { setting: 1, value } => {
                spec.grid_size = value;
                Some(HudPanelEvent::GridSize(value))
            }
            _ => None,
        }
    }

    /// Opens a colour picker for row `row` of module `m`'s (its switch is row 0).
    fn open_picker(&mut self, m: usize, row: usize, fonts: &Fonts) {
        let Some(setting) = row
            .checked_sub(1)
            .and_then(|k| self.spec.modules[m].settings.get(k))
        else {
            return;
        };
        let mut picker = ColourPicker::new(
            self.scale,
            fonts,
            &setting.label,
            setting.value as u32,
            &self.spec.colour_presets,
            &self.spec.recent_colours,
            self.picker_area(),
        );
        picker.set_reduce_motion(self.still);
        picker.set_focus(Part::Square, false);
        if let Some(d) = &mut self.detail {
            d.cancel();
            d.pointer(None);
        }
        self.picker = Some((row, picker));
    }

    /// Closes the colour picker, if one shows: [`HudPanelEvent::ColourUsed`] when the
    /// colour changed, the colours picked last having it first.
    pub fn close_picker(&mut self) -> Option<HudPanelEvent> {
        let (row, picker) = self.picker.take()?;
        if let Some(d) = &mut self.detail {
            d.states.set_focus(Some(row), picker.focus().1);
        }
        let colour = picker.colour();
        if colour == picker.original() {
            return Some(HudPanelEvent::Turned);
        }
        remember(&mut self.spec.recent_colours, colour);
        Some(HudPanelEvent::ColourUsed(colour))
    }

    /// What the colour picker's event means.
    fn picker_event(&mut self, e: PickerEvent) -> Option<HudPanelEvent> {
        match e {
            PickerEvent::Close => self.close_picker(),
            PickerEvent::Changed(colour) => {
                let (row, View::Module(m)) = (self.picker.as_ref()?.0, self.view) else {
                    return None;
                };
                let setting = row - 1;
                self.spec.modules[m].settings.get_mut(setting)?.value = colour as usize;
                if let Some(d) = &mut self.detail {
                    d.set_value(row, colour as usize);
                }
                Some(HudPanelEvent::Setting {
                    module: m,
                    setting,
                    value: colour as usize,
                })
            }
        }
    }

    /// The wheel turned `notches` (positive scrolls up) over the panel.
    pub fn wheel(&mut self, notches: f32) {
        if self.picker.is_some() || self.hidden {
            return;
        }
        match self.view {
            View::Module(_) => {
                if let Some(d) = &mut self.detail {
                    d.wheel(notches);
                }
            }
            View::List => {
                self.scroll_target -= notches * WHEEL_STEP;
                self.clamp_scroll();
            }
            View::Group(..) => {}
        }
    }

    fn max_scroll(&self) -> f32 {
        (self.found.len() as f32 * ROW_H - self.list_area().h).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_target = self.scroll_target.clamp(0.0, self.max_scroll());
    }

    /// Scrolls so that the `k`-th row found shows whole.
    fn reveal(&mut self, k: usize) {
        let (top, h) = (k as f32 * ROW_H, self.list_area().h);
        if top < self.scroll_target {
            self.scroll_target = top;
        } else if top + ROW_H > self.scroll_target + h {
            self.scroll_target = top + ROW_H - h;
        }
        self.clamp_scroll();
    }

    /// A key went down or up, while the keys are the panel's ([`Self::wants_keys`]): a
    /// colour picker's, else the search's (`HubKey::Back` is Escape, `Erase` Backspace).
    pub fn key(&mut self, key: HubKey, down: bool, fonts: &Fonts) -> Option<HudPanelEvent> {
        if let Some((_, picker)) = &mut self.picker {
            let key = match key {
                HubKey::Next => PickerKey::Next,
                HubKey::Previous => PickerKey::Previous,
                HubKey::Left => PickerKey::Left,
                HubKey::Right => PickerKey::Right,
                HubKey::Up => PickerKey::Up,
                HubKey::Down => PickerKey::Down,
                HubKey::Activate => PickerKey::Activate,
                HubKey::Back => PickerKey::Back,
                HubKey::Erase => PickerKey::Erase,
                HubKey::Delete => PickerKey::Delete,
                HubKey::Home => PickerKey::Home,
                HubKey::End => PickerKey::End,
                HubKey::TabLeft | HubKey::TabRight => return None,
            };
            let e = picker.key(key, down)?;
            return self.picker_event(e);
        }
        if self.rows_keys {
            let View::Module(m) = self.view else {
                self.rows_keys = false;
                return None;
            };
            if key == HubKey::Back {
                if down {
                    self.unfocus_rows();
                }
                return None;
            }
            let rows = self.detail.as_mut()?;
            let e = match key {
                HubKey::Next | HubKey::Down => rows.key(Key::Next, down),
                HubKey::Previous | HubKey::Up => rows.key(Key::Previous, down),
                HubKey::Left if down => rows.adjust(-1),
                HubKey::Right if down => rows.adjust(1),
                HubKey::Activate => rows.key(Key::Activate, down),
                _ => None,
            }?;
            return self.rows_event(m, e, Some(fonts));
        }
        if !self.searching || !down {
            return None;
        }
        match key {
            HubKey::Back => self.searching = false,
            HubKey::Erase | HubKey::Delete => {
                let erased = if key == HubKey::Erase {
                    self.query.pop().is_some()
                } else {
                    !std::mem::take(&mut self.query).is_empty()
                };
                if erased {
                    self.query_text =
                        Text::new(fonts, &self.query, &self.scale, 15.0, Weight::MEDIUM, 0.0);
                    return Some(HudPanelEvent::Search);
                }
            }
            HubKey::Down | HubKey::Up => {
                let last = self.found.len().saturating_sub(1);
                self.lit = if key == HubKey::Down {
                    (self.lit + 1).min(last)
                } else {
                    self.lit.saturating_sub(1)
                };
                self.reveal(self.lit);
            }
            HubKey::Activate => {
                let m = *self.found.get(self.lit)?;
                self.searching = false;
                return Some(HudPanelEvent::Select(m));
            }
            _ => {}
        }
        None
    }

    /// Typed text: into a colour picker's hex field, or the search while it has the focus.
    pub fn text(&mut self, text: &str, fonts: &Fonts) -> Option<HudPanelEvent> {
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.text(text)?;
            return self.picker_event(e);
        }
        if !self.searching {
            return None;
        }
        let kept: String = text.chars().filter(|c| !c.is_control()).collect();
        let room = QUERY_MAX.saturating_sub(self.query.chars().count());
        if kept.is_empty() || room == 0 {
            return None;
        }
        self.query.extend(kept.chars().take(room));
        self.query_text = Text::new(fonts, &self.query, &self.scale, 15.0, Weight::MEDIUM, 0.0);
        Some(HudPanelEvent::Search)
    }

    /// Drops a press or a drag (the window lost focus).
    pub fn cancel(&mut self) {
        self.states.cancel();
        self.pressed = None;
        self.grid_rows.cancel();
        if let Some(d) = &mut self.detail {
            d.cancel();
        }
        if let Some((_, p)) = &mut self.picker {
            p.cancel();
        }
    }

    /// Reduced motion: knobs and scrolling jump; fades stay.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.still = on;
        self.states.set_reduce_motion(on);
        self.grid_rows.set_reduce_motion(on);
        if let Some(d) = &mut self.detail {
            d.set_reduce_motion(on);
        }
        if let Some((_, p)) = &mut self.picker {
            p.set_reduce_motion(on);
        }
    }

    /// Advances its motion by `dt` seconds; `busy`: modules are being dragged (or
    /// selected with a marquee), and it fades nearly away.
    pub fn update(&mut self, dt: f32, busy: bool, fonts: &Fonts) {
        let dt = dt.max(0.0);
        let away = self.hidden || self.wanted != self.side;
        self.shown
            .step(if away { 0.0 } else { 1.0 }, dt, SHOW_TAU, SHOW_TAU);
        if self.shown.value == 0.0 && self.wanted != self.side {
            self.side = self.wanted;
            self.picker = None;
            self.frame_rows(fonts);
            self.place_tab();
            self.clamp_scroll();
        }
        let faded = if busy { DRAG_SHOWN } else { 1.0 };
        self.fade.step(faded, dt, FADE_TAU, FADE_TAU);
        let k = 1.0 - (-dt / SCROLL_TAU).exp();
        self.scroll += (self.scroll_target - self.scroll) * k;
        if self.still || (self.scroll - self.scroll_target).abs() < 0.05 {
            self.scroll = self.scroll_target;
        }
        for (row, module) in self.rows.iter_mut().zip(&self.spec.modules) {
            let on = f32::from(u8::from(module.enabled));
            if self.still {
                row.knob.value = on;
            } else {
                row.knob.step(on, dt, KNOB_TAU, KNOB_TAU);
            }
        }
        self.states.update(dt);
        self.grid_rows.update(dt);
        if let Some(d) = &mut self.detail {
            d.update(dt);
        }
        if let Some((_, p)) = &mut self.picker {
            p.update(dt);
        }
    }

    /// Adds its shapes and, once they are on the GPU, its text (`atlas`) and the
    /// modules' symbols (a [`super::SymbolSheet`]'s texture).
    pub fn draw(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        symbols: Option<u32>,
    ) {
        let from_text = text.quads().len();
        let s = &self.scale;
        let shown = smooth(self.shown.value);
        if self.hidden && self.wanted == self.side {
            self.draw_tab(shapes, text, atlas, 1.0 - shown);
        }
        // (On a narrow window the colour picker stands across the window instead of
        // beside the panel: the panel is put away underneath it so its card edges never
        // show beside or behind the picker's.)
        let show_panel = shown > 0.0 && (self.picker.is_none() || self.picker_fits_beside());
        if show_panel {
            let k = shown * self.fade.value;
            let at = (shapes.shapes().len(), text.quads().len());
            self.draw_panel(shapes, text, atlas, symbols);
            shapes.fade_from(at.0, k);
            text.fade_from(at.1, k);
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
        if let Some((_, picker)) = &self.picker {
            let p = picker.panel();
            let cover = [p.x, p.y, p.x + p.w, p.y + p.h].map(|v| v * s.px);
            text.colour_cover(from_text, 1.0, cover);
            let at = (shapes.shapes().len(), text.quads().len());
            picker.draw(shapes, text, atlas);
            shapes.fade_from(at.0, shown);
            text.fade_from(at.1, shown);
        }
    }

    /// The tab at the window's edge, `k` of it.
    fn draw_tab(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        k: f32,
    ) {
        if k <= 0.0 {
            return;
        }
        let s = &self.scale;
        let at = (shapes.shapes().len(), text.quads().len());
        let look = self.states.look(TAB);
        // (Its rounded end shows; the other runs off the window.)
        let r = self.tab_rect();
        let glass = Rect {
            x: match self.side {
                Side::Left => r.x - RADIUS,
                Side::Right => r.x,
            },
            w: r.w + RADIUS,
            ..r
        };
        shapes.glass_rect(
            s,
            glass,
            14.0,
            mix(PANEL_TINT, ROUND_HOVER, look.hover),
            0.6,
        );
        draw_focus_ring(shapes, s, r, 14.0, look.focus);
        if let Some(atlas) = atlas {
            // It points the way the panel comes in.
            let c = &self.chevrons[usize::from(self.side == Side::Left)];
            c.centred(text, atlas, s, r, mix(SOFT, WHITE_TEXT, look.hover));
        }
        shapes.fade_from(at.0, k);
        text.fade_from(at.1, k);
    }

    fn draw_panel(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        symbols: Option<u32>,
    ) {
        let s = &self.scale;
        let r = self.rect();
        shapes.glass_rect(s, r, RADIUS, PANEL_TINT, 0.6);
        // The header: the way back over a module, its symbol, the title, the hide button.
        let round = |shapes: &mut ShapeList, text: &mut TextList, i: usize, at: Rect, c: &Text| {
            let look = self.states.look(i);
            shapes.rounded(s, at, 0.5 * at.h, mix(ROUND_TINT, ROUND_HOVER, look.hover));
            draw_focus_ring(shapes, s, at, 0.5 * at.h, look.focus);
            if let Some(atlas) = atlas {
                c.centred(text, atlas, s, at, mix(SOFT, WHITE_TEXT, look.hover));
            }
        };
        let hide = self.hide_rect();
        // (The hide button points the way the panel goes.)
        let out = &self.chevrons[usize::from(self.side == Side::Right)];
        round(shapes, text, HIDE, hide, out);
        let mut x = r.x + PAD;
        if let View::Module(m) = self.view {
            let back = self.back_rect();
            round(shapes, text, BACK, back, &self.chevrons[0]);
            x = back.x + back.w + 12.0;
            if let Some(symbols) = symbols {
                let at = Rect {
                    x,
                    y: r.y + 0.5 * (HEADER_H - TITLE_SYMBOL),
                    w: TITLE_SYMBOL,
                    h: TITLE_SYMBOL,
                };
                let alpha = if self.spec.modules[m].enabled {
                    1.0
                } else {
                    SYMBOL_OFF
                };
                shapes.image_part(s, at, symbols, self.spec.modules[m].symbol.uv(), alpha);
            }
            x += TITLE_SYMBOL + 10.0;
        }
        if let Some(atlas) = atlas {
            let words = Clip {
                rect: px_rect(
                    s,
                    Rect {
                        x,
                        y: r.y,
                        w: (hide.x - 8.0 - x).max(0.0),
                        h: HEADER_H,
                    },
                ),
                fade_right: FADE * s.px,
                ..Clip::NONE
            };
            text.set_clip(words);
            let mid = r.y + 0.5 * HEADER_H;
            match &self.subtitle {
                Some((line, warn)) => {
                    self.title.left_in(
                        text,
                        atlas,
                        s,
                        Rect {
                            x,
                            y: mid - 20.0,
                            w: 1.0,
                            h: 22.0,
                        },
                        WHITE_TEXT,
                    );
                    let colour = if *warn { CONFLICT_TEXT } else { FAINT };
                    line.left_in(
                        text,
                        atlas,
                        s,
                        Rect {
                            x,
                            y: mid + 2.0,
                            w: 1.0,
                            h: 18.0,
                        },
                        colour,
                    );
                }
                None => self.title.left_in(
                    text,
                    atlas,
                    s,
                    Rect {
                        x,
                        y: mid - 12.0,
                        w: 1.0,
                        h: 24.0,
                    },
                    WHITE_TEXT,
                ),
            }
            text.set_clip(Clip::NONE);
        }
        match self.view {
            View::List => self.draw_list(shapes, text, atlas, symbols),
            View::Module(_) => {
                if let Some(d) = &self.detail {
                    d.draw(shapes, text, atlas);
                }
            }
            View::Group(..) => self.draw_group(shapes, text, atlas),
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
    }

    /// The search, the modules it finds and the grid's rows.
    fn draw_list(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        symbols: Option<u32>,
    ) {
        let s = &self.scale;
        let field = self.search_rect();
        let lit = self.searching || self.hover == Some(Press::Search);
        shapes.rounded(
            s,
            field,
            0.5 * field.h,
            if lit { FIELD_LIT } else { FIELD_TINT },
        );
        if self.searching {
            shapes.ring(s, field, 0.5 * field.h, 1.5, ACCENT);
        }
        let words = Rect {
            x: field.x + FIELD_PAD,
            w: field.w - 2.0 * FIELD_PAD,
            ..field
        };
        // (A long search shows its end, where the caret is.)
        let width = self.query_text.width(s);
        let shift = (width + CARET_W + 2.0 - words.w).max(0.0);
        if let Some(atlas) = atlas {
            text.set_clip(Clip {
                rect: px_rect(s, words),
                fade_left: if shift > 0.0 { FADE * s.px } else { 0.0 },
                ..Clip::NONE
            });
            if self.query.is_empty() {
                self.hint.left_in(text, atlas, s, words, FAINT);
            } else {
                let at = Rect {
                    x: words.x - shift,
                    ..words
                };
                self.query_text.left_in(text, atlas, s, at, WHITE_TEXT);
            }
            text.set_clip(Clip::NONE);
        }
        if self.searching {
            let caret = Rect {
                x: words.x + width - shift + 1.0,
                y: field.y + 0.5 * (field.h - 18.0),
                w: CARET_W,
                h: 18.0,
            };
            shapes.rounded(s, caret, 1.0, WHITE_TEXT);
        }
        // The rows, scrolled, fading out at the list's ends.
        let list = self.list_area();
        let clip = Clip {
            rect: px_rect(s, list),
            fade_top: self.scroll.min(FADE) * s.px,
            fade_bottom: (self.max_scroll() - self.scroll).clamp(0.0, FADE) * s.px,
            ..Clip::NONE
        };
        shapes.set_clip(clip);
        text.set_clip(clip);
        if self.found.is_empty()
            && let Some(atlas) = atlas
        {
            let at = Rect { h: ROW_H, ..list };
            self.nothing.centred(text, atlas, s, at, FAINT);
        }
        for (k, &m) in self.found.iter().enumerate() {
            let row = self.row_rect(k);
            if row.y + row.h < list.y || row.y > list.y + list.h {
                continue;
            }
            let (module, shown) = (&self.spec.modules[m], &self.rows[m]);
            let hovered = matches!(self.hover, Some(Press::Row(h)) if h == k);
            if hovered || (self.searching && k == self.lit) {
                shapes.rounded(s, row, 12.0, ROW_HOVER);
            }
            let icon = Rect {
                x: row.x + 10.0,
                y: row.y + 0.5 * (ROW_H - ROW_SYMBOL),
                w: ROW_SYMBOL,
                h: ROW_SYMBOL,
            };
            if let Some(symbols) = symbols {
                let alpha = if module.enabled { 1.0 } else { SYMBOL_OFF };
                shapes.image_part(s, icon, symbols, module.symbol.uv(), alpha);
            }
            let sw = self.row_switch_rect(k);
            let on = shown.knob.value;
            shapes.rounded(s, sw, 0.5 * sw.h, mix(TRACK_OFF, ACCENT, on));
            let d = sw.h - 2.0 * KNOB_INSET;
            let knob = Rect {
                x: sw.x + KNOB_INSET + on * (sw.w - 2.0 * KNOB_INSET - d),
                y: sw.y + KNOB_INSET,
                w: d,
                h: d,
            };
            shapes.rounded(s, knob, 0.5 * d, KNOB);
            if let Some(atlas) = atlas {
                let x = icon.x + icon.w + 12.0;
                let right = sw.x - 10.0;
                text.set_clip(Clip {
                    rect: [clip.rect[0], clip.rect[1], right * s.px, clip.rect[3]],
                    fade_right: FADE * s.px,
                    ..clip
                });
                let colour = if module.enabled { WHITE_TEXT } else { SOFT };
                let name = Rect {
                    x,
                    y: row.y + 4.0,
                    w: 1.0,
                    h: 20.0,
                };
                shown.name.left_in(text, atlas, s, name, colour);
                let line = Rect {
                    x,
                    y: row.y + 23.0,
                    w: 1.0,
                    h: 16.0,
                };
                shown.category.left_in(text, atlas, s, line, FAINT);
                text.set_clip(clip);
            }
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
        // The grid's rows, under a hairline.
        let g = self.grid_rows.content_height();
        let r = self.rect();
        let line = Rect {
            x: r.x + PAD,
            y: r.y + r.h - ROWS_INSET - g - 0.5 * GAP,
            w: r.w - 2.0 * PAD,
            h: 1.0,
        };
        shapes.rounded(s, line, 0.0, super::settings::HAIRLINE);
        self.grid_rows.draw(shapes, text, atlas);
    }

    /// A group's buttons, each row's caption under it, and what else a group can do.
    fn draw_group(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        let lit = Self::button_of(self.hover).and_then(|i| i.checked_sub(ARRANGE));
        for (i, &a) in Arrange::ALL.iter().enumerate() {
            let r = self.arrange_rect(a);
            let (look, enabled) = (
                self.states.look(ARRANGE + i),
                self.states.enabled(ARRANGE + i),
            );
            let (r, fill, edge) = if enabled {
                let lit = look.hover.max(0.5 * look.focus);
                let mut fill = mix(ARRANGE_TINT, ARRANGE_HOVER, lit);
                fill[3] += 0.08 * look.press;
                (
                    r.scaled(look.size()),
                    fill,
                    mix(ARRANGE_EDGE, ARRANGE_EDGE_LIT, lit),
                )
            } else {
                (r, ARRANGE_DISABLED, ARRANGE_EDGE_DISABLED)
            };
            shapes.rounded(s, r, ARRANGE_CORNER, fill);
            shapes.ring(s, r, ARRANGE_CORNER, 1.0, edge);
            if enabled {
                draw_focus_ring(shapes, s, r, ARRANGE_CORNER, look.focus);
            }
            let colour = if enabled {
                mix(SOFT, WHITE_TEXT, look.hover)
            } else {
                [SOFT[0], SOFT[1], SOFT[2], 0.3]
            };
            draw_arrange_icon(shapes, s, r, a, colour);
        }
        let Some(atlas) = atlas else {
            return;
        };
        let r = self.rect();
        for (row, (first, heading)) in [
            (Arrange::Left, &self.headings[0]),
            (Arrange::Across, &self.headings[1]),
        ]
        .into_iter()
        .enumerate()
        {
            let b = self.arrange_rect(first);
            let at = Rect {
                x: r.x + PAD,
                y: b.y - HEADING_H,
                w: 1.0,
                h: HEADING_H,
            };
            heading.left_in(text, atlas, s, at, FAINT);
            let line = Rect {
                x: r.x + PAD,
                y: b.y + b.h,
                w: 1.0,
                h: CAPTION_H,
            };
            let caption = match lit {
                Some(i) if Arrange::ALL[i].spreads() == (row == 1) => {
                    Some((&self.captions[i], WHITE_TEXT))
                }
                _ => None,
            };
            let (words, colour) = caption.unwrap_or(if row == 0 {
                (&self.rests[0], FAINT)
            } else if self.states.enabled(ARRANGE + 6) {
                (&self.rests[1], FAINT)
            } else {
                (&self.rests[2], FAINT)
            });
            words.left_in(text, atlas, s, line, colour);
        }
        let last = self.arrange_rect(Arrange::Down);
        let mut y = last.y + last.h + CAPTION_H + GAP;
        for tip in &self.tips {
            tip.left_in(
                text,
                atlas,
                s,
                Rect {
                    x: r.x + PAD,
                    y,
                    w: 1.0,
                    h: LINE,
                },
                SOFT,
            );
            y += LINE;
        }
    }
}

/// Draws what a group's button does inside its slab `r`: bars for the modules, and a
/// line for the edge or the middle they line up on, or the gaps they spread out by.
fn draw_arrange_icon(shapes: &mut ShapeList, s: &UiScale, r: Rect, a: Arrange, colour: [f32; 4]) {
    let (cx, cy) = (r.x + 0.5 * r.w, r.y + 0.5 * r.h);
    let (x0, y0) = (cx - 0.5 * ICON, cy - 0.5 * ICON);
    let bar = 4.0;
    let thin = 1.5;
    let mut line = colour;
    line[3] *= 0.6;
    // Two bars, a long one and a short one, across (lined up on a vertical line) or
    // down (on a horizontal one); `at` from 0 (left or top) to 1.
    let bars = |shapes: &mut ShapeList, across: bool, at: f32| {
        for (k, len) in [(0, ICON), (1, 0.6 * ICON)] {
            let lead = 0.2 * ICON + k as f32 * 0.4 * ICON;
            let start = at * (ICON - len);
            let rect = if across {
                Rect {
                    x: x0 + start,
                    y: y0 + lead - 0.5 * bar,
                    w: len,
                    h: bar,
                }
            } else {
                Rect {
                    x: x0 + lead - 0.5 * bar,
                    y: y0 + start,
                    w: bar,
                    h: len,
                }
            };
            shapes.rounded(s, rect, 1.0, colour);
        }
        let edge = at * ICON - at * thin;
        let rect = if across {
            Rect {
                x: x0 + edge,
                y: y0 - 2.0,
                w: thin,
                h: ICON + 4.0,
            }
        } else {
            Rect {
                x: x0 - 2.0,
                y: y0 + edge,
                w: ICON + 4.0,
                h: thin,
            }
        };
        shapes.rounded(s, rect, 0.5 * thin, line);
    };
    match a {
        Arrange::Left => bars(shapes, true, 0.0),
        Arrange::Centre => bars(shapes, true, 0.5),
        Arrange::Right => bars(shapes, true, 1.0),
        Arrange::Top => bars(shapes, false, 0.0),
        Arrange::Middle => bars(shapes, false, 0.5),
        Arrange::Bottom => bars(shapes, false, 1.0),
        Arrange::Across | Arrange::Down => {
            // Three blocks with the same gap between them, and the frame's ends.
            let across = a == Arrange::Across;
            let w = 0.2 * ICON;
            for k in 0..3 {
                let at = 0.1 * ICON + k as f32 * 0.3 * ICON + 0.05 * ICON;
                let long = 0.5 * ICON + if k == 1 { 0.3 * ICON } else { 0.0 };
                let rect = if across {
                    Rect {
                        x: x0 + at,
                        y: cy - 0.5 * long,
                        w,
                        h: long,
                    }
                } else {
                    Rect {
                        x: cx - 0.5 * long,
                        y: y0 + at,
                        w: long,
                        h: w,
                    }
                };
                shapes.rounded(s, rect, 1.0, colour);
            }
            for end in [0.0, ICON - thin] {
                let rect = if across {
                    Rect {
                        x: x0 + end,
                        y: y0,
                        w: thin,
                        h: ICON,
                    }
                } else {
                    Rect {
                        x: x0,
                        y: y0 + end,
                        w: ICON,
                        h: thin,
                    }
                };
                shapes.rounded(s, rect, 0.5 * thin, line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::WEIGHTS;
    use super::*;

    fn setting(label: &str, control: ControlSpec, value: usize) -> SettingSpec {
        SettingSpec {
            label: label.into(),
            detail: "A line about it".into(),
            control,
            value,
        }
    }

    /// Six modules: the first with a slider, a long choice, a colour and words.
    fn spec() -> HudPanelSpec {
        let modules = (0..6)
            .map(|m| PanelModule {
                name: format!("Module {m}"),
                symbol: Symbol::ALL[m % Symbol::ALL.len()],
                category: "Category".into(),
                about: "What it shows".into(),
                enabled: m % 2 == 0,
                note: None,
                settings: if m == 0 {
                    let steps = (0..9).map(|k| format!("{k}0%")).collect();
                    let modes = ["Off", "Small", "Medium", "Large"]
                        .map(String::from)
                        .to_vec();
                    vec![
                        setting("Background Opacity", ControlSpec::Slider(steps), 3),
                        setting("A Rather Long Setting Name", ControlSpec::Choice(modes), 1),
                        setting("Text Colour", ControlSpec::Colour, 0xFFFF_FFFF),
                        setting(
                            "Label",
                            ControlSpec::Button {
                                label: "FPS".into(),
                                enabled: true,
                            },
                            0,
                        ),
                    ]
                } else {
                    vec![setting("Background", ControlSpec::Switch, 0)]
                },
            })
            .collect();
        HudPanelSpec {
            modules,
            colour_presets: vec![("White".into(), 0xFFFF_FFFF), ("Gold".into(), 0xFFFF_AA00)],
            recent_colours: Vec::new(),
            grid: false,
            grid_size: 1,
        }
    }

    fn panel() -> (HudPanel, Fonts) {
        let fonts = Fonts::new(&WEIGHTS);
        let panel = HudPanel::new(UiScale::new(1600, 900), &fonts, spec(), false);
        (panel, fonts)
    }

    fn click(p: &mut HudPanel, fonts: &Fonts, r: Rect) -> Option<HudPanelEvent> {
        let (x, y) = (r.x + 0.5 * r.w, r.y + 0.5 * r.h);
        p.pointer(Some((x, y)));
        let down = p.mouse_down(x, y);
        p.mouse_up(x, y, fonts).or(down)
    }

    fn inside(outer: Rect, r: Rect) -> bool {
        r.x >= outer.x - 1e-3
            && r.y >= outer.y - 1e-3
            && r.x + r.w <= outer.x + outer.w + 1e-3
            && r.y + r.h <= outer.y + outer.h + 1e-3
    }

    #[test]
    fn it_stands_at_the_side_away_from_the_selection_and_changes_sides_once_faded() {
        let (mut p, fonts) = panel();
        let s = UiScale::new(1600, 900);
        let r = p.rect();
        assert_eq!(p.side(), Side::Right);
        assert!((r.x + r.w - (s.width - MARGIN)).abs() < 1e-3 && r.w <= PANEL_W);
        assert!(inside(r, p.search_rect()) && inside(r, p.hide_rect()));
        for k in 0..6 {
            assert!(inside(r, p.row_rect(k)) && inside(p.row_rect(k), p.row_switch_rect(k)));
        }
        // It fades in as the editor opens.
        assert_eq!(p.shown.value, 0.0);
        p.update(1.0, false, &fonts);
        assert_eq!(p.shown.value, 1.0);
        // Something selected on the right: it fades out, then stands on the left.
        p.follow(Some((s.width - 100.0, 100.0)));
        p.update(0.01, false, &fonts);
        assert_eq!(p.side(), Side::Right, "not before it has faded");
        for _ in 0..100 {
            p.update(0.01, false, &fonts);
        }
        assert_eq!((p.side(), p.rect().x), (Side::Left, MARGIN));
        assert!(p.shown.value > 0.99);
        // Nothing selected: it stays where it is.
        p.follow(None);
        p.update(1.0, false, &fonts);
        assert_eq!(p.side(), Side::Left);
        // A drag of modules fades it nearly away.
        p.update(1.0, true, &fonts);
        assert!((p.fade.value - DRAG_SHOWN).abs() < 1e-3);
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        p.draw(&mut shapes, &mut text, None, Some(1));
        assert!(!shapes.shapes().is_empty());
        assert!(
            shapes
                .shapes()
                .iter()
                .all(|s| s.clip.opacity <= DRAG_SHOWN + 1e-3)
        );
    }

    #[test]
    fn the_list_selects_a_module_by_its_row_and_switches_it_by_its_switch() {
        let (mut p, fonts) = panel();
        assert_eq!(p.found(), &[0, 1, 2, 3, 4, 5]);
        let row = p.row_rect(1);
        assert_eq!(click(&mut p, &fonts, row), Some(HudPanelEvent::Select(1)));
        let sw = p.row_switch_rect(1);
        assert_eq!(
            click(&mut p, &fonts, sw),
            Some(HudPanelEvent::Enabled {
                module: 1,
                on: true
            })
        );
        // The knob goes over.
        p.update(1.0, false, &fonts);
        assert_eq!(p.rows[1].knob.value, 1.0);
        // A press on one row let go on another does nothing.
        let (a, b) = (p.row_rect(2), p.row_rect(3));
        p.mouse_down(a.x + 4.0, a.y + 4.0);
        assert_eq!(p.mouse_up(b.x + 4.0, b.y + 4.0, &fonts), None);
        // Under the rows: the grid's switch and size.
        assert!(inside(p.rect(), p.grid_rows().row_rect(1)));
        let g = p.grid_rows().row_rect(0);
        assert_eq!(click(&mut p, &fonts, g), Some(HudPanelEvent::Grid(true)));
        p.set_grid(false, 3);
        assert_eq!(
            (p.grid_rows().value(0), p.grid_rows().value(1)),
            (Some(0), Some(3))
        );
    }

    #[test]
    fn the_search_takes_the_typing_until_escape_and_enter_selects_the_first_found() {
        let (mut p, fonts) = panel();
        // Not focused: typing is not the panel's.
        assert!(!p.wants_keys() && !p.wants_text());
        assert_eq!(p.text("x", &fonts), None);
        let field = p.search_rect();
        assert_eq!(click(&mut p, &fonts, field), None);
        assert!(p.searching() && p.wants_keys() && p.wants_text());
        assert_eq!(p.text("mod 3", &fonts), Some(HudPanelEvent::Search));
        assert_eq!(p.query(), "mod 3");
        p.set_found(vec![3, 9]);
        assert_eq!(p.found(), &[3], "only modules there are");
        assert_eq!(
            p.key(HubKey::Erase, true, &fonts),
            Some(HudPanelEvent::Search)
        );
        assert_eq!(p.query(), "mod ");
        p.set_found(vec![1, 4]);
        // The arrows move the row Enter selects; not past the ends.
        p.key(HubKey::Down, true, &fonts);
        p.key(HubKey::Down, true, &fonts);
        assert_eq!(p.lit, 1);
        assert_eq!(
            p.key(HubKey::Activate, true, &fonts),
            Some(HudPanelEvent::Select(4))
        );
        assert!(!p.searching());
        // Escape leaves the field, keeping the words; the next is the editor's.
        p.focus_search();
        p.set_found(vec![1, 4]);
        assert_eq!(p.key(HubKey::Back, true, &fonts), None);
        assert!(!p.searching() && !p.wants_keys() && p.query() == "mod ");
        // Control characters are left out; long searches stop.
        p.focus_search();
        p.key(HubKey::Delete, true, &fonts);
        p.text("a\u{7f}b\n", &fonts);
        assert_eq!(p.query(), "ab");
        p.text(&"a".repeat(60), &fonts);
        assert_eq!(p.query().chars().count(), QUERY_MAX);
        // Nothing found: Enter selects nothing.
        p.set_found(Vec::new());
        assert_eq!(p.key(HubKey::Activate, true, &fonts), None);
    }

    #[test]
    fn a_module_shows_its_switch_and_settings_narrow_enough_to_read() {
        let (mut p, fonts) = panel();
        p.show_module(0, &fonts);
        assert_eq!(p.module(), Some(0));
        let rows = p.rows().unwrap();
        assert_eq!(rows.len(), 5, "Show, then its four settings");
        assert_eq!(rows.cut_off(), Vec::<&str>::new());
        for i in 0..rows.len() {
            assert!(inside(p.rect(), rows.row_rect(i)), "row {i}");
        }
        // Show, a slider, a choice.
        let show = rows.row_rect(0);
        assert_eq!(
            click(&mut p, &fonts, show),
            Some(HudPanelEvent::Enabled {
                module: 0,
                on: false
            })
        );
        let slider = p.rows().unwrap().row_rect(1);
        let right = Rect {
            x: slider.x + slider.w - PAD - 100.0,
            y: slider.y + slider.h - 26.0,
            w: 1.0,
            h: 1.0,
        };
        match click(&mut p, &fonts, right) {
            Some(HudPanelEvent::Setting {
                module: 0,
                setting: 0,
                value,
            }) => assert!(value > 3),
            e => panic!("{e:?}"),
        }
        // Words: a form sets them.
        let words = p.rows().unwrap().row_rect(4);
        let button = Rect {
            x: words.x + words.w - 60.0,
            w: 1.0,
            ..words
        };
        assert_eq!(
            click(&mut p, &fonts, button),
            Some(HudPanelEvent::Pressed {
                module: 0,
                setting: 3
            })
        );
        // It follows a change made elsewhere (an undo), and goes back to the list.
        let mut m = p.spec.modules[0].clone();
        m.enabled = true;
        m.settings[0].value = 2;
        p.sync_module(0, m, &fonts);
        assert_eq!(p.rows().unwrap().value(0), Some(1));
        assert_eq!(p.rows().unwrap().value(1), Some(2));
        let back = p.back_rect();
        assert_eq!(click(&mut p, &fonts, back), Some(HudPanelEvent::Back));
        p.show_list(&fonts);
        assert_eq!(p.module(), None);
    }

    #[test]
    fn a_colour_opens_a_picker_beside_the_panel_away_from_the_module() {
        let (mut p, fonts) = panel();
        // The module stands at the top left: the panel goes right, the picker under.
        p.follow(Some((200.0, 100.0)));
        p.show_module(0, &fonts);
        let row = p.rows().unwrap().row_rect(3);
        assert_eq!(click(&mut p, &fonts, row), Some(HudPanelEvent::Turned));
        let picker = p.picker().unwrap().panel();
        assert!(
            picker.x + picker.w <= p.rect().x && picker.y >= 450.0,
            "{picker:?}"
        );
        assert!(p.wants_keys() && p.covers(1.0, 1.0));
        // Its keys change the colour (the first shows where the focus is); Escape closes
        // it on the colour used.
        let e = match p.key(HubKey::Down, true, &fonts) {
            None => p.key(HubKey::Down, true, &fonts),
            e => e,
        };
        let Some(HudPanelEvent::Setting {
            module: 0,
            setting: 2,
            value,
        }) = e
        else {
            panic!("{e:?}");
        };
        assert_ne!(value as u32, 0xFFFF_FFFF);
        assert_eq!(p.rows().unwrap().value(3), Some(value));
        let e = p.key(HubKey::Back, true, &fonts);
        assert_eq!(e, Some(HudPanelEvent::ColourUsed(value as u32)));
        assert!(p.picker().is_none() && !p.wants_keys());
        assert_eq!(p.spec.recent_colours, vec![value as u32]);
        // Opened and closed on the same colour: nothing used.
        click(&mut p, &fonts, row);
        assert_eq!(p.close_picker(), Some(HudPanelEvent::Turned));
    }

    #[test]
    fn a_group_lines_up_with_its_buttons_and_spreads_out_with_three() {
        let (mut p, fonts) = panel();
        p.show_group(2, false, &fonts);
        for a in Arrange::ALL {
            assert!(inside(p.rect(), p.arrange_rect(a)), "{a:?}");
        }
        let left = p.arrange_rect(Arrange::Left);
        let right = p.arrange_rect(Arrange::Bottom);
        assert!(left.x + left.w < p.arrange_rect(Arrange::Centre).x && left.y == right.y);
        assert_eq!(
            click(&mut p, &fonts, left),
            Some(HudPanelEvent::Arrange(Arrange::Left))
        );
        // Two cannot spread out.
        let across = p.arrange_rect(Arrange::Across);
        assert_eq!(click(&mut p, &fonts, across), None);
        p.show_group(3, true, &fonts);
        let down = p.arrange_rect(Arrange::Down);
        assert_eq!(
            click(&mut p, &fonts, down),
            Some(HudPanelEvent::Arrange(Arrange::Down))
        );
        let mut shapes = ShapeList::new();
        let mut text = TextList::new();
        p.update(1.0, false, &fonts);
        p.draw(&mut shapes, &mut text, None, None);
        assert!(shapes.shapes().len() > 8 * 3, "slabs and their pictures");
    }

    #[test]
    fn it_hides_to_a_tab_at_the_edge_and_comes_back_from_it() {
        let (mut p, fonts) = panel();
        let hide = p.hide_rect();
        assert_eq!(
            click(&mut p, &fonts, hide),
            Some(HudPanelEvent::Shown(false))
        );
        assert!(p.hidden());
        let tab = p.tab_rect();
        assert!(tab.x + tab.w >= UiScale::new(1600, 900).width - 1e-3);
        // Only the tab is the panel's now; the search cannot take the keys.
        assert!(!p.covers(hide.x + 4.0, hide.y + 4.0) && p.covers(tab.x + 4.0, tab.y + 4.0));
        assert_eq!(p.text("a", &fonts), None);
        assert_eq!(click(&mut p, &fonts, tab), Some(HudPanelEvent::Shown(true)));
        assert!(!p.hidden());
        // Ctrl+F shows it too, focused.
        p.set_hidden(true);
        p.focus_search();
        assert!(!p.hidden() && p.searching());
    }

    #[test]
    fn hidden_tab_avoids_modules_at_the_top_of_its_edge() {
        let (mut p, fonts) = panel();
        let s = UiScale::new(1600, 900);
        p.set_hidden(true);
        let overlaps = |a: Rect, b: Rect| {
            a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
        };
        // Clear edge: stays at the default top spot.
        assert_eq!(p.tab_rect().y, TAB_TOP);
        // Modules on the opposite edge or far down on this edge leave the default spot alone.
        p.set_tab_avoid(&[
            Rect {
                x: 8.0,
                y: 8.0,
                w: 120.0,
                h: 60.0,
            },
            Rect {
                x: s.width - 120.0,
                y: 400.0,
                w: 112.0,
                h: 60.0,
            },
        ]);
        assert_eq!(p.tab_rect().y, TAB_TOP);

        // A module at the top of the right edge: the tab moves clear below it, and hits
        // follow the shifted tab (not the old top spot).
        let top_right = Rect {
            x: s.width - 120.0,
            y: 12.0,
            w: 112.0,
            h: 54.0,
        };
        p.set_tab_avoid(&[top_right]);
        let tab = p.tab_rect();
        assert!(!overlaps(tab, top_right), "{tab:?} vs {top_right:?}");
        assert!(
            tab.y >= top_right.y + top_right.h + TAB_GAP - 1e-3
                && tab.y + tab.h <= s.height - MARGIN + 1e-3,
            "{tab:?}"
        );
        assert!(
            !p.covers(tab.x + 4.0, TAB_TOP + 4.0) && p.covers(tab.x + 4.0, tab.y + 4.0),
            "hit testing tracks the shifted tab"
        );

        // Multiple modules stacked along the right edge:
        // (1) Fits cleanly into a wide gap between two modules.
        let m1 = Rect {
            x: s.width - 100.0,
            y: 12.0,
            w: 92.0,
            h: 48.0,
        };
        let m2 = Rect {
            x: s.width - 100.0,
            y: 150.0,
            w: 92.0,
            h: 50.0,
        };
        p.set_tab_avoid(&[m1, m2]);
        let tab = p.tab_rect();
        assert!(
            !overlaps(tab, m1) && !overlaps(tab, m2),
            "{tab:?} vs {m1:?}, {m2:?}"
        );
        assert!(
            tab.y >= m1.y + m1.h && tab.y + tab.h <= m2.y,
            "sits in the gap between m1 and m2: {tab:?}"
        );

        // (2) Tightly packed top modules: skips below the whole cluster.
        let packed = [
            Rect {
                x: s.width - 100.0,
                y: 10.0,
                w: 92.0,
                h: 40.0,
            },
            Rect {
                x: s.width - 100.0,
                y: 56.0,
                w: 92.0,
                h: 44.0,
            },
            Rect {
                x: s.width - 100.0,
                y: 108.0,
                w: 92.0,
                h: 52.0,
            },
        ];
        p.set_tab_avoid(&packed);
        let tab = p.tab_rect();
        for m in packed {
            assert!(!overlaps(tab, m), "{tab:?} vs {m:?}");
        }
        assert!(tab.y >= 160.0 + TAB_GAP - 1e-3, "{tab:?}");

        // (3) Almost wall-to-wall covered with only a narrow 40-unit gap: picks minimum
        // overlap at that gap rather than staying fully buried at the top.
        let wall = [
            Rect {
                x: s.width - 100.0,
                y: 0.0,
                w: 100.0,
                h: 300.0,
            },
            Rect {
                x: s.width - 100.0,
                y: 340.0,
                w: 100.0,
                h: 560.0,
            },
        ];
        p.set_tab_avoid(&wall);
        let tab = p.tab_rect();
        let ov: f32 = wall
            .iter()
            .map(|m| ((tab.y + tab.h).min(m.y + m.h) - tab.y.max(m.y)).max(0.0))
            .sum();
        assert!((ov - (TAB_H - 40.0)).abs() < 1e-2, "{tab:?} ov={ov}");

        // Switching to the left side recomputes the tab for left-edge modules.
        let top_left = Rect {
            x: 8.0,
            y: 10.0,
            w: 100.0,
            h: 70.0,
        };
        p.set_tab_avoid(&[top_left]);
        assert_eq!(p.tab_rect().y, TAB_TOP, "right edge is clear");
        p.follow(Some((s.width - 100.0, 100.0)));
        for _ in 0..100 {
            p.update(0.01, false, &fonts);
        }
        assert_eq!(p.side(), Side::Left);
        let tab = p.tab_rect();
        assert_eq!(tab.x, 0.0);
        assert!(!overlaps(tab, top_left), "{tab:?} vs {top_left:?}");
        assert!(tab.y >= top_left.y + top_left.h + TAB_GAP - 1e-3, "{tab:?}");
    }

    #[test]
    fn align_and_distribute_buttons_are_flat_and_match_visual_weight() {
        let (mut p, fonts) = panel();
        let s = UiScale::new(1600, 900);
        let same_rect =
            |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-2);
        let inside_px = |outer: [f32; 4], inner: [f32; 4]| {
            inner[0] >= outer[0] - 2.5
                && inner[1] >= outer[1] - 2.5
                && inner[2] <= outer[2] + 2.5
                && inner[3] <= outer[3] + 2.5
        };

        // 3+ modules selected: all 6 align and 2 distribute buttons enabled.
        p.show_group(3, true, &fonts);
        p.update(1.0, false, &fonts);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        p.draw(&mut shapes, &mut text, None, None);
        // Only the panel container itself uses glass; no arrange button punches through it.
        let glass_shapes: Vec<_> = shapes.shapes().iter().filter(|sh| sh.glass).collect();
        assert_eq!(glass_shapes.len(), 1);
        assert!(same_rect(glass_shapes[0].rect, px_rect(&s, p.rect())));

        let button_shapes = |p: &HudPanel, list: &ShapeList, a: Arrange| {
            let target = px_rect(&s, p.arrange_rect(a));
            let bg = list
                .shapes()
                .iter()
                .find(|sh| same_rect(sh.rect, target) && sh.ring == 0.0)
                .unwrap_or_else(|| panic!("missing background for {a:?}"));
            let rim = list
                .shapes()
                .iter()
                .find(|sh| same_rect(sh.rect, target) && sh.ring > 0.0)
                .unwrap_or_else(|| panic!("missing border ring for {a:?}"));
            let icon_max_alpha = list
                .shapes()
                .iter()
                .filter(|sh| {
                    !same_rect(sh.rect, target) && inside_px(target, sh.rect) && sh.ring == 0.0
                })
                .map(|sh| sh.fill[3])
                .fold(0.0_f32, f32::max);
            (*bg, *rim, icon_max_alpha)
        };

        let (align_bg, align_rim, align_icon_a) = button_shapes(&p, &shapes, Arrange::Left);
        for a in Arrange::ALL {
            let (bg, rim, icon_a) = button_shapes(&p, &shapes, a);
            assert!(!bg.glass && !rim.glass, "{a:?} must be flat on the panel");
            assert_eq!(bg.fill, align_bg.fill, "{a:?} fill should match align");
            assert_eq!(rim.fill, align_rim.fill, "{a:?} rim should match align");
            assert!(
                (icon_a - align_icon_a).abs() < 1e-4,
                "{a:?} icon alpha {icon_a} vs {align_icon_a}"
            );
        }

        // 2 modules selected: distribute buttons disabled, strictly dimmer than align and
        // still flat (never glass-on-glass).
        p.show_group(2, false, &fonts);
        p.update(1.0, false, &fonts);
        let (mut shapes2, mut text2) = (ShapeList::new(), TextList::new());
        p.draw(&mut shapes2, &mut text2, None, None);
        assert_eq!(
            shapes2.shapes().iter().filter(|sh| sh.glass).count(),
            1,
            "still only the outer panel is glass"
        );
        let (en_bg, en_rim, en_icon_a) = button_shapes(&p, &shapes2, Arrange::Left);
        for a in [Arrange::Across, Arrange::Down] {
            let (dis_bg, dis_rim, dis_icon_a) = button_shapes(&p, &shapes2, a);
            assert!(!dis_bg.glass && !dis_rim.glass);
            assert!(
                dis_bg.fill[3] < en_bg.fill[3],
                "{a:?} disabled fill alpha {} should be dimmer than enabled {}",
                dis_bg.fill[3],
                en_bg.fill[3]
            );
            assert!(
                dis_rim.fill[3] < en_rim.fill[3],
                "{a:?} disabled rim alpha {} should be dimmer than enabled {}",
                dis_rim.fill[3],
                en_rim.fill[3]
            );
            assert!(
                dis_icon_a < en_icon_a,
                "{a:?} disabled icon alpha {dis_icon_a} should be dimmer than enabled {en_icon_a}"
            );
        }
    }

    #[test]
    fn colour_picker_never_overlaps_panel_edges_or_clips_across_sides_and_window_sizes() {
        let fonts = Fonts::new(&WEIGHTS);
        let mut s_spec = spec();
        // Full 18 presets and 8 recent colours so the rightmost swatch column is exercised.
        s_spec.colour_presets = (0..18)
            .map(|k| {
                (
                    format!("Preset {k}"),
                    0xFF00_0000 | (k as u32 * 0x000D_1107),
                )
            })
            .collect();
        s_spec.recent_colours = (0..8)
            .map(|k| 0xFF00_0000 | (k as u32 * 0x0011_2233))
            .collect();

        let overlaps_px = |a: [f32; 4], b: [f32; 4]| {
            a[0] < b[2] - 0.5 && b[0] < a[2] - 0.5 && a[1] < b[3] - 0.5 && b[1] < a[3] - 0.5
        };

        let cases = [
            (1920, 1080, 1.0),
            (1280, 720, 1.0),
            (1280, 720, 1.3),
            (1024, 768, 1.0),
            (1024, 768, 1.15),
            (1024, 768, 1.3),
            (800, 600, 1.0),
            (800, 600, 1.3),
        ];

        for (pw, ph, factor) in cases {
            let scale = UiScale::sized(pw, ph, factor);
            let window = Rect {
                x: 0.0,
                y: 0.0,
                w: scale.width,
                h: scale.height,
            };
            for side in [Side::Right, Side::Left] {
                for top_focus in [true, false] {
                    let mut p = HudPanel::new(scale, &fonts, s_spec.clone(), false);
                    let fx = match side {
                        // Focus on left pushes panel to Right; focus on right pushes panel to Left.
                        Side::Right => 0.1 * scale.width,
                        Side::Left => 0.9 * scale.width,
                    };
                    let fy = if top_focus {
                        0.15 * scale.height
                    } else {
                        0.85 * scale.height
                    };
                    p.follow(Some((fx, fy)));
                    for _ in 0..100 {
                        p.update(0.02, false, &fonts);
                    }
                    assert_eq!(p.side(), side, "{pw}x{ph}@{factor} {side:?}");
                    p.show_module(0, &fonts);
                    let row = p.rows().unwrap().row_rect(3);
                    assert_eq!(click(&mut p, &fonts, row), Some(HudPanelEvent::Turned));
                    let picker = p.picker().expect("picker open");
                    let pr = picker.panel();

                    // Picker card stays inside the window and keeps every control inside it.
                    assert!(
                        inside(window, pr),
                        "{pw}x{ph}@{factor} {side:?} top={top_focus}: picker {pr:?} outside {window:?}"
                    );
                    assert!(inside(pr, picker.square_rect()));
                    assert!(inside(pr, picker.hue_rect()));
                    assert!(inside(pr, picker.alpha_rect()));
                    assert!(inside(pr, picker.hex_rect()));
                    assert!(inside(pr, picker.done_rect()));
                    for k in 0..2 {
                        assert!(inside(pr, picker.compare_rect(k)));
                    }
                    for k in 0..18 {
                        assert!(
                            inside(pr, picker.preset_rect(k)),
                            "{pw}x{ph}@{factor} {side:?}: preset {k} {:?} outside {pr:?}",
                            picker.preset_rect(k)
                        );
                    }
                    for k in 0..8 {
                        assert!(
                            inside(pr, picker.recent_rect(k)),
                            "{pw}x{ph}@{factor} {side:?}: recent {k} {:?} outside {pr:?}",
                            picker.recent_rect(k)
                        );
                    }

                    // Draw shapes and verify no card-edge overlap between glass cards (and on
                    // narrow windows where the picker would overlap the panel, the panel and
                    // its detail card are put away underneath).
                    let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
                    p.draw(&mut shapes, &mut text, None, None);
                    let glass: Vec<[f32; 4]> = shapes
                        .shapes()
                        .iter()
                        .filter(|sh| sh.glass)
                        .map(|sh| sh.rect)
                        .collect();
                    let picker_px = px_rect(&scale, pr);
                    let panel_px = px_rect(&scale, p.rect());
                    let same_px =
                        |a: [f32; 4], b: [f32; 4]| (0..4).all(|k| (a[k] - b[k]).abs() < 1.0);
                    let inside_px = |outer: [f32; 4], inner: [f32; 4]| {
                        inner[0] >= outer[0] - 4.0
                            && inner[1] >= outer[1] - 4.0
                            && inner[2] <= outer[2] + 4.0
                            && inner[3] <= outer[3] + 4.0
                    };
                    if p.picker_fits_beside() {
                        // Side-by-side: panel glass and picker glass are strictly disjoint,
                        // and every drawn shape belongs cleanly inside one or the other.
                        assert!(glass.iter().any(|&g| same_px(g, panel_px)));
                        assert!(glass.iter().any(|&g| same_px(g, picker_px)));
                        assert!(
                            !overlaps_px(panel_px, picker_px),
                            "{pw}x{ph}@{factor} {side:?}: card overlap {panel_px:?} vs {picker_px:?}"
                        );
                        assert!(
                            shapes
                                .shapes()
                                .iter()
                                .all(|sh| inside_px(panel_px, sh.rect)
                                    || inside_px(picker_px, sh.rect)),
                            "{pw}x{ph}@{factor} {side:?}: shape outside panel and picker"
                        );
                        // At least MARGIN gap between panel and picker cards.
                        let gap = match side {
                            Side::Left => pr.x - (p.rect().x + p.rect().w),
                            Side::Right => p.rect().x - (pr.x + pr.w),
                        };
                        assert!(
                            gap >= MARGIN - 1e-2,
                            "{pw}x{ph}@{factor} {side:?}: gap {gap} < {MARGIN}"
                        );
                    } else {
                        // Narrow window: panel and its settings card are put away under the
                        // picker so no card edges peek beside or behind the picker.
                        assert!(glass.iter().any(|&g| same_px(g, picker_px)));
                        assert!(
                            !glass.iter().any(|&g| same_px(g, panel_px)),
                            "{pw}x{ph}@{factor} {side:?}: panel glass drawn under picker"
                        );
                        assert!(
                            shapes
                                .shapes()
                                .iter()
                                .all(|sh| inside_px(picker_px, sh.rect)),
                            "{pw}x{ph}@{factor} {side:?}: shape outside picker {picker_px:?} (panel {panel_px:?})"
                        );
                    }
                }
            }
        }
    }
}
