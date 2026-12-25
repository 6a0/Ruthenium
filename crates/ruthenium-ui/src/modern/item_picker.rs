//! The item picker: a card over Ruthenium Options' rows, for a profile's icon.
//!
//! Its title, a search field under it, a grid of every item the game has (nine
//! across, scrolled by the wheel), the name of the item under the pointer or the
//! focus, and at the bottom Held Item (the item in the main hand, when there is one),
//! None and Done. Typing searches the items' names and ids, whatever has the focus;
//! a click on an item picks it and closes the card. Escape, Done or a click outside
//! close it with nothing changed.
//!
//! The arrows move over the grid (Up from its top row to the search field, Down from
//! its bottom row to the buttons), Enter picks the item with the focus; Tab goes
//! through the search field, the grid and the buttons.
//!
//! The items themselves are not drawn here: [`ItemPicker::icons`] says where each one
//! goes, for the renderer's item models.

use std::sync::Arc;

use super::hub::{HubKey, draw_slab_button};
use super::settings::SEGMENT_ON;
use super::{
    ButtonStates, FAINT, Rect, SOFT, ShapeList, Text, UiScale, WHITE_TEXT, draw_focus_ring, mix,
    px_rect,
};
use crate::Clip;
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

/// An item the picker offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerItem {
    /// Its id in the game's item registry.
    pub id: i32,
    /// Its id's path (`diamond_sword`), searched with its name.
    pub key: String,
    /// Its name in words, in the player's language.
    pub name: String,
}

/// An item to draw over the window: the item, the square it fills and the rectangle
/// it is cut to (UI units).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HubIcon {
    pub item: i32,
    pub rect: Rect,
    pub clip: Rect,
}

/// What the player did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemPickerEvent {
    /// This item (or none) is the icon now; the card is to close.
    Picked(Option<i32>),
    /// Done, Escape or a click outside: nothing changed.
    Close,
}

/// A part of the card, in the order Tab goes through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemPart {
    Search,
    Grid,
    Held,
    Clear,
    Done,
}

const PANEL_W: f32 = 560.0;
const PANEL_RADIUS: f32 = 20.0;
const PAD: f32 = 24.0;
const TITLE_H: f32 = 40.0;
const FIELD_H: f32 = 38.0;
const FIELD_PAD: f32 = 14.0;
const GAP: f32 = 14.0;
const COLUMNS: usize = 9;
const ROWS: usize = 5;
const CELL: f32 = 54.0;
const CELL_GAP: f32 = 4.0;
/// The item in a cell, and the cell's corners.
const ITEM: f32 = 32.0;
const CELL_RADIUS: f32 = 8.0;
const NAME_H: f32 = 30.0;
const BUTTON_H: f32 = 38.0;
const HELD_W: f32 = 120.0;
const CLEAR_W: f32 = 84.0;
const DONE_W: f32 = 96.0;
const SCROLL_TAU: f32 = 0.07;
const FADE: f32 = 22.0;
const CARET_W: f32 = 2.0;
/// The longest search.
const QUERY_MAX: usize = 40;

const PANEL_TINT: [f32; 4] = [0.05, 0.06, 0.12, 0.62];
const FIELD_TINT: [f32; 4] = [0.6, 0.66, 0.85, 0.10];
const FIELD_LIT: [f32; 4] = [0.7, 0.76, 0.95, 0.16];
const CELL_TINT: [f32; 4] = [0.85, 0.88, 1.0, 0.04];
const CELL_HOVER: [f32; 4] = [0.90, 0.93, 1.0, 0.14];
const CHOSEN: [f32; 4] = [1.0, 1.0, 1.0, 0.85];

/// The buttons, as the card's [`ButtonStates`] counts them.
const HELD: usize = 0;
const CLEAR: usize = 1;
const DONE: usize = 2;

