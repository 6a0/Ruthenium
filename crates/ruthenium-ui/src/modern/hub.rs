//! Ruthenium Options: a glass window in the middle of the screen, over the veiled world.
//!
//! Its header has the logo, three tabs (Modules, Settings, Info), Edit HUD and Done.
//!
//! **Modules** has a lane for each category, one under the other. A lane is a carousel
//! of its modules, each a glass slab with the module's symbol (see [`Symbol`]) and its
//! switch over its name and how many settings it has. Where a lane has more slabs than fit, the next one
//! shows faded at the end, and two small buttons over the lane (or Shift and the wheel,
//! or a sideways wheel) turn it a windowful on. The wheel scrolls the lanes. A click on
//! a slab's switch turns the module on or off; a click anywhere else on the slab opens
//! its settings in the window, with a way back.
//!
//! **Settings** has what is Ruthenium's own and not a module's; **Info** says what this
//! is. The rows of both, and of a module's settings, are a [`SettingsScreen`]'s.
//!
//! The arrows move over the slabs as they stand (Left and Right along a lane, Up and
//! Down between lanes and up to the header), Tab goes through everything, Enter opens
//! the focused slab; Page Up and Page Down turn the tabs; Escape goes back from a
//! module's settings, and closes the window otherwise.
//!
//! A colour setting's row shows a swatch; pressing it opens a [`ColourPicker`] over the
//! window, which has the keys and the pointer until it closes (Done, Escape, a click
//! outside it), the focus back on the row.

use super::colour_picker::{ColourPicker, Part, PickerEvent, PickerKey, remember};
use super::form::wrap_to;
use super::settings::{ACCENT, CONFLICT_TEXT, HAIRLINE, KNOB, SEGMENT_ON, TRACK_OFF, smooth};
use super::symbol::Symbol;
use super::{
    ButtonLook, ButtonStates, ControlSpec, Ease, FAINT, Key, Rect, SOFT, SectionSpec, SettingSpec,
    SettingsEvent, SettingsScreen, ShapeList, Text, UiScale, WHITE_TEXT, draw_focus_ring, mix,
    px_rect,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};

const WINDOW_W: f32 = 1000.0;
/// (Three lanes show whole, and the top of a fourth.)
const WINDOW_H: f32 = 700.0;
/// Between the window and the screen's edges, at least.
const MARGIN: f32 = 24.0;
const WINDOW_RADIUS: f32 = 26.0;
const PAD: f32 = 28.0;
const HEADER_H: f32 = 76.0;
const LOGO: f32 = 44.0;
const TAB_W: f32 = 112.0;
const TAB_H: f32 = 40.0;
const TAB_GAP: f32 = 4.0;
const BUTTON_H: f32 = 40.0;
const EDIT_W: f32 = 112.0;
const DONE_W: f32 = 88.0;
/// The corners of slabs and of the window's buttons: a slab's, not a pill's.
const CORNER: f32 = 8.0;

const SLAB_W: f32 = 204.0;
const SLAB_H: f32 = 132.0;
const SLAB_GAP: f32 = 14.0;
const PITCH: f32 = SLAB_W + SLAB_GAP;
const SLAB_PAD: f32 = 16.0;
/// A slab's symbol, at its upper left; its name's and its last line's tops.
const SYMBOL: f32 = 56.0;
const SLAB_TOP: f32 = 13.0;
const NAME_Y: f32 = 74.0;
const HINT_Y: f32 = 99.0;
/// How much of a symbol shows while its module is off and the pointer elsewhere.
const SYMBOL_OFF: f32 = 0.55;
/// A lane's title, over its slabs; from a lane to the next; over the first lane and
/// under the last.
const LANE_TITLE_H: f32 = 40.0;
const LANE_GAP: f32 = 14.0;
const LIST_TOP: f32 = 6.0;
const LIST_BOTTOM: f32 = 24.0;
const CHEVRON: f32 = 28.0;
const SWITCH_W: f32 = 44.0;
const SWITCH_H: f32 = 26.0;
const KNOB_INSET: f32 = 3.0;
/// Around a slab's switch, a click is still the switch's.
const SWITCH_GRAB: f32 = 8.0;

/// A module's settings: the rows' width, and the bar over them with the way back.
const ROWS_W: f32 = 680.0;
const BAR_H: f32 = 60.0;
const BACK_W: f32 = 116.0;
const BACK_H: f32 = 36.0;

const WHEEL_STEP: f32 = 64.0;
const SCROLL_TAU: f32 = 0.07;
const LANE_TAU: f32 = 0.09;
const GLIDE_TAU: f32 = 0.065;
const SLIDE_TAU: f32 = 0.08;
/// Seconds a tab's or a module's page takes to come.
const PAGE_IN: f32 = 0.14;
/// How far the lanes fade at the list's top and bottom, and a lane at an end with more.
const FADE: f32 = 28.0;
const SIDE_FADE: f32 = 64.0;

/// Darker than the menus' cards: the window is read against the world, veiled as it is.
const WINDOW_TINT: [f32; 4] = [0.05, 0.06, 0.12, 0.46];
const SLAB_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.045];
const SLAB_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.13];
/// A slab whose module is on.
const SLAB_ON: [f32; 4] = [0.50, 0.66, 1.0, 0.13];
const SLAB_ON_HOVER: [f32; 4] = [0.56, 0.72, 1.0, 0.22];
const LABEL_DISABLED: [f32; 4] = [0.85, 0.87, 1.0, 0.25];
/// Over the window while a colour picker shows.
const PICKER_VEIL: [f32; 4] = [0.02, 0.025, 0.06, 0.55];

/// A module on the Modules tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSpec {
    pub name: String,
    /// What its slab shows for it.
    pub symbol: Symbol,
    /// A line saying what it shows: under Show, among its settings.
    pub about: String,
    /// Its place in [`HubSpec::categories`].
    pub category: usize,
    pub enabled: bool,
    /// Why it does not show even when it is on (the server does not allow it).
    pub note: Option<String>,
    pub settings: Vec<SettingSpec>,
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HubSpec {
    /// The lanes' titles, in their order; one without modules has no lane.
    pub categories: Vec<String>,
    pub modules: Vec<ModuleSpec>,
    /// The Settings tab.
    pub settings: Vec<SectionSpec>,
    /// The Info tab: what each paragraph is about (or nothing), and the paragraph.
    pub info: Vec<(String, String)>,
    /// The colours a colour picker offers first, by name.
    pub colour_presets: Vec<(String, u32)>,
    /// The colours picked last, newest first.
    pub recent_colours: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubTab {
    Modules,
    Settings,
    Info,
}

const TABS: [(&str, HubTab); 3] = [
    ("Modules", HubTab::Modules),
    ("Settings", HubTab::Settings),
    ("Info", HubTab::Info),
];

/// What the player did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubEvent {
    /// A module was turned on or off.
    Enabled {
        module: usize,
        on: bool,
    },
    /// A module's setting (counted as in its [`ModuleSpec::settings`]) has a new value.
    ModuleSetting {
        module: usize,
        setting: usize,
        value: usize,
    },
    /// A row of the Settings tab changed or was pressed.
    Setting(SettingsEvent),
    /// A colour picker closed on a colour other than the one it opened with: for the
    /// colours picked last (the window's own list has it first already).
    ColourUsed(u32),
    EditHud,
    /// The window turned to another tab, a module's settings or back, or a lane on:
    /// nothing changed.
    Turned,
    /// Done, or Escape.
    Done,
    /// A module's setting that is a button (words to set in a form) was pressed.
    ModulePressed {
        module: usize,
        setting: usize,
    },
}

/// The keys the window understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubKey {
    /// Tab and Shift+Tab.
    Next,
    Previous,
    Left,
    Right,
    Up,
    Down,
    /// Enter or Space.
    Activate,
    /// Escape.
    Back,
    /// Page Up and Page Down.
    TabLeft,
    TabRight,
    /// Backspace, Delete, Home and End: a colour picker's hex field's.
    Erase,
    Delete,
    Home,
    End,
}

/// The controls of the window, as its [`ButtonStates`] counts them: the tabs, these,
/// then two buttons a lane, then the slabs.
const DONE: usize = 3;
const EDIT: usize = 4;
const BACK: usize = 5;
const FIXED: usize = 6;

#[derive(Debug, Clone)]
struct Lane {
    title: Text,
    /// Its top in the list (UI units, before scrolling).
    y: f32,
    modules: Vec<usize>,
    /// How far it is turned, in UI units, and is to be.
    scroll: f32,
    wish: f32,
}

#[derive(Debug, Clone)]
struct Slab {
    name: Text,
    /// How many settings it has; or why it does not show though it is on.
    hint: Text,
    lane: usize,
    /// Its place in the lane.
    place: usize,
    /// Where the switch's knob shows (eased towards on or off).
    knob: Ease,
}

/// A paragraph of the Info tab.
#[derive(Debug, Clone)]
struct Info {
    label: Text,
    lines: Vec<Text>,
}

const NO_RECT: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 0.0,
    h: 0.0,
};

