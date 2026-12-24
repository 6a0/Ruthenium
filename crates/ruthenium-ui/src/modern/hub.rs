//! Ruthenium Options: a glass window in the middle of the screen, over the veiled world.
//!
//! Its header has the logo, three tabs (Modules, Profiles, Settings), Edit HUD and Done.
//!
//! **Modules** has a lane for each category, one under the other. A lane is a carousel
//! of its modules, each a glass slab with the module's symbol (see [`Symbol`]) and its
//! switch over its name and how many settings it has. Where a lane has more slabs than fit, the next one
//! shows faded at the end, and two small buttons over the lane (or Shift and the wheel,
//! or a sideways wheel) turn it a windowful on. The wheel scrolls the lanes. A click on
//! a slab's switch turns the module on or off; a click anywhere else on the slab opens
//! its settings in the window, with a way back.
//!
//! A search field stands in the header between the tabs and Edit HUD (where the header
//! has no room for it, over the lanes instead). What is typed into it filters the lanes
//! to the modules it finds by their names, ids, categories, settings' labels and the
//! lines about them (see [`super::search`]): each lane keeps its category, sorted best
//! first, the lane with the best first; a line over them says how many were found, or
//! that none were. A slab found only by a setting says which on its last line, and its
//! page opens with that setting's row in focus. Ctrl+F goes to the field from anywhere
//! in the window (turning to the lanes), and typing over the lanes starts a search.
//! Enter in the field opens the first module found, Down goes to the lanes and Up from
//! the first lane comes back; Escape clears the search (and leaves the field) before it
//! goes back or closes. The search lasts while the window is open; it is new each time
//! the window opens.
//!
//! **Profiles** has a slab for each HUD profile: its icon (an item, drawn by the
//! renderer where [`HubScreen::icons`] says) or its initial, its name, and a dot that is
//! full on the profile chosen; a click on the dot uses it, anywhere else on the slab opens
//! its page (its name, icon and servers; Use, Duplicate and Delete, which asks for a
//! second press). The last slab makes a new profile. The icon is chosen on an
//! [`ItemPicker`] over the page.
//!
//! **Settings** has what is Ruthenium's own and not a module's, and under its rows a few
//! faint lines: the version, where the profiles are kept and the disclaimer. Its rows,
//! and a module's settings, are a [`SettingsScreen`]'s.
//!
//! The arrows move over the slabs as they stand (Left and Right along a lane, Up and
//! Down between lanes, and up from the first to the search field), Tab goes through
//! everything, Enter opens the focused slab; Page Up and Page Down turn the tabs; Escape
//! clears the search, goes back from a module's settings, and closes the window
//! otherwise.
//!
//! A colour setting's row shows a swatch; pressing it opens a [`ColourPicker`] over the
//! window, which has the keys and the pointer until it closes (Done, Escape, a click
//! outside it), the focus back on the row.

use std::sync::Arc;

use super::colour_picker::{ColourPicker, Part, PickerEvent, PickerKey, remember};
use super::form::TextField;
use super::form::wrap_to;
use super::item_picker::{HubIcon, ItemPart, ItemPicker, ItemPickerEvent, PickerItem};
use super::search::{Query, Rank, SearchField, Searched};
use super::settings::{
    ACCENT, CONFLICT_TEXT, GRID_SWITCH_H, GRID_SWITCH_W, HAIRLINE, SEGMENT_ON, TRACK_OFF,
    draw_grid_switch, smooth,
};
use super::symbol::Symbol;
use super::{
    ButtonLook, ButtonStates, ControlSpec, Ease, EditKey, FAINT, Key, Rect, SOFT, SectionSpec,
    SettingSpec, SettingsEvent, SettingsScreen, ShapeList, Text, UiScale, WHITE_TEXT,
    draw_focus_ring, mix, px_rect,
};
use crate::Clip;
use crate::hud::{HudExtras, HudSprite};
use crate::text::{Fonts, GlyphAtlas, TextList, TextStyle, Weight};
use crate::{NO_TEXTURE, Quad};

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
/// The search field: its width at most, the least it may be in the header, and its gap
/// to the tabs and to Edit HUD there; where the header has no room for it, the bar it
/// stands in over the lanes.
const SEARCH_W: f32 = 236.0;
const SEARCH_MIN: f32 = 168.0;
const SEARCH_GAP: f32 = 14.0;
const SEARCH_BAR_H: f32 = 56.0;
const SEARCH_HINT: &str = "Search modules";
/// Over the lanes a search found: the line saying how many.
const FOUND_H: f32 = 30.0;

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
/// A HUD module's page: a well with its live (or sample) picture between the bar with
/// the way back and its rows, padded inside, scaled up to this factor so a one-line
/// module reads well without filling the well; shown only while the rows keep room.
/// The well is as tall as the module at [`PREVIEW_NATURAL`] UI units a GUI unit, within
/// [`PREVIEW_MIN_H`] and [`PREVIEW_MAX_H`] (a tall module such as Armour Status is not
/// squeezed into a one-line module's well).
const PREVIEW_NATURAL: f32 = 1.25;
const PREVIEW_MIN_H: f32 = 72.0;
const PREVIEW_MAX_H: f32 = 150.0;
const PREVIEW_GAP: f32 = 12.0;
const PREVIEW_PAD: f32 = 10.0;
const PREVIEW_RADIUS: f32 = 10.0;
const PREVIEW_MAX_SCALE: f32 = 2.5;
const PREVIEW_MIN_ROWS: f32 = 220.0;
const PREVIEW_TEXT_SIZE: f32 = 10.0;
const PREVIEW_GLYPH_H: f32 = 8.0;
const PREVIEW_OFF: f32 = 0.72;
const PREVIEW_WELL: [f32; 4] = [0.02, 0.03, 0.08, 0.36];
const PREVIEW_RING: [f32; 4] = [0.85, 0.88, 1.0, 0.09];
const PREVIEW_SLOT: [f32; 4] = [0.85, 0.88, 1.0, 0.14];
const PREVIEW_SLOT_MARK: [f32; 4] = [0.85, 0.88, 1.0, 0.28];
/// How far the pointer must move horizontally on a lane before a carousel drag starts
/// (leaving normal slab and switch clicks unaffected).
const LANE_DRAG_THRESHOLD: f32 = 7.0;
/// A lane's title, over its slabs; from a lane to the next; over the first lane and
/// under the last.
const LANE_TITLE_H: f32 = 40.0;
const LANE_GAP: f32 = 14.0;
const LIST_TOP: f32 = 6.0;
const LIST_BOTTOM: f32 = 24.0;
const CHEVRON: f32 = 28.0;
const SWITCH_W: f32 = GRID_SWITCH_W;
const SWITCH_H: f32 = GRID_SWITCH_H;
/// Around a slab's switch, a click is still the switch's.
const SWITCH_GRAB: f32 = 8.0;
/// A profile's dot (full on the one chosen), and its icon in its symbol's place.
const DOT: f32 = 24.0;
const DOT_INSET: f32 = 6.0;
const ICON: f32 = 44.0;
/// The icon beside the name over a profile's page.
const TITLE_ICON: f32 = 28.0;
/// The longest a button's words on a profile's page are, in characters.
const ROW_WORDS: usize = 28;

/// A module's settings: the rows' width, and the bar over them with the way back.
const ROWS_W: f32 = 680.0;
/// The Settings tab's faint lines under its rows: their size and their pitch.
const FOOTER_SIZE: f32 = 12.0;
const FOOTER_LINE: f32 = 17.0;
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

/// A filled rectangle inside a module slab's preview (in module GUI units, `0..size`).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewFill {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    /// Corner radius in module GUI units (0 for sharp rectangles).
    pub radius: f32,
}

/// A line of text inside a module slab's preview (in module GUI units).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewText {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub color: [f32; 4],
    pub shadow: bool,
}

/// An item icon inside a module slab's preview (16 GUI units square at scale 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewItem {
    pub item: i32,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

/// A client texture (such as a server icon) inside a module slab's preview.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewImage {
    pub rect: [f32; 4],
    pub texture: u32,
    pub color: [f32; 4],
}

/// A live or sample drawing of a HUD module, rendered scaled and clipped on its slab.
#[derive(Debug, Clone, PartialEq)]
pub struct SlabPreview {
    /// Natural bounds in module GUI units (`[width, height]`, both positive).
    pub size: [f32; 2],
    pub fills: Vec<PreviewFill>,
    pub images: Vec<PreviewImage>,
    pub items: Vec<PreviewItem>,
    pub texts: Vec<PreviewText>,
}

fn argb_to_rgba(c: u32) -> [f32; 4] {
    [
        ((c >> 16) & 0xFF) as f32 / 255.0,
        ((c >> 8) & 0xFF) as f32 / 255.0,
        (c & 0xFF) as f32 / 255.0,
        ((c >> 24) & 0xFF) as f32 / 255.0,
    ]
}

fn effect_badge_colour(id: i32) -> [f32; 4] {
    match id {
        0 => [0.20, 0.92, 1.0, 0.88],   // Speed
        1 => [0.35, 0.42, 0.51, 0.88],  // Slowness
        2 => [0.85, 0.75, 0.26, 0.88],  // Haste
        4 => [1.0, 0.78, 0.15, 0.88],   // Strength
        9 => [0.80, 0.36, 0.67, 0.88],  // Regeneration
        10 => [0.57, 0.27, 0.23, 0.88], // Resistance
        11 => [1.0, 0.60, 0.0, 0.88],   // Fire Resistance
        12 => [0.18, 0.32, 0.60, 0.88], // Water Breathing
        15 => [0.36, 0.43, 0.88, 0.88], // Night Vision
        18 => [0.31, 0.58, 0.19, 0.88], // Poison
        _ => [0.55, 0.68, 1.0, 0.85],
    }
}

fn shape_quad_fill(q: &Quad) -> Option<PreviewFill> {
    let corners = q.corners();
    let (mut x0, mut y0) = (f32::INFINITY, f32::INFINITY);
    let (mut x1, mut y1) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for [x, y] in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    if !(x1 > x0 && y1 > y0) {
        return None;
    }
    let sa = q.shape_alpha();
    let avg = ((sa & 0xFF) + ((sa >> 8) & 0xFF) + ((sa >> 16) & 0xFF) + ((sa >> 24) & 0xFF)) as f32
        / (4.0 * 255.0);
    let mut color = argb_to_rgba(q.color);
    color[3] *= avg;
    (color[3] > 0.002).then_some(PreviewFill {
        rect: [x0, y0, x1, y1],
        color,
        radius: 0.5 * (x1 - x0).min(y1 - y0),
    })
}

impl SlabPreview {
    /// Captures what a HUD module drew into `extras` at natural size `size`.
    /// Returns `None` if `size` is empty or nothing was drawn.
    pub fn from_extras(size: [f32; 2], extras: &HudExtras) -> Option<SlabPreview> {
        if !size[0].is_finite() || !size[1].is_finite() || size[0] <= 0.0 || size[1] <= 0.0 {
            return None;
        }
        // The space look's slabs, under all the rest as on the HUD.
        let mut fills: Vec<PreviewFill> = extras
            .slabs()
            .iter()
            .filter(|s| s.rect[2] > s.rect[0] && s.rect[3] > s.rect[1])
            .map(|s| PreviewFill {
                rect: s.rect,
                color: argb_to_rgba(s.color),
                radius: s.radius,
            })
            .collect();
        let mut images = Vec::new();
        for q in extras.quads() {
            if q.texture == NO_TEXTURE {
                let [x0, y0, x1, y1] = q.rect;
                if x1 > x0 && y1 > y0 {
                    fills.push(PreviewFill {
                        rect: q.rect,
                        color: argb_to_rgba(q.color),
                        radius: 0.0,
                    });
                }
            } else if q.is_shape() {
                if let Some(fill) = shape_quad_fill(q) {
                    fills.push(fill);
                }
            } else if let Some(sprite) = extras.sprite_of(q) {
                let [x0, y0, x1, y1] = q.rect;
                let (w, h) = (x1 - x0, y1 - y0);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let alpha = argb_to_rgba(q.color)[3];
                match sprite {
                    HudSprite::Effect(id) => {
                        let mut c = effect_badge_colour(id);
                        c[3] *= alpha;
                        fills.push(PreviewFill {
                            rect: q.rect,
                            color: c,
                            radius: 0.25 * w.min(h),
                        });
                        let inset = 0.28 * w.min(h);
                        fills.push(PreviewFill {
                            rect: [x0 + inset, y0 + inset, x1 - inset, y1 - inset],
                            color: [1.0, 1.0, 1.0, 0.55 * alpha],
                            radius: 0.5 * (w - 2.0 * inset).max(0.0),
                        });
                    }
                    HudSprite::EmptySlot(_) => {
                        let mut outer = PREVIEW_SLOT;
                        outer[3] *= alpha;
                        let mut inner = PREVIEW_SLOT_MARK;
                        inner[3] *= alpha;
                        fills.push(PreviewFill {
                            rect: q.rect,
                            color: outer,
                            radius: 2.0,
                        });
                        let inset = 0.28 * w.min(h);
                        fills.push(PreviewFill {
                            rect: [x0 + inset, y0 + inset, x1 - inset, y1 - inset],
                            color: inner,
                            radius: 1.5,
                        });
                    }
                }
            } else {
                let [x0, y0, x1, y1] = q.rect;
                if x1 > x0 && y1 > y0 {
                    images.push(PreviewImage {
                        rect: q.rect,
                        texture: q.texture,
                        color: argb_to_rgba(q.color),
                    });
                }
            }
        }
        let items: Vec<PreviewItem> = extras
            .items()
            .iter()
            .filter(|i| !i.stack.is_empty())
            .map(|i| PreviewItem {
                item: i.stack.item,
                x: i.x,
                y: i.y,
                scale: i.scale,
            })
            .collect();
        let texts: Vec<PreviewText> = extras
            .texts()
            .iter()
            .chain(extras.space_texts())
            .filter(|t| !t.text.is_empty())
            .map(|t| PreviewText {
                text: t.text.clone(),
                x: t.x,
                y: t.y,
                scale: t.scale,
                color: argb_to_rgba(t.color),
                shadow: t.shadow,
            })
            .collect();
        if fills.is_empty() && images.is_empty() && items.is_empty() && texts.is_empty() {
            return None;
        }
        Some(SlabPreview {
            size,
            fills,
            images,
            items,
            texts,
        })
    }
}

/// A module on the Modules tab.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleSpec {
    pub name: String,
    /// Its id (in the profile's files): searched as its name is.
    pub id: String,
    /// What its slab shows for it when it has no HUD preview.
    pub symbol: Symbol,
    /// A live or sample drawing of the HUD module (`None` for non-HUD modules).
    pub preview: Option<SlabPreview>,
    /// A line saying what it shows: under Show, among its settings.
    pub about: String,
    /// Its place in [`HubSpec::categories`].
    pub category: usize,
    pub enabled: bool,
    /// Why it does not show even when it is on (the server does not allow it).
    pub note: Option<String>,
    pub settings: Vec<SettingSpec>,
}

/// A HUD profile on the Profiles tab.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileSpec {
    pub name: String,
    /// The item its slab shows (by its id in the game's registry), if it has one.
    pub icon: Option<i32>,
    /// That item's name in words, or "None".
    pub icon_name: String,
    /// Where it has no item: the favicon of (the first of) its servers in the server
    /// list, as a texture index, once the renderer has it.
    pub favicon: Option<u32>,
    /// Its servers in one line ("" for none).
    pub servers: String,
    /// The player chose it.
    pub chosen: bool,
    /// It is the one in use (the chosen one, or the server's).
    pub in_use: bool,
    pub modules_on: usize,
}