/// What the button went down on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Cell(usize),
    Button(usize),
    Search,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct ItemPicker {
    scale: UiScale,
    area: Rect,
    panel: Rect,
    items: Arc<Vec<PickerItem>>,
    /// The items the search finds, by their places in `items`.
    shown: Vec<usize>,
    query: String,
    /// The item that is the icon now, and the one in the main hand.
    chosen: Option<i32>,
    held: Option<i32>,
    title: Text,
    hint: Text,
    query_text: Text,
    nothing: Text,
    labels: [Text; 3],
    /// The name under the grid, and the item it is of.
    name: Option<(usize, Text)>,
    /// The texts are to be shaped again (the search changed).
    stale: bool,
    focus: ItemPart,
    focus_visible: bool,
    /// The cell (among `shown`) the arrows are on.
    at: usize,
    hover: Option<usize>,
    pressed: Option<Hit>,
    buttons: ButtonStates,
    scroll: f32,
    scroll_target: f32,
    still: bool,
}

impl ItemPicker {
    /// A card titled `title` over `items`, with `chosen` picked now and `held` in the
    /// main hand, centred in `area` (UI units).
    pub fn new(
        scale: UiScale,
        fonts: &Fonts,
        title: &str,
        items: Arc<Vec<PickerItem>>,
        chosen: Option<i32>,
        held: Option<i32>,
        area: Rect,
    ) -> ItemPicker {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let mut picker = ItemPicker {
            scale,
            area,
            panel: area,
            shown: (0..items.len()).collect(),
            items,
            query: String::new(),
            chosen,
            held,
            title: blank(),
            hint: blank(),
            query_text: blank(),
            nothing: blank(),
            labels: [blank(), blank(), blank()],
            name: None,
            stale: false,
            focus: ItemPart::Search,
            focus_visible: false,
            at: 0,
            hover: None,
            pressed: None,
            buttons: ButtonStates::new(3),
            scroll: 0.0,
            scroll_target: 0.0,
            still: false,
        };
        picker.buttons.set_enabled(HELD, held.is_some());
        picker.layout(scale, fonts, area, title);
        // The grid opens on the item that is the icon now.
        if let Some(k) =
            chosen.and_then(|c| picker.shown.iter().position(|&i| picker.items[i].id == c))
        {
            picker.at = k;
            picker.reveal(k);
            picker.scroll = picker.scroll_target;
        }
        picker
    }

    /// Lays it out for `scale` in `area`, keeping the search, the focus and scrolling.
    pub fn layout(&mut self, scale: UiScale, fonts: &Fonts, area: Rect, title: &str) {
        self.scale = scale;
        self.area = area;
        let s = &scale;
        let w = PANEL_W.min(area.w);
        let h = PAD + TITLE_H + FIELD_H + GAP + self.grid_h() + 6.0 + NAME_H + 6.0 + BUTTON_H + PAD;
        self.panel = Rect {
            x: area.x + 0.5 * (area.w - w),
            y: area.y + (0.5 * (area.h - h)).max(0.0),
            w,
            h,
        };
        self.title = Text::new(fonts, title, s, 21.0, Weight::SEMIBOLD, 0.0);
        self.hint = Text::new(fonts, "Search items", s, 15.0, Weight::REGULAR, 0.0);
        self.nothing = Text::new(fonts, "No item has that name", s, 15.0, Weight::MEDIUM, 0.0);
        let label = |t: &str| Text::new(fonts, t, s, 15.0, Weight::SEMIBOLD, 0.01);
        self.labels = [label("Held Item"), label("None"), label("Done")];
        self.stale = true;
        self.prepare(fonts);
        self.clamp_scroll();
    }

    /// Shapes what changed since it was last drawn: the search's words, and the name of
    /// the item under the pointer or the focus.
    pub fn prepare(&mut self, fonts: &Fonts) {
        let s = &self.scale;
        if self.stale {
            self.query_text = Text::new(fonts, &self.query, s, 15.0, Weight::MEDIUM, 0.0);
            self.stale = false;
        }
        let named = self.named();
        if self.name.as_ref().map(|n| n.0) != named {
            self.name = named.map(|i| {
                let item = &self.items[i];
                (
                    i,
                    Text::new(fonts, &item.name, s, 14.5, Weight::MEDIUM, 0.0),
                )
            });
        }
    }