/// See the module docs.
#[derive(Debug, Clone)]
pub struct HubScreen {
    pub scale: UiScale,
    spec: HubSpec,
    tab: HubTab,
    /// The module whose settings show, on the Modules tab.
    open: Option<usize>,
    states: ButtonStates,
    window: Rect,
    logo: Rect,
    tabs: [Rect; 3],
    done: Rect,
    edit: Rect,
    back: Rect,
    /// Where the lanes show.
    view: Rect,
    /// Where a module's rows show, and the Settings tab's.
    module_frame: Rect,
    settings_frame: Rect,
    tab_labels: Vec<Text>,
    done_label: Text,
    edit_label: Text,
    back_label: Text,
    chevrons: [Text; 2],
    /// Where the tabs' highlight is, in tabs.
    glide: f32,
    lanes: Vec<Lane>,
    slabs: Vec<Slab>,
    content_h: f32,
    scroll: f32,
    scroll_target: f32,
    /// The open module's rows (its switch first), its name and what keeps it hidden.
    detail: Option<SettingsScreen>,
    detail_name: Option<Text>,
    detail_note: Option<Text>,
    settings: SettingsScreen,
    info: Vec<Info>,
    /// The colour picker over the open module's rows, and the row it is for.
    picker: Option<(usize, ColourPicker)>,
    pointer: Option<(f32, f32)>,
    /// How far what is under the header has come, from 0 to 1.
    shown: f32,
    still: bool,
}

impl HubScreen {
    pub fn new(scale: UiScale, fonts: &Fonts, spec: HubSpec) -> HubScreen {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let lanes = spec.categories.len();
        let settings = SettingsScreen::framed(scale, fonts, NO_RECT, spec.settings.clone());
        let mut hub = HubScreen {
            scale,
            tab: HubTab::Modules,
            open: None,
            states: ButtonStates::new(FIXED + 2 * lanes + spec.modules.len()),
            window: NO_RECT,
            logo: NO_RECT,
            tabs: [NO_RECT; 3],
            done: NO_RECT,
            edit: NO_RECT,
            back: NO_RECT,
            view: NO_RECT,
            module_frame: NO_RECT,
            settings_frame: NO_RECT,
            tab_labels: Vec::new(),
            done_label: blank(),
            edit_label: blank(),
            back_label: blank(),
            chevrons: [blank(), blank()],
            glide: 0.0,
            lanes: Vec::new(),
            slabs: Vec::new(),
            content_h: 0.0,
            scroll: 0.0,
            scroll_target: 0.0,
            detail: None,
            detail_name: None,
            detail_note: None,
            settings,
            info: Vec::new(),
            picker: None,
            pointer: None,
            shown: 1.0,
            still: false,
            spec,
        };
        hub.layout(scale, fonts);
        for (slab, module) in hub.slabs.iter_mut().zip(&hub.spec.modules) {
            slab.knob.value = f32::from(u8::from(module.enabled));
        }
        hub
    }

    /// Lays the window out for `scale`, keeping the tab, the open module, values, focus
    /// and scrolling.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts) {
        self.scale = scale;
        let s = &scale;
        let w = WINDOW_W.min(scale.width - 2.0 * MARGIN).max(1.0);
        let h = WINDOW_H.min(scale.height - 2.0 * MARGIN).max(HEADER_H);
        let window = Rect {
            x: 0.5 * (scale.width - w),
            y: 0.5 * (scale.height - h),
            w,
            h,
        };
        self.window = window;
        self.logo = Rect {
            x: window.x + PAD,
            y: window.y + 0.5 * (HEADER_H - LOGO),
            w: LOGO,
            h: LOGO,
        };
        let tabs_x = self.logo.x + LOGO + 20.0;
        let tabs_y = window.y + 0.5 * (HEADER_H - TAB_H);
        for (i, r) in self.tabs.iter_mut().enumerate() {
            *r = Rect {
                x: tabs_x + i as f32 * (TAB_W + TAB_GAP),
                y: tabs_y,
                w: TAB_W,
                h: TAB_H,
            };
        }
        let button_y = window.y + 0.5 * (HEADER_H - BUTTON_H);
        self.done = Rect {
            x: window.x + w - PAD - DONE_W,
            y: button_y,
            w: DONE_W,
            h: BUTTON_H,
        };
        self.edit = Rect {
            x: self.done.x - 10.0 - EDIT_W,
            y: button_y,
            w: EDIT_W,
            h: BUTTON_H,
        };
        let label = |t: &str| Text::new(fonts, t, s, 15.0, Weight::SEMIBOLD, 0.01);
        self.tab_labels = TABS
            .iter()
            .map(|(name, _)| Text::new(fonts, name, s, 15.5, Weight::SEMIBOLD, 0.01))
            .collect();
        self.done_label = label("Done");
        self.edit_label = label("Edit HUD");
        self.back_label = label("\u{2039}  Modules");
        self.chevrons = ["\u{2039}", "\u{203a}"]
            .map(|c| Text::new(fonts, c, s, 20.0, Weight::SEMIBOLD, 0.0).ink_centred(fonts));
        let body_y = window.y + HEADER_H;
        let body_h = h - HEADER_H;
        self.view = Rect {
            x: window.x + PAD,
            y: body_y,
            w: (w - 2.0 * PAD).max(1.0),
            h: (body_h - 14.0).max(1.0),
        };
        let rows_w = ROWS_W.min(self.view.w);
        let rows_x = window.x + 0.5 * (w - rows_w);
        self.back = Rect {
            x: rows_x,
            y: body_y + 12.0,
            w: BACK_W,
            h: BACK_H,
        };
        self.module_frame = Rect {
            x: rows_x,
            y: body_y + BAR_H,
            w: rows_w,
            h: (body_h - BAR_H - 22.0).max(1.0),
        };
        self.settings_frame = Rect {
            x: rows_x,
            y: body_y + 6.0,
            w: rows_w,
            h: (body_h - 28.0).max(1.0),
        };
        self.settings.set_frame(self.settings_frame);
        self.settings.layout(scale, fonts);
        if let Some(d) = &mut self.detail {
            d.set_frame(self.module_frame);
            d.layout(scale, fonts);
        }
        if let Some(m) = self.open {
            self.name_detail(m, fonts);
        }
        let area = self.picker_area();
        if let (Some(m), Some((row, picker))) = (self.open, &mut self.picker) {
            let label = &self.spec.modules[m].settings[*row - 1].label;
            picker.layout(scale, fonts, area, label, &self.spec.colour_presets);
        }
        self.lay_out_lanes(fonts);
        let column = rows_w * scale.px;
        let body = TextStyle {
            size: 15.0 * scale.px,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        self.info = self
            .spec
            .info
            .iter()
            .map(|(about, paragraph)| Info {
                label: Text::new(
                    fonts,
                    &about.to_uppercase(),
                    s,
                    12.0,
                    Weight::EXTRABOLD,
                    0.08,
                ),
                lines: wrap_to(fonts, paragraph, body, column)
                    .iter()
                    .map(|l| Text::new(fonts, l, s, 15.0, Weight::REGULAR, 0.0))
                    .collect(),
            })
            .collect();
        self.clamp_scroll();
        self.scroll = self.scroll_target;
        self.enable();
    }

    /// The lanes and their slabs, for the modules as they are.
    fn lay_out_lanes(&mut self, fonts: &Fonts) {
        let s = &self.scale;
        let old_lanes = std::mem::take(&mut self.lanes);
        let old_slabs = std::mem::take(&mut self.slabs);
        let mut place = vec![(0, 0); self.spec.modules.len()];
        let mut y = 0.0;
        for (c, title) in self.spec.categories.iter().enumerate() {
            let modules: Vec<usize> = (0..self.spec.modules.len())
                .filter(|&m| self.spec.modules[m].category == c)
                .collect();
            if modules.is_empty() {
                continue;
            }
            let l = self.lanes.len();
            if l > 0 {
                y += LANE_GAP;
            }
            for (k, &m) in modules.iter().enumerate() {
                place[m] = (l, k);
            }
            let (scroll, wish) = old_lanes.get(l).map_or((0.0, 0.0), |o| (o.scroll, o.wish));
            self.lanes.push(Lane {
                title: Text::new(
                    fonts,
                    &title.to_uppercase(),
                    s,
                    12.0,
                    Weight::EXTRABOLD,
                    0.08,
                ),
                y,
                modules,
                scroll,
                wish,
            });
            y += LANE_TITLE_H + SLAB_H;
        }
        self.content_h = LIST_TOP + y + LIST_BOTTOM;
        for (m, module) in self.spec.modules.iter().enumerate() {
            let hint = match (&module.note, module.settings.len()) {
                (Some(note), _) => note.clone(),
                (None, 0) => String::new(),
                (None, 1) => "1 setting".to_owned(),
                (None, n) => format!("{n} settings"),
            };
            self.slabs.push(Slab {
                name: Text::new(fonts, &module.name, s, 17.0, Weight::SEMIBOLD, 0.0),
                hint: Text::new(fonts, &hint, s, 12.5, Weight::MEDIUM, 0.0),
                lane: place[m].0,
                place: place[m].1,
                knob: old_slabs.get(m).map_or(Ease::default(), |o| o.knob),
            });
        }
        for l in 0..self.lanes.len() {
            let max = self.lane_max(l);
            let lane = &mut self.lanes[l];
            lane.wish = lane.wish.clamp(0.0, max);
            lane.scroll = lane.scroll.clamp(0.0, max);
        }
    }

    /// The open module's name over its rows, and what keeps it hidden.
    fn name_detail(&mut self, m: usize, fonts: &Fonts) {
        let s = &self.scale;
        let module = &self.spec.modules[m];
        self.detail_name = Some(Text::new(
            fonts,
            &module.name,
            s,
            21.0,
            Weight::SEMIBOLD,
            0.0,
        ));
        self.detail_note = module
            .note
            .as_ref()
            .map(|n| Text::new(fonts, n, s, 13.5, Weight::MEDIUM, 0.0));
    }

    fn chevron(l: usize, forwards: bool) -> usize {
        FIXED + 2 * l + usize::from(forwards)
    }

    fn slab(&self, m: usize) -> usize {
        FIXED + 2 * self.lanes.len() + m
    }