/// What a profile's slab or page asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileAction {
    /// Use profile `p` from now on.
    Use(usize),
    /// Make a new profile.
    New,
    /// Set its name, or its servers, in a form.
    Rename(usize),
    Servers(usize),
    /// Its icon is this item now (or none).
    Icon(usize, Option<i32>),
    Duplicate(usize),
    /// Delete it (pressed twice).
    Delete(usize),
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HubSpec {
    /// The lanes' titles, in their order; one without modules has no lane.
    pub categories: Vec<String>,
    pub modules: Vec<ModuleSpec>,
    /// The Settings tab.
    pub settings: Vec<SectionSpec>,
    /// The faint lines under the Settings tab's rows (each wrapped to the rows' width).
    pub footer: Vec<String>,
    /// The colours a colour picker offers first, by name.
    pub colour_presets: Vec<(String, u32)>,
    /// The colours picked last, newest first.
    pub recent_colours: Vec<u32>,
    /// The HUD profiles, in the order their slabs show.
    pub profiles: Vec<ProfileSpec>,
    /// Profiles are kept in files: they can be made, copied and deleted.
    pub profiles_kept: bool,
    /// The items an icon can be, and the one in the main hand.
    pub items: Arc<Vec<PickerItem>>,
    pub held_item: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubTab {
    Modules,
    Profiles,
    Settings,
}

const TABS: [(&str, HubTab); 3] = [
    ("Modules", HubTab::Modules),
    ("Profiles", HubTab::Profiles),
    ("Settings", HubTab::Settings),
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
    /// A profile's slab or page asked for something.
    Profile(ProfileAction),
    /// A module's Reset was pressed twice: all its settings back to their defaults.
    ResetModule(usize),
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
/// then two buttons for each category's lane, then the modules' slabs, then the
/// profiles' (and the new one's). The search field has the keys while it has the
/// focus; the button that clears it takes only the pointer.
const DONE: usize = 3;
const EDIT: usize = 4;
const BACK: usize = 5;
const SEARCH: usize = 6;
const CLEAR: usize = 7;
const FIXED: usize = 8;

#[derive(Debug, Clone)]
struct Lane {
    /// Its category, in [`HubSpec::categories`].
    category: usize,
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
    /// How many settings it has; or why it does not show though it is on; or, found by
    /// the search through one of its settings, which (`why`).
    hint: Text,
    why: Option<usize>,
    lane: usize,
    /// Its place in the lane.
    place: usize,
    /// The search did not find it: it is in no lane.
    hidden: bool,
    /// Where the switch's knob shows (eased towards on or off).
    knob: Ease,
}

/// A horizontal pointer drag on a category lane's carousel.
#[derive(Debug, Clone, Copy)]
struct LaneDrag {
    lane: usize,
    start: (f32, f32),
    start_scroll: f32,
    active: bool,
}

/// A profile's slab.
#[derive(Debug, Clone)]
struct ProfileSlab {
    name: Text,
    hint: Text,
    /// Its initial, where it has no icon.
    initial: Text,
    /// How full its dot shows (eased towards chosen or not).
    dot: Ease,
}

/// The rows of a profile's page.
const ROW_NAME: usize = 0;
const ROW_ICON: usize = 1;
const ROW_SERVERS: usize = 2;
const ROW_USE: usize = 3;
const ROW_DUPLICATE: usize = 4;
const ROW_DELETE: usize = 5;

/// `words` shaped, cut with an ellipsis where they are wider than `room` (UI units).
fn fitted(fonts: &Fonts, words: &str, s: &UiScale, size: f32, weight: Weight, room: f32) -> Text {
    let whole = Text::new(fonts, words, s, size, weight, 0.0);
    if whole.width(s) <= room {
        return whole;
    }
    let chars: Vec<char> = words.chars().collect();
    for n in (1..chars.len()).rev() {
        let head: String = chars[..n].iter().collect();
        let t = Text::new(
            fonts,
            &format!("{}\u{2026}", head.trim_end()),
            s,
            size,
            weight,
            0.0,
        );
        if t.width(s) <= room {
            return t;
        }
    }
    Text::new(fonts, "\u{2026}", s, size, weight, 0.0)
}

/// Words cut to `ROW_WORDS` characters, with an ellipsis where they were cut.
fn cut_words(s: &str) -> String {
    if s.chars().count() <= ROW_WORDS {
        return s.to_owned();
    }
    let head: String = s.chars().take(ROW_WORDS - 1).collect();
    format!("{}\u{2026}", head.trim_end())
}

/// The last row of a module's page: all its settings back to their defaults, on a
/// second press (`armed`: pressed once).
fn reset_row(armed: bool) -> SettingSpec {
    SettingSpec {
        label: "Reset Settings".into(),
        detail: "Every setting here back to its default".into(),
        control: ControlSpec::Button {
            label: if armed { "Press Again" } else { "Reset" }.into(),
            enabled: true,
        },
        value: 0,
        tooltip: None,
    }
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
    /// Where the lanes show; where the profiles' slabs do (lower than the lanes where
    /// the search field stands over them).
    view: Rect,
    profiles_view: Rect,
    /// Where a module's rows show, and the Settings tab's.
    module_frame: Rect,
    settings_frame: Rect,
    tab_labels: Vec<Text>,
    done_label: Text,
    edit_label: Text,
    back_label: Text,
    back_profiles: Text,
    chevrons: [Text; 2],
    /// Where the tabs' highlight is, in tabs.
    glide: f32,
    lanes: Vec<Lane>,
    /// Each category's lane's title.
    titles: Vec<Text>,
    slabs: Vec<Slab>,
    /// The search field, and whether it stands in the header (else over the lanes).
    search: SearchField,
    search_in_header: bool,
    /// What the search looks for, and how each module ranks by it (`None`: not found).
    query: Option<Query>,
    ranks: Vec<Option<Rank>>,
    /// Where the list and each category's lane stood before the search began.
    browse: Option<(f32, Vec<(usize, f32)>)>,
    /// How many were found, or that none were, and what clears the search.
    found_line: Text,
    nothing: [Text; 2],
    content_h: f32,
    scroll: f32,
    scroll_target: f32,
    /// The open module's rows (its switch first), its name and what keeps it hidden.
    detail: Option<SettingsScreen>,
    detail_name: Option<Text>,
    detail_note: Option<Text>,
    /// The open HUD module's preview's lines, shaped at the well's scale.
    detail_preview: Vec<Text>,
    /// Each module's rows that show only while another of its settings has some values
    /// ([`Self::set_module_conditions`]).
    module_conditions: Vec<Vec<super::settings::RowWhen>>,
    settings: SettingsScreen,
    /// The Settings tab's faint lines under its rows.
    footer: Vec<Text>,
    /// The colour picker over the open module's rows, and the row it is for.
    picker: Option<(usize, ColourPicker)>,
    /// The profile whose page shows, on the Profiles tab.
    open_profile: Option<usize>,
    profile_slabs: Vec<ProfileSlab>,
    /// The new profile's slab: its name, its line, its mark.
    new_slab: [Text; 3],
    profiles_title: Text,
    /// How far the profiles' slabs are scrolled, and are to be; how tall they are.
    profile_scroll: f32,
    profile_scroll_target: f32,
    profiles_h: f32,
    /// The item picker over the open profile's page.
    item_picker: Option<ItemPicker>,
    /// Delete was pressed once on the open profile's page.
    delete_armed: bool,
    /// The open module's Reset was pressed once: the next press resets.
    reset_armed: bool,
    /// An active or pending horizontal carousel drag on a category lane.
    lane_drag: Option<LaneDrag>,
    pointer: Option<(f32, f32)>,
    /// How far what is under the header has come, from 0 to 1.
    shown: f32,
    still: bool,
    /// Edit HUD can be pressed (there is a world).
    edit_hud: bool,
}

impl HubScreen {
    pub fn new(scale: UiScale, fonts: &Fonts, spec: HubSpec) -> HubScreen {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let lanes = spec.categories.len();
        let mut settings = SettingsScreen::framed(scale, fonts, NO_RECT, spec.settings.clone());
        settings.set_grid(true, fonts);
        settings.set_typed_values(true);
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
            edit_hud: true,
            back: NO_RECT,
            view: NO_RECT,
            profiles_view: NO_RECT,
            module_frame: NO_RECT,
            settings_frame: NO_RECT,
            tab_labels: Vec::new(),
            done_label: blank(),
            edit_label: blank(),
            back_label: blank(),
            back_profiles: blank(),
            chevrons: [blank(), blank()],
            glide: 0.0,
            lanes: Vec::new(),
            titles: Vec::new(),
            slabs: Vec::new(),
            search: SearchField::new(scale, fonts, SEARCH_HINT),
            search_in_header: true,
            query: None,
            ranks: Vec::new(),
            browse: None,
            found_line: blank(),
            nothing: [blank(), blank()],
            content_h: 0.0,
            scroll: 0.0,
            scroll_target: 0.0,
            detail: None,
            detail_name: None,
            detail_note: None,
            detail_preview: Vec::new(),
            module_conditions: Vec::new(),
            settings,
            footer: Vec::new(),
            picker: None,
            open_profile: None,
            profile_slabs: Vec::new(),
            new_slab: [blank(), blank(), blank()],
            profiles_title: blank(),
            profile_scroll: 0.0,
            profile_scroll_target: 0.0,
            profiles_h: 0.0,
            item_picker: None,
            delete_armed: false,
            reset_armed: false,
            lane_drag: None,
            pointer: None,
            shown: 1.0,
            still: false,
            spec,
        };
        hub.layout(scale, fonts);
        for (slab, module) in hub.slabs.iter_mut().zip(&hub.spec.modules) {
            slab.knob.value = f32::from(u8::from(module.enabled));
        }
        for (slab, profile) in hub.profile_slabs.iter_mut().zip(&hub.spec.profiles) {
            slab.dot.value = f32::from(u8::from(profile.chosen));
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
        self.back_profiles = label("\u{2039}  Profiles");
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
        self.profiles_view = self.view;
        // The search field: in the header between the tabs and Edit HUD where it has the
        // room, else in a bar over the lanes.
        let tabs_end = self.tabs[2].x + TAB_W;
        let room = self.edit.x - tabs_end - 2.0 * SEARCH_GAP;
        self.search_in_header = room >= SEARCH_MIN;
        let field = if self.search_in_header {
            let w = SEARCH_W.min(room);
            Rect {
                x: self.edit.x - SEARCH_GAP - w,
                y: button_y,
                w,
                h: BUTTON_H,
            }
        } else {
            self.view.y += SEARCH_BAR_H;
            self.view.h = (self.view.h - SEARCH_BAR_H).max(1.0);
            Rect {
                x: self.view.x,
                y: body_y + 0.5 * (SEARCH_BAR_H - BUTTON_H) + 4.0,
                w: SEARCH_W.min(self.view.w),
                h: BUTTON_H,
            }
        };
        self.search.layout(scale, fonts, field, SEARCH_HINT);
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
        let column = rows_w * scale.px;
        let small = TextStyle {
            size: FOOTER_SIZE * scale.px,
            weight: Weight::REGULAR,
            tracking: 0.0,
        };
        self.footer = self
            .spec
            .footer
            .iter()
            .flat_map(|l| wrap_to(fonts, l, small, column))
            .map(|l| Text::new(fonts, &l, s, FOOTER_SIZE, Weight::REGULAR, 0.0))
            .collect();
        let footer_h = if self.footer.is_empty() {
            0.0
        } else {
            self.footer.len() as f32 * FOOTER_LINE + 12.0
        };
        self.settings_frame = Rect {
            x: rows_x,
            y: body_y + 6.0,
            w: rows_w,
            h: (body_h - 28.0 - footer_h).max(1.0),
        };
        self.settings.set_frame(self.settings_frame);
        self.settings.layout(scale, fonts);
        let detail_frame = self.detail_frame();
        if let Some(d) = &mut self.detail {
            d.set_frame(detail_frame);
            d.layout(scale, fonts);
        }
        if let Some(m) = self.open {
            self.name_detail(m, fonts);
            self.frame_detail(fonts);
        }
        if let Some(p) = self.open_profile {
            self.name_profile(p, fonts);
        }
        let area = self.picker_area();
        if let (Some(m), Some((row, picker))) = (self.open, &mut self.picker) {
            let label = &self.spec.modules[m].settings[*row - 1].label;
            picker.layout(scale, fonts, area, label, &self.spec.colour_presets);
        }
        if let Some(picker) = &mut self.item_picker {
            picker.layout(scale, fonts, area, "Icon");
        }
        self.lay_out_lanes(fonts);
        self.shape_found(fonts);
        self.lay_out_profiles(fonts);
        self.clamp_scroll();
        self.scroll = self.scroll_target;
        self.clamp_profile_scroll();
        self.profile_scroll = self.profile_scroll_target;
        self.ensure_states();
        self.enable();
    }

    /// The button states, as many as there are controls (the focus kept where it can be).
    fn ensure_states(&mut self) {
        let n = FIXED + 2 * self.lane_slots() + self.slabs.len() + self.spec.profiles.len() + 1;
        if self.states.len() == n {
            return;
        }
        let (focus, visible) = (self.states.focused(), self.states.focus_visible());
        self.states = ButtonStates::new(n);
        self.states.set_reduce_motion(self.still);
        self.states.set_focus(focus.filter(|&f| f < n), visible);
    }

    /// The profiles' slabs, for the profiles as they are.
    fn lay_out_profiles(&mut self, fonts: &Fonts) {
        let s = &self.scale;
        let old = std::mem::take(&mut self.profile_slabs);
        for (p, profile) in self.spec.profiles.iter().enumerate() {
            let hint = if profile.in_use && !profile.chosen {
                "In use on this server".to_owned()
            } else if !profile.servers.is_empty() {
                cut_words(&format!("For {}", profile.servers))
            } else {
                match profile.modules_on {
                    1 => "1 module on".to_owned(),
                    n => format!("{n} modules on"),
                }
            };
            let initial: String = profile
                .name
                .chars()
                .next()
                .map_or(String::new(), |c| c.to_uppercase().collect());
            let room = SLAB_W - 2.0 * SLAB_PAD;
            self.profile_slabs.push(ProfileSlab {
                name: fitted(fonts, &profile.name, s, 17.0, Weight::SEMIBOLD, room),
                hint: fitted(fonts, &hint, s, 12.5, Weight::MEDIUM, room),
                initial: Text::new(fonts, &initial, s, 24.0, Weight::EXTRABOLD, 0.0)
                    .ink_centred(fonts),
                dot: old.get(p).map_or(
                    Ease {
                        value: f32::from(u8::from(profile.chosen)),
                    },
                    |o| o.dot,
                ),
            });
        }
        self.new_slab = [
            Text::new(fonts, "New Profile", s, 17.0, Weight::SEMIBOLD, 0.0),
            Text::new(
                fonts,
                "With the modules as they start",
                s,
                12.5,
                Weight::MEDIUM,
                0.0,
            ),
            Text::new(fonts, "+", s, 30.0, Weight::SEMIBOLD, 0.0).ink_centred(fonts),
        ];
        self.profiles_title = Text::new(fonts, "PROFILES", s, 12.0, Weight::EXTRABOLD, 0.08);
        let rows = (self.spec.profiles.len() + 1).div_ceil(self.whole()) as f32;
        self.profiles_h =
            LIST_TOP + LANE_TITLE_H + rows * (SLAB_H + SLAB_GAP) - SLAB_GAP + LIST_BOTTOM;
        self.clamp_profile_scroll();
    }

    /// The profiles are these now (one was made, changed, used or deleted), the one in
    /// the main hand `held`: their slabs, and the open one's page, show them.
    pub fn set_profiles(&mut self, profiles: Vec<ProfileSpec>, held: Option<i32>, fonts: &Fonts) {
        self.spec.profiles = profiles;
        self.spec.held_item = held;
        self.open_profile = self.open_profile.filter(|&p| p < self.spec.profiles.len());
        if self.open_profile.is_none() && self.tab == HubTab::Profiles {
            self.detail = None;
            self.item_picker = None;
        }
        self.lay_out_profiles(fonts);
        if let (Some(p), Some(detail)) = (self.open_profile, &mut self.detail) {
            for (i, row) in Self::profile_rows(&self.spec, p, self.delete_armed)
                .iter()
                .flat_map(|s| &s.settings)
                .enumerate()
            {
                detail.set_spec(i, row, fonts);
            }
            self.name_profile(p, fonts);
        }
        self.ensure_states();
        self.enable();
    }

    /// The profiles' servers' favicons, in their slabs' order (a texture index each, or
    /// none): they show where a profile has no item for its icon.
    pub fn set_favicons(&mut self, favicons: &[Option<u32>]) {
        for (p, favicon) in self.spec.profiles.iter_mut().zip(favicons) {
            p.favicon = *favicon;
        }
    }

    /// Updates the item held in the main hand (so opening the item picker uses what is
    /// held now, not what was held when the window opened).
    pub fn set_held_item(&mut self, held: Option<i32>) {
        self.spec.held_item = held;
    }

    /// The modules are these now (another profile is in use): their slabs show them.
    pub fn set_modules(&mut self, modules: Vec<ModuleSpec>, fonts: &Fonts) {
        if modules.len() != self.spec.modules.len() {
            return;
        }
        if self.open.is_some() {
            self.open_module(None, fonts);
        }
        self.spec.modules = modules;
        self.lay_out_lanes(fonts);
        self.enable();
    }

    /// Module `m`'s settings are these now (put back to their defaults): its page shows
    /// them where it is open.
    pub fn set_module_settings(&mut self, m: usize, settings: Vec<SettingSpec>, fonts: &Fonts) {
        let Some(module) = self.spec.modules.get_mut(m) else {
            return;
        };
        if settings.len() != module.settings.len() {
            return;
        }
        module.settings = settings;
        if self.tab == HubTab::Modules
            && self.open == Some(m)
            && let Some(d) = &mut self.detail
        {
            for (k, s) in self.spec.modules[m].settings.iter().enumerate() {
                d.set_spec(k + 1, s, fonts);
            }
        }
    }

    /// Updates each module's server-policy note in place without resetting scrolling,
    /// active tab, search query, open module page, or row focus.
    pub fn set_module_notes(&mut self, notes: &[Option<String>], fonts: &Fonts) {
        let count = notes.len().min(self.spec.modules.len());
        for (m, note) in notes.iter().take(count).enumerate() {
            if self.spec.modules[m].note == *note {
                continue;
            }
            self.spec.modules[m].note = note.clone();
            if m < self.slabs.len() {
                self.shape_hint(m, fonts);
            }
            if self.tab == HubTab::Modules && self.open == Some(m) {
                self.name_detail(m, fonts);
            }
        }
    }

    /// Replaces module `m`'s slab preview (for example after one of its settings changes).
    pub fn set_module_preview(&mut self, m: usize, preview: Option<SlabPreview>, fonts: &Fonts) {
        let Some(module) = self.spec.modules.get_mut(m) else {
            return;
        };
        module.preview = preview;
        if self.open == Some(m) && self.tab == HubTab::Modules {
            self.frame_detail(fonts);
        }
    }

    /// The current policy/hidden note shown on module `m`'s slab, if any.
    pub fn module_note(&self, m: usize) -> Option<&str> {
        self.spec.modules.get(m)?.note.as_deref()
    }

    /// The policy/hidden notice banner currently shown on the open module's settings page.
    pub fn detail_note(&self) -> Option<&str> {
        let m = self.open.filter(|_| self.tab == HubTab::Modules)?;
        self.detail_note
            .as_ref()
            .and(self.spec.modules.get(m)?.note.as_deref())
    }

    /// Measures `text` at the base preview text size so a HUD module's preview layout
    /// matches the Nunito glyphs rendered on its slab.
    pub fn preview_measure(fonts: &Fonts, text: &str) -> f32 {
        fonts.shape(text, HubScreen::preview_style()).width
    }

    /// The style [`HubScreen::preview_measure`] measures in.
    pub fn preview_style() -> TextStyle {
        TextStyle {
            size: PREVIEW_TEXT_SIZE,
            weight: Weight::SEMIBOLD,
            tracking: 0.0,
        }
    }

    /// Computes `(origin_x, origin_y, scale)` fitting a preview of natural `size` inside
    /// `inner`, centred and clamped to [`PREVIEW_MAX_SCALE`].
    fn preview_fit(inner: Rect, size: [f32; 2]) -> (f32, f32, f32) {
        let w = size[0].max(1.0);
        let h = size[1].max(1.0);
        let k = (inner.w / w).min(inner.h / h).min(PREVIEW_MAX_SCALE);
        let (dw, dh) = (w * k, h * k);
        (
            inner.x + 0.5 * (inner.w - dw),
            inner.y + 0.5 * (inner.h - dh),
            k,
        )
    }

    /// The module whose page shows, if one does.
    pub fn shown_module(&self) -> Option<usize> {
        self.open.filter(|_| self.tab == HubTab::Modules)
    }

    /// The open module's preview, when it has one and its page shows it.
    fn open_preview(&self) -> Option<&SlabPreview> {
        let m = self.open.filter(|_| self.tab == HubTab::Modules)?;
        self.spec.modules.get(m)?.preview.as_ref()
    }

    /// The well with the open module's preview over its rows, if it has one and the rows
    /// keep [`PREVIEW_MIN_ROWS`] under it.
    pub fn preview_rect(&self) -> Option<Rect> {
        let preview = self.open_preview()?;
        let f = self.module_frame;
        let h = (preview.size[1] * PREVIEW_NATURAL + 2.0 * PREVIEW_PAD)
            .clamp(PREVIEW_MIN_H, PREVIEW_MAX_H);
        (f.h - h - PREVIEW_GAP >= PREVIEW_MIN_ROWS).then_some(Rect { h, ..f })
    }

    /// The open module's rows' frame: under its preview's well where it has one.
    fn detail_frame(&self) -> Rect {
        match self.preview_rect() {
            Some(well) => {
                let f = self.module_frame;
                let down = well.h + PREVIEW_GAP;
                Rect {
                    y: f.y + down,
                    h: f.h - down,
                    ..f
                }
            }
            None => self.module_frame,
        }
    }

    /// Puts the open module's rows in their frame and shapes its preview's lines (after
    /// the module opens, the window is laid out or its preview changes).
    fn frame_detail(&mut self, fonts: &Fonts) {
        let frame = self.detail_frame();
        if let (Some(_), Some(d)) = (self.open, &mut self.detail)
            && d.frame() != Some(frame)
        {
            d.set_frame(frame);
            d.layout(self.scale, fonts);
        }
        let s = &self.scale;
        self.detail_preview = match (self.open_preview(), self.preview_rect()) {
            (Some(preview), Some(well)) => {
                let (_, _, k) = Self::preview_fit(well.outset(-PREVIEW_PAD), preview.size);
                preview
                    .texts
                    .iter()
                    .map(|t| {
                        let size = (PREVIEW_TEXT_SIZE * t.scale * k).max(1.0);
                        Text::new(fonts, &t.text, s, size, Weight::SEMIBOLD, 0.0)
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
    }

    /// The lanes and their slabs, for the modules as they are (and the search).
    fn lay_out_lanes(&mut self, fonts: &Fonts) {
        let scale = self.scale;
        let s = &scale;
        self.titles = self
            .spec
            .categories
            .iter()
            .map(|title| {
                Text::new(
                    fonts,
                    &title.to_uppercase(),
                    s,
                    12.0,
                    Weight::EXTRABOLD,
                    0.08,
                )
            })
            .collect();
        self.rank_all();
        let old_slabs = std::mem::take(&mut self.slabs);
        for (m, module) in self.spec.modules.iter().enumerate() {
            self.slabs.push(Slab {
                name: Text::new(fonts, &module.name, s, 17.0, Weight::SEMIBOLD, 0.0),
                hint: Text::new(fonts, "", s, 12.5, Weight::MEDIUM, 0.0),
                why: None,
                lane: 0,
                place: 0,
                hidden: false,
                knob: old_slabs.get(m).map_or(Ease::default(), |o| o.knob),
            });
        }
        for m in 0..self.slabs.len() {
            self.shape_hint(m, fonts);
        }
        self.place_lanes();
    }

    /// Module `m`'s slab's last line: what keeps it hidden, else the setting the search
    /// found it by, else empty.
    fn shape_hint(&mut self, m: usize, fonts: &Fonts) {
        let module = &self.spec.modules[m];
        let why = match (&module.note, self.ranks.get(m).copied().flatten()) {
            (None, Some(Rank::Setting(k))) if k < module.settings.len() => Some(k),
            _ => None,
        };
        let s = &self.scale;
        let hint = match (&module.note, why) {
            (Some(note), _) => Text::new(fonts, note, s, 12.5, Weight::MEDIUM, 0.0),
            (None, Some(k)) => fitted(
                fonts,
                &format!("Setting: {}", module.settings[k].label),
                s,
                12.5,
                Weight::MEDIUM,
                SLAB_W - 2.0 * SLAB_PAD,
            ),
            (None, None) => Text::new(fonts, "", s, 12.5, Weight::MEDIUM, 0.0),
        };
        let slab = &mut self.slabs[m];
        slab.hint = hint;
        slab.why = why;
    }

    /// How each module ranks by the search (none without one).
    fn rank_all(&mut self) {
        let spec = &self.spec;
        self.ranks = spec
            .modules
            .iter()
            .map(|module| {
                let searched = Searched {
                    name: &module.name,
                    id: &module.id,
                    category: spec
                        .categories
                        .get(module.category)
                        .map_or("", String::as_str),
                    about: &module.about,
                };
                let labels = module.settings.iter().map(|s| s.label.as_str());
                self.query.as_ref()?.rank(searched, labels)
            })
            .collect();
    }

    /// The lanes for the modules and the search: every module under its category, in
    /// the categories' order; or only those found, best first in each lane and the lane
    /// with the best first, under the line saying how many.
    fn place_lanes(&mut self) {
        self.lane_drag = None;
        let old = std::mem::take(&mut self.lanes);
        let n = self.spec.modules.len();
        let searching = self.query.is_some();
        let mut lanes: Vec<(Option<u8>, usize, Vec<usize>)> = Vec::new();
        for c in 0..self.spec.categories.len() {
            let mut modules: Vec<usize> = (0..n)
                .filter(|&m| self.spec.modules[m].category == c)
                .filter(|&m| !searching || self.ranks[m].is_some())
                .collect();
            if modules.is_empty() {
                continue;
            }
            // (Sorting is stable: among equals, the modules' and categories' order.)
            modules.sort_by_key(|&m| self.ranks[m].map(Rank::tier));
            lanes.push((self.ranks[modules[0]].map(Rank::tier), c, modules));
        }
        lanes.sort_by_key(|l| l.0);
        for slab in &mut self.slabs {
            slab.hidden = true;
        }
        let mut y = if searching { FOUND_H } else { 0.0 };
        for (l, (_, category, modules)) in lanes.into_iter().enumerate() {
            if l > 0 {
                y += LANE_GAP;
            }
            for (k, &m) in modules.iter().enumerate() {
                let slab = &mut self.slabs[m];
                (slab.lane, slab.place, slab.hidden) = (l, k, false);
            }
            let (scroll, wish) = old
                .get(l)
                .filter(|o| o.category == category)
                .map_or((0.0, 0.0), |o| (o.scroll, o.wish));
            self.lanes.push(Lane {
                category,
                y,
                modules,
                scroll,
                wish,
            });
            y += LANE_TITLE_H + SLAB_H;
        }
        self.content_h = LIST_TOP + y + LIST_BOTTOM;
        for l in 0..self.lanes.len() {
            let max = self.lane_max(l);
            let lane = &mut self.lanes[l];
            lane.wish = lane.wish.clamp(0.0, max);
            lane.scroll = lane.scroll.clamp(0.0, max);
        }
        self.clamp_scroll();
    }

    /// The line over what the search found, and the words for when it found nothing.
    fn shape_found(&mut self, fonts: &Fonts) {
        let s = &self.scale;
        let found = self.lanes.iter().map(|l| l.modules.len()).sum::<usize>();
        let line = match found {
            1 => "1 module".to_owned(),
            n => format!("{n} modules"),
        };
        self.found_line = Text::new(fonts, &line, s, 13.5, Weight::SEMIBOLD, 0.01);
        let typed = self.search.value().trim();
        self.nothing = [
            fitted(
                fonts,
                &format!("No modules match \u{201c}{typed}\u{201d}"),
                s,
                18.0,
                Weight::SEMIBOLD,
                self.view.w - 40.0,
            ),
            Text::new(
                fonts,
                "Escape clears the search",
                s,
                14.0,
                Weight::MEDIUM,
                0.0,
            ),
        ];
    }

    /// The search's words changed: the modules it finds, and the lanes they stand in
    /// (from their starts while it looks for something; as they stood before it began
    /// once it is cleared).
    fn search_changed(&mut self, fonts: &Fonts) {
        let query = Query::new(self.search.value());
        if query == self.query {
            self.shape_found(fonts);
            return;
        }
        if self.query.is_none() {
            let lanes = self.lanes.iter().map(|l| (l.category, l.wish)).collect();
            self.browse = Some((self.scroll_target, lanes));
        }
        self.query = query;
        self.rank_all();
        for m in 0..self.slabs.len() {
            let module = &self.spec.modules[m];
            let why = match self.ranks[m] {
                Some(Rank::Setting(k)) if module.note.is_none() => Some(k),
                _ => None,
            };
            if why != self.slabs[m].why {
                self.shape_hint(m, fonts);
            }
        }
        self.place_lanes();
        let back = if self.query.is_none() {
            self.browse.take()
        } else {
            None
        };
        let (scroll, lanes) = back.unwrap_or_default();
        for lane in &mut self.lanes {
            let at = lanes.iter().find(|(c, _)| *c == lane.category);
            lane.wish = at.map_or(0.0, |(_, w)| *w);
            lane.scroll = lane.wish;
        }
        for l in 0..self.lanes.len() {
            let to = self.lane_target(l);
            self.lanes[l].scroll = to;
        }
        self.scroll_target = scroll;
        self.clamp_scroll();
        self.scroll = self.scroll_target;
        self.shape_found(fonts);
        self.enable();
    }

    /// Edits the search's words with `edit`; the lanes follow when they changed.
    fn search_edit(&mut self, fonts: &Fonts, edit: impl FnOnce(&mut TextField)) {
        let changed = self.search.edit(edit);
        self.search.prepare(fonts);
        if changed {
            self.search_changed(fonts);
        }
    }

    /// Clears the search: every module shows again.
    fn clear_search(&mut self, fonts: &Fonts) {
        self.search_edit(fonts, |f| {
            f.select_all();
            f.insert("");
        });
    }

    /// The search's words, as typed.
    pub fn query(&self) -> &str {
        self.search.value()
    }

    /// Sets the search's words (the window opened again where it was).
    pub fn set_query(&mut self, words: &str, fonts: &Fonts) {
        self.search_edit(fonts, |f| {
            f.select_all();
            f.insert(words);
        });
    }

    /// The modules in the lanes, lane by lane: all of them, or those the search found.
    pub fn shown_modules(&self) -> Vec<usize> {
        self.lanes
            .iter()
            .flat_map(|l| l.modules.iter().copied())
            .collect()
    }

    /// Where the search field is.
    pub fn search_rect(&self) -> Rect {
        self.search.rect()
    }

    /// Where the button that clears the search is (it shows while there are words).
    pub fn search_clear_rect(&self) -> Rect {
        self.search.clear_rect()
    }

    /// Whether the search field shows: always in the header, over the lanes only.
    fn search_shown(&self) -> bool {
        self.search_in_header || self.listing()
    }

    /// Whether the search field has the keys.
    pub fn searching(&self) -> bool {
        self.states.focused() == Some(SEARCH) && self.search_shown()
    }

    /// The field takes the keys, its caret at the end of its words (`visible`: the
    /// focus came by the keys).
    fn enter_search(&mut self, visible: bool) {
        self.states.set_focus(Some(SEARCH), visible);
        self.search.edit(|f| f.end(false));
    }

    /// Turns to the lanes: from another tab, or from a module's settings.
    fn show_lanes(&mut self, fonts: &Fonts) {
        if self.tab != HubTab::Modules {
            self.show_tab(HubTab::Modules);
        } else if self.open.is_some() {
            self.open_module(None, fonts);
        }
    }

    /// Ctrl+F: the search field from anywhere in the window (turning to the lanes), its
    /// words selected; nothing while a picker shows.
    pub fn find(&mut self, fonts: &Fonts) {
        if self.picker.is_some() || self.item_picker.is_some() {
            return;
        }
        self.show_lanes(fonts);
        self.states.set_focus(Some(SEARCH), true);
        self.search_edit(fonts, TextField::select_all);
    }

    /// Opens module `m`'s settings; found by one of them, that one's row has the focus.
    fn open_found(&mut self, m: usize, fonts: &Fonts) {
        self.open_module(Some(m), fonts);
        if let (Some(Some(Rank::Setting(k))), Some(d)) = (self.ranks.get(m), &mut self.detail) {
            d.focus(Some(k + 1));
        }
    }

    /// A key while the search field has the keys (`shift` extends the selection,
    /// `word` steps by words): `None` for a key it leaves to the window.
    fn search_key(
        &mut self,
        key: HubKey,
        down: bool,
        (shift, word): (bool, bool),
        fonts: &Fonts,
    ) -> Option<Option<HubEvent>> {
        let header = self.header();
        let k = header.iter().position(|&h| h == SEARCH);
        match key {
            HubKey::Back | HubKey::Next | HubKey::Previous | HubKey::TabLeft | HubKey::TabRight => {
                return None;
            }
            _ if !down => {}
            // Enter: the first module found.
            HubKey::Activate => {
                let first = self
                    .query
                    .as_ref()
                    .and_then(|_| self.shown_modules().first().copied());
                if let Some(m) = first {
                    self.open_found(m, fonts);
                    return Some(Some(HubEvent::Turned));
                }
            }
            HubKey::Down => {
                if let Some(&m) = self.lanes.first().and_then(|l| l.modules.first()) {
                    self.focus(self.slab(m));
                }
            }
            // (Over the lanes, Up goes to the tab; in the header there is nothing over it.)
            HubKey::Up if !self.search_in_header => self.focus(self.tab as usize),
            HubKey::Up => {}
            // Past either end of its words, along the header.
            HubKey::Left | HubKey::Right
                if !shift && k.is_some() && self.search.at_edge(key == HubKey::Right) =>
            {
                let by = if key == HubKey::Right { 1 } else { -1 };
                let to = k.map_or(0, |k| k as isize + by);
                self.focus(header[to.clamp(0, header.len() as isize - 1) as usize]);
            }
            HubKey::Left | HubKey::Right => {
                self.search_edit(fonts, |f| f.step(key == HubKey::Right, word, shift));
            }
            HubKey::Home => self.search_edit(fonts, |f| f.home(shift)),
            HubKey::End => self.search_edit(fonts, |f| f.end(shift)),
            HubKey::Erase => self.search_edit(fonts, |f| f.backspace(word)),
            HubKey::Delete => self.search_edit(fonts, |f| f.delete(word)),
        }
        Some(None)
    }

    /// Typed text into the search, turning to the lanes if a module's settings show.
    fn type_search(&mut self, text: &str, fonts: &Fonts) {
        if self.tab != HubTab::Modules || self.open.is_some() {
            let visible = self.states.focus_visible();
            self.show_lanes(fonts);
            self.states.set_focus(Some(SEARCH), visible);
        }
        self.search_edit(fonts, |f| f.insert(text));
    }

    /// The header's controls, left to right: the search field among them while it stands
    /// there and the lanes' tab shows.
    fn header(&self) -> Vec<usize> {
        let mut header = vec![0, 1, 2];
        if self.search_in_header && self.tab == HubTab::Modules {
            header.push(SEARCH);
        }
        header.extend([EDIT, DONE]);
        header
    }

    /// How many lanes there can be: one a category (their buttons are counted so).
    fn lane_slots(&self) -> usize {
        self.spec.categories.len()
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

    /// The open profile's name over its rows.
    fn name_profile(&mut self, p: usize, fonts: &Fonts) {
        let name = &self.spec.profiles[p].name;
        self.detail_name = Some(Text::new(
            fonts,
            name,
            &self.scale,
            21.0,
            Weight::SEMIBOLD,
            0.0,
        ));
        self.detail_note = None;
    }

    /// A profile's page: its rows.
    fn profile_rows(spec: &HubSpec, p: usize, delete_armed: bool) -> Vec<SectionSpec> {
        let profile = &spec.profiles[p];
        let button = |label: &str, enabled: bool| ControlSpec::Button {
            label: cut_words(label),
            enabled,
        };
        let row = |label: &str, detail: &str, control: ControlSpec| SettingSpec {
            label: label.into(),
            detail: detail.into(),
            control,
            value: 0,
            tooltip: None,
        };
        let servers = if profile.servers.is_empty() {
            "None"
        } else {
            &profile.servers
        };
        let using = profile.chosen && profile.in_use;
        let kept = spec.profiles_kept;
        vec![
            SectionSpec {
                title: String::new(),
                settings: vec![
                    row("Name", "What its slab says", button(&profile.name, true)),
                    row(
                        "Icon",
                        "The item its slab shows",
                        button(&profile.icon_name, !spec.items.is_empty()),
                    ),
                    row(
                        "Servers",
                        "Used by itself on joining one of these (*.example.org: and its subdomains)",
                        button(servers, true),
                    ),
                ],
            },
            SectionSpec {
                title: "Profile".into(),
                settings: vec![
                    row(
                        "Use",
                        if using {
                            "The profile in use"
                        } else {
                            "Use it from now on"
                        },
                        button(if using { "In Use" } else { "Use" }, !using),
                    ),
                    row(
                        "Duplicate",
                        "A new profile with its modules, places and settings",
                        button("Duplicate", kept),
                    ),
                    row(
                        "Delete",
                        "Moved into the deleted folder beside the profiles' files",
                        button(
                            if delete_armed {
                                "Press Again"
                            } else {
                                "Delete"
                            },
                            kept && spec.profiles.len() > 1,
                        ),
                    ),
                ],
            },
        ]
    }

    /// The control that is profile `p`'s slab (the new profile's when `p` is their
    /// number).
    fn profile_slab(&self, p: usize) -> usize {
        FIXED + 2 * self.lane_slots() + self.slabs.len() + p
    }

    /// The profile whose slab is control `i` (their number: the new profile's).
    fn profile_of(&self, i: usize) -> Option<usize> {
        i.checked_sub(FIXED + 2 * self.lane_slots() + self.slabs.len())
            .filter(|&p| p <= self.spec.profiles.len())
    }

    /// Whether the profiles' slabs show.
    fn profiling(&self) -> bool {
        self.tab == HubTab::Profiles && self.open_profile.is_none()
    }

    /// Whether a page shows: a module's settings or a profile's.
    fn paged(&self) -> bool {
        match self.tab {
            HubTab::Modules => self.open.is_some(),
            HubTab::Profiles => self.open_profile.is_some(),
            _ => false,
        }
    }

    fn max_profile_scroll(&self) -> f32 {
        (self.profiles_h - self.profiles_view.h).max(0.0)
    }

    fn clamp_profile_scroll(&mut self) {
        self.profile_scroll_target = self
            .profile_scroll_target
            .clamp(0.0, self.max_profile_scroll());
    }

    /// Profile `p`'s slab as it shows now (the new profile's when `p` is their number).
    pub fn profile_rect(&self, p: usize) -> Rect {
        let columns = self.whole();
        let (row, column) = (p / columns, p % columns);
        let view = self.profiles_view;
        Rect {
            x: view.x + column as f32 * PITCH,
            y: view.y + LIST_TOP + LANE_TITLE_H + row as f32 * (SLAB_H + SLAB_GAP)
                - self.profile_scroll,
            w: SLAB_W,
            h: SLAB_H,
        }
    }

    /// The dot on profile `p`'s slab.
    pub fn dot_rect(&self, p: usize) -> Rect {
        let r = self.profile_rect(p);
        Rect {
            x: r.x + r.w - SLAB_PAD - DOT,
            y: r.y + SLAB_TOP + 0.5 * (SYMBOL - DOT),
            w: DOT,
            h: DOT,
        }
    }

    /// Where profile `p`'s icon (or initial) shows on its slab.
    fn icon_rect(&self, p: usize) -> Rect {
        let r = self.profile_rect(p);
        Rect {
            x: r.x + SLAB_PAD,
            y: r.y + SLAB_TOP,
            w: SYMBOL,
            h: SYMBOL,
        }
    }

    /// The profile whose page shows.
    pub fn open_profile_page(&self) -> Option<usize> {
        self.open_profile
    }

    /// The item picker that shows, if one does.
    pub fn item_picker(&self) -> Option<&ItemPicker> {
        self.item_picker.as_ref()
    }

    /// Where the window wants items drawn: the profiles' icons, the items in an open
    /// module's preview, or the item picker's items while it shows. Over a colour
    /// picker, none.
    pub fn icons(&self) -> Vec<HubIcon> {
        let mut out = Vec::new();
        if let Some(picker) = &self.item_picker {
            picker.icons(&mut out);
            return out;
        }
        if self.picker.is_some() {
            return out;
        }
        if let (Some(preview), Some(well)) = (self.open_preview(), self.preview_rect()) {
            if self.spec.items.is_empty() {
                return out;
            }
            let inner = well.outset(-PREVIEW_PAD);
            let (ox, oy, k) = Self::preview_fit(inner, preview.size);
            for item in &preview.items {
                let side = 16.0 * item.scale * k;
                out.push(HubIcon {
                    item: item.item,
                    rect: Rect {
                        x: ox + item.x * k,
                        y: oy + item.y * k,
                        w: side,
                        h: side,
                    },
                    clip: inner,
                });
            }
            return out;
        }
        if self.tab != HubTab::Profiles {
            return out;
        }
        match self.open_profile {
            Some(p) => {
                if let Some(item) = self.spec.profiles[p].icon {
                    out.push(HubIcon {
                        item,
                        rect: self.title_icon_rect(),
                        clip: self.window,
                    });
                }
            }
            None => {
                let clip = self.profiles_view;
                for (p, profile) in self.spec.profiles.iter().enumerate() {
                    let (Some(item), r) = (profile.icon, self.icon_rect(p)) else {
                        continue;
                    };
                    if r.y + r.h < clip.y || r.y > clip.y + clip.h {
                        continue;
                    }
                    let inset = 0.5 * (SYMBOL - ICON);
                    out.push(HubIcon {
                        item,
                        rect: Rect {
                            x: r.x + inset,
                            y: r.y + inset,
                            w: ICON,
                            h: ICON,
                        },
                        clip,
                    });
                }
            }
        }
        out
    }

    /// The icon beside the open profile's name.
    fn title_icon_rect(&self) -> Rect {
        Rect {
            x: self.back.x + self.back.w + 18.0,
            y: self.back.y + 0.5 * (self.back.h - TITLE_ICON),
            w: TITLE_ICON,
            h: TITLE_ICON,
        }
    }

    fn chevron(l: usize, forwards: bool) -> usize {
        FIXED + 2 * l + usize::from(forwards)
    }

    fn slab(&self, m: usize) -> usize {
        FIXED + 2 * self.lane_slots() + m
    }

    /// The module whose slab is control `i`.
    fn module_of(&self, i: usize) -> Option<usize> {
        i.checked_sub(FIXED + 2 * self.lane_slots())
            .filter(|&m| m < self.slabs.len() && !self.slabs[m].hidden)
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

    /// Where lane `l` comes to rest: on the nearest slab edge, or at its end.
    fn lane_target(&self, l: usize) -> f32 {
        let max = self.lane_max(l);
        let wish = self.lanes[l].wish.clamp(0.0, max);
        let snapped = ((wish / PITCH).round() * PITCH).clamp(0.0, max);
        if (max - wish).abs() < (snapped - wish).abs() {
            max
        } else {
            snapped
        }
    }

    /// Lane `l`'s current horizontal scroll offset (UI units).
    pub fn lane_scroll(&self, l: usize) -> f32 {
        self.lanes.get(l).map_or(0.0, |lane| lane.scroll)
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
        if self.search_shown() {
            if self.search.clear_rect().contains(x, y) && !self.search.value().is_empty() {
                return Some(CLEAR);
            }
            if self.search.rect().contains(x, y) {
                return Some(SEARCH);
            }
        }
        if self.paged() {
            return self.back.contains(x, y).then_some(BACK);
        }
        if self.profiling() {
            if !self.profiles_view.contains(x, y) {
                return None;
            }
            return (0..=self.spec.profiles.len())
                .find(|&p| self.profile_rect(p).contains(x, y))
                .map(|p| self.profile_slab(p));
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
            .filter(|&m| !self.slabs[m].hidden)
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

    /// The lane whose slabs strip contains `(x, y)` (excluding the title and chevrons).
    fn lane_slabs_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.view.contains(x, y) {
            return None;
        }
        (0..self.lanes.len()).find(|&l| {
            let top = self.lane_top(l) + LANE_TITLE_H;
            y >= top && y < top + SLAB_H
        })
    }

    /// What takes the pointer and the focus: the header always, the way back over a
    /// module's settings, the slabs and the lanes' buttons while the lanes show (a
    /// button only while its lane has more that way).
    fn enable(&mut self) {
        let listing = self.listing();
        let back = self.paged();
        self.states.set_enabled(BACK, back);
        let profiling = self.profiling();
        let n = self.spec.profiles.len();
        for p in 0..=n {
            let i = self.profile_slab(p);
            let on = profiling && (p < n || self.spec.profiles_kept);
            if i < self.states.len() {
                self.states.set_enabled(i, on);
            }
        }
        for l in 0..self.lanes.len() {
            let (at, max) = (self.lane_target(l), self.lane_max(l));
            self.states
                .set_enabled(Self::chevron(l, false), listing && at > 0.5);
            self.states
                .set_enabled(Self::chevron(l, true), listing && at < max - 0.5);
        }
        for m in 0..self.slabs.len() {
            let i = self.slab(m);
            self.states.set_enabled(i, listing && !self.slabs[m].hidden);
        }
        self.states.set_enabled(EDIT, self.edit_hud);
        let shown = self.search_shown();
        self.states.set_enabled(SEARCH, shown);
        self.states
            .set_enabled(CLEAR, shown && !self.search.value().is_empty());
    }

    /// Whether Edit HUD can be pressed (not out of a world).
    pub fn set_edit_hud(&mut self, on: bool) {
        self.edit_hud = on;
        self.enable();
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
        if let Some(p) = &mut self.item_picker {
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
        if tab == self.tab && !self.paged() {
            return;
        }
        self.tab = tab;
        self.search.cancel();
        self.lane_drag = None;
        if tab != HubTab::Modules && self.states.focused() == Some(SEARCH) {
            self.states.set_focus(None, false);
        }
        self.open = None;
        self.open_profile = None;
        self.detail = None;
        self.picker = None;
        self.item_picker = None;
        self.delete_armed = false;
        self.settings.cancel();
        self.settings.focus(None);
        self.page_in();
        self.enable();
    }

    /// Rows of a module's page that show only while another of its settings has some
    /// values: `conditions[m]` for module `m`, counted by its settings (Show not
    /// among them).
    pub fn set_module_conditions(&mut self, conditions: Vec<Vec<super::settings::RowWhen>>) {
        self.module_conditions = conditions;
        let open = self.open.filter(|_| self.tab == HubTab::Modules);
        if let (Some(c), Some(d)) = (
            open.and_then(|m| self.module_conditions.get(m)),
            &mut self.detail,
        ) {
            d.set_conditions(super::settings::RowWhen::shifted(c, 1));
        }
    }

    /// The open module's rows (its Show switch first), if a module's page shows.
    pub fn module_rows(&self) -> Option<&SettingsScreen> {
        self.detail.as_ref().filter(|_| self.open.is_some())
    }

    /// Opens module `m`'s settings on the Modules tab, or goes back to the lanes
    /// (`None`), where the module that was open has the focus.
    pub fn open_module(&mut self, m: Option<usize>, fonts: &Fonts) {
        let m = m.filter(|&m| m < self.spec.modules.len());
        let was = self.open.filter(|_| self.tab == HubTab::Modules);
        let detail_visible = self
            .detail
            .as_ref()
            .is_some_and(|d| d.states.focus_visible());
        self.search.cancel();
        self.lane_drag = None;
        if m.is_some() {
            let visible = self.states.focus_visible();
            self.states.set_focus(None, visible);
        }
        self.tab = HubTab::Modules;
        self.open = m;
        self.open_profile = None;
        self.picker = None;
        self.item_picker = None;
        self.reset_armed = false;
        let frame = self.detail_frame();
        self.detail = m.map(|m| {
            let module = &self.spec.modules[m];
            let mut rows = vec![SettingSpec {
                label: "Show".into(),
                detail: module.about.clone(),
                control: ControlSpec::Switch,
                value: usize::from(module.enabled),
                tooltip: None,
            }];
            rows.extend(module.settings.iter().cloned());
            if !module.settings.is_empty() {
                rows.push(reset_row(false));
            }
            let section = SectionSpec {
                title: String::new(),
                settings: rows,
            };
            let mut screen = SettingsScreen::framed(self.scale, fonts, frame, vec![section]);
            screen.set_grid(true, fonts);
            screen.set_reduce_motion(self.still);
            // (A click on a slider's value types one, as in the Options window.)
            screen.set_typed_values(true);
            if let Some(c) = self.module_conditions.get(m) {
                screen.set_conditions(super::settings::RowWhen::shifted(c, 1));
            }
            screen
        });
        self.frame_detail(fonts);
        match m {
            Some(m) => self.name_detail(m, fonts),
            None => {
                let visible = self.states.focus_visible() || detail_visible;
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

    /// Opens profile `p`'s page on the Profiles tab, or goes back to the slabs
    /// (`None`), where the profile that was open has the focus.
    pub fn open_profile(&mut self, p: Option<usize>, fonts: &Fonts) {
        let p = p.filter(|&p| p < self.spec.profiles.len());
        let was = self.open_profile.filter(|_| self.tab == HubTab::Profiles);
        let detail_visible = self
            .detail
            .as_ref()
            .is_some_and(|d| d.states.focus_visible());
        self.search.cancel();
        self.lane_drag = None;
        if p.is_some() {
            let visible = self.states.focus_visible();
            self.states.set_focus(None, visible);
        }
        self.tab = HubTab::Profiles;
        self.open = None;
        self.open_profile = p;
        self.picker = None;
        self.item_picker = None;
        self.delete_armed = false;
        self.detail = p.map(|p| {
            let rows = Self::profile_rows(&self.spec, p, false);
            let mut screen = SettingsScreen::framed(self.scale, fonts, self.module_frame, rows);
            screen.set_grid(true, fonts);
            screen.set_reduce_motion(self.still);
            screen
        });
        match p {
            Some(p) => self.name_profile(p, fonts),
            None => {
                let visible = self.states.focus_visible() || detail_visible;
                let slab = was.map(|p| self.profile_slab(p));
                self.states.set_focus(slab, visible && slab.is_some());
            }
        }
        self.page_in();
        self.enable();
        if let (None, Some(was)) = (p, was) {
            self.reveal_profile(was);
        }
    }

    /// Scrolls so that profile `p`'s slab shows whole.
    fn reveal_profile(&mut self, p: usize) {
        let row = (p / self.whole()) as f32;
        let top = row * (SLAB_H + SLAB_GAP);
        let bottom = LIST_TOP + LANE_TITLE_H + top + SLAB_H + LIST_BOTTOM;
        if top < self.profile_scroll_target {
            self.profile_scroll_target = top;
        } else if bottom > self.profile_scroll_target + self.profiles_view.h {
            self.profile_scroll_target = bottom - self.profiles_view.h;
        }
        self.clamp_profile_scroll();
    }

    /// The rows that show, if rows do.
    fn rows(&mut self) -> Option<&mut SettingsScreen> {
        match self.tab {
            HubTab::Modules | HubTab::Profiles => self.detail.as_mut(),
            HubTab::Settings => Some(&mut self.settings),
        }
    }

    /// What an event of a profile's page means.
    fn profile_event(&mut self, e: SettingsEvent, fonts: Option<&Fonts>) -> Option<HubEvent> {
        let p = self.open_profile?;
        let SettingsEvent::Pressed { setting } = e else {
            return None;
        };
        let action = match setting {
            ROW_NAME => ProfileAction::Rename(p),
            ROW_SERVERS => ProfileAction::Servers(p),
            ROW_USE => ProfileAction::Use(p),
            ROW_DUPLICATE => ProfileAction::Duplicate(p),
            ROW_DELETE if self.delete_armed => ProfileAction::Delete(p),
            ROW_DELETE => {
                self.delete_armed = true;
                let rows = Self::profile_rows(&self.spec, p, true);
                let row = &rows[1].settings[ROW_DELETE - rows[0].settings.len()];
                if let (Some(d), Some(fonts)) = (&mut self.detail, fonts) {
                    d.set_spec(ROW_DELETE, row, fonts);
                }
                return Some(HubEvent::Turned);
            }
            ROW_ICON => {
                self.open_item_picker(fonts?);
                return Some(HubEvent::Turned);
            }
            _ => return None,
        };
        Some(HubEvent::Profile(action))
    }

    /// Opens the item picker for the open profile's icon.
    fn open_item_picker(&mut self, fonts: &Fonts) {
        let Some(p) = self.open_profile else { return };
        let keyboard = self
            .detail
            .as_ref()
            .is_some_and(|d| d.states.focus_visible());
        let mut picker = ItemPicker::new(
            self.scale,
            fonts,
            "Icon",
            self.spec.items.clone(),
            self.spec.profiles[p].icon,
            self.spec.held_item,
            self.picker_area(),
        );
        picker.set_reduce_motion(self.still);
        picker.set_focus(super::item_picker::ItemPart::Search, keyboard);
        self.search.cancel();
        self.states.hover(None);
        if let Some(d) = &mut self.detail {
            d.cancel();
            d.pointer(None);
        }
        self.item_picker = Some(picker);
    }

    /// Closes the item picker, the focus back on the icon's row.
    fn close_item_picker(&mut self) {
        if let Some(picker) = self.item_picker.take()
            && let Some(d) = &mut self.detail
        {
            d.states.set_focus(Some(ROW_ICON), picker.focus().1);
        }
    }

    /// What the item picker's event means: the open profile's icon changed, or the
    /// picker closed.
    fn item_picker_event(&mut self, e: ItemPickerEvent) -> Option<HubEvent> {
        self.close_item_picker();
        match e {
            ItemPickerEvent::Close => Some(HubEvent::Turned),
            ItemPickerEvent::Picked(item) => {
                let p = self.open_profile?;
                self.spec.profiles[p].icon = item;
                Some(HubEvent::Profile(ProfileAction::Icon(p, item)))
            }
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
        if self.tab == HubTab::Profiles {
            return self.profile_event(e, fonts);
        }
        match (self.tab, self.open, e) {
            (HubTab::Modules, Some(m), SettingsEvent::Pressed { setting })
                if setting == self.spec.modules[m].settings.len() + 1 =>
            {
                // Reset: once arms it, again resets.
                let armed = !self.reset_armed;
                self.reset_armed = armed;
                if let (Some(d), Some(fonts)) = (&mut self.detail, fonts) {
                    d.set_spec(setting, &reset_row(armed), fonts);
                }
                Some(if armed {
                    HubEvent::Turned
                } else {
                    HubEvent::ResetModule(m)
                })
            }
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
        // (The first lane's: the line over it too.)
        let (top, bottom) = (
            if l == 0 { 0.0 } else { self.lanes[l].y },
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

    /// The pointer moved to `(x, y)` (UI units), or left (`None`); a slider, lane
    /// carousel, or search selection being dragged follows it.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> Option<HubEvent> {
        self.pointer = at;
        if let Some(picker) = &mut self.item_picker {
            self.states.hover(None);
            picker.pointer(at);
            return None;
        }
        if let Some((_, picker)) = &mut self.picker {
            self.states.hover(None);
            let e = picker.pointer(at)?;
            return self.picker_event(e);
        }
        if self.search.dragging() {
            if let Some((x, _)) = at {
                self.search.pointer_move(x);
            }
            self.states.hover(Some(SEARCH));
            return None;
        }
        if let Some(mut drag) = self.lane_drag {
            if !self.listing() || drag.lane >= self.lanes.len() {
                self.lane_drag = None;
            } else if let Some((x, _)) = at {
                let dx = x - drag.start.0;
                if !drag.active && dx.abs() >= LANE_DRAG_THRESHOLD {
                    drag.active = true;
                    self.states.cancel();
                    self.states.hover(None);
                }
                if drag.active {
                    let max = self.lane_max(drag.lane);
                    let next = (drag.start_scroll - dx).clamp(0.0, max);
                    self.lanes[drag.lane].scroll = next;
                    self.lanes[drag.lane].wish = next;
                    self.lane_drag = Some(drag);
                    self.enable();
                    return None;
                }
                self.lane_drag = Some(drag);
            }
        }
        self.states.hover(at.and_then(|(x, y)| self.hit(x, y)));
        let e = self.rows()?.pointer(at)?;
        self.rows_event(e, None, false)
    }

    /// The left button went down at `(x, y)`.
    pub fn mouse_down(&mut self, x: f32, y: f32) -> Option<HubEvent> {
        self.mouse_down_with(x, y, false)
    }

    /// The left button went down at `(x, y)` (`shift` held extends a search selection).
    pub fn mouse_down_with(&mut self, x: f32, y: f32, shift: bool) -> Option<HubEvent> {
        self.lane_drag = None;
        if let Some(picker) = &mut self.item_picker {
            let e = picker.mouse_down(x, y)?;
            return self.item_picker_event(e);
        }
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.mouse_down(x, y)?;
            return self.picker_event(e);
        }
        let was_searching = self.searching();
        let hit = self.hit(x, y);
        // A click on the window's own controls sets a value being typed, as a click
        // elsewhere on the rows does.
        let typed = if hit.is_some() && self.editing_value() {
            self.rows().and_then(SettingsScreen::commit_edit)
        } else {
            None
        };
        if let Some(e) = typed {
            self.states.mouse_down(hit);
            return self.rows_event(e, None, false);
        }
        self.states.mouse_down(hit);
        if hit.is_some()
            && let Some(rows) = self.rows()
        {
            rows.states.set_focus(None, false);
        }
        if hit == Some(SEARCH) {
            if let Some(rows) = self.rows() {
                rows.cancel();
            }
            self.search.pointer_down(x, shift && was_searching);
            return None;
        }
        if self.listing()
            && let Some(l) = self.lane_slabs_at(x, y)
            && self.lane_max(l) > 0.0
        {
            self.lane_drag = Some(LaneDrag {
                lane: l,
                start: (x, y),
                start_scroll: self.lanes[l].scroll,
                active: false,
            });
        }
        let e = self.rows()?.mouse_down(x, y)?;
        self.rows_event(e, None, false)
    }

    /// The left button went up at `(x, y)`.
    pub fn mouse_up(&mut self, x: f32, y: f32, fonts: &Fonts) -> Option<HubEvent> {
        if let Some(picker) = &mut self.item_picker {
            let e = picker.mouse_up(x, y)?;
            return self.item_picker_event(e);
        }
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.mouse_up(x, y)?;
            return self.picker_event(e);
        }
        if let Some(drag) = self.lane_drag.take()
            && drag.active
        {
            if drag.lane < self.lanes.len() {
                let target = self.lane_target(drag.lane);
                self.lanes[drag.lane].wish = target;
                if self.still {
                    self.lanes[drag.lane].scroll = target;
                }
            }
            self.states.cancel();
            self.states.hover(self.hit(x, y));
            self.enable();
            return None;
        }
        if self.search.pointer_up() {
            self.search.place_caret(x, true);
            let _ = self.states.mouse_up(None);
            if let Some(rows) = self.rows() {
                rows.cancel();
            }
            let turned = !self.listing();
            self.show_lanes(fonts);
            self.states.set_focus(Some(SEARCH), false);
            self.states.hover(self.hit(x, y));
            return turned.then_some(HubEvent::Turned);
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
            SEARCH => {
                let visible = at.is_none();
                self.show_lanes(fonts);
                self.states.set_focus(Some(SEARCH), visible);
            }
            CLEAR => {
                self.clear_search(fonts);
                self.show_lanes(fonts);
                self.states.set_focus(Some(SEARCH), false);
            }
            BACK if self.tab == HubTab::Profiles => self.open_profile(None, fonts),
            BACK => self.open_module(None, fonts),
            _ => {
                if let Some(p) = self.profile_of(i) {
                    if p == self.spec.profiles.len() {
                        return Some(HubEvent::Profile(ProfileAction::New));
                    }
                    let dot = self.dot_rect(p).outset(SWITCH_GRAB);
                    if at.is_some_and(|(x, y)| dot.contains(x, y)) {
                        return Some(HubEvent::Profile(ProfileAction::Use(p)));
                    }
                    self.open_profile(Some(p), fonts);
                } else if let Some(m) = self.module_of(i) {
                    let switch = self.switch_rect(m).outset(SWITCH_GRAB);
                    if at.is_some_and(|(x, y)| switch.contains(x, y)) {
                        let on = !self.spec.modules[m].enabled;
                        self.spec.modules[m].enabled = on;
                        return Some(HubEvent::Enabled { module: m, on });
                    }
                    self.open_found(m, fonts);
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
        if let Some(picker) = &mut self.item_picker {
            picker.wheel(notches);
            return;
        }
        if self.picker.is_some() {
            return;
        }
        if let Some(rows) = self.rows() {
            rows.wheel(notches);
            return;
        }
        if self.profiling() {
            self.profile_scroll_target -= notches * WHEEL_STEP;
            self.clamp_profile_scroll();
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

    /// What Tab goes through: the header (with the search field where it stands
    /// there), then the slabs lane by lane (after the search field where it stands over
    /// them).
    fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = self
            .header()
            .into_iter()
            .filter(|&i| self.states.enabled(i))
            .collect();
        if self.listing() {
            if !self.search_in_header {
                order.push(SEARCH);
            }
            for lane in &self.lanes {
                order.extend(lane.modules.iter().map(|&m| self.slab(m)));
            }
        }
        if self.profiling() {
            let n = self.spec.profiles.len() + usize::from(self.spec.profiles_kept);
            order.extend((0..n).map(|p| self.profile_slab(p)));
        }
        order
    }

    /// Enabled chrome controls above a rows page: header controls, then Back on a
    /// module or profile page.
    fn row_chrome(&self) -> Vec<usize> {
        let mut chrome: Vec<usize> = self
            .header()
            .into_iter()
            .filter(|&i| self.states.enabled(i))
            .collect();
        if self.paged() && self.states.enabled(BACK) {
            chrome.push(BACK);
        }
        chrome
    }

    /// Moves the focus to control `i`, its ring showing.
    fn focus(&mut self, i: usize) {
        if i == SEARCH {
            self.enter_search(true);
            return;
        }
        self.states.set_focus(Some(i), true);
        if let Some(p) = self.profile_of(i) {
            self.reveal_profile(p);
        } else if let Some(m) = self.module_of(i) {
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
        if let Some(p) = self.profile_of(at) {
            let n = self.spec.profiles.len() + usize::from(self.spec.profiles_kept);
            let columns = self.whole() as isize;
            let to = p as isize + dx + dy * columns;
            if to < 0 && dy < 0 {
                self.focus(self.tab as usize);
            } else if n > 0 {
                let to = to.clamp(0, n as isize - 1) as usize;
                self.focus(self.profile_slab(to));
            }
            return;
        }
        let Some(m) = self.module_of(at) else {
            // The header: along it, or down to the search field over the lanes, or the
            // first slab.
            let header = self.header();
            let k = header.iter().position(|&h| h == at).unwrap_or(0) as isize;
            if dy > 0 {
                if self.listing() && !self.search_in_header {
                    self.focus(SEARCH);
                } else if let Some(&m) = self.lanes.first().and_then(|l| l.modules.first())
                    && self.listing()
                {
                    self.focus(self.slab(m));
                } else if self.profiling()
                    && (!self.spec.profiles.is_empty() || self.spec.profiles_kept)
                {
                    self.focus(self.profile_slab(0));
                }
            } else if dx != 0 {
                self.focus(header[(k + dx).clamp(0, header.len() as isize - 1) as usize]);
            }
            return;
        };
        let (l, place) = (self.slabs[m].lane as isize, self.slabs[m].place as isize);
        let to = l + dy;
        if to < 0 {
            // Up from the first lane: the search field.
            self.focus(SEARCH);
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
        self.key_with(key, down, (false, false), fonts)
    }

    /// A key went down or up, with Shift (`shift`) or the shortcut key (`word`) held:
    /// in the search field, Shift extends the selection and the shortcut key steps and
    /// erases by words.
    pub fn key_with(
        &mut self,
        key: HubKey,
        down: bool,
        (shift, word): (bool, bool),
        fonts: &Fonts,
    ) -> Option<HubEvent> {
        if let Some(picker) = &mut self.item_picker {
            let e = picker.key(key, down)?;
            return self.item_picker_event(e);
        }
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
        if self.editing_value() {
            let edit = match key {
                HubKey::Activate => Some(EditKey::Commit),
                HubKey::Back => Some(EditKey::Cancel),
                HubKey::Erase => Some(EditKey::Erase),
                HubKey::Delete => Some(EditKey::Delete),
                HubKey::Left => Some(EditKey::Left),
                HubKey::Right => Some(EditKey::Right),
                HubKey::Home => Some(EditKey::Home),
                HubKey::End => Some(EditKey::End),
                // (The focus moves on with what was typed set.)
                _ => None,
            };
            if edit.is_some() && !down {
                return None;
            }
            let e = self
                .rows()
                .and_then(|r| r.edit_key(edit.unwrap_or(EditKey::Commit), word, fonts));
            let e = e.and_then(|e| self.rows_event(e, Some(fonts), true));
            if edit.is_some() || e.is_some() {
                return e;
            }
        }
        if self.searching()
            && let Some(e) = self.search_key(key, down, (shift, word), fonts)
        {
            return e;
        }
        match key {
            // Escape: the search's words first (leaving the field), then as before.
            HubKey::Back if down && self.searching() => {
                self.clear_search(fonts);
                self.states.set_focus(None, false);
                return None;
            }
            HubKey::Back if down && self.listing() && !self.search.value().is_empty() => {
                self.clear_search(fonts);
                if let Some(m) = self.focused_module() {
                    self.reveal(m);
                }
                return None;
            }
            HubKey::Back if down => {
                if self.tab == HubTab::Modules && self.open.is_some() {
                    self.open_module(None, fonts);
                    return None;
                }
                if self.tab == HubTab::Profiles && self.open_profile.is_some() {
                    self.open_profile(None, fonts);
                    return None;
                }
                return Some(HubEvent::Done);
            }
            HubKey::TabLeft | HubKey::TabRight if down => {
                let by = if key == HubKey::TabLeft { -1 } else { 1 };
                let to = (self.tab as isize + by).clamp(0, TABS.len() as isize - 1) as usize;
                self.show_tab(TABS[to].1);
                return None;
            }
            HubKey::Back | HubKey::TabLeft | HubKey::TabRight => return None,
            HubKey::Erase | HubKey::Delete | HubKey::Home | HubKey::End => return None,
            _ => {}
        }
        if self.rows().is_some() {
            let chrome = self.row_chrome();
            let chrome_at = self
                .states
                .focused()
                .filter(|&f| (self.states.focus_visible() || f == SEARCH) && chrome.contains(&f));
            match key {
                HubKey::Next | HubKey::Previous => {
                    if !down {
                        return None;
                    }
                    let forward = key == HubKey::Next;
                    if let Some(c) = chrome_at {
                        let idx = chrome.iter().position(|&h| h == c).unwrap_or(0);
                        if forward && idx + 1 < chrome.len() {
                            if let Some(rows) = self.rows() {
                                rows.states.set_focus(None, false);
                            }
                            self.focus(chrome[idx + 1]);
                        } else if !forward && idx > 0 {
                            if let Some(rows) = self.rows() {
                                rows.states.set_focus(None, false);
                            }
                            self.focus(chrome[idx - 1]);
                        } else if let Some(edge) =
                            self.rows().and_then(|rows| rows.edge_row(forward))
                        {
                            self.states.set_focus(None, false);
                            if let Some(rows) = self.rows() {
                                rows.focus(Some(edge));
                            }
                        } else if !chrome.is_empty() {
                            let wrap = if forward { 0 } else { chrome.len() - 1 };
                            self.focus(chrome[wrap]);
                        }
                        return None;
                    }
                    let current = self.rows().and_then(|rows| rows.focused());
                    let next_row = match current {
                        Some(r) => self.rows().and_then(|rows| rows.step_row(r, forward)),
                        None => self.rows().and_then(|rows| rows.edge_row(forward)),
                    };
                    if let Some(target) = next_row {
                        self.states.set_focus(None, false);
                        if let Some(rows) = self.rows() {
                            rows.focus(Some(target));
                        }
                    } else if !chrome.is_empty() {
                        if let Some(rows) = self.rows() {
                            rows.states.set_focus(None, false);
                        }
                        let idx = if forward { 0 } else { chrome.len() - 1 };
                        self.focus(chrome[idx]);
                    }
                    return None;
                }
                HubKey::Activate if chrome_at.is_some() => {
                    let i = self.states.key(Key::Activate, down)?;
                    return self.act(i, None, fonts);
                }
                HubKey::Left | HubKey::Right if chrome_at.is_some() => {
                    if down && let Some(c) = chrome_at.filter(|&c| c != BACK) {
                        let header: Vec<usize> = self
                            .header()
                            .into_iter()
                            .filter(|&i| self.states.enabled(i))
                            .collect();
                        if let Some(k) = header.iter().position(|&h| h == c) {
                            let dx = if key == HubKey::Right { 1isize } else { -1 };
                            let to = (k as isize + dx).clamp(0, header.len() as isize - 1) as usize;
                            self.focus(header[to]);
                        }
                    }
                    return None;
                }
                HubKey::Down if chrome_at.is_some() => {
                    if down {
                        if chrome_at != Some(BACK) && self.paged() && self.states.enabled(BACK) {
                            self.focus(BACK);
                        } else if let Some(first) = self.rows().and_then(|rows| rows.edge_row(true))
                        {
                            self.states.set_focus(None, false);
                            if let Some(rows) = self.rows() {
                                rows.focus(Some(first));
                            }
                        }
                    }
                    return None;
                }
                HubKey::Up if chrome_at.is_some() => {
                    if down && chrome_at == Some(BACK) {
                        self.focus(self.tab as usize);
                    }
                    return None;
                }
                _ => {}
            }
            let e = {
                let rows = self.rows()?;
                match key {
                    HubKey::Down => rows.key(Key::Next, down),
                    HubKey::Up => rows.key(Key::Previous, down),
                    HubKey::Left if down => rows.adjust(-1),
                    HubKey::Right if down => rows.adjust(1),
                    HubKey::Activate => rows.key(Key::Activate, down),
                    _ => None,
                }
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

    /// Whether a slider, lane carousel, search selection, or colour picker's square or
    /// strip is being dragged.
    pub fn dragging(&self) -> bool {
        self.search.dragging()
            || self.lane_drag.is_some_and(|d| d.active)
            || self.detail.as_ref().is_some_and(SettingsScreen::dragging)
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
        self.search.cancel();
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

    /// Typed text: for a picker's field, the search field, or over the lanes the
    /// start of a search.
    pub fn text_input(&mut self, text: &str, fonts: &Fonts) -> Option<HubEvent> {
        if let Some(picker) = &mut self.item_picker {
            picker.text(text);
            return None;
        }
        if let Some((_, picker)) = &mut self.picker {
            let e = picker.text(text)?;
            return self.picker_event(e);
        }
        if self.editing_value() {
            if let Some(rows) = self.rows() {
                rows.type_text(text, fonts);
            }
            return None;
        }
        if self.searching() {
            self.type_search(text, fonts);
        } else if self.listing() && text.chars().any(|c| !c.is_whitespace() && !c.is_control()) {
            self.enter_search(self.states.focus_visible());
            self.type_search(text, fonts);
        }
        None
    }

    /// Whether typed text is wanted: the colour picker's hex field has the focus, an
    /// item picker shows (typing searches it), a slider's value is being typed, the
    /// search field has the keys, or the lanes show (typing starts a search).
    pub fn wants_text(&self) -> bool {
        self.item_picker.is_some()
            || self.picker.as_ref().is_some_and(|p| p.1.wants_text())
            || self.editing_value()
            || self.searching()
            || self.listing()
    }

    /// Whether a field for words has the keys: the item picker's search while it shows,
    /// else the search field or a slider's value.
    pub fn typing(&self) -> bool {
        match &self.item_picker {
            Some(picker) => picker.focus().0 == ItemPart::Search,
            None => self.searching() || self.editing_value(),
        }
    }

    /// Whether a slider's value on the page that shows is being typed.
    pub fn editing_value(&self) -> bool {
        let rows = match self.tab {
            HubTab::Modules | HubTab::Profiles => self.detail.as_ref(),
            HubTab::Settings => Some(&self.settings),
        };
        rows.is_some_and(SettingsScreen::editing)
    }

    /// Ctrl+A while a slider's value is being typed: all of it selected.
    pub fn select_all_value(&mut self, fonts: &Fonts) {
        if self.editing_value()
            && let Some(rows) = self.rows()
        {
            rows.edit_key(EditKey::SelectAll, false, fonts);
        }
    }

    /// Shapes what the item picker shows anew (its search, the name under its grid):
    /// before each frame's [`Self::draw`].
    pub fn prepare(&mut self, fonts: &Fonts) {
        self.search.prepare(fonts);
        if let Some(rows) = self.rows() {
            rows.prepare(fonts);
        }
        if let Some(picker) = &mut self.item_picker {
            picker.prepare(fonts);
        }
    }

    /// Drops a press or a drag (the window lost focus).
    pub fn cancel(&mut self) {
        self.search.cancel();
        if let Some(drag) = self.lane_drag.take()
            && drag.active
            && drag.lane < self.lanes.len()
        {
            self.lanes[drag.lane].wish = self.lane_target(drag.lane);
        }
        self.states.cancel();
        self.settings.cancel();
        if let Some(d) = &mut self.detail {
            d.cancel();
        }
        if let Some((_, p)) = &mut self.picker {
            p.cancel();
        }
        if let Some(p) = &mut self.item_picker {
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
        towards(
            &mut self.profile_scroll,
            self.profile_scroll_target,
            SCROLL_TAU,
            self.still,
        );
        for (slab, profile) in self.profile_slabs.iter_mut().zip(&self.spec.profiles) {
            let target = f32::from(u8::from(profile.chosen));
            if self.still {
                slab.dot.value = target;
            } else {
                slab.dot.step(target, dt, SLIDE_TAU, SLIDE_TAU);
            }
        }
        for l in 0..self.lanes.len() {
            if self.lane_drag.is_some_and(|d| d.active && d.lane == l) {
                continue;
            }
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
        self.search.update(dt);
        self.enable();
        self.states.update(dt);
        self.settings.update(dt);
        if let Some(d) = &mut self.detail {
            d.update(dt);
        }
        if let Some((_, p)) = &mut self.picker {
            p.update(dt);
        }
        if let Some(p) = &mut self.item_picker {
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
        if !self.search.hint_fits() {
            cut.push(SEARCH_HINT);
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
        if self.search_in_header {
            self.draw_search(shapes, text, atlas);
        }
        let line = Rect {
            x: self.window.x + PAD,
            y: self.window.y + HEADER_H - 1.0,
            w: self.window.w - 2.0 * PAD,
            h: 1.0,
        };
        shapes.rounded(s, line, 0.0, HAIRLINE);
        match (self.tab, &self.detail) {
            (HubTab::Modules | HubTab::Profiles, Some(detail)) => {
                let page = Clip {
                    opacity: smooth(self.shown),
                    ..Clip::NONE
                };
                shapes.set_clip(page);
                text.set_clip(page);
                let profile = self.open_profile.filter(|_| self.tab == HubTab::Profiles);
                let back = if profile.is_some() {
                    &self.back_profiles
                } else {
                    &self.back_label
                };
                button(shapes, text, BACK, self.back, back);
                // (A profile's icon, or its server's favicon, shows before its name.)
                let iconed = profile.is_some_and(|p| {
                    let p = &self.spec.profiles[p];
                    p.icon.is_some() || p.favicon.is_some()
                });
                if let Some(texture) = profile.and_then(|p| {
                    let p = &self.spec.profiles[p];
                    p.favicon.filter(|_| p.icon.is_none())
                }) {
                    let radius = CORNER * TITLE_ICON / SYMBOL;
                    shapes.image_rounded(s, self.title_icon_rect(), radius, texture);
                }
                if let (Some(atlas), Some(name)) = (atlas, &self.detail_name) {
                    let r = Rect {
                        x: self.back.x
                            + self.back.w
                            + 18.0
                            + if iconed { TITLE_ICON + 12.0 } else { 0.0 },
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
                if let (Some(preview), Some(well), Some(m)) =
                    (self.open_preview(), self.preview_rect(), self.open)
                {
                    let on = self.slabs.get(m).map_or(1.0, |slab| slab.knob.value);
                    let shown = PREVIEW_OFF + (1.0 - PREVIEW_OFF) * on;
                    self.draw_preview(shapes, text, atlas, preview, well, page, shown);
                }
                // (Under a picker the rows' card is put away: its edges showed just
                // beside the picker's, a card on a card.)
                if self.picker.is_none() && self.item_picker.is_none() {
                    detail.draw(shapes, text, atlas);
                }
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
                if let Some(picker) = &self.item_picker {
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
            (HubTab::Profiles, None) => self.draw_profiles(shapes, text, atlas),
            (HubTab::Settings, _) => {
                self.settings.draw(shapes, text, atlas);
                self.draw_footer(text, atlas);
            }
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
        if !self.search_in_header {
            let page = Clip {
                opacity: smooth(self.shown),
                ..Clip::NONE
            };
            shapes.set_clip(page);
            text.set_clip(page);
            self.draw_search(shapes, text, atlas);
        }
        // What the search found: how many, or that it found nothing.
        if let (Some(atlas), Some(_)) = (atlas, &self.query) {
            shapes.set_clip(list);
            text.set_clip(list);
            if self.lanes.is_empty() {
                let r = Rect {
                    y: self.view.y + 40.0,
                    h: 120.0,
                    ..self.view
                };
                let [first, second] = &self.nothing;
                first.centred(text, atlas, s, Rect { h: 70.0, ..r }, SOFT);
                second.centred(
                    text,
                    atlas,
                    s,
                    Rect {
                        y: r.y + 52.0,
                        h: 40.0,
                        ..r
                    },
                    FAINT,
                );
            } else {
                let y = self.view.y + LIST_TOP + FOUND_H - 12.0 - self.scroll;
                self.found_line
                    .draw_at(text, atlas, s, self.view.x + 2.0, y, SOFT);
            }
        }
        for (l, lane) in self.lanes.iter().enumerate() {
            let y = self.lane_top(l);
            if y + LANE_TITLE_H + SLAB_H < top - 8.0 || y > bottom + 8.0 {
                continue;
            }
            shapes.set_clip(list);
            text.set_clip(list);
            if let Some(atlas) = atlas {
                self.titles[lane.category].draw_at(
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

    #[allow(clippy::too_many_arguments)]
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
        draw_grid_switch(shapes, s, sw, on);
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
        let has_hint = slab.hint.line.width > 0.0;
        let name = Rect {
            x: r.x + SLAB_PAD,
            y: r.y + if has_hint { NAME_Y } else { 86.0 },
            w: r.w - 2.0 * SLAB_PAD,
            h: 26.0,
        };
        slab.name.left_in(text, atlas, s, name, WHITE_TEXT);
        if has_hint {
            let hint = Rect {
                y: r.y + HINT_Y,
                h: 20.0,
                ..name
            };
            // (What keeps it hidden, or which setting the search matched.)
            let colour = if module.note.is_some() {
                CONFLICT_TEXT
            } else if slab.why.is_some() {
                mix(SOFT, WHITE_TEXT, lit)
            } else {
                mix(FAINT, SOFT, lit)
            };
            slab.hint.left_in(text, atlas, s, hint, colour);
        }
    }

    /// The open module's live (or sample) picture in its well over its rows, scaled to
    /// fit and clipped to the well; `shown` dims it while the module is off.
    #[allow(clippy::too_many_arguments)]
    fn draw_preview(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
        preview: &SlabPreview,
        well: Rect,
        page: Clip,
        shown: f32,
    ) {
        let s = &self.scale;
        shapes.rounded(s, well, PREVIEW_RADIUS, PREVIEW_WELL);
        shapes.ring(s, well, PREVIEW_RADIUS, 1.0, PREVIEW_RING);
        let inner = well.outset(-PREVIEW_PAD);
        let (ox, oy, k) = Self::preview_fit(inner, preview.size);
        let preview_clip = intersect_clip(page, px_rect(s, inner), shown);
        shapes.set_clip(preview_clip);
        text.set_clip(preview_clip);
        for fill in &preview.fills {
            let rect = Rect {
                x: ox + fill.rect[0] * k,
                y: oy + fill.rect[1] * k,
                w: (fill.rect[2] - fill.rect[0]) * k,
                h: (fill.rect[3] - fill.rect[1]) * k,
            };
            if rect.w > 0.0 && rect.h > 0.0 {
                shapes.rounded(s, rect, fill.radius * k, fill.color);
            }
        }
        for image in &preview.images {
            let rect = Rect {
                x: ox + image.rect[0] * k,
                y: oy + image.rect[1] * k,
                w: (image.rect[2] - image.rect[0]) * k,
                h: (image.rect[3] - image.rect[1]) * k,
            };
            if rect.w > 0.0 && rect.h > 0.0 {
                shapes.image_part(s, rect, image.texture, [0.0, 0.0, 1.0, 1.0], image.color[3]);
            }
        }
        for item in &preview.items {
            let side = 16.0 * item.scale * k;
            let rect = Rect {
                x: ox + item.x * k,
                y: oy + item.y * k,
                w: side,
                h: side,
            };
            shapes.rounded(s, rect, 2.0 * k, PREVIEW_SLOT);
            if self.spec.items.is_empty() {
                let inset = 0.25 * side;
                shapes.rounded(
                    s,
                    Rect {
                        x: rect.x + inset,
                        y: rect.y + inset,
                        w: (side - 2.0 * inset).max(0.5),
                        h: (side - 2.0 * inset).max(0.5),
                    },
                    1.5 * k,
                    PREVIEW_SLOT_MARK,
                );
            }
        }
        if let Some(atlas) = atlas {
            for (pt, shaped) in preview.texts.iter().zip(&self.detail_preview) {
                let line_x = ox + pt.x * k;
                let line_rect = Rect {
                    x: line_x,
                    y: oy + pt.y * k,
                    w: (inner.x + inner.w - line_x).max(1.0),
                    h: PREVIEW_GLYPH_H * pt.scale * k,
                };
                if pt.shadow {
                    let off = (0.75 * k).max(0.5);
                    shaped.left_in(
                        text,
                        atlas,
                        s,
                        Rect {
                            x: line_rect.x + off,
                            y: line_rect.y + off,
                            ..line_rect
                        },
                        [0.0, 0.0, 0.0, 0.55 * pt.color[3]],
                    );
                }
                shaped.left_in(text, atlas, s, line_rect, pt.color);
            }
        }
        shapes.set_clip(page);
        text.set_clip(page);
    }

    /// The search field, lit while it has the keys or the pointer.
    fn draw_search(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let (hover, clear) = (self.states.look(SEARCH), self.states.look(CLEAR));
        let editing = self.searching();
        self.search
            .draw(shapes, text, atlas, editing, hover.hover, clear.hover);
    }

    /// The profiles' slabs, row by row, and the new profile's last.
    fn draw_profiles(
        &self,
        shapes: &mut ShapeList,
        text: &mut TextList,
        atlas: Option<&GlyphAtlas>,
    ) {
        let s = &self.scale;
        let max = self.max_profile_scroll();
        let mut rect = px_rect(s, self.profiles_view);
        rect[0] -= 8.0 * s.px;
        rect[2] += 8.0 * s.px;
        let clip = Clip {
            rect,
            fade_top: self.profile_scroll.min(FADE) * s.px,
            fade_bottom: (max - self.profile_scroll).clamp(0.0, FADE) * s.px,
            opacity: smooth(self.shown),
            ..Clip::NONE
        };
        shapes.set_clip(clip);
        text.set_clip(clip);
        if let Some(atlas) = atlas {
            let y = self.profiles_view.y + LIST_TOP + LANE_TITLE_H - 14.0 - self.profile_scroll;
            self.profiles_title
                .draw_at(text, atlas, s, self.profiles_view.x + 2.0, y, FAINT);
        }
        let (top, bottom) = (
            self.profiles_view.y - 8.0,
            self.profiles_view.y + self.profiles_view.h + 8.0,
        );
        let n = self.spec.profiles.len();
        for p in 0..=n {
            let r = self.profile_rect(p);
            if r.y + r.h < top || r.y > bottom {
                continue;
            }
            let i = self.profile_slab(p);
            let (look, enabled) = (self.states.look(i), self.states.enabled(i));
            let lit = look.hover.max(0.5 * look.focus);
            let icon = self.icon_rect(p);
            if p == n {
                // The new profile's slab: fainter, its mark where an icon would be.
                if !enabled {
                    continue;
                }
                let mut tint = mix(SLAB_TINT, SLAB_HOVER, lit);
                tint[3] *= 0.8;
                tint[3] += 0.05 * look.press;
                shapes.glass_rect(s, r, CORNER, tint, 0.4 + 0.3 * lit);
                draw_focus_ring(shapes, s, r, CORNER, look.focus);
                shapes.ring(s, icon, CORNER, 1.5, mix(FAINT, SOFT, lit));
                let Some(atlas) = atlas else { continue };
                let [name, hint, plus] = &self.new_slab;
                plus.centred(text, atlas, s, icon, mix(SOFT, WHITE_TEXT, lit));
                self.slab_words(text, atlas, r, name, hint, mix(FAINT, SOFT, lit));
                continue;
            }
            let (slab, profile) = (&self.profile_slabs[p], &self.spec.profiles[p]);
            let on = if profile.in_use { 1.0 } else { 0.0 };
            let mut tint = mix(
                mix(SLAB_TINT, SLAB_HOVER, lit),
                mix(SLAB_ON, SLAB_ON_HOVER, lit),
                on,
            );
            tint[3] += 0.05 * look.press;
            shapes.glass_rect(s, r, CORNER, tint, 0.5 + 0.3 * lit);
            draw_focus_ring(shapes, s, r, CORNER, look.focus);
            // The dot: a ring, filled as the profile is chosen.
            let dot = self.dot_rect(p);
            let full = slab.dot.value;
            shapes.ring(
                s,
                dot,
                0.5 * DOT,
                2.0,
                mix(mix(TRACK_OFF, SOFT, lit), ACCENT, full),
            );
            if full > 0.0 {
                let d = (DOT - 2.0 * DOT_INSET) * (0.4 + 0.6 * full);
                let inner = Rect {
                    x: dot.x + 0.5 * (DOT - d),
                    y: dot.y + 0.5 * (DOT - d),
                    w: d,
                    h: d,
                };
                let mut colour = ACCENT;
                colour[3] *= full;
                shapes.rounded(s, inner, 0.5 * d, colour);
            }
            // Its icon is the renderer's to draw; without one, its server's favicon, else
            // its initial.
            shapes.rounded(s, icon, CORNER, mix(SLAB_TINT, SLAB_HOVER, 0.5 + 0.5 * lit));
            let favicon = profile.favicon.filter(|_| profile.icon.is_none());
            if let Some(texture) = favicon {
                shapes.image_rounded(s, icon, CORNER, texture);
            }
            let Some(atlas) = atlas else { continue };
            if profile.icon.is_none() && favicon.is_none() {
                slab.initial
                    .centred(text, atlas, s, icon, mix(SOFT, WHITE_TEXT, on.max(lit)));
            }
            let hint_colour = if profile.in_use && !profile.chosen {
                ACCENT
            } else {
                mix(FAINT, SOFT, lit)
            };
            self.slab_words(text, atlas, r, &slab.name, &slab.hint, hint_colour);
        }
    }

    /// A slab's name and the line under it.
    fn slab_words(
        &self,
        text: &mut TextList,
        atlas: &GlyphAtlas,
        r: Rect,
        name: &Text,
        hint: &Text,
        hint_colour: [f32; 4],
    ) {
        let s = &self.scale;
        let at = Rect {
            x: r.x + SLAB_PAD,
            y: r.y + NAME_Y,
            w: r.w - 2.0 * SLAB_PAD,
            h: 26.0,
        };
        name.left_in(text, atlas, s, at, WHITE_TEXT);
        let under = Rect {
            y: r.y + HINT_Y,
            h: 20.0,
            ..at
        };
        hint.left_in(text, atlas, s, under, hint_colour);
    }

    /// The Settings tab's faint lines, under its rows.
    fn draw_footer(&self, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let Some(atlas) = atlas else { return };
        let s = &self.scale;
        text.set_clip(Clip {
            opacity: smooth(self.shown),
            ..Clip::NONE
        });
        let x = self.settings_frame.x + 4.0;
        let mut y = self.settings_frame.y + self.settings_frame.h + 12.0;
        for line in &self.footer {
            line.draw_at(text, atlas, s, x, y + FOOTER_SIZE, FAINT);
            y += FOOTER_LINE;
        }
    }
}

/// Intersects two UI rectangles, returning zero width/height if disjoint.
/// Tightens `base`'s clip rectangle to `rect` (pixels) and multiplies its opacity by `opacity`.
fn intersect_clip(base: Clip, rect: [f32; 4], opacity: f32) -> Clip {
    let x0 = base.rect[0].max(rect[0]);
    let y0 = base.rect[1].max(rect[1]);
    let x1 = base.rect[2].min(rect[2]).max(x0);
    let y1 = base.rect[3].min(rect[3]).max(y0);
    Clip {
        rect: [x0, y0, x1, y1],
        opacity: base.opacity * opacity,
        ..base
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
                    id: format!("module_{c}_{k}"),
                    symbol: Symbol::ALL[k % Symbol::ALL.len()],
                    preview: None,
                    about: "What it shows".into(),
                    category: c,
                    enabled: false,
                    note: None,
                    settings: vec![SettingSpec {
                        label: "Background".into(),
                        detail: String::new(),
                        control: ControlSpec::Switch,
                        value: 0,
                        tooltip: None,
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
                    tooltip: None,
                }],
            }],
            footer: vec!["A faint line. ".repeat(30)],
            colour_presets: vec![
                ("Crimson".into(), 0xFFCF_2846),
                ("White".into(), 0xFFFF_FFFF),
                ("Gold".into(), 0xFFFF_AA00),
            ],
            recent_colours: Vec::new(),
            profiles: vec![
                ProfileSpec {
                    name: "Default".into(),
                    icon: None,
                    icon_name: "None".into(),
                    favicon: None,
                    servers: String::new(),
                    chosen: true,
                    in_use: true,
                    modules_on: 6,
                },
                ProfileSpec {
                    name: "PvP".into(),
                    icon: Some(7),
                    icon_name: "Diamond Sword".into(),
                    favicon: None,
                    servers: "*.example.org".into(),
                    chosen: false,
                    in_use: false,
                    modules_on: 9,
                },
            ],
            profiles_kept: true,
            items: Arc::new(
                (1..=30)
                    .map(|id| PickerItem {
                        id,
                        key: format!("item_{id}"),
                        name: format!("Item {id}"),
                    })
                    .collect(),
            ),
            held_item: Some(3),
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
        let tabs = [HubTab::Modules, HubTab::Profiles, HubTab::Settings].map(|t| hub.tab_rect(t));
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
        // (Show, Background, Reset Settings.)
        let row = hub.detail.as_ref().unwrap().len();
        assert_eq!(row, 3);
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
        // Up from the first lane: the search field in the header; past its words' start,
        // along the header.
        press(&mut hub, HubKey::Up);
        assert!(hub.searching() && hub.wants_text());
        press(&mut hub, HubKey::Up);
        assert!(hub.searching());
        for _ in 0..4 {
            press(&mut hub, HubKey::Left);
        }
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
        assert_eq!((hub.tab(), hub.open()), (HubTab::Profiles, None));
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
        // The last tab: Page Down stays there.
        hub.key(HubKey::TabRight, true, &fonts);
        assert_eq!(hub.tab(), HubTab::Settings);
        // The faint lines are broken into lines no wider than the rows, and stand under
        // them inside the window.
        let lines = &hub.footer;
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| l.width(&hub.scale) <= f.w + 1e-3));
        let under = f.y + f.h + 12.0 + lines.len() as f32 * FOOTER_LINE;
        assert!(under <= hub.window().y + hub.window().h, "{under}");
        // A click on a tab turns to it.
        let modules = hub.tab_rect(HubTab::Modules);
        assert_eq!(
            click(&mut hub, &fonts, modules.x + 4.0, modules.y + 4.0),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.tab(), HubTab::Modules);
        hub.show_tab(HubTab::Settings);
        // Page Up at the first tab stays there; Escape closes from any tab.
        for _ in 0..4 {
            hub.key(HubKey::TabLeft, true, &fonts);
        }
        assert_eq!(hub.tab(), HubTab::Modules);
        hub.show_tab(HubTab::Settings);
        assert_eq!(hub.key(HubKey::Back, true, &fonts), Some(HubEvent::Done));
        // The window draws: glass under everything, the slabs' too.
        hub.show_tab(HubTab::Modules);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        hub.draw(&mut shapes, &mut text, None, Some(3), Some(4));
        let glass = shapes.shapes().iter().filter(|s| s.glass).count();
        // (The window, Edit HUD, Done, the search field, two slabs.)
        assert_eq!(glass, 6);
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
    /// Presses row `row` of the page that shows, by the keys.
    fn press_row(hub: &mut HubScreen, fonts: &Fonts, row: usize) -> Option<HubEvent> {
        if let Some(d) = &mut hub.detail {
            d.focus(None);
        }
        for _ in 0..=row {
            hub.key(HubKey::Down, true, fonts);
        }
        hub.key(HubKey::Activate, true, fonts);
        hub.key(HubKey::Activate, false, fonts)
    }

    #[test]
    fn a_modules_page_ends_with_reset_which_asks_for_a_second_press() {
        let (mut hub, fonts) = hub(&[2]);
        hub.open_module(Some(1), &fonts);
        // Show, Background, Reset Settings.
        let rows = hub.module_rows().unwrap();
        assert_eq!(rows.len(), 3);
        // Once: it says to press again and resets nothing; again: the module resets.
        assert_eq!(press_row(&mut hub, &fonts, 2), Some(HubEvent::Turned));
        assert_eq!(
            press_row(&mut hub, &fonts, 2),
            Some(HubEvent::ResetModule(1))
        );
        // Pressed once, then left: the next visit asks twice again.
        press_row(&mut hub, &fonts, 2);
        hub.open_module(None, &fonts);
        hub.open_module(Some(1), &fonts);
        assert_eq!(press_row(&mut hub, &fonts, 2), Some(HubEvent::Turned));
        // The client puts the defaults back: the rows show them.
        let mut settings = hub.spec.modules[1].settings.clone();
        settings[0].value = 1;
        hub.set_module_settings(1, settings, &fonts);
        assert_eq!(hub.module_rows().unwrap().value(1), Some(1));
        assert_eq!(hub.spec.modules[1].settings[0].value, 1);
        // A module with nothing to set has no Reset.
        hub.spec.modules[0].settings.clear();
        hub.open_module(Some(0), &fonts);
        assert_eq!(hub.module_rows().unwrap().len(), 1);
    }

    #[test]
    fn a_sliders_value_on_a_modules_page_is_typed() {
        let (_, fonts) = hub(&[1]);
        let mut spec = spec(&[1]);
        spec.modules[0].settings[0] = SettingSpec {
            label: "Size".into(),
            detail: String::new(),
            control: ControlSpec::Slider((50..=200).step_by(10).map(|v| format!("{v}%")).collect()),
            value: 5,
            tooltip: None,
        };
        let mut hub = HubScreen::new(UiScale::new(1600, 900), &fonts, spec);
        hub.open_module(Some(0), &fonts);
        let rows = hub.module_rows().unwrap();
        let b = rows.value_rect(1, rows.row_rect(1));
        click(&mut hub, &fonts, b.x + 0.5 * b.w, b.y + 0.5 * b.h);
        assert!(hub.editing_value() && hub.wants_text());
        // Typing goes into the box, not into a search.
        hub.select_all_value(&fonts);
        hub.text_input("120", &fonts);
        hub.prepare(&fonts);
        assert!(!hub.searching());
        assert_eq!(
            hub.key(HubKey::Activate, true, &fonts),
            Some(HubEvent::ModuleSetting {
                module: 0,
                setting: 0,
                value: 7
            })
        );
        assert_eq!(hub.key(HubKey::Activate, false, &fonts), None);
        assert!(!hub.editing_value());
        // Escape leaves it as it was and stays on the page.
        click(&mut hub, &fonts, b.x + 0.5 * b.w, b.y + 0.5 * b.h);
        hub.text_input("9", &fonts);
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert_eq!(hub.open(), Some(0));
        assert_eq!(hub.module_rows().unwrap().value(1), Some(7));
        // A click on Back sets what was typed before it goes back.
        click(&mut hub, &fonts, b.x + 0.5 * b.w, b.y + 0.5 * b.h);
        hub.select_all_value(&fonts);
        hub.text_input("200", &fonts);
        let back = hub.back;
        hub.pointer(Some((back.x + 4.0, back.y + 4.0)));
        assert_eq!(
            hub.mouse_down(back.x + 4.0, back.y + 4.0),
            Some(HubEvent::ModuleSetting {
                module: 0,
                setting: 0,
                value: 15
            })
        );
        assert_eq!(
            hub.mouse_up(back.x + 4.0, back.y + 4.0, &fonts),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open(), None);
    }

    #[test]
    fn the_profiles_tab_has_a_slab_each_and_their_pages_ask_for_what_was_pressed() {
        let (mut hub, fonts) = hub(&[2]);
        let tab = hub.tab_rect(HubTab::Profiles);
        click(&mut hub, &fonts, tab.x + 4.0, tab.y + 4.0);
        assert_eq!(hub.tab(), HubTab::Profiles);
        hub.update(1.0);
        // Two slabs and the new one's, in a row; only the PvP profile has an icon, in
        // its slab's corner.
        let view = hub.view;
        for p in 0..3 {
            assert!(inside(view, hub.profile_rect(p)), "{p}");
        }
        assert!(hub.profile_rect(1).x > hub.profile_rect(0).x + SLAB_W);
        let icons = hub.icons();
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].item, 7);
        assert!(inside(hub.profile_rect(1), icons[0].rect) && icons[0].clip == view);
        // The dot uses a profile; the new slab makes one.
        let dot = hub.dot_rect(1);
        let c = |r: Rect| (r.x + 0.5 * r.w, r.y + 0.5 * r.h);
        let (x, y) = c(dot);
        assert_eq!(
            click(&mut hub, &fonts, x, y),
            Some(HubEvent::Profile(ProfileAction::Use(1)))
        );
        let (x, y) = c(hub.profile_rect(2));
        assert_eq!(
            click(&mut hub, &fonts, x, y),
            Some(HubEvent::Profile(ProfileAction::New))
        );
        // Anywhere else on a slab opens its page.
        let r = hub.profile_rect(1);
        assert_eq!(
            click(&mut hub, &fonts, r.x + 20.0, r.y + r.h - 10.0),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open_profile_page(), Some(1));
        assert_eq!(hub.detail.as_ref().map(SettingsScreen::len), Some(6));
        // The page's icon stands before its name.
        let icons = hub.icons();
        assert_eq!((icons.len(), icons[0].item), (1, 7));
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_NAME),
            Some(HubEvent::Profile(ProfileAction::Rename(1)))
        );
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_SERVERS),
            Some(HubEvent::Profile(ProfileAction::Servers(1)))
        );
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_USE),
            Some(HubEvent::Profile(ProfileAction::Use(1)))
        );
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_DUPLICATE),
            Some(HubEvent::Profile(ProfileAction::Duplicate(1)))
        );
        // Delete asks twice.
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_DELETE),
            Some(HubEvent::Turned)
        );
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_DELETE),
            Some(HubEvent::Profile(ProfileAction::Delete(1)))
        );
        // The icon's row opens the item picker, which has the keys and the typing.
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_ICON),
            Some(HubEvent::Turned)
        );
        assert!(hub.item_picker().is_some() && hub.wants_text());
        assert!(
            hub.icons().len() >= 25,
            "the picker's items, not the page's icon"
        );
        hub.text_input("item 2", &fonts);
        hub.prepare(&fonts);
        assert_eq!(hub.item_picker().unwrap().found()[0], 2);
        assert_eq!(
            hub.key(HubKey::Activate, true, &fonts),
            Some(HubEvent::Profile(ProfileAction::Icon(1, Some(2))))
        );
        assert!(hub.item_picker().is_none());
        // Escape: back to the slabs, then closed.
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert_eq!(
            (hub.tab(), hub.open_profile_page()),
            (HubTab::Profiles, None)
        );
        assert_eq!(hub.key(HubKey::Back, true, &fonts), Some(HubEvent::Done));
    }

    #[test]
    fn a_profile_without_an_item_shows_its_servers_favicon() {
        let (mut hub, fonts) = hub(&[2]);
        hub.show_tab(HubTab::Profiles);
        hub.update(1.0);
        // The Default profile has no item, the PvP one has: only the first's shows.
        hub.set_favicons(&[Some(9), Some(10)]);
        let drawn = |hub: &HubScreen| {
            let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
            hub.draw(&mut shapes, &mut text, None, Some(3), Some(4));
            shapes
                .shapes()
                .iter()
                .filter_map(|s| Some((s.image?.texture, s.rect)))
                .filter(|(t, _)| *t == 9 || *t == 10)
                .collect::<Vec<_>>()
        };
        let px = hub.scale.px;
        let [(texture, [x0, y0, x1, y1])] = drawn(&hub)[..] else {
            panic!("{:?}", drawn(&hub))
        };
        let icon = hub.icon_rect(0);
        assert_eq!(texture, 9);
        assert!((x0 - icon.x * px).abs() < 1e-3 && (y1 - (icon.y + icon.h) * px).abs() < 1e-3);
        assert!((x1 - x0 - SYMBOL * px).abs() < 1e-3 && (y1 - y0 - SYMBOL * px).abs() < 1e-3);
        // The item is still the renderer's to draw, as before.
        assert_eq!(hub.icons().iter().map(|i| i.item).collect::<Vec<_>>(), [7]);
        // On its page it stands before the name.
        let r = hub.profile_rect(0);
        click(&mut hub, &fonts, r.x + 20.0, r.y + r.h - 10.0);
        assert_eq!(hub.open_profile_page(), Some(0));
        hub.update(1.0);
        let title = hub.title_icon_rect();
        let [(9, [x0, _, x1, _])] = drawn(&hub)[..] else {
            panic!("{:?}", drawn(&hub))
        };
        assert!((x0 - title.x * px).abs() < 1e-3 && (x1 - x0 - TITLE_ICON * px).abs() < 1e-3);
        // Without one (none in the list, or not uploaded yet), the initial again.
        hub.set_favicons(&[None, None]);
        assert!(drawn(&hub).is_empty());
    }

    #[test]
    fn profiles_coming_and_going_keep_the_controls_counted() {
        let (mut hub, fonts) = hub(&[3]);
        hub.show_tab(HubTab::Profiles);
        let mut more = hub.spec.profiles.clone();
        for k in 0..17 {
            more.push(ProfileSpec {
                name: format!("A profile with a very long name {k}"),
                icon_name: "None".into(),
                favicon: None,
                ..ProfileSpec::default()
            });
        }
        hub.set_profiles(more, None, &fonts);
        let n = hub.spec.profiles.len();
        assert_eq!(hub.states.len(), FIXED + 2 + 3 + n + 1);
        // Long names are cut to their slab.
        let room = SLAB_W - 2.0 * SLAB_PAD;
        assert!(
            hub.profile_slabs
                .iter()
                .all(|s| s.name.width(&hub.scale) <= room + 1e-3)
        );
        // The keys reach the last slab, scrolling to it, and Up from the first row the
        // header.
        hub.key(HubKey::Down, true, &fonts);
        hub.key(HubKey::Down, true, &fonts);
        for _ in 0..12 {
            hub.key(HubKey::Down, true, &fonts);
        }
        for _ in 0..4 {
            hub.key(HubKey::Right, true, &fonts);
        }
        assert_eq!(hub.states.focused(), Some(hub.profile_slab(n)));
        hub.update(10.0);
        assert!(hub.profile_scroll > 0.0);
        let last = hub.profile_rect(n);
        assert!(last.y + last.h <= hub.view.y + hub.view.h + 1e-3);
        for _ in 0..12 {
            hub.key(HubKey::Up, true, &fonts);
        }
        assert!(hub.states.focused().is_some_and(|f| f < 3));
        hub.update(10.0);
        assert_eq!(hub.profile_scroll, 0.0);
        // Kept nowhere: no new profile's slab.
        let mut spec = hub.spec.clone();
        spec.profiles_kept = false;
        let mut hub = HubScreen::new(hub.scale, &fonts, spec);
        hub.show_tab(HubTab::Profiles);
        let new = hub.profile_slab(n);
        assert!(!hub.states.enabled(new));
        // Fewer again, with a page open past their number: back to the slabs.
        hub.open_profile(Some(n - 1), &fonts);
        let fewer = hub.spec.profiles[..2].to_vec();
        hub.set_profiles(fewer, None, &fonts);
        assert_eq!(hub.open_profile_page(), None);
        assert_eq!(hub.states.len(), FIXED + 2 + 3 + 3);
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
            tooltip: None,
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
        let r2 = hub.detail.as_ref().unwrap().row_rect(2);
        let row = (r2.x + 40.0, r2.y + 0.5 * r2.h);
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
        hub.update(10.0);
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
        // The rows' card is put away under it, its edges not beside the picker's.
        let frame = px(hub.module_frame);
        let card = |r: [f32; 4]| (r[0] - frame[0]).abs() < 1.0 && r[1] >= frame[1] - 1.0;
        assert!(!all.iter().any(|s| s.glass && card(s.rect)));
        // Going back to the slabs puts it away; so does the window closing (the client
        // asks it first what was picked).
        hub.open_module(None, &fonts);
        assert!(hub.picker().is_none());
        assert_eq!(hub.close_picker(), None);
        hub.open_module(Some(0), &fonts);
        click(&mut hub, &fonts, row.0, row.1);
        assert_eq!(hub.close_picker(), Some(HubEvent::Turned));
        // Rows of other kinds open nothing.
        let r1 = hub.detail.as_ref().unwrap().row_rect(1);
        click(&mut hub, &fonts, r1.x + 40.0, r1.y + 0.5 * r1.h);
        assert!(hub.picker().is_none());
    }

    /// A window of a few modules with names, settings and lines as the real ones have.
    fn named() -> (HubScreen, Fonts) {
        let fonts = Fonts::new(&WEIGHTS);
        let mut spec = spec(&[]);
        spec.categories = ["Performance", "Input", "View", "World"]
            .map(String::from)
            .to_vec();
        let modules: [(&str, usize, &str, &[&str]); 6] = [
            ("FPS", 0, "Frames a second", &["Background", "Text Colour"]),
            ("Ping", 0, "Your latency", &["Dot Colour", "Mode"]),
            ("Keystrokes", 1, "The movement keys", &["Background"]),
            (
                "Crosshair",
                2,
                "The mark in the middle",
                &["Gap", "Colour", "Full Size"],
            ),
            ("Full Bright", 2, "Lights the world up", &[]),
            ("Coordinates", 3, "Where you stand", &["Biome"]),
        ];
        spec.modules = modules
            .iter()
            .map(|&(name, category, about, settings)| ModuleSpec {
                name: name.into(),
                id: name.to_lowercase().replace(' ', ""),
                symbol: Symbol::Gauge,
                preview: None,
                about: about.into(),
                category,
                enabled: false,
                note: None,
                settings: settings
                    .iter()
                    .map(|&label| SettingSpec {
                        label: label.into(),
                        detail: String::new(),
                        control: ControlSpec::Switch,
                        value: 0,
                        tooltip: None,
                    })
                    .collect(),
            })
            .collect();
        (HubScreen::new(UiScale::new(1600, 900), &fonts, spec), fonts)
    }

    #[test]
    fn typing_over_the_lanes_finds_modules_best_first_and_escape_clears_it() {
        let (mut hub, fonts) = named();
        assert!(hub.wants_text() && !hub.searching());
        // Blanks start nothing.
        hub.text_input(" ", &fonts);
        assert!(!hub.searching() && hub.query().is_empty());
        // "co": Coordinates by its name; FPS, Ping and Crosshair by a colour setting. The
        // lane with the best first, the rest in the categories' order.
        hub.text_input("co", &fonts);
        assert!(hub.searching() && hub.query() == "co");
        assert_eq!(hub.shown_modules(), [5, 0, 1, 3]);
        assert_eq!(
            hub.lanes.iter().map(|l| l.category).collect::<Vec<_>>(),
            [3, 0, 2]
        );
        assert_eq!(hub.lanes[0].y, FOUND_H);
        // Those found by a setting say which; the rest are in no lane and take nothing.
        assert_eq!(
            hub.slabs.iter().map(|s| s.why).collect::<Vec<_>>(),
            [Some(1), Some(0), None, Some(1), None, None]
        );
        assert!(hub.slabs[2].hidden && hub.slabs[4].hidden && !hub.slabs[5].hidden);
        hub.update(0.0);
        assert!(!hub.states.enabled(hub.slab(2)) && hub.states.enabled(hub.slab(1)));
        let r = hub.slab_rect(5);
        assert_eq!(
            (r.x, r.y),
            (hub.view.x, hub.view.y + LIST_TOP + FOUND_H + LANE_TITLE_H)
        );
        // A slab found by a setting opens on that setting's row.
        let r = hub.slab_rect(1);
        assert_eq!(
            click(&mut hub, &fonts, r.x + 10.0, r.y + 10.0),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open(), Some(1));
        let rows = hub.detail.as_ref().unwrap();
        assert_eq!((rows.focused(), hub.searching()), (Some(1), false));
        // Back: the search as it was, the slab that was open with the focus.
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert_eq!((hub.open(), hub.query()), (None, "co"));
        assert_eq!(hub.shown_modules(), [5, 0, 1, 3]);
        assert_eq!(hub.focused_module(), Some(1));
        // A found slab's switch works.
        let sw = hub.switch_rect(3);
        assert_eq!(
            click(&mut hub, &fonts, sw.x + 4.0, sw.y + 4.0),
            Some(HubEvent::Enabled {
                module: 3,
                on: true
            })
        );
        // Escape clears the search, then closes.
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert_eq!(hub.query(), "");
        assert_eq!(hub.shown_modules(), [0, 1, 2, 3, 4, 5]);
        assert_eq!(hub.lanes.len(), 4);
        assert!(hub.slabs.iter().all(|s| !s.hidden && s.why.is_none()));
        assert_eq!(hub.lanes[0].y, 0.0);
        // In a lane too the best come first: Full Bright by its name before Crosshair by
        // a setting, though it stands after it.
        hub.set_query("full", &fonts);
        assert_eq!(hub.shown_modules(), [4, 3]);
        hub.set_query("", &fonts);
        assert_eq!(hub.key(HubKey::Back, true, &fonts), Some(HubEvent::Done));
    }

    #[test]
    fn the_search_field_has_the_keys_enter_opens_the_first_found_and_down_reaches_the_lanes() {
        let (mut hub, fonts) = named();
        // Ctrl+F from another tab: the lanes, the field with the keys.
        hub.show_tab(HubTab::Settings);
        assert!(!hub.wants_text());
        hub.find(&fonts);
        assert!(hub.tab() == HubTab::Modules && hub.searching());
        hub.text_input("fullbright", &fonts);
        assert_eq!(hub.shown_modules(), [4]);
        // Enter opens the first found; the field lets go of the keys.
        assert_eq!(
            hub.key(HubKey::Activate, true, &fonts),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.key(HubKey::Activate, false, &fonts), None);
        assert_eq!((hub.open(), hub.searching()), (Some(4), false));
        // Typing on a module's page is not a search.
        hub.text_input("x", &fonts);
        assert_eq!((hub.open(), hub.query()), (Some(4), "fullbright"));
        hub.key(HubKey::Back, true, &fonts);
        // Up from the first lane: the field; Down: the first slab again.
        hub.key(HubKey::Up, true, &fonts);
        assert!(hub.searching());
        hub.key(HubKey::Down, true, &fonts);
        assert_eq!(hub.focused_module(), Some(4));
        hub.key(HubKey::Up, true, &fonts);
        // The words are edited: Home, a character, a word back from the end.
        hub.key(HubKey::Home, true, &fonts);
        hub.key_with(HubKey::Delete, true, (false, false), &fonts);
        assert_eq!(hub.query(), "ullbright");
        hub.key(HubKey::End, true, &fonts);
        hub.key_with(HubKey::Erase, true, (false, true), &fonts);
        assert_eq!(hub.query(), "");
        assert_eq!(hub.shown_modules().len(), 6);
        // Shift and the arrows select; typing replaces what is selected.
        hub.text_input("ping", &fonts);
        hub.key_with(HubKey::Left, true, (true, false), &fonts);
        hub.text_input("g", &fonts);
        assert_eq!(hub.query(), "ping");
        hub.key_with(HubKey::Home, true, (true, false), &fonts);
        hub.text_input("zzz", &fonts);
        assert_eq!(hub.query(), "zzz");
        // Nothing found: no lanes; Enter and Down do nothing.
        assert!(hub.shown_modules().is_empty() && hub.lanes.is_empty());
        assert_eq!(hub.key(HubKey::Activate, true, &fonts), None);
        hub.key(HubKey::Down, true, &fonts);
        assert!(hub.searching() && hub.open().is_none());
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        hub.draw(&mut shapes, &mut text, None, Some(3), Some(4));
        // The clear button clears it, the field keeping the keys.
        hub.update(0.0);
        let c = hub.search_clear_rect();
        assert_eq!(
            click(&mut hub, &fonts, c.x + 0.5 * c.w, c.y + 0.5 * c.h),
            Some(HubEvent::Turned)
        );
        assert!(hub.query().is_empty() && hub.searching());
        hub.update(0.0);
        assert!(!hub.states.enabled(CLEAR));
        // Escape with words clears them and leaves the field; without, leaves it.
        hub.text_input("crosshair colour", &fonts);
        assert_eq!(hub.shown_modules(), [3]);
        assert_eq!(hub.slabs[3].why, Some(1));
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert!(hub.query().is_empty() && !hub.searching());
        hub.find(&fonts);
        assert_eq!(hub.key(HubKey::Back, true, &fonts), None);
        assert!(!hub.searching());
        assert_eq!(hub.key(HubKey::Back, true, &fonts), Some(HubEvent::Done));
        // A click on the field from another tab turns to the lanes with the keys there.
        hub.show_tab(HubTab::Profiles);
        let f = hub.search_rect();
        assert_eq!(
            click(&mut hub, &fonts, f.x + 30.0, f.y + 10.0),
            Some(HubEvent::Turned)
        );
        assert!(hub.tab() == HubTab::Modules && hub.searching());
        // Leaving for another tab leaves the field.
        hub.key(HubKey::TabRight, true, &fonts);
        assert!(!hub.searching() && !hub.wants_text());
    }

    #[test]
    fn the_lanes_come_back_as_they_stood_once_the_search_is_cleared() {
        let (mut hub, fonts) = hub(&[9, 1, 1, 1, 1]);
        hub.turn_lane(0, 1.0);
        hub.scroll_target = 40.0;
        hub.update(10.0);
        let (wish, scroll) = (hub.lanes[0].wish, hub.scroll_target);
        assert!(wish > 0.0 && scroll > 0.0);
        // A search starts from the lanes' starts; the slab found is where it shows.
        hub.text_input("module 0.8", &fonts);
        assert_eq!(hub.shown_modules(), [8]);
        assert_eq!((hub.lanes[0].wish, hub.scroll_target), (0.0, 0.0));
        assert_eq!(hub.slab_rect(8).x, hub.view.x);
        // Its words changed but not what they find (a space more): nothing moves.
        hub.lanes[0].wish = 1.0;
        hub.text_input(" ", &fonts);
        assert_eq!(hub.lanes[0].wish, 1.0);
        hub.key(HubKey::Back, true, &fonts);
        assert_eq!(hub.shown_modules().len(), 13);
        assert_eq!((hub.lanes[0].wish, hub.scroll_target), (wish, scroll));
        // The modules changing (another profile) keep the search.
        hub.set_query("module 1.0", &fonts);
        let modules = hub.spec.modules.clone();
        hub.set_modules(modules, &fonts);
        assert_eq!(hub.shown_modules(), [9]);
    }

    #[test]
    fn the_search_field_stands_in_the_header_or_over_the_lanes_where_it_has_no_room() {
        let (mut hub, fonts) = hub(&[3, 2]);
        // In the header: between the tabs and Edit HUD, the profiles where the lanes are.
        let f = hub.search_rect();
        let w = hub.window();
        let tabs = hub.tab_rect(HubTab::Settings);
        assert!(hub.search_in_header && inside(Rect { h: HEADER_H, ..w }, f));
        assert!(tabs.x + tabs.w + SEARCH_GAP <= f.x && f.x + f.w + SEARCH_GAP <= hub.edit.x);
        assert_eq!(hub.view, hub.profiles_view);
        // In a narrow window with large menus, under the header over the lanes.
        hub.layout(UiScale::sized(1024, 768, 1.5), &fonts);
        let (f, w) = (hub.search_rect(), hub.window());
        assert!(!hub.search_in_header && inside(w, f), "{f:?} {w:?}");
        assert!(f.y >= w.y + HEADER_H && f.y + f.h <= hub.view.y);
        assert!(hub.profiles_view.y < hub.view.y);
        assert!(hub.cut_off().is_empty(), "{:?}", hub.cut_off());
        assert!(inside(w, hub.slab_rect(4)));
        // There, Down from the tabs comes to it and Up from it goes back; Tab goes from
        // the header to it, then to the slabs.
        hub.key(HubKey::Down, true, &fonts);
        hub.key(HubKey::Down, true, &fonts);
        assert!(hub.searching());
        hub.key(HubKey::Up, true, &fonts);
        assert_eq!(hub.states.focused(), Some(0));
        let order = hub.order();
        assert_eq!(order[..7], [0, 1, 2, EDIT, DONE, SEARCH, hub.slab(0)]);
        // Over another tab it does not show and takes nothing.
        hub.show_tab(HubTab::Profiles);
        hub.states.set_focus(Some(SEARCH), false);
        assert!(!hub.searching() && hub.hit(f.x + 4.0, f.y + 4.0).is_none());
        // In the header, the field is in the header's order while the lanes' tab shows.
        hub.layout(UiScale::new(1600, 900), &fonts);
        hub.show_tab(HubTab::Modules);
        assert_eq!(hub.order()[..7], [0, 1, 2, SEARCH, EDIT, DONE, hub.slab(0)]);
        hub.show_tab(HubTab::Profiles);
        assert_eq!(hub.header(), [0, 1, 2, EDIT, DONE]);
    }

    #[test]
    fn dragging_in_the_search_field_selects_and_edits_and_clamps_past_edges() {
        let (mut hub, fonts) = named();
        hub.find(&fonts);
        hub.text_input("fullbright", &fonts);
        assert_eq!(hub.shown_modules(), [4]);
        let r = hub.search_rect();
        let cy = r.y + 0.5 * r.h;
        // Measure character boundary positions inside the search field.
        let px = hub.scale.px;
        let style = TextStyle {
            size: 15.0 * px,
            weight: Weight::MEDIUM,
            tracking: 0.0,
        };
        let words_x = r.x + 13.0 + 15.0 + 10.0;
        let x_of = |prefix: &str| words_x + fonts.shape(prefix, style).width / px;

        // Drag left-to-right over "bright" and delete it with Backspace.
        let x4 = x_of("full");
        let x10 = x_of("fullbright");
        hub.pointer(Some((x4, cy)));
        hub.mouse_down(x4, cy);
        assert!(hub.dragging());
        hub.pointer(Some((x10, cy)));
        assert_eq!(hub.search.field().selected_text(), "bright");
        assert_eq!(hub.mouse_up(x10, cy, &fonts), None);
        assert!(!hub.dragging() && hub.searching());
        assert_eq!(hub.search.field().selected_text(), "bright");
        // Backspace deletes the dragged selection ("full" remains, matching Full Bright and Crosshair).
        hub.key(HubKey::Erase, true, &fonts);
        assert_eq!(hub.query(), "full");
        assert_eq!(hub.shown_modules(), [4, 3]);

        // Drag right-to-left past the left edge (over the Settings tab) clamps to 0 and
        // does not switch tabs on release.
        let info = hub.tab_rect(HubTab::Settings);
        let x2 = x_of("fu");
        hub.pointer(Some((x2, cy)));
        hub.mouse_down(x2, cy);
        hub.pointer(Some((info.x + 4.0, info.y + 4.0)));
        assert_eq!(hub.search.field().selected_text(), "fu");
        assert_eq!(hub.mouse_up(info.x + 4.0, info.y + 4.0, &fonts), None);
        assert_eq!(hub.tab(), HubTab::Modules);
        assert!(hub.searching());
        assert_eq!(hub.search.field().selected_text(), "fu");
        // Typing replaces the dragged selection.
        hub.text_input("pi", &fonts);
        assert_eq!(hub.query(), "pill");

        // Drag left-to-right past the right edge (over Done) clamps to the end and does
        // not close the window on release.
        let done = hub.done_rect();
        hub.set_query("ping pong", &fonts);
        hub.find(&fonts);
        let x_space = x_of("ping");
        hub.pointer(Some((x_space, cy)));
        hub.mouse_down(x_space, cy);
        hub.pointer(Some((done.x + 4.0, done.y + 4.0)));
        assert_eq!(hub.search.field().selected_text(), " pong");
        assert_eq!(hub.mouse_up(done.x + 4.0, done.y + 4.0, &fonts), None);
        assert!(hub.searching());
        hub.key(HubKey::Delete, true, &fonts);
        assert_eq!(hub.query(), "ping");
        assert_eq!(hub.shown_modules(), [1]);

        // Click without drag places the caret and clears any selection.
        hub.find(&fonts);
        assert_eq!(hub.search.field().selected_text(), "ping");
        let x_p = x_of("p");
        hub.mouse_down(x_p, cy);
        hub.mouse_up(x_p, cy, &fonts);
        assert_eq!(hub.search.field().caret(), 1);
        assert!(hub.search.field().selection().is_empty());

        // Shift+click extends the selection from the caret to the clicked boundary.
        let x_pin = x_of("pin");
        hub.mouse_down_with(x_pin, cy, true);
        hub.mouse_up(x_pin, cy, &fonts);
        assert_eq!(hub.search.field().selected_text(), "in");

        // Cancel drops an active drag.
        hub.mouse_down(x_p, cy);
        assert!(hub.dragging());
        hub.cancel();
        assert!(!hub.dragging());
    }

    #[test]
    fn set_held_item_updates_what_the_item_picker_opens_with() {
        let (mut hub, fonts) = hub(&[1]);
        hub.open_profile(Some(0), &fonts);
        // Clear held item before opening the picker: no Held Item button.
        hub.set_held_item(None);
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_ICON),
            Some(HubEvent::Turned)
        );
        let picker = hub.item_picker().unwrap();
        assert_eq!(
            picker.button_rect(1).x,
            picker.search_rect().x,
            "None sits at the left edge when nothing is held"
        );
        hub.key(HubKey::Back, true, &fonts);
        // Hold item 5, open again: Held Item picks 5.
        hub.set_held_item(Some(5));
        assert_eq!(
            press_row(&mut hub, &fonts, ROW_ICON),
            Some(HubEvent::Turned)
        );
        let picker = hub.item_picker().unwrap();
        let held_btn = picker.button_rect(0);
        let (x, y) = (held_btn.x + 0.5 * held_btn.w, held_btn.y + 0.5 * held_btn.h);
        assert_eq!(
            click(&mut hub, &fonts, x, y),
            Some(HubEvent::Profile(ProfileAction::Icon(0, Some(5))))
        );
    }

    #[test]
    fn module_previews_show_on_their_page_and_slabs_keep_symbols() {
        use crate::hud::{HudExtras, HudSprite};
        use crate::text::GlyphAtlas;
        use ruthenium_sim::item::Stack;

        // Empty extras or non-positive size produce no preview.
        let empty = HudExtras::new();
        assert_eq!(SlabPreview::from_extras([48.0, 12.0], &empty), None);
        assert_eq!(SlabPreview::from_extras([0.0, 12.0], &empty), None);

        // Build a rich preview containing fills, shape quad, sprites, item, and text.
        let mut extras = HudExtras::new();
        extras.fill(0.0, 0.0, 320.0, 120.0, 0x8000_0000);
        extras.shape(
            [[10.0, 10.0], [30.0, 10.0], [10.0, 30.0], [30.0, 30.0]],
            0xFFFF_5555,
            [255, 255, 128, 128],
        );
        extras.sprite(HudSprite::Effect(0), 4.0, 4.0, 22.0, 22.0, 0xFFFF_FFFF);
        extras.sprite(HudSprite::EmptySlot(0), 26.0, 4.0, 42.0, 20.0, 0xFFFF_FFFF);
        extras.item(
            &Stack {
                item: 7,
                count: 1,
                ..Stack::empty()
            },
            48.0,
            4.0,
            1.0,
        );
        extras.text(format_args!("240 FPS"), 4.0, 40.0, 0xFFFF_FFFF, true);
        let big = SlabPreview::from_extras([320.0, 120.0], &extras).expect("preview built");
        assert!(big.fills.len() >= 4);
        assert_eq!(big.items.len(), 1);
        assert_eq!(big.texts.len(), 1);

        // A small one-line preview (tests max-scale clamping).
        let mut small_extras = HudExtras::new();
        small_extras.fill(0.0, 0.0, 36.0, 12.0, 0x8000_0000);
        small_extras.text(format_args!("20 ms"), 3.0, 2.0, 0xFFFF_FFFF, false);
        let small = SlabPreview::from_extras([36.0, 12.0], &small_extras).expect("small preview");

        let fonts = Fonts::new(&WEIGHTS);
        let mut s = spec(&[3]);
        s.modules[0].preview = Some(big);
        s.modules[1].preview = Some(small);
        // Module 2 has no preview (it draws nothing on the HUD).
        s.modules[2].preview = None;

        let mut atlas = GlyphAtlas::new(1024);
        let sample = Text::new(
            &fonts,
            "240 FPS ms",
            &UiScale::new(1600, 900),
            12.0,
            Weight::SEMIBOLD,
            0.0,
        );
        let keys: Vec<_> = sample.line.glyphs.iter().map(|g| g.key()).collect();
        assert!(atlas.add_many(&fonts, &keys));
        let symbol_count = |shapes: &ShapeList| {
            shapes
                .shapes()
                .iter()
                .filter(|sh| sh.image.is_some_and(|i| i.texture == 4))
                .count()
        };

        for factor in [0.9, 1.0, 1.15, 1.3] {
            for (w, h) in [(1600, 900), (1024, 768)] {
                let scale = UiScale::sized(w, h, factor);
                let mut hub = HubScreen::new(scale, &fonts, s.clone());

                // The lanes: every slab shows its symbol, previews or not, and no
                // preview items are asked for.
                let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
                hub.draw(&mut shapes, &mut text, Some(&atlas), Some(3), Some(4));
                assert_eq!(symbol_count(&shapes), 3);
                assert!(hub.icons().is_empty());
                assert_eq!(hub.preview_rect(), None);

                // A module's page: its preview in a well under the bar, over the rows.
                for m in [0, 1] {
                    hub.open_module(Some(m), &fonts);
                    let well = hub
                        .preview_rect()
                        .expect("a page with a preview has its well");
                    let rows = hub.module_rows().unwrap().frame().unwrap();
                    assert!(inside(hub.window, well));
                    assert!(
                        well.y >= hub.back.y + hub.back.h,
                        "{well:?} under {:?}",
                        hub.back
                    );
                    assert!(well.y + well.h <= rows.y, "{well:?} over {rows:?}");
                    assert!(rows.h >= PREVIEW_MIN_ROWS);
                    let inner = well.outset(-PREVIEW_PAD);
                    let preview = hub.spec.modules[m].preview.as_ref().unwrap();
                    let (ox, oy, k) = HubScreen::preview_fit(inner, preview.size);
                    assert!(k <= PREVIEW_MAX_SCALE + 1e-6);
                    let fitted = Rect {
                        x: ox,
                        y: oy,
                        w: preview.size[0] * k,
                        h: preview.size[1] * k,
                    };
                    assert!(
                        fitted.x >= inner.x - 1e-3
                            && fitted.y >= inner.y - 1e-3
                            && fitted.x + fitted.w <= inner.x + inner.w + 1e-3
                            && fitted.y + fitted.h <= inner.y + inner.h + 1e-3,
                        "fitted {fitted:?} overflows inner {inner:?}"
                    );
                    assert_eq!(hub.detail_preview.len(), preview.texts.len());
                    let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
                    hub.draw(&mut shapes, &mut text, Some(&atlas), Some(3), Some(4));
                    assert_eq!(symbol_count(&shapes), 0);
                    assert!(!text.quads().is_empty());
                    // Its item is drawn inside the well and clipped to it.
                    let icons = hub.icons();
                    if m == 0 {
                        assert_eq!(icons.len(), 1);
                        assert_eq!(icons[0].item, 7);
                        assert!(inside(inner, icons[0].rect));
                        assert_eq!(icons[0].clip, inner);
                    } else {
                        assert!(icons.is_empty());
                    }
                }

                // A module without one: no well, its rows right under the bar.
                hub.open_module(Some(2), &fonts);
                assert_eq!(hub.preview_rect(), None);
                assert_eq!(hub.module_rows().unwrap().frame(), Some(hub.module_frame));
                assert!(hub.icons().is_empty());

                // Back on the lanes: symbols again.
                hub.open_module(None, &fonts);
                assert_eq!(hub.preview_rect(), None);
            }
        }

        // A window too short to keep the rows' room under a well shows none.
        let scale = UiScale::sized(1024, 300, 1.3);
        let mut hub = HubScreen::new(scale, &fonts, s.clone());
        hub.open_module(Some(0), &fonts);
        assert_eq!(hub.preview_rect(), None);
        assert_eq!(hub.module_rows().unwrap().frame(), Some(hub.module_frame));

        // Growing the window brings it back, the rows moving under it.
        hub.layout(UiScale::sized(1600, 900, 1.0), &fonts);
        let well = hub.preview_rect().expect("room again");
        assert!(well.y + well.h <= hub.module_rows().unwrap().frame().unwrap().y);
    }

    #[test]
    fn dragging_a_lane_scrolls_clamps_and_suppresses_click() {
        let (mut hub, fonts) = hub(&[9, 2]);
        let max = hub.lane_max(0);
        assert!(max > PITCH);
        assert_eq!(hub.lane_max(1), 0.0);

        // Small pointer jitter below threshold does NOT drag; normal slab click still opens.
        let r0 = hub.slab_rect(0);
        let (x0, y0) = (r0.x + 20.0, r0.y + 40.0);
        hub.pointer(Some((x0, y0)));
        hub.mouse_down(x0, y0);
        hub.pointer(Some((x0 - (LANE_DRAG_THRESHOLD - 2.0), y0)));
        assert!(!hub.dragging());
        assert_eq!(
            hub.mouse_up(x0 - (LANE_DRAG_THRESHOLD - 2.0), y0, &fonts),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open(), Some(0));
        hub.open_module(None, &fonts);

        // Normal switch click with sub-threshold jitter still toggles the module.
        let sw = hub.switch_rect(1);
        let (sx, sy) = (sw.x + 0.5 * sw.w, sw.y + 0.5 * sw.h);
        hub.pointer(Some((sx, sy)));
        hub.mouse_down(sx, sy);
        hub.pointer(Some((sx + 2.0, sy)));
        assert_eq!(
            hub.mouse_up(sx + 2.0, sy, &fonts),
            Some(HubEvent::Enabled {
                module: 1,
                on: true
            })
        );

        // Horizontal drag past threshold scrolls the lane 1:1 and suppresses click on release.
        let start_x = r0.x + 120.0;
        let start_y = r0.y + 60.0;
        hub.pointer(Some((start_x, start_y)));
        hub.mouse_down(start_x, start_y);
        // Drag left by 260 units -> scroll advances by 260.
        hub.pointer(Some((start_x - 260.0, start_y)));
        assert!(hub.dragging());
        assert!((hub.lane_scroll(0) - 260.0).abs() < 1e-3);
        // While dragging, update() does not snap the lane away from the pointer.
        hub.update(0.5);
        assert!((hub.lane_scroll(0) - 260.0).abs() < 1e-3);
        // Drag far past the end -> clamped to max.
        hub.pointer(Some((start_x - 5000.0, start_y)));
        assert_eq!(hub.lane_scroll(0), max);
        // Drag back to 240 units and release -> click suppressed (no module opened!).
        hub.pointer(Some((start_x - 240.0, start_y)));
        assert_eq!(hub.mouse_up(start_x - 240.0, start_y, &fonts), None);
        assert!(!hub.dragging());
        assert_eq!(hub.open(), None);
        // Settling after release snaps to the nearest slab edge (1 * PITCH = 218.0).
        hub.update(10.0);
        assert!((hub.lane_scroll(0) - PITCH).abs() < 1e-3);

        // Dragging past 0 clamps at 0.0; Reduce Motion snaps immediately on mouse_up.
        hub.set_reduce_motion(true);
        let r_mid = hub.slab_rect(2);
        hub.pointer(Some((r_mid.x + 20.0, r_mid.y + 40.0)));
        hub.mouse_down(r_mid.x + 20.0, r_mid.y + 40.0);
        hub.pointer(Some((r_mid.x + 500.0, r_mid.y + 40.0)));
        assert_eq!(hub.lane_scroll(0), 0.0);
        hub.pointer(Some((r_mid.x - 10.0, r_mid.y + 40.0)));
        // Dragged slightly from PITCH -> PITCH + 30 -> snaps immediately back to PITCH on release.
        assert_eq!(hub.mouse_up(r_mid.x - 10.0, r_mid.y + 40.0, &fonts), None);
        assert!((hub.lane_scroll(0) - PITCH).abs() < 1e-3);

        // Non-scrollable lane (lane 1, only 2 slabs) does not start a drag.
        let r_short = hub.slab_rect(9);
        hub.pointer(Some((r_short.x + 20.0, r_short.y + 40.0)));
        hub.mouse_down(r_short.x + 20.0, r_short.y + 40.0);
        hub.pointer(Some((r_short.x - 80.0, r_short.y + 40.0)));
        assert!(!hub.dragging());
        assert_eq!(hub.lane_scroll(1), 0.0);
        hub.mouse_up(r_short.x - 80.0, r_short.y + 40.0, &fonts);
    }

    #[test]
    fn tab_and_shift_tab_reach_header_from_module_profile_and_settings_rows() {
        let (mut hub, fonts) = hub(&[2]);
        let tab = |hub: &mut HubScreen, next: bool| {
            hub.key(
                if next { HubKey::Next } else { HubKey::Previous },
                true,
                &fonts,
            )
        };

        // 1. Module settings page: 3 rows (Show = 0, Background = 1, Reset = 2).
        hub.open_module(Some(0), &fonts);
        // Tab focuses row 0 (Show), then row 1 (Background), then row 2 (Reset).
        tab(&mut hub, true);
        assert_eq!(hub.module_rows().unwrap().focused(), Some(0));
        assert_eq!(hub.states.focused(), None);
        tab(&mut hub, true);
        assert_eq!(hub.module_rows().unwrap().focused(), Some(1));
        tab(&mut hub, true);
        assert_eq!(hub.module_rows().unwrap().focused(), Some(2));
        // Tab past the last row reaches header tab 0 (Modules), then traverses header -> BACK -> row 0.
        let expected_chrome = [0, 1, 2, SEARCH, EDIT, DONE, BACK];
        for &ctrl in &expected_chrome {
            tab(&mut hub, true);
            assert_eq!(hub.states.focused(), Some(ctrl), "expected chrome {ctrl}");
            assert_eq!(hub.module_rows().unwrap().focused(), None);
        }
        // Tab past BACK returns cleanly to row 0.
        tab(&mut hub, true);
        assert_eq!(hub.module_rows().unwrap().focused(), Some(0));
        assert_eq!(hub.states.focused(), None);

        // Shift+Tab from row 0 reaches BACK, then traverses header backwards -> last row (2).
        for &ctrl in expected_chrome.iter().rev() {
            tab(&mut hub, false);
            assert_eq!(hub.states.focused(), Some(ctrl), "reverse chrome {ctrl}");
            assert_eq!(hub.module_rows().unwrap().focused(), None);
        }
        tab(&mut hub, false);
        assert_eq!(hub.module_rows().unwrap().focused(), Some(2));
        assert_eq!(hub.states.focused(), None);

        // Activating a focused header control (BACK) returns to the lanes!
        tab(&mut hub, false); // row 1
        tab(&mut hub, false); // row 0
        tab(&mut hub, false); // BACK
        assert_eq!(hub.states.focused(), Some(BACK));
        hub.key(HubKey::Activate, true, &fonts);
        assert_eq!(
            hub.key(HubKey::Activate, false, &fonts),
            Some(HubEvent::Turned)
        );
        assert_eq!(hub.open(), None);

        // With Edit HUD disabled (e.g. Title screen), Tab skips EDIT.
        hub.set_edit_hud(false);
        hub.open_module(Some(0), &fonts);
        tab(&mut hub, true); // row 0
        tab(&mut hub, true); // row 1
        tab(&mut hub, true); // row 2
        let mut visited = Vec::new();
        for _ in 0..6 {
            tab(&mut hub, true);
            visited.push(hub.states.focused().unwrap());
        }
        assert_eq!(visited, [0, 1, 2, SEARCH, DONE, BACK]);
        hub.set_edit_hud(true);

        // 2. Profile page: Tab past last row reaches header and cycles through BACK -> row 0.
        hub.open_profile(Some(1), &fonts);
        let last_profile_row = hub.detail.as_ref().unwrap().edge_row(false).unwrap();
        hub.detail.as_mut().unwrap().focus(Some(last_profile_row));
        tab(&mut hub, true);
        assert_eq!(hub.states.focused(), Some(0));
        assert_eq!(hub.detail.as_ref().unwrap().focused(), None);
        // Header on Profiles tab has no SEARCH: [0, 1, 2, EDIT, DONE, BACK].
        for &ctrl in &[1, 2, EDIT, DONE, BACK] {
            tab(&mut hub, true);
            assert_eq!(hub.states.focused(), Some(ctrl));
        }
        tab(&mut hub, true);
        assert_eq!(hub.detail.as_ref().unwrap().focused(), Some(0));
        assert_eq!(hub.states.focused(), None);

        // 3. Settings tab: Tab past last row reaches header -> DONE -> row 0 (no BACK).
        hub.show_tab(HubTab::Settings);
        tab(&mut hub, true); // row 0 (only row in test spec)
        assert_eq!(hub.settings().focused(), Some(0));
        for &ctrl in &[0, 1, 2, EDIT, DONE] {
            tab(&mut hub, true);
            assert_eq!(hub.states.focused(), Some(ctrl));
            assert_eq!(hub.settings().focused(), None);
        }
        // Activating DONE from keyboard closes the window.
        hub.key(HubKey::Activate, true, &fonts);
        assert_eq!(
            hub.key(HubKey::Activate, false, &fonts),
            Some(HubEvent::Done)
        );
        // Tab wraps back to row 0.
        tab(&mut hub, true);
        assert_eq!(hub.settings().focused(), Some(0));
    }

    #[test]
    fn set_module_notes_updates_slabs_and_open_page_without_resetting_state() {
        let (mut hub, fonts) = hub(&[9, 1, 1, 1, 1]);
        hub.turn_lane(0, 1.0);
        hub.scroll_target = 36.0;
        hub.update(10.0);
        let (lane_before, scroll_before) = (hub.lane_scroll(0), hub.scroll);
        hub.set_query("module 0", &fonts);
        assert_eq!(hub.query(), "module 0");

        let mut notes = vec![None; hub.spec.modules.len()];
        notes[0] = Some("Not allowed on this server".into());
        hub.set_module_notes(&notes, &fonts);
        assert_eq!(hub.module_note(0), Some("Not allowed on this server"));
        assert_eq!(hub.query(), "module 0");
        assert_eq!(hub.tab(), HubTab::Modules);
        // Clear search and verify browse scroll/lane positions survived intact.
        hub.set_query("", &fonts);
        assert_eq!(
            (hub.lane_scroll(0), hub.scroll),
            (lane_before, scroll_before)
        );

        // On an open module's settings page, note banner updates without losing row focus.
        hub.open_module(Some(0), &fonts);
        hub.detail.as_mut().unwrap().focus(Some(1));
        assert_eq!(hub.detail_note(), Some("Not allowed on this server"));
        notes[0] = None;
        hub.set_module_notes(&notes, &fonts);
        assert_eq!(hub.open(), Some(0));
        assert_eq!(hub.detail_note(), None);
        assert_eq!(hub.module_rows().unwrap().focused(), Some(1));
    }

    #[test]
    fn hub_cards_hide_setting_count_and_pages_use_options_grid_controls_and_typing() {
        let (mut hub, fonts) = hub(&[2]);
        // Main page cards no longer show an "x settings" hint line at rest.
        assert_eq!(hub.slabs[0].hint.line.width, 0.0);
        assert!(hub.settings().grid());
        // Module settings page uses the Options grid look and typing-in descriptions.
        hub.open_module(Some(0), &fonts);
        hub.update(1.0);
        let rows = hub.module_rows().unwrap();
        assert!(rows.grid());
        let r0 = rows.row_rect(0);
        hub.pointer(Some((r0.x + 20.0, r0.y + 0.5 * r0.h)));
        hub.update(0.03);
        assert_eq!(hub.module_rows().unwrap().open_state(0).0, 0.0);
        let mut partway = false;
        for _ in 0..40 {
            hub.update(0.005);
            let (_, typed, total) = hub.module_rows().unwrap().open_state(0);
            partway |= typed > 0.0 && typed < total as f32;
        }
        assert!(partway);
        assert_eq!(hub.module_rows().unwrap().open_state(0).0, 1.0);
    }
}