    /// The item whose name shows: under the pointer, else with the focus, else the
    /// icon now.
    fn named(&self) -> Option<usize> {
        if let Some(k) = self.hover {
            return self.shown.get(k).copied();
        }
        if self.focus == ItemPart::Grid {
            return self.shown.get(self.at).copied();
        }
        let chosen = self.chosen?;
        self.items.iter().position(|i| i.id == chosen)
    }

    pub fn panel(&self) -> Rect {
        self.panel
    }

    /// The search as typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The items the search finds, by their ids.
    pub fn found(&self) -> Vec<i32> {
        self.shown.iter().map(|&i| self.items[i].id).collect()
    }

    /// The part with the focus, and whether its ring shows.
    pub fn focus(&self) -> (ItemPart, bool) {
        (self.focus, self.focus_visible)
    }

    pub fn search_rect(&self) -> Rect {
        Rect {
            x: self.panel.x + PAD,
            y: self.panel.y + PAD + TITLE_H,
            w: self.panel.w - 2.0 * PAD,
            h: FIELD_H,
        }
    }

    fn grid_w(&self) -> f32 {
        COLUMNS as f32 * CELL + (COLUMNS - 1) as f32 * CELL_GAP
    }

    fn grid_h(&self) -> f32 {
        ROWS as f32 * CELL + (ROWS - 1) as f32 * CELL_GAP
    }

    /// Where the grid shows.
    pub fn grid_rect(&self) -> Rect {
        let w = self.grid_w();
        Rect {
            x: self.panel.x + 0.5 * (self.panel.w - w),
            y: self.search_rect().y + FIELD_H + GAP,
            w,
            h: self.grid_h(),
        }
    }

    /// Cell `k` of the items found, as it shows now (scrolled).
    pub fn cell_rect(&self, k: usize) -> Rect {
        let g = self.grid_rect();
        let (row, column) = (k / COLUMNS, k % COLUMNS);
        Rect {
            x: g.x + column as f32 * (CELL + CELL_GAP),
            y: g.y + row as f32 * (CELL + CELL_GAP) - self.scroll,
            w: CELL,
            h: CELL,
        }
    }

    fn name_rect(&self) -> Rect {
        let g = self.grid_rect();
        Rect {
            x: g.x,
            y: g.y + g.h + 6.0,
            w: g.w,
            h: NAME_H,
        }
    }

    pub fn button_rect(&self, b: usize) -> Rect {
        let y = self.panel.y + self.panel.h - PAD - BUTTON_H;
        let left = self.panel.x + PAD;
        let right = self.panel.x + self.panel.w - PAD;
        let (x, w) = match b {
            HELD => (left, HELD_W),
            CLEAR if self.held.is_some() => (left + HELD_W + 10.0, CLEAR_W),
            CLEAR => (left, CLEAR_W),
            _ => (right - DONE_W, DONE_W),
        };
        Rect {
            x,
            y,
            w,
            h: BUTTON_H,
        }
    }

    fn rows(&self) -> usize {
        self.shown.len().div_ceil(COLUMNS)
    }

    fn max_scroll(&self) -> f32 {
        let rows = self.rows() as f32;
        (rows * (CELL + CELL_GAP) - CELL_GAP - self.grid_h()).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_target = self.scroll_target.clamp(0.0, self.max_scroll());
    }

    /// Scrolls so that cell `k` shows whole.
    fn reveal(&mut self, k: usize) {
        let top = (k / COLUMNS) as f32 * (CELL + CELL_GAP);
        if top < self.scroll_target {
            self.scroll_target = top;
        } else if top + CELL > self.scroll_target + self.grid_h() {
            self.scroll_target = top + CELL - self.grid_h();
        }
        self.clamp_scroll();
    }