    /// The module whose slab is control `i`.
    fn module_of(&self, i: usize) -> Option<usize> {
        i.checked_sub(FIXED + 2 * self.lanes.len())
            .filter(|&m| m < self.slabs.len())
    }

    /// Whether the lanes show (not a module's settings, nor another tab).
    fn listing(&self) -> bool {
        self.tab == HubTab::Modules && self.open.is_none()
    }

    /// How many slabs show whole in a lane.
    fn whole(&self) -> usize {
        (((self.view.w + SLAB_GAP) / PITCH) as usize).max(1)
    }

    /// How far lane `l` can be turned.
    fn lane_max(&self, l: usize) -> f32 {
        let n = self.lanes[l].modules.len() as f32;
        (n * PITCH - SLAB_GAP - self.view.w).max(0.0)
    }

    /// Where lane `l` comes to rest: on a slab's edge, or at its end.
    fn lane_target(&self, l: usize) -> f32 {
        ((self.lanes[l].wish / PITCH).round() * PITCH).clamp(0.0, self.lane_max(l))
    }

    /// How far lane `l` fades at its left and right ends (UI units): as far as a slab
    /// is cut by that end, so a slab standing whole at an end is not faded.
    fn lane_fades(&self, l: usize) -> (f32, f32) {
        if self.lane_max(l) <= 0.0 {
            return (0.0, 0.0);
        }
        let fade = |cut: f32| cut.min(SLAB_W - cut).clamp(0.0, SIDE_FADE);
        let scroll = self.lanes[l].scroll;
        (
            fade(scroll.rem_euclid(PITCH)),
            fade((scroll + self.view.w).rem_euclid(PITCH)),
        )
    }

    fn max_scroll(&self) -> f32 {
        (self.content_h - self.view.h).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_target = self.scroll_target.clamp(0.0, self.max_scroll());
    }

    /// Lane `l`'s top as it shows now (UI units).
    fn lane_top(&self, l: usize) -> f32 {
        self.view.y + LIST_TOP + self.lanes[l].y - self.scroll
    }

    /// Module `m`'s slab as it shows now (UI units).
    pub fn slab_rect(&self, m: usize) -> Rect {
        let slab = &self.slabs[m];
        Rect {
            x: self.view.x + slab.place as f32 * PITCH - self.lanes[slab.lane].scroll,
            y: self.lane_top(slab.lane) + LANE_TITLE_H,
            w: SLAB_W,
            h: SLAB_H,
        }
    }

    /// The switch on module `m`'s slab.
    pub fn switch_rect(&self, m: usize) -> Rect {
        let r = self.slab_rect(m);
        Rect {
            x: r.x + r.w - SLAB_PAD - SWITCH_W,
            y: r.y + SLAB_TOP + 0.5 * (SYMBOL - SWITCH_H),
            w: SWITCH_W,
            h: SWITCH_H,
        }
    }

    /// The button that turns lane `l` back or on.
    pub fn chevron_rect(&self, l: usize, forwards: bool) -> Rect {
        let right = self.view.x + self.view.w;
        Rect {
            x: right - CHEVRON - if forwards { 0.0 } else { CHEVRON + 6.0 },
            y: self.lane_top(l) + LANE_TITLE_H - CHEVRON - 8.0,
            w: CHEVRON,
            h: CHEVRON,
        }
    }

    pub fn window(&self) -> Rect {
        self.window
    }

    pub fn tab_rect(&self, tab: HubTab) -> Rect {
        self.tabs[tab as usize]
    }

    pub fn done_rect(&self) -> Rect {
        self.done
    }

    pub fn edit_rect(&self) -> Rect {
        self.edit
    }

    pub fn back_rect(&self) -> Rect {
        self.back
    }

    /// The tab that shows.
    pub fn tab(&self) -> HubTab {
        self.tab
    }

    /// The module whose settings show.
    pub fn open(&self) -> Option<usize> {
        self.open
    }

    /// The module whose slab has the focus.
    pub fn focused_module(&self) -> Option<usize> {
        self.states.focused().and_then(|i| self.module_of(i))
    }

    /// The rows of the Settings tab.
    pub fn settings(&self) -> &SettingsScreen {
        &self.settings
    }

    /// Shows a row of the Settings tab as `value` (it changed elsewhere).
    pub fn set_setting(&mut self, i: usize, value: usize) {
        self.settings.set_value(i, value);
    }

    /// The control at `(x, y)` (UI units).
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if let Some(i) = self.tabs.iter().position(|r| r.contains(x, y)) {
            return Some(i);
        }
        if self.done.contains(x, y) {
            return Some(DONE);
        }
        if self.edit.contains(x, y) {
            return Some(EDIT);
        }
        if self.open.is_some() && self.tab == HubTab::Modules {
            return self.back.contains(x, y).then_some(BACK);
        }
        if !self.listing() || !self.view.contains(x, y) {
            return None;
        }
        for l in 0..self.lanes.len() {
            if self.lane_max(l) > 0.0 {
                for forwards in [false, true] {
                    if self.chevron_rect(l, forwards).contains(x, y) {
                        return Some(Self::chevron(l, forwards));
                    }
                }
            }
        }
        (0..self.slabs.len())
            .find(|&m| self.slab_rect(m).contains(x, y))
            .map(|m| self.slab(m))
    }

    /// The lane at `(x, y)`: its title or its slabs.
    fn lane_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.view.contains(x, y) {
            return None;
        }
        (0..self.lanes.len()).find(|&l| {
            let top = self.lane_top(l);
            y >= top && y < top + LANE_TITLE_H + SLAB_H
        })
    }

    /// What takes the pointer and the focus: the header always, the way back over a
    /// module's settings, the slabs and the lanes' buttons while the lanes show (a
    /// button only while its lane has more that way).
    fn enable(&mut self) {
        let listing = self.listing();
        let back = self.tab == HubTab::Modules && self.open.is_some();
        self.states.set_enabled(BACK, back);
        for l in 0..self.lanes.len() {
            let (at, max) = (self.lane_target(l), self.lane_max(l));
            self.states
                .set_enabled(Self::chevron(l, false), listing && at > 0.5);
            self.states
                .set_enabled(Self::chevron(l, true), listing && at < max - 0.5);
        }
        for m in 0..self.slabs.len() {
            let i = self.slab(m);
            self.states.set_enabled(i, listing);
        }
    }

    /// Reduced motion: knobs, highlights and scrolling jump instead of sliding.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.still = on;
        self.states.set_reduce_motion(on);
        self.settings.set_reduce_motion(on);
        if let Some(d) = &mut self.detail {
            d.set_reduce_motion(on);
        }
        if let Some((_, p)) = &mut self.picker {
            p.set_reduce_motion(on);
        }
    }

    /// What is under the header comes anew.
    fn page_in(&mut self) {
        self.shown = if self.still { 1.0 } else { 0.0 };
        self.settings.fade_in();
        if let Some(d) = &mut self.detail {
            d.fade_in();
        }
    }

    /// Turns to `tab`; a module's settings are put away.
    pub fn show_tab(&mut self, tab: HubTab) {
        if tab == self.tab && self.open.is_none() {
            return;
        }
        self.tab = tab;
        self.open = None;
        self.detail = None;
        self.picker = None;
        self.settings.cancel();
        self.settings.focus(None);
        self.page_in();
        self.enable();
    }

    /// Opens module `m`'s settings on the Modules tab, or goes back to the lanes
    /// (`None`), where the module that was open has the focus.
    pub fn open_module(&mut self, m: Option<usize>, fonts: &Fonts) {
        let m = m.filter(|&m| m < self.spec.modules.len());
        let was = self.open.filter(|_| self.tab == HubTab::Modules);
        self.tab = HubTab::Modules;
        self.open = m;
        self.picker = None;
        self.detail = m.map(|m| {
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
            let mut screen =
                SettingsScreen::framed(self.scale, fonts, self.module_frame, vec![section]);
            screen.set_reduce_motion(self.still);
            screen
        });
        match m {
            Some(m) => self.name_detail(m, fonts),
            None => {
                let visible = self.states.focus_visible();
                let slab = was.map(|m| self.slab(m));
                self.states.set_focus(slab, visible && slab.is_some());
            }
        }
        self.page_in();
        self.enable();
        if let (None, Some(was)) = (m, was) {
            self.reveal(was);
        }
    }

    /// The rows that show, if rows do.
    fn rows(&mut self) -> Option<&mut SettingsScreen> {
        match self.tab {
            HubTab::Modules => self.detail.as_mut(),
            HubTab::Settings => Some(&mut self.settings),
            HubTab::Info => None,
        }
    }

    /// What an event of the rows that show means; a colour's row pressed opens a colour
    /// picker (`fonts`: when the event can do that; `keyboard`: its focus shows).
    fn rows_event(
        &mut self,
        e: SettingsEvent,
        fonts: Option<&Fonts>,
        keyboard: bool,
    ) -> Option<HubEvent> {
        match (self.tab, self.open, e) {
            (HubTab::Modules, Some(m), SettingsEvent::Pressed { setting }) => {
                let k = setting.checked_sub(1)?;
                if let Some(ControlSpec::Button { .. }) =
                    self.spec.modules[m].settings.get(k).map(|s| &s.control)
                {
                    return Some(HubEvent::ModulePressed {
                        module: m,
                        setting: k,
                    });
                }
                self.open_picker(setting, keyboard, fonts?);
                self.picker.as_ref().map(|_| HubEvent::Turned)
            }
            (HubTab::Settings, _, SettingsEvent::Done) => None,
            (HubTab::Settings, _, e) => Some(HubEvent::Setting(e)),
            (HubTab::Modules, Some(m), SettingsEvent::Changed { setting: 0, value }) => {
                let on = value != 0;
                self.spec.modules[m].enabled = on;
                Some(HubEvent::Enabled { module: m, on })
            }
            (HubTab::Modules, Some(m), SettingsEvent::Changed { setting, value }) => {
                let setting = setting - 1;
                self.spec.modules[m].settings.get_mut(setting)?.value = value;
                Some(HubEvent::ModuleSetting {
                    module: m,
                    setting,
                    value,
                })
            }
            _ => None,
        }
    }

    /// Scrolls so that module `m`'s slab shows whole, its lane's title too.
    fn reveal(&mut self, m: usize) {
        let Some(slab) = self.slabs.get(m) else {
            return;
        };
        let (l, place) = (slab.lane, slab.place as f32);
        let (top, bottom) = (
            self.lanes[l].y,
            LIST_TOP + self.lanes[l].y + LANE_TITLE_H + SLAB_H + LIST_BOTTOM,
        );
        if top < self.scroll_target {
            self.scroll_target = top;
        } else if bottom > self.scroll_target + self.view.h {
            self.scroll_target = bottom - self.view.h;
        }
        self.clamp_scroll();
        let (left, max) = (place * PITCH, self.lane_max(l));
        let at = self.lane_target(l);
        let lane = &mut self.lanes[l];
        if left < at {
            lane.wish = left;
        } else if left + SLAB_W > at + self.view.w {
            lane.wish = (((left + SLAB_W - self.view.w) / PITCH).ceil() * PITCH).min(max);
        }
    }

    /// The pointer moved to `(x, y)` (UI units), or left (`None`); a slider being
    /// dragged follows it.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> Option<HubEvent> {
        self.pointer = at;
        if let Some((_, picker)) = &mut self.picker {
            self.states.hover(None);
            let e = picker.pointer(at)?;
            return self.picker_event(e);
        }
        self.states.hover(at.and_then(|(x, y)| self.hit(x, y)));
        let e = self.rows()?.pointer(at)?;
        self.rows_event(e, None, false)
    }

    /// The left button went down at `(x, y)`.
    pub fn mouse_down(&mut self, x: f32, y: f32) -> Option<HubEvent> {
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.mouse_down(x, y)?;
            return self.picker_event(e);
        }
        let hit = self.hit(x, y);
        self.states.mouse_down(hit);
        let e = self.rows()?.mouse_down(x, y)?;
        self.rows_event(e, None, false)
    }

    /// The left button went up at `(x, y)`.
    pub fn mouse_up(&mut self, x: f32, y: f32, fonts: &Fonts) -> Option<HubEvent> {
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.mouse_up(x, y)?;
            return self.picker_event(e);
        }
        let hit = self.hit(x, y);
        if let Some(i) = self.states.mouse_up(hit) {
            if let Some(rows) = self.rows() {
                rows.cancel();
            }
            return self.act(i, Some((x, y)), fonts);
        }
        let e = self.rows()?.mouse_up(x, y)?;
        self.rows_event(e, Some(fonts), false)
    }

    /// Control `i` was pressed, with the pointer at `at` or by the keyboard.
    fn act(&mut self, i: usize, at: Option<(f32, f32)>, fonts: &Fonts) -> Option<HubEvent> {
        match i {
            0..=2 => self.show_tab(TABS[i].1),
            DONE => return Some(HubEvent::Done),
            EDIT => return Some(HubEvent::EditHud),
            BACK => self.open_module(None, fonts),
            _ => {
                if let Some(m) = self.module_of(i) {
                    let switch = self.switch_rect(m).outset(SWITCH_GRAB);
                    if at.is_some_and(|(x, y)| switch.contains(x, y)) {
                        let on = !self.spec.modules[m].enabled;
                        self.spec.modules[m].enabled = on;
                        return Some(HubEvent::Enabled { module: m, on });
                    }
                    self.open_module(Some(m), fonts);
                } else {
                    let (l, forwards) = ((i - FIXED) / 2, (i - FIXED) % 2 == 1);
                    self.turn_lane(l, if forwards { 1.0 } else { -1.0 });
                }
            }
        }
        Some(HubEvent::Turned)
    }

    /// Turns lane `l` a windowful of slabs on (or back).
    fn turn_lane(&mut self, l: usize, by: f32) {
        let (step, max) = (self.whole() as f32 * PITCH, self.lane_max(l));
        let at = self.lane_target(l);
        self.lanes[l].wish = (at + by * step).clamp(0.0, max);
        self.enable();
    }

    /// The wheel turned `notches` (positive scrolls up), or `sideways` (positive: to
    /// the right); with Shift held the wheel turns the lane under the pointer.
    pub fn wheel(&mut self, notches: f32, sideways: f32, shift: bool) {
        if self.picker.is_some() {
            return;
        }
        if let Some(rows) = self.rows() {
            rows.wheel(notches);
            return;
        }
        if !self.listing() {
            return;
        }
        let along = if shift { -notches } else { sideways };
        let lane = self.pointer.and_then(|(x, y)| self.lane_at(x, y));
        if let (Some(l), true) = (lane, along != 0.0) {
            let max = self.lane_max(l);
            let lane = &mut self.lanes[l];
            lane.wish = (lane.wish + along * PITCH).clamp(0.0, max);
            self.enable();
            return;
        }
        if !shift {
            self.scroll_target -= notches * WHEEL_STEP;
            self.clamp_scroll();
        }
    }

    /// What Tab goes through: the header, then the slabs lane by lane.
    fn order(&self) -> Vec<usize> {
        let mut order = vec![0, 1, 2, EDIT, DONE];
        if self.listing() {
            for lane in &self.lanes {
                order.extend(lane.modules.iter().map(|&m| self.slab(m)));
            }
        }
        order
    }

    /// Moves the focus to control `i`, its ring showing.
    fn focus(&mut self, i: usize) {
        self.states.set_focus(Some(i), true);
        if let Some(m) = self.module_of(i) {
            self.reveal(m);
        }
    }

    /// An arrow key over the header and the slabs.
    fn arrow(&mut self, dx: isize, dy: isize) {
        let Some(at) = self
            .states
            .focused()
            .filter(|_| self.states.focus_visible())
        else {
            self.focus(self.tab as usize);
            return;
        };
        let Some(m) = self.module_of(at) else {
            // The header: along it, or down to the first slab.
            let header = [0, 1, 2, EDIT, DONE];
            let k = header.iter().position(|&h| h == at).unwrap_or(0) as isize;
            if dy > 0 {
                if let Some(&m) = self.lanes.first().and_then(|l| l.modules.first())
                    && self.listing()
                {
                    self.focus(self.slab(m));
                }
            } else if dx != 0 {
                self.focus(header[(k + dx).clamp(0, 4) as usize]);
            }
            return;
        };
        let (l, place) = (self.slabs[m].lane as isize, self.slabs[m].place as isize);
        let to = l + dy;
        if to < 0 {
            self.focus(self.tab as usize);
            return;
        }
        let Some(lane) = self.lanes.get(to as usize) else {
            return;
        };
        let k = (place + dx).clamp(0, lane.modules.len() as isize - 1);
        self.focus(self.slab(lane.modules[k as usize]));
    }

    /// A key went down or up.
    pub fn key(&mut self, key: HubKey, down: bool, fonts: &Fonts) -> Option<HubEvent> {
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
        match key {
            HubKey::Back if down => {
                if self.tab == HubTab::Modules && self.open.is_some() {
                    self.open_module(None, fonts);
                    return None;
                }
                return Some(HubEvent::Done);
            }
            HubKey::TabLeft | HubKey::TabRight if down => {
                let by = if key == HubKey::TabLeft { -1 } else { 1 };
                let to = (self.tab as isize + by).clamp(0, 2) as usize;
                self.show_tab(TABS[to].1);
                return None;
            }
            HubKey::Back | HubKey::TabLeft | HubKey::TabRight => return None,
            HubKey::Erase | HubKey::Delete | HubKey::Home | HubKey::End => return None,
            _ => {}
        }
        if let Some(rows) = self.rows() {
            let e = match key {
                HubKey::Next | HubKey::Down => rows.key(Key::Next, down),
                HubKey::Previous | HubKey::Up => rows.key(Key::Previous, down),
                HubKey::Left if down => rows.adjust(-1),
                HubKey::Right if down => rows.adjust(1),
                HubKey::Activate => rows.key(Key::Activate, down),
                _ => None,
            };
            return self.rows_event(e?, Some(fonts), true);
        }
        match key {
            HubKey::Activate => {
                let i = self.states.key(Key::Activate, down)?;
                return self.act(i, None, fonts);
            }
            _ if !down => {}
            HubKey::Next | HubKey::Previous => {
                let order = self.order();
                let n = order.len() as isize;
                let at = self
                    .states
                    .focused()
                    .and_then(|f| order.iter().position(|&i| i == f));
                let to = match (at, key == HubKey::Next) {
                    (None, true) => 0,
                    (None, false) => n - 1,
                    (Some(k), true) => (k as isize + 1) % n,
                    (Some(k), false) => (k as isize + n - 1) % n,
                };
                self.focus(order[to as usize]);
            }
            HubKey::Left => self.arrow(-1, 0),
            HubKey::Right => self.arrow(1, 0),
            HubKey::Up => self.arrow(0, -1),
            HubKey::Down => self.arrow(0, 1),
            _ => {}
        }
        None
    }

    /// Whether a slider, or a colour picker's square or strip, is being dragged.
    pub fn dragging(&self) -> bool {
        self.detail.as_ref().is_some_and(SettingsScreen::dragging)
            || self.settings.dragging()
            || self.picker.as_ref().is_some_and(|p| p.1.dragging())
    }

    /// The colour picker that shows, if one does.
    pub fn picker(&self) -> Option<&ColourPicker> {
        self.picker.as_ref().map(|p| &p.1)
    }

    /// Where a colour picker stands: in the window, under its header.
    fn picker_area(&self) -> Rect {
        Rect {
            y: self.window.y + HEADER_H,
            h: (self.window.h - HEADER_H).max(1.0),
            ..self.window
        }
    }

    /// Opens a colour picker for row `row` of the open module's (its switch is row 0),
    /// if that is a colour's; `keyboard`: its focus shows.
    fn open_picker(&mut self, row: usize, keyboard: bool, fonts: &Fonts) {
        let Some(m) = self.open else { return };
        let module = &self.spec.modules[m];
        let Some(setting) = row.checked_sub(1).and_then(|k| module.settings.get(k)) else {
            return;
        };
        if setting.control != ControlSpec::Colour {
            return;
        }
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
        picker.set_focus(Part::Square, keyboard);
        self.states.hover(None);
        if let Some(d) = &mut self.detail {
            d.cancel();
            d.pointer(None);
        }
        self.picker = Some((row, picker));
    }

    /// Closes the colour picker, the focus back on its row: [`HubEvent::ColourUsed`]
    /// when the colour changed, the colours picked last having it first.
    pub fn close_picker(&mut self) -> Option<HubEvent> {
        let (row, picker) = self.picker.take()?;
        if let Some(d) = &mut self.detail {
            d.states.set_focus(Some(row), picker.focus().1);
        }
        let colour = picker.colour();
        if colour == picker.original() {
            return Some(HubEvent::Turned);
        }
        remember(&mut self.spec.recent_colours, colour);
        Some(HubEvent::ColourUsed(colour))
    }

    /// What the colour picker's event means: the open module's setting changed, or the
    /// picker closed.
    fn picker_event(&mut self, e: PickerEvent) -> Option<HubEvent> {
        match e {
            PickerEvent::Close => self.close_picker(),
            PickerEvent::Changed(colour) => {
                let (row, m) = (self.picker.as_ref()?.0, self.open?);
                let setting = row - 1;
                self.spec.modules[m].settings.get_mut(setting)?.value = colour as usize;
                if let Some(d) = &mut self.detail {
                    d.set_value(row, colour as usize);
                }
                Some(HubEvent::ModuleSetting {
                    module: m,
                    setting,
                    value: colour as usize,
                })
            }
        }
    }

    /// Typed text, for the colour picker's hex field.
    pub fn text_input(&mut self, text: &str) -> Option<HubEvent> {
        let e = self.picker.as_mut()?.1.text(text)?;
        self.picker_event(e)
    }

    /// Whether typed text is wanted: the colour picker's hex field has the focus.
    pub fn wants_text(&self) -> bool {
        self.picker.as_ref().is_some_and(|p| p.1.wants_text())
    }

    /// Drops a press or a drag (the window lost focus).
    pub fn cancel(&mut self) {
        self.states.cancel();
        self.settings.cancel();
        if let Some(d) = &mut self.detail {
            d.cancel();
        }
        if let Some((_, p)) = &mut self.picker {
            p.cancel();
        }
    }

    /// Advances scrolling and the controls' motion by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        let towards = |v: &mut f32, target: f32, tau: f32, still: bool| {
            *v += (target - *v) * (1.0 - (-dt / tau).exp());
            if still || (*v - target).abs() < 0.05 {
                *v = target;
            }
        };
        towards(&mut self.scroll, self.scroll_target, SCROLL_TAU, self.still);
        for l in 0..self.lanes.len() {
            let target = self.lane_target(l);
            towards(&mut self.lanes[l].scroll, target, LANE_TAU, self.still);
        }
        let tab = self.tab as usize as f32;
        self.glide += (tab - self.glide) * (1.0 - (-dt / GLIDE_TAU).exp());
        if self.still || (self.glide - tab).abs() < 0.001 {
            self.glide = tab;
        }
        for (slab, module) in self.slabs.iter_mut().zip(&self.spec.modules) {
            let target = f32::from(u8::from(module.enabled));
            if self.still {
                slab.knob.value = target;
            } else {
                slab.knob.step(target, dt, SLIDE_TAU, SLIDE_TAU);
            }
        }
        self.shown = (self.shown + dt / PAGE_IN).min(1.0);
        self.enable();
        self.states.update(dt);
        self.settings.update(dt);
        if let Some(d) = &mut self.detail {
            d.update(dt);
        }
        if let Some((_, p)) = &mut self.picker {
            p.update(dt);
        }
    }

    /// Words that do not fit where they stand: a module's name or what keeps it hidden
    /// on its slab, and the labels of the rows that show.
    pub fn cut_off(&self) -> Vec<&str> {
        let s = &self.scale;
        let room = SLAB_W - 2.0 * SLAB_PAD;
        let mut cut = Vec::new();
        for (slab, module) in self.slabs.iter().zip(&self.spec.modules) {
            if slab.name.width(s) > room {
                cut.push(module.name.as_str());
            }
            if let Some(note) = module.note.as_deref().filter(|_| slab.hint.width(s) > room) {
                cut.push(note);
            }
        }
        cut.extend(self.settings.cut_off());
        if let Some(d) = &self.detail {
            cut.extend(d.cut_off());
        }
        cut
    }

    /// The clip for the lanes: the list's top and bottom fade while there is more
    /// beyond them.
    fn list_clip(&self) -> Clip {
        let s = &self.scale;
        let mut rect = px_rect(s, self.view);
        rect[0] -= 8.0 * s.px;
        rect[2] += 8.0 * s.px;
        Clip {
            rect,
            fade_top: self.scroll.min(FADE) * s.px,
            fade_bottom: (self.max_scroll() - self.scroll).clamp(0.0, FADE) * s.px,
            opacity: smooth(self.shown),
            ..Clip::NONE
        }
    }

    /// Adds the window's shapes and, once they are on the GPU, its text (`atlas`), the
    /// logo and the modules' symbols (a [`super::SymbolSheet`]): texture indices.
    pub fn draw(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        logo: Option<u32>,
        symbols: Option<u32>,
    ) {
        let from = text.quads().len();
        let s = &self.scale;
        shapes.glass_rect(s, self.window, WINDOW_RADIUS, WINDOW_TINT, 0.6);
        if let Some(logo) = logo {
            shapes.image(s, self.logo, logo);
        }
        // The tabs: a highlight under the one that shows, gliding to the next.
        let on = Rect {
            x: self.tabs[0].x + self.glide * (TAB_W + TAB_GAP),
            ..self.tabs[0]
        };
        shapes.rounded(s, on, CORNER, SEGMENT_ON);
        for (i, (r, label)) in self.tabs.iter().zip(&self.tab_labels).enumerate() {
            let look = self.states.look(i);
            draw_focus_ring(shapes, s, *r, CORNER, look.focus);
            if let Some(atlas) = atlas {
                let near = (1.0 - (self.glide - i as f32).abs()).max(0.0);
                let lit = near.max(0.6 * look.hover).max(0.6 * look.focus);
                label.centred(text, atlas, s, *r, mix(SOFT, WHITE_TEXT, lit));
            }
        }
        let button = |shapes: &mut ShapeList, text: &mut TextList, i: usize, r: Rect, t: &Text| {
            let (look, enabled) = (self.states.look(i), self.states.enabled(i));
            draw_slab_button(shapes, text, atlas, s, r, t, look, enabled);
        };
        button(shapes, text, EDIT, self.edit, &self.edit_label);
        button(shapes, text, DONE, self.done, &self.done_label);
        let line = Rect {
            x: self.window.x + PAD,
            y: self.window.y + HEADER_H - 1.0,
            w: self.window.w - 2.0 * PAD,
            h: 1.0,
        };
        shapes.rounded(s, line, 0.0, HAIRLINE);
        match (self.tab, &self.detail) {
            (HubTab::Modules, Some(detail)) => {
                let page = Clip {
                    opacity: smooth(self.shown),
                    ..Clip::NONE
                };
                shapes.set_clip(page);
                text.set_clip(page);
                button(shapes, text, BACK, self.back, &self.back_label);
                if let (Some(atlas), Some(name)) = (atlas, &self.detail_name) {
                    let r = Rect {
                        x: self.back.x + self.back.w + 18.0,
                        ..self.back
                    };
                    name.left_in(text, atlas, s, r, WHITE_TEXT);
                    if let Some(note) = &self.detail_note {
                        let r = Rect {
                            x: self.module_frame.x + self.module_frame.w - note.width(s) - 4.0,
                            ..self.back
                        };
                        note.left_in(text, atlas, s, r, CONFLICT_TEXT);
                    }
                }
                detail.draw(shapes, text, atlas);
                if let Some((_, picker)) = &self.picker {
                    // Over the window, veiled, as a card of its own.
                    shapes.set_clip(Clip::NONE);
                    text.set_clip(Clip::NONE);
                    shapes.rounded(s, self.window, WINDOW_RADIUS, PICKER_VEIL);
                    let p = picker.panel();
                    let cover = [p.x, p.y, p.x + p.w, p.y + p.h].map(|v| v * s.px);
                    text.colour_cover(from, 1.0 - PICKER_VEIL[3], cover);
                    picker.draw(shapes, text, atlas);
                }
            }
            (HubTab::Modules, None) => self.draw_lanes(shapes, text, atlas, symbols),
            (HubTab::Settings, _) => self.settings.draw(shapes, text, atlas),
            (HubTab::Info, _) => self.draw_info(text, atlas),
        }
        shapes.set_clip(Clip::NONE);
        text.set_clip(Clip::NONE);
    }

    /// The lanes: each one's title, its buttons where it has more than fits, and its
    /// slabs, fading at an end with more beyond it.
    fn draw_lanes(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        symbols: Option<u32>,
    ) {
        let s = &self.scale;
        let list = self.list_clip();
        let (top, bottom) = (self.view.y, self.view.y + self.view.h);
        for (l, lane) in self.lanes.iter().enumerate() {
            let y = self.lane_top(l);
            if y + LANE_TITLE_H + SLAB_H < top - 8.0 || y > bottom + 8.0 {
                continue;
            }
            shapes.set_clip(list);
            text.set_clip(list);
            if let Some(atlas) = atlas {
                lane.title.draw_at(
                    text,
                    atlas,
                    s,
                    self.view.x + 2.0,
                    y + LANE_TITLE_H - 14.0,
                    FAINT,
                );
            }
            let max = self.lane_max(l);
            if max > 0.0 {
                for (forwards, mark) in [false, true].into_iter().zip(&self.chevrons) {
                    let i = Self::chevron(l, forwards);
                    let r = self.chevron_rect(l, forwards);
                    let (look, enabled) = (self.states.look(i), self.states.enabled(i));
                    draw_slab_button(shapes, text, atlas, s, r, mark, look, enabled);
                }
            }
            // (The clip reaches a little over the view, for the slabs' focus rings.)
            let (left, right) = self.lane_fades(l);
            let over = |fade: f32| if fade > 0.0 { (fade + 8.0) * s.px } else { 0.0 };
            let clip = Clip {
                fade_left: over(left),
                fade_right: over(right),
                ..list
            };
            shapes.set_clip(clip);
            text.set_clip(clip);
            for &m in &lane.modules {
                let r = self.slab_rect(m);
                if r.x + r.w > self.view.x - 8.0 && r.x < self.view.x + self.view.w + 8.0 {
                    self.draw_slab(shapes, text, atlas, symbols, m, r);
                }
            }
        }
    }

    fn draw_slab(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        symbols: Option<u32>,
        m: usize,
        r: Rect,
    ) {
        let s = &self.scale;
        let (slab, module) = (&self.slabs[m], &self.spec.modules[m]);
        let look = self.states.look(self.slab(m));
        let lit = look.hover.max(0.5 * look.focus);
        let on = slab.knob.value;
        let mut tint = mix(
            mix(SLAB_TINT, SLAB_HOVER, lit),
            mix(SLAB_ON, SLAB_ON_HOVER, lit),
            on,
        );
        tint[3] += 0.05 * look.press;
        shapes.glass_rect(s, r, CORNER, tint, 0.5 + 0.3 * lit);
        draw_focus_ring(shapes, s, r, CORNER, look.focus);
        let sw = self.switch_rect(m);
        shapes.rounded(s, sw, 0.5 * sw.h, mix(TRACK_OFF, ACCENT, on));
        let d = sw.h - 2.0 * KNOB_INSET;
        let knob = Rect {
            x: sw.x + KNOB_INSET + on * (sw.w - 2.0 * KNOB_INSET - d),
            y: sw.y + KNOB_INSET,
            w: d,
            h: d,
        };
        shapes.rounded(s, knob, 0.5 * d, KNOB);
        // Its symbol: whole while the module is on or the pointer over the slab.
        if let Some(symbols) = symbols {
            let at = Rect {
                x: r.x + SLAB_PAD,
                y: r.y + SLAB_TOP,
                w: SYMBOL,
                h: SYMBOL,
            };
            let shown = SYMBOL_OFF + (1.0 - SYMBOL_OFF) * on.max(lit);
            shapes.image_part(s, at, symbols, module.symbol.uv(), shown);
        }
        let Some(atlas) = atlas else { return };
        let name = Rect {
            x: r.x + SLAB_PAD,
            y: r.y + NAME_Y,
            w: r.w - 2.0 * SLAB_PAD,
            h: 26.0,
        };
        slab.name.left_in(text, atlas, s, name, WHITE_TEXT);
        let hint = Rect {
            y: r.y + HINT_Y,
            h: 20.0,
            ..name
        };
        // (What keeps it hidden stands where the count of its settings does.)
        let colour = if module.note.is_some() {
            CONFLICT_TEXT
        } else {
            mix(FAINT, SOFT, lit)
        };
        slab.hint.left_in(text, atlas, s, hint, colour);
    }

    /// The Info tab's paragraphs, one under the other.
    fn draw_info(&self, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let Some(atlas) = atlas else { return };
        let s = &self.scale;
        let clip = Clip {
            rect: px_rect(s, self.settings_frame.outset(8.0)),
            opacity: smooth(self.shown),
            ..Clip::NONE
        };
        text.set_clip(clip);
        let x = self.settings_frame.x + 4.0;
        let mut y = self.settings_frame.y + 22.0;
        for info in &self.info {
            if info.label.line.width > 0.0 {
                info.label.draw_at(text, atlas, s, x, y + 12.0, FAINT);
                y += 26.0;
            }
            for line in &info.lines {
                line.draw_at(text, atlas, s, x, y + 14.0, SOFT);
                y += 23.0;
            }
            y += 18.0;
        }
    }
}