    /// The cell at `(x, y)`, among those found.
    fn cell_at(&self, x: f32, y: f32) -> Option<usize> {
        let g = self.grid_rect();
        if !g.contains(x, y) {
            return None;
        }
        let (dx, dy) = (x - g.x, y - g.y + self.scroll);
        let (column, row) = (
            (dx / (CELL + CELL_GAP)) as usize,
            (dy / (CELL + CELL_GAP)) as usize,
        );
        let inside = dx - column as f32 * (CELL + CELL_GAP) < CELL
            && dy - row as f32 * (CELL + CELL_GAP) < CELL;
        let k = row * COLUMNS + column;
        (column < COLUMNS && inside && k < self.shown.len()).then_some(k)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.search_rect().contains(x, y) {
            return Some(Hit::Search);
        }
        if let Some(k) = self.cell_at(x, y) {
            return Some(Hit::Cell(k));
        }
        (0..3)
            .find(|&b| self.buttons.enabled(b) && self.button_rect(b).contains(x, y))
            .map(Hit::Button)
    }

    /// The search changed: what it finds, from the first.
    fn search(&mut self) {
        let words: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.shown = (0..self.items.len())
            .filter(|&i| {
                let item = &self.items[i];
                let name = item.name.to_lowercase();
                words
                    .iter()
                    .all(|w| name.contains(w.as_str()) || item.key.contains(w.as_str()))
            })
            .collect();
        self.at = 0;
        self.hover = None;
        self.scroll_target = 0.0;
        self.scroll = 0.0;
        self.stale = true;
    }

    /// The focus to `part`, its ring showing or not.
    pub fn set_focus(&mut self, part: ItemPart, visible: bool) {
        self.focus = part;
        self.focus_visible = visible;
        let button = match part {
            ItemPart::Held => Some(HELD),
            ItemPart::Clear => Some(CLEAR),
            ItemPart::Done => Some(DONE),
            _ => None,
        };
        self.buttons.set_focus(button, visible);
        if part == ItemPart::Grid {
            self.at = self.at.min(self.shown.len().saturating_sub(1));
            self.reveal(self.at);
        }
    }

    /// Typed text: into the search.
    pub fn text(&mut self, text: &str) {
        let kept: String = text.chars().filter(|c| !c.is_control()).collect();
        if kept.is_empty() || self.query.chars().count() >= QUERY_MAX {
            return;
        }
        let room = QUERY_MAX - self.query.chars().count();
        self.query.extend(kept.chars().take(room));
        if self.focus != ItemPart::Search {
            self.set_focus(ItemPart::Search, self.focus_visible);
        }
        self.search();
    }