/// A button of the window: a glass slab with its label, lit, pressed and focused as
/// `look` says; a disabled one is dim and still.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_slab_button(
    shapes: &mut ShapeList,
    text: &mut TextList,
    atlas: Option<&GlyphAtlas>,
    s: &UiScale,
    rect: Rect,
    label: &Text,
    look: ButtonLook,
    enabled: bool,
) {
    if !enabled {
        shapes.glass_rect(s, rect, CORNER, [0.85, 0.88, 1.0, 0.015], 0.3);
        if let Some(atlas) = atlas {
            label.centred(text, atlas, s, rect, LABEL_DISABLED);
        }
        return;
    }
    let lit = look.hover.max(0.5 * look.focus);
    let k = look.size();
    let r = rect.scaled(k);
    let mut tint = mix(SLAB_TINT, SLAB_HOVER, lit);
    tint[3] += 0.08 * look.press;
    shapes.glass_rect(s, r, CORNER, tint, 0.6 + 0.3 * lit);
    draw_focus_ring(shapes, s, r, CORNER, look.focus);
    if let Some(atlas) = atlas {
        label.centred_scaled(text, atlas, s, r, k, mix(SOFT, WHITE_TEXT, lit.max(0.4)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::colour_picker::Part;
    use super::super::{Shape, WEIGHTS};
    use super::*;

    /// A window with this many modules in each category, each with one switch.
    fn spec(per_category: &[usize]) -> HubSpec {
        let mut modules = Vec::new();
        for (c, &n) in per_category.iter().enumerate() {
            for k in 0..n {
                modules.push(ModuleSpec {
                    name: format!("Module {c}.{k}"),
                    symbol: Symbol::ALL[k % Symbol::ALL.len()],
                    about: "What it shows".into(),
                    category: c,
                    enabled: false,
                    note: None,
                    settings: vec![SettingSpec {
                        label: "Background".into(),
                        detail: String::new(),
                        control: ControlSpec::Switch,
                        value: 0,
                    }],
                });
            }
        }
        HubSpec {
            categories: (0..per_category.len())
                .map(|c| format!("Category {c}"))
                .collect(),
            modules,
            settings: vec![SectionSpec {
                title: "HUD".into(),
                settings: vec![SettingSpec {
                    label: "HUD Editor".into(),
                    detail: String::new(),
                    control: ControlSpec::Button {
                        label: "Edit HUD".into(),
                        enabled: true,
                    },
                    value: 0,
                }],
            }],
            info: vec![("About".into(), "A paragraph. ".repeat(30))],
            colour_presets: vec![
                ("Crimson".into(), 0xFFCF_2846),
                ("White".into(), 0xFFFF_FFFF),
                ("Gold".into(), 0xFFFF_AA00),
            ],
            recent_colours: Vec::new(),
        }
    }

    fn hub(per_category: &[usize]) -> (HubScreen, Fonts) {
        let fonts = Fonts::new(&WEIGHTS);
        let hub = HubScreen::new(UiScale::new(1600, 900), &fonts, spec(per_category));
        (hub, fonts)
    }

    fn click(hub: &mut HubScreen, fonts: &Fonts, x: f32, y: f32) -> Option<HubEvent> {
        hub.pointer(Some((x, y)));
        hub.mouse_down(x, y);
        hub.mouse_up(x, y, fonts)
    }

    fn inside(outer: Rect, r: Rect) -> bool {
        r.x >= outer.x
            && r.y >= outer.y
            && r.x + r.w <= outer.x + outer.w
            && r.y + r.h <= outer.y + outer.h
    }

    #[test]
    fn the_window_stands_in_the_middle_with_a_lane_for_each_category() {
        // (The second category has no modules: it has no lane.)
        let (mut hub, fonts) = hub(&[2, 0, 3]);
        let w = hub.window();
        assert_eq!((w.w, w.h), (WINDOW_W, WINDOW_H));
        assert_eq!((w.x + 0.5 * w.w, w.y + 0.5 * w.h), (800.0, 450.0));
        assert_eq!(hub.lanes.len(), 2);
        let r: Vec<Rect> = (0..5).map(|m| hub.slab_rect(m)).collect();
        // A lane's slabs stand side by side, the next lane under them.
        assert_eq!((r[1].x - r[0].x, r[1].y), (PITCH, r[0].y));
        assert_eq!((r[2].x, r[3].x - r[2].x), (r[0].x, PITCH));
        assert_eq!(r[2].y - r[0].y, SLAB_H + LANE_GAP + LANE_TITLE_H);
        assert!(r.iter().all(|s| inside(w, *s)), "{r:?}");
        assert!(inside(r[4], hub.switch_rect(4)));
        // The header: the logo, the tabs, Edit HUD, Done, from the left.
        let tabs = [HubTab::Modules, HubTab::Settings, HubTab::Info].map(|t| hub.tab_rect(t));
        assert!(hub.logo.x + hub.logo.w < tabs[0].x && tabs[0].x + tabs[0].w <= tabs[1].x);
        assert!(tabs[2].x + tabs[2].w < hub.edit_rect().x);
        assert!(hub.edit_rect().x + hub.edit_rect().w < hub.done_rect().x);
        for part in [hub.logo, tabs[0], tabs[2], hub.edit_rect(), hub.done_rect()] {
            assert!(inside(Rect { h: HEADER_H, ..w }, part), "{part:?}");
        }
        // Nothing fits badly, and nothing turns: no lane has more than shows.
        assert!(hub.cut_off().is_empty(), "{:?}", hub.cut_off());
        assert!((0..2).all(|l| hub.lane_max(l) == 0.0));
        assert_eq!(hub.max_scroll(), 0.0);
        // A window too small for it: it keeps the margin.
        hub.layout(UiScale::new(854, 480), &fonts);
        let (s, w) = (hub.scale, hub.window());
        assert_eq!(w.h, s.height - 2.0 * MARGIN);
        assert!(w.y == MARGIN && inside(w, hub.done_rect()));
    }

    #[test]
    fn a_click_on_the_switch_turns_a_module_on_and_one_on_the_slab_opens_its_settings() {
        let (mut hub, fonts) = hub(&[2, 2]);
        let sw = hub.switch_rect(2);
        let on = click(&mut hub, &fonts, sw.x + 0.5 * sw.w, sw.y + 0.5 * sw.h);
        assert_eq!(
            on,
            Some(HubEvent::Enabled {
                module: 2,
                on: true
            })
        );
        assert_eq!(hub.open(), None);
        // Just beside the switch is still the switch; the slab's other end is not.
        let off = click(&mut hub, &fonts, sw.x - 4.0, sw.y + 2.0);
        assert_eq!(
            off,
            Some(HubEvent::Enabled {
                module: 2,
                on: false
            })
        );
        let r = hub.slab_rect(2);
        assert_eq!(
            click(&mut hub, &fonts, r.x + 10.0, r.y + 10.0),
            Some(HubEvent::Turned)
        );
        assert_eq!((hub.tab(), hub.open()), (HubTab::Modules, Some(2)));
        // Its rows: the switch, then its own settings. The slabs take nothing now.
        let f = hub.module_frame;
        let show = click(&mut hub, &fonts, f.x + 40.0, f.y + 30.0);
        assert_eq!(
            show,
            Some(HubEvent::Enabled {
                module: 2,
                on: true
            })
        );
        let row = hub.detail.as_ref().unwrap().len();
        assert_eq!(row, 2);
        // (The click left the focus on the switch's row.)
        hub.key(HubKey::Down, true, &fonts);
        hub.key(HubKey::Activate, true, &fonts);
        let set = hub.key(HubKey::Activate, false, &fonts);
        let changed = HubEvent::ModuleSetting {
            module: 2,
            setting: 0,
            value: 1,
        };
        assert_eq!(set, Some(changed));
        // The way back, by its button and by Escape: the slab shows what was set.
        let back = hub.back_rect();
        assert_eq!(
            click(&mut hub, &fonts, back.x + 4.0, back.y + 4.0),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open(), None);
        assert!(hub.spec.modules[2].enabled && hub.spec.modules[2].settings[0].value == 1);
        hub.open_module(Some(1), &fonts);
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert_eq!(hub.open(), None);
        // With the lanes showing, Escape closes the window; so does Done.
        assert_eq!(hub.key(HubKey::Back, true, &fonts), Some(HubEvent::Done));
        let done = hub.done_rect();
        assert_eq!(
            click(&mut hub, &fonts, done.x + 4.0, done.y + 4.0),
            Some(HubEvent::Done)
        );
        let edit = hub.edit_rect();
        assert_eq!(
            click(&mut hub, &fonts, edit.x + 4.0, edit.y + 4.0),
            Some(HubEvent::EditHud)
        );
    }

    #[test]
    fn a_lane_with_more_slabs_than_fit_turns() {
        let (mut hub, fonts) = hub(&[9, 1]);
        let whole = hub.whole();
        assert_eq!(whole, 4);
        let max = hub.lane_max(0);
        assert_eq!(max, 9.0 * PITCH - SLAB_GAP - hub.view.w);
        assert_eq!(hub.lane_max(1), 0.0);
        hub.update(0.0);
        // At its start only the button onwards can be pressed.
        let (back, on) = (HubScreen::chevron(0, false), HubScreen::chevron(0, true));
        assert!(!hub.states.enabled(back) && hub.states.enabled(on));
        // The fifth slab shows in part, fading; the first stands whole.
        assert_eq!(hub.lane_fades(0), (0.0, SIDE_FADE));
        assert_eq!(hub.lane_fades(1), (0.0, 0.0));
        let r = hub.chevron_rect(0, true);
        assert_eq!(
            click(&mut hub, &fonts, r.x + 4.0, r.y + 4.0),
            Some(HubEvent::Turned)
        );
        hub.update(10.0);
        assert_eq!(hub.lanes[0].scroll, whole as f32 * PITCH);
        assert_eq!(hub.slab_rect(4).x, hub.view.x);
        assert_eq!(hub.lane_fades(0).0, 0.0);
        // A slab turned away takes no click.
        let first = hub.slab_rect(0);
        assert!(first.x + first.w < hub.view.x);
        // Once more: the end, the last slab's right edge on the view's.
        click(&mut hub, &fonts, r.x + 4.0, r.y + 4.0);
        hub.update(10.0);
        assert_eq!(hub.lanes[0].scroll, max);
        let last = hub.slab_rect(8);
        assert!((last.x + last.w - (hub.view.x + hub.view.w)).abs() < 1e-3);
        assert!(hub.states.enabled(back) && !hub.states.enabled(on));
        assert_eq!(hub.lane_fades(0), (SIDE_FADE, 0.0));
        // Shift and the wheel over the lane turn it a slab; the wheel alone does not
        // (and scrolls nothing here: both lanes show).
        hub.pointer(Some((last.x + 4.0, last.y + 4.0)));
        hub.wheel(1.0, 0.0, false);
        hub.update(10.0);
        assert_eq!((hub.lanes[0].scroll, hub.scroll), (max, 0.0));
        hub.wheel(1.0, 0.0, true);
        hub.wheel(0.0, -1.0, false);
        hub.update(10.0);
        assert!(hub.lanes[0].scroll < max - PITCH && hub.lanes[0].scroll % PITCH == 0.0);
        // The focus coming to a slab out of view turns its lane to it.
        hub.lanes[0].wish = 0.0;
        hub.update(10.0);
        hub.focus(hub.slab(6));
        hub.update(10.0);
        let r = hub.slab_rect(6);
        assert!(
            r.x >= hub.view.x && r.x + r.w <= hub.view.x + hub.view.w + 1e-3,
            "{r:?}"
        );
        assert_eq!(hub.lanes[0].scroll, 3.0 * PITCH);
        // Many lanes: the wheel scrolls them.
        let (mut hub, _) = super::tests::hub(&[1, 1, 1, 1, 1]);
        assert!(hub.max_scroll() > 0.0);
        let slab = hub.slab_rect(0);
        hub.pointer(Some((slab.x + 4.0, slab.y + 4.0)));
        hub.wheel(-1.0, 0.0, false);
        hub.update(10.0);
        assert_eq!(hub.scroll, WHEEL_STEP);
        hub.wheel(-100.0, 0.0, false);
        hub.update(10.0);
        assert_eq!(hub.scroll, hub.max_scroll());
        let last = hub.slab_rect(4);
        assert!(last.y + last.h <= hub.view.y + hub.view.h);
    }

    #[test]
    fn the_keys_move_over_the_slabs_as_they_stand() {
        let (mut hub, fonts) = hub(&[3, 2]);
        let press = |hub: &mut HubScreen, key| hub.key(key, true, &fonts);
        // The first arrow shows where the focus starts: on the tab that shows.
        press(&mut hub, HubKey::Down);
        assert_eq!(hub.states.focused(), Some(0));
        press(&mut hub, HubKey::Down);
        assert_eq!(hub.focused_module(), Some(0));
        press(&mut hub, HubKey::Right);
        press(&mut hub, HubKey::Right);
        press(&mut hub, HubKey::Right);
        assert_eq!(hub.focused_module(), Some(2));
        // Down from the third of a lane to a lane of two: its last.
        press(&mut hub, HubKey::Down);
        assert_eq!(hub.focused_module(), Some(4));
        press(&mut hub, HubKey::Down);
        press(&mut hub, HubKey::Left);
        assert_eq!(hub.focused_module(), Some(3));
        press(&mut hub, HubKey::Up);
        assert_eq!(hub.focused_module(), Some(0));
        // Up from the first lane: the header, and along it.
        press(&mut hub, HubKey::Up);
        assert_eq!(hub.states.focused(), Some(0));
        for _ in 0..9 {
            press(&mut hub, HubKey::Right);
        }
        assert_eq!(hub.states.focused(), Some(DONE));
        // Tab goes through all of it and around.
        press(&mut hub, HubKey::Next);
        assert_eq!(hub.focused_module(), Some(0));
        press(&mut hub, HubKey::Previous);
        press(&mut hub, HubKey::Previous);
        assert_eq!(hub.states.focused(), Some(EDIT));
        for _ in 0..7 {
            press(&mut hub, HubKey::Next);
        }
        assert_eq!(hub.states.focused(), Some(0));
        // Enter on a slab opens its settings, and Escape comes back to it.
        press(&mut hub, HubKey::Down);
        press(&mut hub, HubKey::Right);
        press(&mut hub, HubKey::Activate);
        assert_eq!(
            hub.key(HubKey::Activate, false, &fonts),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open(), Some(1));
        press(&mut hub, HubKey::Back);
        assert_eq!((hub.open(), hub.focused_module()), (None, Some(1)));
        assert!(hub.states.focus_visible());
    }

    #[test]
    fn the_tabs_turn_and_the_settings_rows_are_pressed() {
        let (mut hub, fonts) = hub(&[2]);
        hub.open_module(Some(0), &fonts);
        hub.key(HubKey::TabRight, true, &fonts);
        assert_eq!((hub.tab(), hub.open()), (HubTab::Settings, None));
        // The row's button.
        let f = hub.settings_frame;
        hub.key(HubKey::Down, true, &fonts);
        hub.key(HubKey::Activate, true, &fonts);
        let pressed = hub.key(HubKey::Activate, false, &fonts);
        let edit = HubEvent::Setting(SettingsEvent::Pressed { setting: 0 });
        assert_eq!(pressed, Some(edit));
        assert!(f.w <= ROWS_W && inside(hub.window(), f));
        let info = hub.tab_rect(HubTab::Info);
        assert_eq!(
            click(&mut hub, &fonts, info.x + 4.0, info.y + 4.0),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.tab(), HubTab::Info);
        // The paragraph is broken into lines no wider than the rows.
        let lines = &hub.info[0].lines;
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| l.width(&hub.scale) <= f.w + 1e-3));
        // Page Up at the first tab stays there; Escape closes from any tab.
        hub.key(HubKey::TabLeft, true, &fonts);
        hub.key(HubKey::TabLeft, true, &fonts);
        hub.key(HubKey::TabLeft, true, &fonts);
        assert_eq!(hub.tab(), HubTab::Modules);
        hub.show_tab(HubTab::Info);
        assert_eq!(hub.key(HubKey::Back, true, &fonts), Some(HubEvent::Done));
        // The window draws: glass under everything, the slabs' too.
        hub.show_tab(HubTab::Modules);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        hub.draw(&mut shapes, &mut text, None, Some(3), Some(4));
        let glass = shapes.shapes().iter().filter(|s| s.glass).count();
        // (The window, Edit HUD, Done, two slabs.)
        assert_eq!(glass, 5);
        assert!(shapes.shapes()[0].glass && shapes.shapes()[1].image.is_some());
        // Each slab has its module's symbol out of the sheet, dimmed while it is off.
        let symbols: Vec<&Shape> = shapes
            .shapes()
            .iter()
            .filter(|s| s.image.is_some_and(|i| i.texture == 4))
            .collect();
        assert_eq!(symbols.len(), 2);
        for (m, shape) in symbols.iter().enumerate() {
            let slab = hub.slab_rect(m);
            assert_eq!(shape.image.unwrap().uv, Symbol::ALL[m].uv());
            assert_eq!(shape.fill, [SYMBOL_OFF; 4]);
            let [x0, y0, x1, y1] = shape.rect;
            let px = hub.scale.px;
            assert!((x1 - x0 - SYMBOL * px).abs() < 1e-3 && (y1 - y0 - SYMBOL * px).abs() < 1e-3);
            assert!(x0 >= slab.x * px && y1 <= (slab.y + slab.h) * px);
            // Clear of the switch beside it.
            assert!(x1 < hub.switch_rect(m).x * px);
        }
        // Without the sheet (not on the GPU yet) the slabs come without them.
        shapes.clear();
        hub.draw(&mut shapes, &mut text, None, Some(3), None);
        assert_eq!(
            shapes.shapes().iter().filter(|s| s.image.is_some()).count(),
            1
        );
    }
    /// A window of two modules, the first with a colour after its switch.
    fn with_colour() -> (HubScreen, Fonts) {
        let fonts = Fonts::new(&WEIGHTS);
        let mut spec = spec(&[2]);
        spec.modules[0].settings.push(SettingSpec {
            label: "Text Colour".into(),
            detail: String::new(),
            control: ControlSpec::Colour,
            value: 0xFFFF_FFFF,
        });
        (HubScreen::new(UiScale::new(1600, 900), &fonts, spec), fonts)
    }

    #[test]
    fn a_colour_row_opens_the_picker_which_has_the_keys_until_it_closes() {
        let (mut hub, fonts) = with_colour();
        hub.open_module(Some(0), &fonts);
        // Show, Background, then the colour's row: Enter opens the picker, its focus
        // showing on the square.
        for _ in 0..3 {
            hub.key(HubKey::Down, true, &fonts);
        }
        assert_eq!(hub.key(HubKey::Activate, true, &fonts), None);
        assert_eq!(
            hub.key(HubKey::Activate, false, &fonts),
            Some(HubEvent::Turned)
        );
        let picker = hub.picker().unwrap();
        assert_eq!(
            (picker.focus(), picker.colour()),
            ((Part::Square, true), 0xFFFF_FFFF)
        );
        assert!(inside(hub.window(), picker.panel()));
        // The keys are the picker's: the tabs stay; an arrow changes the colour at once.
        hub.key(HubKey::TabRight, true, &fonts);
        assert_eq!(hub.tab(), HubTab::Modules);
        let e = hub.key(HubKey::Down, true, &fonts);
        let darker = hub.picker().unwrap().colour();
        assert_ne!(darker, 0xFFFF_FFFF);
        let set = HubEvent::ModuleSetting {
            module: 0,
            setting: 1,
            value: darker as usize,
        };
        assert_eq!(e, Some(set));
        assert_eq!(hub.spec.modules[0].settings[1].value, darker as usize);
        assert_eq!(hub.detail.as_ref().unwrap().value(2), Some(darker as usize));
        // Escape closes it, not the module's page: the colour is the first of those
        // picked last, the focus back on its row.
        assert_eq!(
            hub.key(HubKey::Back, true, &fonts),
            Some(HubEvent::ColourUsed(darker))
        );
        hub.key(HubKey::Back, false, &fonts);
        assert!(hub.picker().is_none() && hub.open() == Some(0));
        assert_eq!(hub.spec.recent_colours, [darker]);
        let rows = hub.detail.as_ref().unwrap();
        assert_eq!(
            (rows.focused(), rows.states.focus_visible()),
            (Some(2), true)
        );
        // Opened by the pointer on the row; a click outside it closes it, and the
        // window's own buttons under that click take nothing. Unchanged, nothing is
        // picked.
        let f = hub.module_frame;
        let row = (f.x + 40.0, f.y + 2.0 * 68.0 + 30.0);
        assert_eq!(
            click(&mut hub, &fonts, row.0, row.1),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.picker().unwrap().focus(), (Part::Square, false));
        let done = hub.done_rect();
        hub.pointer(Some((done.x + 4.0, done.y + 4.0)));
        assert_eq!(
            hub.mouse_down(done.x + 4.0, done.y + 4.0),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.mouse_up(done.x + 4.0, done.y + 4.0, &fonts), None);
        assert!(hub.picker().is_none() && hub.open() == Some(0));
        assert_eq!(hub.spec.recent_colours, [darker]);
        // Opened by the pointer and left by the keys: the row's focus shows.
        click(&mut hub, &fonts, row.0, row.1);
        for key in [HubKey::Next, HubKey::Back] {
            hub.key(key, true, &fonts);
            hub.key(key, false, &fonts);
        }
        let rows = hub.detail.as_ref().unwrap();
        assert!(hub.picker().is_none());
        assert_eq!(
            (rows.focused(), rows.states.focus_visible()),
            (Some(2), true)
        );
        // A drag on the square is the setting's as it goes.
        click(&mut hub, &fonts, row.0, row.1);
        let sq = hub.picker().unwrap().square_rect();
        // (Dragged past its corner: held at it.)
        let (x, y) = (sq.x + sq.w + 5.0, sq.y - 5.0);
        hub.pointer(Some((sq.x + 1.0, sq.y + 1.0)));
        let e = hub.mouse_down(sq.x + 1.0, sq.y + 1.0);
        assert!(matches!(
            e,
            Some(HubEvent::ModuleSetting { setting: 1, .. })
        ));
        assert!(hub.dragging());
        let e = hub.pointer(Some((x, y)));
        let red = HubEvent::ModuleSetting {
            module: 0,
            setting: 1,
            value: 0xFFFF_0000,
        };
        assert_eq!(e, Some(red));
        hub.wheel(1.0, 0.0, false);
        assert_eq!(hub.mouse_up(x, y, &fonts), None);
        assert!(!hub.dragging() && hub.picker().is_some());
        // It is drawn over the rows, the window veiled under it.
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        hub.draw(&mut shapes, &mut text, None, Some(3), None);
        let all = shapes.shapes();
        let px = |r: Rect| super::super::px_rect(&hub.scale, r);
        let veil = all
            .iter()
            .position(|s| s.rect == px(hub.window()) && s.fill == PICKER_VEIL);
        let panel = all
            .iter()
            .position(|s| s.glass && s.rect == px(hub.picker().unwrap().panel()));
        assert!(veil.unwrap() < panel.unwrap(), "{veil:?} {panel:?}");
        // Going back to the slabs puts it away; so does the window closing (the client
        // asks it first what was picked).
        hub.open_module(None, &fonts);
        assert!(hub.picker().is_none());
        assert_eq!(hub.close_picker(), None);
        hub.open_module(Some(0), &fonts);
        click(&mut hub, &fonts, row.0, row.1);
        assert_eq!(hub.close_picker(), Some(HubEvent::Turned));
        // Rows of other kinds open nothing.
        click(&mut hub, &fonts, row.0, f.y + 68.0 + 30.0);
        assert!(hub.picker().is_none());
    }
}