    /// The pointer moved to `(x, y)`, or left.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) {
        let hit = at.and_then(|(x, y)| self.hit(x, y));
        self.hover = match hit {
            Some(Hit::Cell(k)) => Some(k),
            _ => None,
        };
        self.buttons.hover(match hit {
            Some(Hit::Button(b)) => Some(b),
            _ => None,
        });
    }

    /// The left button went down at `(x, y)`: outside the card it closes.
    pub fn mouse_down(&mut self, x: f32, y: f32) -> Option<ItemPickerEvent> {
        if !self.panel.contains(x, y) {
            return Some(ItemPickerEvent::Close);
        }
        let hit = self.hit(x, y);
        self.pressed = hit;
        match hit {
            Some(Hit::Search) => self.set_focus(ItemPart::Search, false),
            Some(Hit::Button(b)) => self.buttons.mouse_down(Some(b)),
            Some(Hit::Cell(k)) => {
                self.at = k;
                self.set_focus(ItemPart::Grid, false);
            }
            None => {}
        }
        None
    }

    /// The left button went up at `(x, y)`: an item it went down on is picked.
    pub fn mouse_up(&mut self, x: f32, y: f32) -> Option<ItemPickerEvent> {
        let pressed = self.pressed.take();
        let hit = self.hit(x, y);
        let button = self.buttons.mouse_up(match hit {
            Some(Hit::Button(b)) => Some(b),
            _ => None,
        });
        if pressed != hit {
            return None;
        }
        match pressed? {
            Hit::Cell(k) => Some(ItemPickerEvent::Picked(Some(self.items[self.shown[k]].id))),
            Hit::Button(_) => self.press(button?),
            Hit::Search => None,
        }
    }

    /// Button `b` was pressed.
    fn press(&self, b: usize) -> Option<ItemPickerEvent> {
        match b {
            HELD => self.held.map(|h| ItemPickerEvent::Picked(Some(h))),
            CLEAR => Some(ItemPickerEvent::Picked(None)),
            _ => Some(ItemPickerEvent::Close),
        }
    }

    /// The wheel turned `notches` (positive: up).
    pub fn wheel(&mut self, notches: f32) {
        self.scroll_target -= notches * (CELL + CELL_GAP);
        self.clamp_scroll();
    }

    /// The parts Tab goes through.
    fn parts(&self) -> Vec<ItemPart> {
        let mut parts = vec![ItemPart::Search];
        if !self.shown.is_empty() {
            parts.push(ItemPart::Grid);
        }
        if self.held.is_some() {
            parts.push(ItemPart::Held);
        }
        parts.extend([ItemPart::Clear, ItemPart::Done]);
        parts
    }

    /// A key went down (`down`) or up: `HubKey::Back` is Escape, `HubKey::Erase` Backspace.
    pub fn key(&mut self, key: HubKey, down: bool) -> Option<ItemPickerEvent> {
        if !down {
            return None;
        }
        let parts = self.parts();
        let place = parts.iter().position(|&p| p == self.focus).unwrap_or(0);
        let n = parts.len();
        match key {
            HubKey::Back => return Some(ItemPickerEvent::Close),
            HubKey::Next => self.set_focus(parts[(place + 1) % n], true),
            HubKey::Previous => self.set_focus(parts[(place + n - 1) % n], true),
            HubKey::Erase => {
                if self.query.pop().is_some() {
                    self.set_focus(ItemPart::Search, self.focus_visible);
                    self.search();
                }
            }
            HubKey::Activate => {
                self.focus_visible = true;
                return match self.focus {
                    ItemPart::Grid => {
                        let i = *self.shown.get(self.at)?;
                        Some(ItemPickerEvent::Picked(Some(self.items[i].id)))
                    }
                    // (Enter in the search: the first item it finds, once there is a word.)
                    ItemPart::Search if self.query.trim().is_empty() => None,
                    ItemPart::Search => {
                        let i = *self.shown.first()?;
                        Some(ItemPickerEvent::Picked(Some(self.items[i].id)))
                    }
                    ItemPart::Held => self.press(HELD),
                    ItemPart::Clear => self.press(CLEAR),
                    ItemPart::Done => self.press(DONE),
                };
            }
            HubKey::Left | HubKey::Right | HubKey::Up | HubKey::Down => self.arrow(key),
            _ => {}
        }
        None
    }

    fn arrow(&mut self, key: HubKey) {
        let n = self.shown.len();
        let buttons: Vec<ItemPart> = [ItemPart::Held, ItemPart::Clear, ItemPart::Done]
            .into_iter()
            .filter(|&p| p != ItemPart::Held || self.held.is_some())
            .collect();
        match (self.focus, key) {
            (ItemPart::Search, HubKey::Down) if n > 0 => self.set_focus(ItemPart::Grid, true),
            (ItemPart::Search, HubKey::Down) => self.set_focus(buttons[0], true),
            (ItemPart::Grid, _) => {
                let at = self.at as isize;
                let to = match key {
                    HubKey::Left => at - 1,
                    HubKey::Right => at + 1,
                    HubKey::Up => at - COLUMNS as isize,
                    _ => at + COLUMNS as isize,
                };
                if to < 0 {
                    if key == HubKey::Up {
                        self.set_focus(ItemPart::Search, true);
                    }
                } else if (to as usize) < n {
                    self.at = to as usize;
                    self.set_focus(ItemPart::Grid, true);
                } else if key == HubKey::Down {
                    self.set_focus(buttons[0], true);
                }
            }
            (part, HubKey::Left | HubKey::Right) if buttons.contains(&part) => {
                let k = buttons.iter().position(|&p| p == part).unwrap_or(0) as isize;
                let by = if key == HubKey::Left { -1 } else { 1 };
                let to = (k + by).clamp(0, buttons.len() as isize - 1) as usize;
                self.set_focus(buttons[to], true);
            }
            (part, HubKey::Up) if buttons.contains(&part) => {
                let to = if n > 0 {
                    ItemPart::Grid
                } else {
                    ItemPart::Search
                };
                self.set_focus(to, true);
            }
            _ => {}
        }
    }

    /// Drops a press (the window lost the focus).
    pub fn cancel(&mut self) {
        self.pressed = None;
        self.buttons.cancel();
    }

    pub fn set_reduce_motion(&mut self, on: bool) {
        self.still = on;
        self.buttons.set_reduce_motion(on);
    }

    pub fn update(&mut self, dt: f32) {
        let k = 1.0 - (-dt.max(0.0) / SCROLL_TAU).exp();
        self.scroll += (self.scroll_target - self.scroll) * k;
        if self.still || (self.scroll - self.scroll_target).abs() < 0.05 {
            self.scroll = self.scroll_target;
        }
        self.buttons.update(dt);
    }

    /// The clip of the grid: it fades at the top and bottom while there is more.
    fn grid_clip(&self) -> Clip {
        let s = &self.scale;
        let mut rect = px_rect(s, self.grid_rect());
        // (Room for the focus ring at the sides.)
        rect[0] -= 6.0 * s.px;
        rect[2] += 6.0 * s.px;
        Clip {
            rect,
            fade_top: self.scroll.min(FADE) * s.px,
            fade_bottom: (self.max_scroll() - self.scroll).clamp(0.0, FADE) * s.px,
            ..Clip::NONE
        }
    }

    /// The cells that show, by their places among the items found.
    fn visible(&self) -> std::ops::Range<usize> {
        let pitch = CELL + CELL_GAP;
        let first = (self.scroll / pitch).floor().max(0.0) as usize;
        let last = ((self.scroll + self.grid_h()) / pitch).ceil() as usize + 1;
        (first * COLUMNS).min(self.shown.len())..(last * COLUMNS).min(self.shown.len())
    }

    /// Where the items of the cells that show are drawn.
    pub fn icons(&self, out: &mut Vec<HubIcon>) {
        let clip = self.grid_rect();
        for k in self.visible() {
            let c = self.cell_rect(k);
            out.push(HubIcon {
                item: self.items[self.shown[k]].id,
                rect: Rect {
                    x: c.x + 0.5 * (CELL - ITEM),
                    y: c.y + 0.5 * (CELL - ITEM),
                    w: ITEM,
                    h: ITEM,
                },
                clip,
            });
        }
    }

    /// Adds the card's shapes and text.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        shapes.glass_rect(s, self.panel, PANEL_RADIUS, PANEL_TINT, 0.7);
        let field = self.search_rect();
        let searching = self.focus == ItemPart::Search;
        shapes.rounded(
            s,
            field,
            10.0,
            if searching { FIELD_LIT } else { FIELD_TINT },
        );
        if searching && self.focus_visible {
            draw_focus_ring(shapes, s, field, 10.0, 1.0);
        }
        // The cells: the chosen one ringed, the focused one's ring over it.
        let clip = self.grid_clip();
        shapes.set_clip(clip);
        for k in self.visible() {
            let r = self.cell_rect(k);
            let id = self.items[self.shown[k]].id;
            let lit = if self.hover == Some(k) { 1.0 } else { 0.0 };
            shapes.rounded(s, r, CELL_RADIUS, mix(CELL_TINT, CELL_HOVER, lit));
            if self.chosen == Some(id) {
                shapes.rounded(s, r, CELL_RADIUS, SEGMENT_ON);
                shapes.ring(s, r, CELL_RADIUS, 1.5, CHOSEN);
            }
            if self.focus == ItemPart::Grid && self.focus_visible && self.at == k {
                draw_focus_ring(shapes, s, r, CELL_RADIUS, 1.0);
            }
        }
        shapes.set_clip(Clip::NONE);
        for b in [HELD, CLEAR, DONE] {
            if b == HELD && self.held.is_none() {
                continue;
            }
            let (look, enabled) = (self.buttons.look(b), self.buttons.enabled(b));
            draw_slab_button(
                shapes,
                text,
                atlas,
                s,
                self.button_rect(b),
                &self.labels[b],
                look,
                enabled,
            );
        }
        let Some(atlas) = atlas else { return };
        let title = Rect {
            x: self.panel.x + PAD,
            y: self.panel.y + PAD,
            w: self.panel.w - 2.0 * PAD,
            h: TITLE_H - 10.0,
        };
        self.title.left_in(text, atlas, s, title, WHITE_TEXT);
        let words = Rect {
            x: field.x + FIELD_PAD,
            w: field.w - 2.0 * FIELD_PAD,
            ..field
        };
        if self.query.is_empty() {
            self.hint.left_in(text, atlas, s, words, FAINT);
        } else {
            self.query_text.left_in(text, atlas, s, words, WHITE_TEXT);
        }
        if searching {
            let caret = Rect {
                x: words.x + self.query_text.width(s).min(words.w) + 1.0,
                y: field.y + 9.0,
                w: CARET_W,
                h: field.h - 18.0,
            };
            shapes.rounded(s, caret, 1.0, SOFT);
        }
        if self.shown.is_empty() {
            self.nothing
                .centred(text, atlas, s, self.grid_rect(), FAINT);
        }
        if let Some((_, name)) = &self.name {
            name.left_in(text, atlas, s, self.name_rect(), SOFT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Arc<Vec<PickerItem>> {
        let names = [
            ("stone", "Stone"),
            ("diamond_sword", "Diamond Sword"),
            ("diamond", "Diamond"),
            ("golden_apple", "Golden Apple"),
            ("totem_of_undying", "Totem of Undying"),
        ];
        let mut all: Vec<PickerItem> = names
            .iter()
            .enumerate()
            .map(|(i, (key, name))| PickerItem {
                id: i as i32 + 1,
                key: (*key).into(),
                name: (*name).into(),
            })
            .collect();
        for k in 0..60 {
            all.push(PickerItem {
                id: 100 + k,
                key: format!("filler_{k}"),
                name: format!("Filler {k}"),
            });
        }
        Arc::new(all)
    }

    fn picker(chosen: Option<i32>, held: Option<i32>) -> (ItemPicker, Fonts) {
        let fonts = Fonts::new(&super::super::WEIGHTS);
        let scale = UiScale::new(1920, 1080);
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: scale.width,
            h: scale.height,
        };
        let p = ItemPicker::new(scale, &fonts, "Icon", items(), chosen, held, area);
        (p, fonts)
    }

    fn centre(r: Rect) -> (f32, f32) {
        (r.x + 0.5 * r.w, r.y + 0.5 * r.h)
    }

    #[test]
    fn typing_searches_names_and_ids_and_a_click_picks() {
        let (mut p, _fonts) = picker(None, None);
        assert_eq!(p.found().len(), 65);
        p.text("diam");
        assert_eq!(p.found(), [2, 3]);
        // Words in any order; the id's path counts too.
        p.text(" SWORD");
        assert_eq!(p.found(), [2]);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        assert_eq!(p.query(), "diam");
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.key(HubKey::Erase, true);
        p.text("of_und");
        assert_eq!(p.found(), [5]);
        let (x, y) = centre(p.cell_rect(0));
        assert_eq!(p.mouse_down(x, y), None);
        assert_eq!(p.mouse_up(x, y), Some(ItemPickerEvent::Picked(Some(5))));
        // Enter in the search: the first found.
        p.key(HubKey::Erase, true);
        p.text("x");
        p.text("qqqq");
        assert!(p.found().is_empty());
        p.set_focus(ItemPart::Search, true);
        assert_eq!(p.key(HubKey::Activate, true), None);
    }

    #[test]
    fn the_grid_scrolls_to_what_the_arrows_reach_and_the_buttons_pick_or_close() {
        let (mut p, _fonts) = picker(Some(3), Some(4));
        let mut icons = Vec::new();
        p.icons(&mut icons);
        // Five rows and the start of a sixth show, of eight.
        assert!(
            icons.len() >= COLUMNS * ROWS && icons.len() <= COLUMNS * (ROWS + 1),
            "{}",
            icons.len()
        );
        assert!(icons.iter().all(|i| i.rect.w == ITEM));
        p.set_focus(ItemPart::Grid, true);
        assert_eq!(p.at, 2, "the grid opens on the icon chosen");
        for _ in 0..6 {
            p.key(HubKey::Down, true);
        }
        assert_eq!(p.at, 2 + 6 * COLUMNS);
        p.update(10.0);
        let r = p.cell_rect(p.at);
        let g = p.grid_rect();
        assert!(
            r.y >= g.y - 0.01 && r.y + r.h <= g.y + g.h + 0.01,
            "{r:?} {g:?}"
        );
        assert_eq!(
            p.key(HubKey::Activate, true),
            Some(ItemPickerEvent::Picked(Some(151)))
        );
        // Down from the last row: the buttons; Held Item gives the hand's.
        p.key(HubKey::Down, true);
        assert_eq!(p.focus(), (ItemPart::Held, true));
        assert_eq!(
            p.key(HubKey::Activate, true),
            Some(ItemPickerEvent::Picked(Some(4)))
        );
        p.key(HubKey::Right, true);
        assert_eq!(
            p.key(HubKey::Activate, true),
            Some(ItemPickerEvent::Picked(None))
        );
        p.key(HubKey::Right, true);
        assert_eq!(p.key(HubKey::Activate, true), Some(ItemPickerEvent::Close));
        assert_eq!(p.key(HubKey::Back, true), Some(ItemPickerEvent::Close));
        // A click outside closes; the wheel scrolls.
        assert_eq!(p.mouse_down(1.0, 1.0), Some(ItemPickerEvent::Close));
        p.scroll_target = 0.0;
        p.wheel(-2.0);
        assert!(p.scroll_target > 0.0);
        // Without a held item there is no such button, and None sits at the left edge.
        let (mut p, _fonts) = picker(None, None);
        assert_eq!(
            p.parts(),
            [
                ItemPart::Search,
                ItemPart::Grid,
                ItemPart::Clear,
                ItemPart::Done
            ]
        );
        let left = p.panel().x + PAD;
        let right = p.panel().x + p.panel().w - PAD;
        assert_eq!(p.button_rect(CLEAR).x, left);
        assert_eq!(p.button_rect(CLEAR).x, p.search_rect().x);
        assert_eq!(p.button_rect(DONE).x + p.button_rect(DONE).w, right);
        let (x, y) = centre(p.button_rect(CLEAR));
        assert_eq!(p.mouse_down(x, y), None);
        assert_eq!(p.mouse_up(x, y), Some(ItemPickerEvent::Picked(None)));
        // The space to the right of None where it used to float takes nothing.
        let stale_x = left + HELD_W + 10.0 + 0.5 * CLEAR_W;
        assert_eq!(p.mouse_down(stale_x, y), None);
        assert_eq!(p.mouse_up(stale_x, y), None);
        // With a held item, Held Item sits at the left edge and None follows it.
        let (with_held, _fonts) = picker(None, Some(4));
        let left = with_held.panel().x + PAD;
        assert_eq!(with_held.button_rect(HELD).x, left);
        assert_eq!(with_held.button_rect(CLEAR).x, left + HELD_W + 10.0);
    }
}
