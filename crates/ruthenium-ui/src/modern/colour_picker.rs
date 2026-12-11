//! The colour picker: a panel over Ruthenium Options' rows, for a setting whose value is a
//! colour (`0xAARRGGBB`).
//!
//! Its title is the setting's name, with the preset's name under it when the colour is
//! one (else "Custom"), and beside them the colour as it was when the panel opened and as
//! it is now (a click on the first takes it back). Under them, from the left: a square of
//! saturation (across) and brightness (up) for the hue that is chosen, the hue strip (red
//! at the top, round to red at the bottom), the opacity strip (opaque at the top, over a
//! checkerboard), and a column of the presets (two rows of nine), the colours used last
//! (newest first, at most [`RECENT`]) and the hex field (`#RRGGBB` or `#AARRGGBB`, the
//! `#` optional; what does not read as a colour shows in amber and changes nothing). Done
//! at the bottom right.
//!
//! Every change applies at once ([`PickerEvent::Changed`]); Done, Escape or a click
//! outside the panel close it ([`PickerEvent::Close`]). Tab goes through the square,
//! the strips, the hex field, the presets, the colours used last and Done; the arrows
//! move the square's and the strips' marks, and over the presets and the colours used
//! last the focus, which Enter picks.
//!
//! The square and the strips are drawn with painted shapes ([`ShapeList::gradient`]):
//! the hue's colour across from white, then black down from clear over it, which is the
//! square's colour everywhere as the window mixes colours (in their encoded values, as
//! the colour's own numbers are); the hue strip is six such pieces, red to yellow to
//! green to cyan to blue to magenta to red.

use super::form::TextField;
use super::hub::draw_slab_button;
use super::settings::CONFLICT_TEXT;
use super::{
    ButtonStates, FAINT, Rect, SOFT, ShapeList, Text, UiScale, WHITE_TEXT, draw_focus_ring,
};
use crate::text::{Fonts, GlyphAtlas, TextList, Weight};

/// How many colours used last are kept.
pub const RECENT: usize = 8;

/// `"#RRGGBB"` (opaque) or `"#AARRGGBB"`, either case, the `#` optional; `None` for
/// anything else.
pub fn parse_hex(s: &str) -> Option<u32> {
    let hex = s.strip_prefix('#').unwrap_or(s);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(0xFF00_0000 | v),
        8 => Some(v),
        _ => None,
    }
}

/// The same red, green and blue, whatever the opacity.
fn same_rgb(a: u32, b: u32) -> bool {
    (a ^ b) & 0x00FF_FFFF == 0
}

/// `"#RRGGBB"` when opaque, else `"#AARRGGBB"`.
pub fn format_hex(argb: u32) -> String {
    if argb >> 24 == 0xFF {
        format!("#{:06X}", argb & 0x00FF_FFFF)
    } else {
        format!("#{argb:08X}")
    }
}

/// Puts `colour` first among the colours used last, once, keeping at most [`RECENT`].
pub fn remember(recent: &mut Vec<u32>, colour: u32) {
    recent.retain(|&c| c != colour);
    recent.insert(0, colour);
    recent.truncate(RECENT);
}

/// Red, green and blue (0 to 1) of a hue (degrees, red at 0), saturation and brightness.
pub fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> [f32; 3] {
    let h = (hue / 60.0).rem_euclid(6.0);
    let c = value * saturation;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = value - c;
    let [r, g, b] = match h as u32 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    [r + m, g + m, b + m]
}

/// The hue (degrees), saturation and brightness of red, green and blue (0 to 1); a grey
/// has hue 0, black saturation 0.
pub fn rgb_to_hsv([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let hue = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let saturation = if max <= 0.0 { 0.0 } else { d / max };
    [hue, saturation, max]
}

/// A colour's channels (straight alpha, 0 to 1), as shapes take them.
pub fn rgba(argb: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|s| ((argb >> s) & 0xFF) as f32 / 255.0)
}

fn channel(v: f32) -> u32 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u32
}

/// A part of the panel, in the order Tab goes through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Square,
    Hue,
    Alpha,
    Hex,
    Presets,
    Recent,
    Done,
}

const ORDER: [Part; 7] = [
    Part::Square,
    Part::Hue,
    Part::Alpha,
    Part::Hex,
    Part::Presets,
    Part::Recent,
    Part::Done,
];

/// What the player did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerEvent {
    /// The colour is now this.
    Changed(u32),
    /// Done, Escape or a click outside.
    Close,
}

/// The keys the panel understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKey {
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
    /// Backspace and Delete, Home and End: the hex field's.
    Erase,
    Delete,
    Home,
    End,
}

const PANEL_W: f32 = 640.0;
const PANEL_RADIUS: f32 = 20.0;
const PAD: f32 = 24.0;
const TITLE_H: f32 = 58.0;
const SQUARE: f32 = 216.0;
const STRIP_W: f32 = 18.0;
const STRIP_GAP: f32 = 12.0;
const COLUMN_GAP: f32 = 28.0;
const RADIUS: f32 = 6.0;
const SWATCH: f32 = 26.0;
const SWATCH_GAP: f32 = 6.0;
const SWATCH_RADIUS: f32 = 7.0;
const PER_ROW: usize = 9;
/// A heading's line over what it names, and the room after a group.
const HEADING_H: f32 = 24.0;
const GROUP_GAP: f32 = 12.0;
const FIELD_W: f32 = 150.0;
const FIELD_H: f32 = 36.0;
const FIELD_PAD: f32 = 12.0;
const COMPARE: f32 = 30.0;
const DONE_W: f32 = 96.0;
const DONE_H: f32 = 38.0;
/// The square's mark, and the strips' thumbs.
const MARK: f32 = 14.0;
const THUMB_H: f32 = 8.0;
/// How far an arrow moves the square's mark and the opacity, and the hue (degrees).
const STEP: f32 = 0.02;
const HUE_STEP: f32 = 4.0;
/// The hex field's caret, the longest text it takes.
const CARET_W: f32 = 2.0;
const HEX_MAX: usize = 9;
/// What the hex field writes with: every character it can show, one advance apart.
const HEX_CHARS: &str = "#0123456789ABCDEF";

const PANEL_TINT: [f32; 4] = [0.05, 0.06, 0.12, 0.62];
const FIELD_TINT: [f32; 4] = [0.6, 0.66, 0.85, 0.10];
const FIELD_LIT: [f32; 4] = [0.7, 0.76, 0.95, 0.16];
const SELECTION: [f32; 4] = [0.45, 0.62, 1.0, 0.38];
/// A checkerboard under what is not opaque.
const CHECK_LIGHT: [f32; 4] = [0.82, 0.84, 0.9, 1.0];
const CHECK_DARK: [f32; 4] = [0.56, 0.58, 0.64, 1.0];
const CHECK_CELL: f32 = 6.0;
/// The edge of a swatch, and the ring of the one that is the colour now.
const EDGE: [f32; 4] = [1.0, 1.0, 1.0, 0.22];
const CHOSEN: [f32; 4] = [1.0, 1.0, 1.0, 0.92];
const MARK_SHADOW: [f32; 4] = [0.0, 0.0, 0.0, 0.45];

/// See the module docs.
#[derive(Debug, Clone)]
pub struct ColourPicker {
    scale: UiScale,
    /// Where it stands in: it is centred there.
    area: Rect,
    panel: Rect,
    /// The colour when it opened, and now.
    original: u32,
    colour: u32,
    /// Where the marks are: the hue (degrees), saturation and brightness, which the
    /// colour leaves open where it is grey or black.
    hsv: [f32; 3],
    presets: Vec<u32>,
    recent: Vec<u32>,
    title: Text,
    preset_names: Vec<Text>,
    custom: Text,
    headings: [Text; 3],
    nothing_yet: Text,
    done_label: Text,
    /// `HEX_CHARS`, shaped, and the widest one's advance (UI units).
    glyphs: Vec<Text>,
    advance: f32,
    /// What the hex field holds while it has the focus.
    hex: TextField,
    focus: Part,
    /// The focus shows (it came by the keyboard).
    focus_visible: bool,
    /// The preset and the colour used last that the arrows are on.
    preset_at: usize,
    recent_at: usize,
    /// The square or strip under the pointer since the button went down.
    drag: Option<Part>,
    /// The swatch (or Done) the button went down on: a part, and its place in it (for
    /// the square: 0 the colour it opened with).
    pressed: Option<(Part, usize)>,
    /// Done's look.
    done: ButtonStates,
    pointer: Option<(f32, f32)>,
}

impl ColourPicker {
    /// Ideal width and height of the picker card in UI units.
    pub const WIDTH: f32 = PANEL_W;
    pub const HEIGHT: f32 = PAD + TITLE_H + SQUARE + 20.0 + DONE_H + PAD;

    /// A panel for the setting `label`, at `colour`, centred in `area` (UI units).
    pub fn new(
        scale: UiScale,
        fonts: &Fonts,
        label: &str,
        colour: u32,
        presets: &[(String, u32)],
        recent: &[u32],
        area: Rect,
    ) -> ColourPicker {
        let blank = || Text::new(fonts, "", &scale, 12.0, Weight::REGULAR, 0.0);
        let mut picker = ColourPicker {
            scale,
            area,
            panel: area,
            original: colour,
            colour,
            hsv: [0.0, 0.0, 1.0],
            presets: presets.iter().map(|p| p.1).collect(),
            recent: recent.iter().copied().take(RECENT).collect(),
            title: Text::new(fonts, label, &scale, 21.0, Weight::SEMIBOLD, 0.0),
            preset_names: Vec::new(),
            custom: blank(),
            headings: [blank(), blank(), blank()],
            nothing_yet: blank(),
            done_label: blank(),
            glyphs: Vec::new(),
            advance: 0.0,
            hex: TextField::new(&format_hex(colour), HEX_MAX),
            focus: Part::Square,
            focus_visible: false,
            preset_at: 0,
            recent_at: 0,
            drag: None,
            pressed: None,
            done: ButtonStates::new(1),
            pointer: None,
        };
        picker.set_colour(colour);
        picker.preset_at = picker
            .presets
            .iter()
            .position(|&p| same_rgb(p, colour))
            .unwrap_or(0);
        picker.layout(scale, fonts, area, label, presets);
        picker
    }

    /// Lays it out for `scale` in `area`, keeping the colour and the focus.
    pub fn layout(
        &mut self,
        scale: UiScale,
        fonts: &Fonts,
        area: Rect,
        label: &str,
        presets: &[(String, u32)],
    ) {
        self.scale = scale;
        self.area = area;
        let s = &scale;
        let w = PANEL_W.min(area.w);
        let h = Self::HEIGHT;
        self.panel = Rect {
            x: (area.x + 0.5 * (area.w - w)).clamp(0.0, (scale.width - w).max(0.0)),
            y: (area.y + 0.5 * (area.h - h)).clamp(0.0, (scale.height - h).max(0.0)),
            w,
            h,
        };
        self.title = Text::new(fonts, label, s, 21.0, Weight::SEMIBOLD, 0.0);
        let small = |t: &str| Text::new(fonts, t, s, 13.5, Weight::MEDIUM, 0.0);
        self.preset_names = presets.iter().map(|p| small(&p.0)).collect();
        self.custom = small("Custom");
        self.nothing_yet = small("Colours you pick show here");
        self.headings = ["Presets", "Recent", "Hex"]
            .map(|t| Text::new(fonts, &t.to_uppercase(), s, 12.0, Weight::EXTRABOLD, 0.08));
        self.done_label = Text::new(fonts, "Done", s, 15.0, Weight::SEMIBOLD, 0.01);
        self.glyphs = HEX_CHARS
            .chars()
            .map(|c| Text::new(fonts, &c.to_string(), s, 16.0, Weight::SEMIBOLD, 0.0))
            .collect();
        // (The digits' widest: a `#` a little wider spills evenly into its neighbours'.)
        let digits = self.glyphs.iter().skip(1);
        self.advance = digits.map(|g| g.width(s)).fold(0.0, f32::max) + 1.0;
    }

    /// The colour now.
    pub fn colour(&self) -> u32 {
        self.colour
    }

    /// The colour it opened with.
    pub fn original(&self) -> u32 {
        self.original
    }

    pub fn panel(&self) -> Rect {
        self.panel
    }

    /// The part with the focus, and whether its ring shows.
    pub fn focus(&self) -> (Part, bool) {
        (self.focus, self.focus_visible)
    }

    /// Whether typed text is for it: the hex field has the focus.
    pub fn wants_text(&self) -> bool {
        self.focus == Part::Hex
    }

    /// What the hex field shows.
    pub fn hex_text(&self) -> &str {
        self.hex.value()
    }

    /// Whether a square or strip is being dragged.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The focus to `part`, its ring showing or not; the hex field, coming, has all its
    /// text selected, and going, shows the colour again.
    pub fn set_focus(&mut self, part: Part, visible: bool) {
        if part != Part::Hex || self.focus != Part::Hex {
            self.hex = TextField::new(&format_hex(self.colour), HEX_MAX);
            if part == Part::Hex {
                self.hex.select_all();
            }
        }
        self.focus = part;
        self.focus_visible = visible;
        self.done
            .set_focus((part == Part::Done).then_some(0), visible);
    }

    /// The colour, and the marks where it puts them (a grey keeps the hue, black the
    /// saturation too).
    fn set_colour(&mut self, colour: u32) {
        let [r, g, b, _] = rgba(colour);
        let [h, sat, v] = rgb_to_hsv([r, g, b]);
        if v <= 0.0 {
            self.hsv[2] = 0.0;
        } else if sat <= 0.0 {
            self.hsv[1] = 0.0;
            self.hsv[2] = v;
        } else {
            self.hsv = [h, sat, v];
        }
        self.colour = colour;
    }

    /// A preset's colour at the opacity the colour has now (a preset says no opacity:
    /// the hit colour keeps vanilla's 30% unless the opacity strip moves), or the
    /// preset's own where the colour is quite clear (it would not show).
    fn keep_opacity(&self, preset: u32) -> u32 {
        match self.colour >> 24 {
            0 => preset,
            a => a << 24 | preset & 0x00FF_FFFF,
        }
    }

    /// Sets the colour (and the marks); the event if it changed.
    fn pick(&mut self, colour: u32) -> Option<PickerEvent> {
        let was = self.colour;
        self.set_colour(colour);
        if self.focus != Part::Hex {
            self.hex = TextField::new(&format_hex(colour), HEX_MAX);
        }
        (colour != was).then_some(PickerEvent::Changed(colour))
    }

    /// The colour from the marks and `alpha`; the event if it changed.
    fn colour_of_marks(&mut self, alpha: u32) -> Option<PickerEvent> {
        let [h, s, v] = self.hsv;
        let [r, g, b] = hsv_to_rgb(h, s, v);
        let colour = alpha << 24 | channel(r) << 16 | channel(g) << 8 | channel(b);
        let was = self.colour;
        self.colour = colour;
        self.hex = TextField::new(&format_hex(colour), HEX_MAX);
        if self.focus == Part::Hex {
            self.hex.select_all();
        }
        (colour != was).then_some(PickerEvent::Changed(colour))
    }

    fn alpha(&self) -> u32 {
        self.colour >> 24
    }

    // Where its parts are (UI units).

    pub fn square_rect(&self) -> Rect {
        Rect {
            x: self.panel.x + PAD,
            y: self.panel.y + PAD + TITLE_H,
            w: SQUARE,
            h: SQUARE,
        }
    }

    pub fn hue_rect(&self) -> Rect {
        let sq = self.square_rect();
        Rect {
            x: sq.x + sq.w + STRIP_GAP,
            w: STRIP_W,
            ..sq
        }
    }

    pub fn alpha_rect(&self) -> Rect {
        let hue = self.hue_rect();
        Rect {
            x: hue.x + hue.w + STRIP_GAP,
            ..hue
        }
    }

    /// The column of the presets, the colours used last and the hex field: its left and
    /// top.
    fn column(&self) -> (f32, f32) {
        let a = self.alpha_rect();
        (a.x + a.w + COLUMN_GAP, a.y)
    }

    /// Preset `k`'s swatch.
    pub fn preset_rect(&self, k: usize) -> Rect {
        let (x, y) = self.column();
        let pitch = SWATCH + SWATCH_GAP;
        Rect {
            x: x + (k % PER_ROW) as f32 * pitch,
            y: y + HEADING_H + (k / PER_ROW) as f32 * pitch,
            w: SWATCH,
            h: SWATCH,
        }
    }

    fn preset_rows(&self) -> usize {
        self.presets.len().div_ceil(PER_ROW).max(1)
    }

    /// The top of the colours used last's heading.
    fn recent_top(&self) -> f32 {
        let (_, y) = self.column();
        let pitch = SWATCH + SWATCH_GAP;
        y + HEADING_H + self.preset_rows() as f32 * pitch - SWATCH_GAP + GROUP_GAP
    }

    /// The colour used `k`-th last's swatch.
    pub fn recent_rect(&self, k: usize) -> Rect {
        let (x, _) = self.column();
        Rect {
            x: x + k as f32 * (SWATCH + SWATCH_GAP),
            y: self.recent_top() + HEADING_H,
            w: SWATCH,
            h: SWATCH,
        }
    }

    pub fn hex_rect(&self) -> Rect {
        let (x, _) = self.column();
        let top = self.recent_top() + HEADING_H + SWATCH + GROUP_GAP;
        Rect {
            x,
            y: top + HEADING_H,
            w: FIELD_W,
            h: FIELD_H,
        }
    }

    /// The colour it opened with (0) and the colour now (1), at the top right.
    pub fn compare_rect(&self, k: usize) -> Rect {
        let right = self.panel.x + self.panel.w - PAD;
        Rect {
            x: right - (2 - k) as f32 * COMPARE - if k == 0 { 6.0 } else { 0.0 },
            y: self.panel.y + PAD + 4.0,
            w: COMPARE,
            h: COMPARE,
        }
    }

    pub fn done_rect(&self) -> Rect {
        Rect {
            x: self.panel.x + self.panel.w - PAD - DONE_W,
            y: self.panel.y + self.panel.h - PAD - DONE_H,
            w: DONE_W,
            h: DONE_H,
        }
    }

    /// The swatch or button at `(x, y)`.
    fn swatch_at(&self, x: f32, y: f32) -> Option<(Part, usize)> {
        if self.compare_rect(0).contains(x, y) {
            return Some((Part::Square, 0));
        }
        if self.done_rect().contains(x, y) {
            return Some((Part::Done, 0));
        }
        if let Some(k) = (0..self.presets.len()).find(|&k| self.preset_rect(k).contains(x, y)) {
            return Some((Part::Presets, k));
        }
        (0..self.recent.len())
            .find(|&k| self.recent_rect(k).contains(x, y))
            .map(|k| (Part::Recent, k))
    }

    /// The pointer moved to `(x, y)`, or left: a square or strip being dragged follows.
    pub fn pointer(&mut self, at: Option<(f32, f32)>) -> Option<PickerEvent> {
        self.pointer = at;
        let over_done = at.is_some_and(|(x, y)| self.done_rect().contains(x, y));
        self.done.hover(over_done.then_some(0));
        let (part, (x, y)) = (self.drag?, at?);
        self.drag_to(part, x, y)
    }

    /// The mark of `part` to `(x, y)`.
    fn drag_to(&mut self, part: Part, x: f32, y: f32) -> Option<PickerEvent> {
        let along = |r: Rect| ((x - r.x) / r.w).clamp(0.0, 1.0);
        let down = |r: Rect| ((y - r.y) / r.h).clamp(0.0, 1.0);
        let alpha = self.alpha();
        match part {
            Part::Square => {
                let sq = self.square_rect();
                self.hsv[1] = along(sq);
                self.hsv[2] = 1.0 - down(sq);
                self.colour_of_marks(alpha)
            }
            Part::Hue => {
                self.hsv[0] = 360.0 * down(self.hue_rect());
                self.colour_of_marks(alpha)
            }
            Part::Alpha => self.colour_of_marks(channel(1.0 - down(self.alpha_rect()))),
            _ => None,
        }
    }

    /// The left button went down at `(x, y)`: outside the panel it closes.
    pub fn mouse_down(&mut self, x: f32, y: f32) -> Option<PickerEvent> {
        if !self.panel.contains(x, y) {
            return Some(PickerEvent::Close);
        }
        self.pressed = None;
        let strips = [
            (Part::Square, self.square_rect()),
            (Part::Hue, self.hue_rect().outset(3.0)),
            (Part::Alpha, self.alpha_rect().outset(3.0)),
        ];
        if let Some(&(part, _)) = strips.iter().find(|(_, r)| r.contains(x, y)) {
            self.set_focus(part, false);
            self.drag = Some(part);
            return self.drag_to(part, x, y);
        }
        if self.hex_rect().contains(x, y) {
            if self.focus != Part::Hex {
                self.set_focus(Part::Hex, false);
            } else {
                let at = ((x - self.hex_rect().x - FIELD_PAD) / self.advance).round();
                self.hex.move_to(at.max(0.0) as usize, false);
            }
            return None;
        }
        let hit = self.swatch_at(x, y);
        self.pressed = hit;
        match hit {
            Some((Part::Done, _)) => self.done.mouse_down(Some(0)),
            Some((Part::Presets, k)) => {
                self.preset_at = k;
                self.set_focus(Part::Presets, false);
            }
            Some((Part::Recent, k)) => {
                self.recent_at = k;
                self.set_focus(Part::Recent, false);
            }
            _ => {}
        }
        None
    }

    /// The left button went up at `(x, y)`: a swatch it went down on is picked, Done
    /// closes.
    pub fn mouse_up(&mut self, x: f32, y: f32) -> Option<PickerEvent> {
        if self.drag.take().is_some() {
            return None;
        }
        let pressed = self.pressed.take();
        let over_done = self.done_rect().contains(x, y);
        let done = self.done.mouse_up(over_done.then_some(0)).is_some();
        if pressed != self.swatch_at(x, y) {
            return None;
        }
        match pressed? {
            (Part::Done, _) => done.then_some(PickerEvent::Close),
            (Part::Square, _) => self.pick(self.original),
            (Part::Presets, k) => self.pick(self.keep_opacity(self.presets[k])),
            (Part::Recent, k) => self.pick(self.recent[k]),
            _ => None,
        }
    }

    /// A key went down (`down`) or up.
    pub fn key(&mut self, key: PickerKey, down: bool) -> Option<PickerEvent> {
        if !down {
            if key == PickerKey::Activate && self.focus == Part::Done {
                return Some(PickerEvent::Close);
            }
            return None;
        }
        let (dx, dy) = match key {
            PickerKey::Left => (-1, 0),
            PickerKey::Right => (1, 0),
            PickerKey::Up => (0, -1),
            PickerKey::Down => (0, 1),
            PickerKey::Back => return Some(PickerEvent::Close),
            PickerKey::Next | PickerKey::Previous => {
                let parts: Vec<Part> = ORDER
                    .into_iter()
                    .filter(|&p| p != Part::Recent || !self.recent.is_empty())
                    .collect();
                let n = parts.len();
                let at = parts.iter().position(|&p| p == self.focus).unwrap_or(0);
                let to = if key == PickerKey::Next {
                    (at + 1) % n
                } else {
                    (at + n - 1) % n
                };
                self.set_focus(parts[to], true);
                return None;
            }
            PickerKey::Activate => {
                self.focus_visible = true;
                return match self.focus {
                    Part::Presets => {
                        let preset = *self.presets.get(self.preset_at)?;
                        self.pick(self.keep_opacity(preset))
                    }
                    Part::Recent => self.pick(*self.recent.get(self.recent_at)?),
                    // (Enter in the hex field leaves what it reads as the colour, written
                    // out.)
                    Part::Hex => {
                        self.set_focus(Part::Hex, true);
                        None
                    }
                    Part::Done => {
                        self.done.set_focus(Some(0), true);
                        None
                    }
                    _ => None,
                };
            }
            PickerKey::Erase | PickerKey::Delete | PickerKey::Home | PickerKey::End => {
                if self.focus != Part::Hex {
                    return None;
                }
                match key {
                    PickerKey::Erase => self.hex.backspace(false),
                    PickerKey::Delete => self.hex.delete(false),
                    PickerKey::Home => self.hex.home(false),
                    _ => self.hex.end(false),
                }
                return self.typed();
            }
        };
        self.focus_visible = true;
        let alpha = self.alpha();
        match self.focus {
            Part::Square => {
                self.hsv[1] = (self.hsv[1] + dx as f32 * STEP).clamp(0.0, 1.0);
                self.hsv[2] = (self.hsv[2] - dy as f32 * STEP).clamp(0.0, 1.0);
                self.colour_of_marks(alpha)
            }
            Part::Hue => {
                let by = (dx + dy) as f32 * HUE_STEP;
                self.hsv[0] = (self.hsv[0] + by).clamp(0.0, 360.0);
                self.colour_of_marks(alpha)
            }
            Part::Alpha => {
                let by = (dx - dy) as f32 * STEP;
                let a = (alpha as f32 / 255.0 + by).clamp(0.0, 1.0);
                self.colour_of_marks(channel(a))
            }
            Part::Presets => {
                let n = self.presets.len() as isize;
                let to = self.preset_at as isize + dx + dy * PER_ROW as isize;
                if (0..n).contains(&to) {
                    self.preset_at = to as usize;
                }
                None
            }
            Part::Recent => {
                let n = self.recent.len() as isize;
                self.recent_at = (self.recent_at as isize + dx).clamp(0, (n - 1).max(0)) as usize;
                None
            }
            Part::Hex => {
                self.hex.step(dx > 0, false, false);
                None
            }
            Part::Done => None,
        }
    }

    /// Typed text: into the hex field, while it has the focus (only what a colour is
    /// written with).
    pub fn text(&mut self, text: &str) -> Option<PickerEvent> {
        if self.focus != Part::Hex {
            return None;
        }
        let kept: String = text
            .chars()
            .filter(|c| *c == '#' || c.is_ascii_hexdigit())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if kept.is_empty() {
            return None;
        }
        self.hex.insert(&kept);
        self.typed()
    }

    /// The hex field changed: the colour it reads as, if it reads as one.
    fn typed(&mut self) -> Option<PickerEvent> {
        let colour = parse_hex(self.hex.value())?;
        let was = self.colour;
        self.set_colour(colour);
        (colour != was).then_some(PickerEvent::Changed(colour))
    }

    /// Drops a press or a drag (the window lost the focus).
    pub fn cancel(&mut self) {
        self.drag = None;
        self.pressed = None;
        self.done.cancel();
    }

    /// Reduced motion: Done lights up without growing.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.done.set_reduce_motion(on);
    }

    pub fn update(&mut self, dt: f32) {
        self.done.update(dt);
    }

    /// Adds the panel's shapes and text.
    pub fn draw(&self, shapes: &mut ShapeList, text: &mut TextList, atlas: Option<&GlyphAtlas>) {
        let s = &self.scale;
        shapes.glass_rect(s, self.panel, PANEL_RADIUS, PANEL_TINT, 0.7);
        let ring = |shapes: &mut ShapeList, part: Part, r: Rect, radius: f32| {
            if self.focus == part && self.focus_visible {
                draw_focus_ring(shapes, s, r, radius, 1.0);
            }
        };
        // The square: the hue across from white, black down over it.
        let sq = self.square_rect();
        let [h, sat, v] = self.hsv;
        let pure = hsv_to_rgb(h, 1.0, 1.0);
        let hue = [pure[0], pure[1], pure[2], 1.0];
        shapes.gradient(s, sq, RADIUS, [1.0; 4], hue, false);
        shapes.gradient(
            s,
            sq,
            RADIUS,
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            true,
        );
        ring(shapes, Part::Square, sq, RADIUS);
        let mark = Rect {
            x: sq.x + sat * sq.w - 0.5 * MARK,
            y: sq.y + (1.0 - v) * sq.h - 0.5 * MARK,
            w: MARK,
            h: MARK,
        };
        shapes.ring(s, mark.outset(1.5), 0.5 * MARK + 1.5, 1.5, MARK_SHADOW);
        shapes.ring(s, mark, 0.5 * MARK, 2.0, CHOSEN);
        // The hue strip, six pieces (see the module docs).
        let hr = self.hue_rect();
        let stops: Vec<[f32; 4]> = (0..=6)
            .map(|k| {
                let [r, g, b] = hsv_to_rgb(60.0 * k as f32, 1.0, 1.0);
                [r, g, b, 1.0]
            })
            .collect();
        strip(shapes, s, hr, RADIUS, &stops);
        ring(shapes, Part::Hue, hr, RADIUS);
        thumb(shapes, s, hr, h / 360.0);
        // The opacity strip, over a checkerboard.
        let ar = self.alpha_rect();
        let opaque = rgba(self.colour | 0xFF00_0000);
        let clear = [opaque[0], opaque[1], opaque[2], 0.0];
        shapes.checker(s, ar, RADIUS, CHECK_CELL, CHECK_LIGHT, CHECK_DARK);
        shapes.gradient(s, ar, RADIUS, opaque, clear, true);
        ring(shapes, Part::Alpha, ar, RADIUS);
        thumb(shapes, s, ar, 1.0 - self.alpha() as f32 / 255.0);
        // The swatches.
        for k in 0..2 {
            let c = if k == 0 { self.original } else { self.colour };
            swatch(shapes, s, self.compare_rect(k), 8.0, c);
        }
        let lit = |r: Rect| self.pointer.is_some_and(|(x, y)| r.contains(x, y));
        for (k, &c) in self.presets.iter().enumerate() {
            let r = self.preset_rect(k);
            swatch(shapes, s, r, SWATCH_RADIUS, c);
            mark_swatch(shapes, s, r, c == self.colour, lit(r));
            if self.focus == Part::Presets && self.focus_visible && k == self.preset_at {
                draw_focus_ring(shapes, s, r.outset(2.0), SWATCH_RADIUS + 2.0, 1.0);
            }
        }
        for (k, &c) in self.recent.iter().enumerate() {
            let r = self.recent_rect(k);
            swatch(shapes, s, r, SWATCH_RADIUS, c);
            mark_swatch(shapes, s, r, c == self.colour, lit(r));
            if self.focus == Part::Recent && self.focus_visible && k == self.recent_at {
                draw_focus_ring(shapes, s, r.outset(2.0), SWATCH_RADIUS + 2.0, 1.0);
            }
        }
        // The hex field.
        let field = self.hex_rect();
        let editing = self.focus == Part::Hex;
        let tint = if editing || lit(field) {
            FIELD_LIT
        } else {
            FIELD_TINT
        };
        shapes.glass_rect(s, field, 10.0, tint, 0.6);
        if editing {
            draw_focus_ring(shapes, s, field, 10.0, 1.0);
        }
        let x0 = field.x + FIELD_PAD;
        let sel = self.hex.selection();
        if editing && !sel.is_empty() {
            let r = Rect {
                x: x0 + sel.start as f32 * self.advance - 1.0,
                y: field.y + 7.0,
                w: (sel.end - sel.start) as f32 * self.advance + 2.0,
                h: field.h - 14.0,
            };
            shapes.rounded(s, r, 3.0, SELECTION);
        } else if editing {
            let r = Rect {
                x: x0 + self.hex.caret() as f32 * self.advance - 0.5 * CARET_W,
                y: field.y + 8.0,
                w: CARET_W,
                h: field.h - 16.0,
            };
            shapes.rounded(s, r, 1.0, WHITE_TEXT);
        }
        let done = self.done_rect();
        draw_slab_button(
            shapes,
            text,
            atlas,
            s,
            done,
            &self.done_label,
            self.done.look(0),
            true,
        );
        let Some(atlas) = atlas else { return };
        let (px, py) = (self.panel.x + PAD, self.panel.y + PAD);
        self.title
            .draw_at(text, atlas, s, px, py + 20.0, WHITE_TEXT);
        let name = self
            .presets
            .iter()
            .position(|&p| same_rgb(p, self.colour))
            .and_then(|k| self.preset_names.get(k))
            .unwrap_or(&self.custom);
        name.draw_at(text, atlas, s, px, py + 44.0, SOFT);
        let (cx, _) = self.column();
        let heads = [
            self.preset_rect(0).y,
            self.recent_rect(0).y,
            self.hex_rect().y,
        ];
        for (head, y) in self.headings.iter().zip(heads) {
            head.draw_at(text, atlas, s, cx + 2.0, y - 10.0, FAINT);
        }
        if self.recent.is_empty() {
            let r = Rect {
                x: cx + 2.0,
                ..self.recent_rect(0)
            };
            self.nothing_yet.left_in(text, atlas, s, r, FAINT);
        }
        // The hex text, a character at a time on even steps; amber while it is no colour.
        let shown = if editing {
            self.hex.value().to_owned()
        } else {
            format_hex(self.colour)
        };
        let colour = if parse_hex(&shown).is_some() {
            WHITE_TEXT
        } else {
            CONFLICT_TEXT
        };
        for (i, c) in shown.chars().enumerate() {
            let Some(k) = HEX_CHARS.find(c) else { continue };
            let cell = Rect {
                x: x0 + i as f32 * self.advance,
                w: self.advance,
                ..field
            };
            self.glyphs[k].centred(text, atlas, s, cell, colour);
        }
    }
}

/// A swatch of `colour`: over a checkerboard while it is not opaque, with a faint edge
/// that shows it on any ground.
pub(crate) fn swatch(shapes: &mut ShapeList, s: &UiScale, r: Rect, radius: f32, colour: u32) {
    if colour >> 24 != 0xFF {
        shapes.checker(s, r, radius, CHECK_CELL, CHECK_LIGHT, CHECK_DARK);
    }
    shapes.rounded(s, r, radius, rgba(colour));
    shapes.ring(s, r, radius, 1.0, EDGE);
}

/// The ring round the swatch that is the colour now, and a fainter one under the
/// pointer.
fn mark_swatch(shapes: &mut ShapeList, s: &UiScale, r: Rect, chosen: bool, lit: bool) {
    if chosen {
        shapes.ring(s, r.outset(3.0), SWATCH_RADIUS + 3.0, 2.0, CHOSEN);
    } else if lit {
        shapes.ring(
            s,
            r.outset(2.0),
            SWATCH_RADIUS + 2.0,
            1.5,
            [1.0, 1.0, 1.0, 0.45],
        );
    }
}

/// A strip from `stops[0]` at the top to the last at the bottom, through the others at
/// even steps, with rounded ends: the first and last pieces reach a corner's radius into
/// their neighbours (which are drawn over them), their colours carried on as far, so that
/// only the strip's own ends are round.
pub(crate) fn strip(shapes: &mut ShapeList, s: &UiScale, r: Rect, radius: f32, stops: &[[f32; 4]]) {
    let n = stops.len().saturating_sub(1);
    if n == 0 {
        return;
    }
    let piece = r.h / n as f32;
    let lerp = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    };
    if n == 1 {
        shapes.gradient(s, r, radius, stops[0], stops[1], true);
        return;
    }
    let reach = radius.min(piece);
    let k = (piece + reach) / piece;
    // The last, then the first, then the ones between over their ends.
    let (a, b) = (stops[n - 1], stops[n]);
    let last = Rect {
        y: r.y + r.h - piece - reach,
        h: piece + reach,
        ..r
    };
    shapes.gradient(s, last, radius, lerp(b, a, k), b, true);
    let first = Rect {
        h: piece + reach,
        ..r
    };
    shapes.gradient(
        s,
        first,
        radius,
        stops[0],
        lerp(stops[0], stops[1], k),
        true,
    );
    for i in 1..n - 1 {
        let part = Rect {
            y: r.y + i as f32 * piece,
            h: piece,
            ..r
        };
        shapes.gradient(s, part, 0.0, stops[i], stops[i + 1], true);
    }
}

/// A strip's thumb at `t` (0 at the top, 1 at the bottom).
fn thumb(shapes: &mut ShapeList, s: &UiScale, r: Rect, t: f32) {
    let at = Rect {
        x: r.x - 3.0,
        y: r.y + t.clamp(0.0, 1.0) * r.h - 0.5 * THUMB_H,
        w: r.w + 6.0,
        h: THUMB_H,
    };
    shapes.ring(s, at.outset(1.5), 0.5 * THUMB_H + 1.5, 1.5, MARK_SHADOW);
    shapes.ring(s, at, 0.5 * THUMB_H, 2.0, CHOSEN);
}

#[cfg(test)]
mod tests {
    use super::super::{Paint, WEIGHTS};
    use super::*;

    const WHITE: u32 = 0xFFFF_FFFF;
    const GOLD: u32 = 0xFFFF_AA00;

    fn presets() -> Vec<(String, u32)> {
        [("Crimson", 0xFFCF_2846), ("White", WHITE), ("Gold", GOLD)]
            .into_iter()
            .chain((0..9).map(|k| ("Grey", 0xFF00_0000 | (0x10_1010 * (k + 1)))))
            .map(|(n, c)| (n.to_owned(), c))
            .collect()
    }

    fn picker(colour: u32, recent: &[u32]) -> ColourPicker {
        let fonts = Fonts::new(&WEIGHTS);
        let area = Rect {
            x: 100.0,
            y: 100.0,
            w: 1000.0,
            h: 600.0,
        };
        let s = UiScale::new(1600, 900);
        ColourPicker::new(s, &fonts, "Text Colour", colour, &presets(), recent, area)
    }

    fn inside(outer: Rect, r: Rect) -> bool {
        r.x >= outer.x
            && r.y >= outer.y
            && r.x + r.w <= outer.x + outer.w
            && r.y + r.h <= outer.y + outer.h
    }

    #[test]
    fn hex_is_read_with_or_without_its_hash_and_written_short_when_opaque() {
        assert_eq!(parse_hex("#cf2846"), Some(0xFFCF_2846));
        assert_eq!(parse_hex("CF2846"), Some(0xFFCF_2846));
        assert_eq!(parse_hex("#80ffffff"), Some(0x80FF_FFFF));
        for bad in [
            "", "#", "#CF284", "#CF28461", "#GG2846", "#+F2846", "##CF2846", " CF2846",
        ] {
            assert_eq!(parse_hex(bad), None, "{bad:?}");
        }
        assert_eq!(format_hex(0xFFCF_2846), "#CF2846");
        assert_eq!(format_hex(0x0000_00AA), "#000000AA");
    }

    #[test]
    fn hues_go_round_the_six_corners_and_back() {
        let corners = [
            (0.0, [1.0, 0.0, 0.0]),
            (60.0, [1.0, 1.0, 0.0]),
            (120.0, [0.0, 1.0, 0.0]),
            (180.0, [0.0, 1.0, 1.0]),
            (240.0, [0.0, 0.0, 1.0]),
            (300.0, [1.0, 0.0, 1.0]),
            (360.0, [1.0, 0.0, 0.0]),
        ];
        for (h, rgb) in corners {
            assert_eq!(hsv_to_rgb(h, 1.0, 1.0), rgb, "{h}");
        }
        assert_eq!(hsv_to_rgb(30.0, 0.5, 0.5), [0.5, 0.375, 0.25]);
        assert_eq!(rgb_to_hsv([0.5, 0.375, 0.25]), [30.0, 0.5, 0.5]);
        assert_eq!(rgb_to_hsv([0.0, 0.0, 1.0]), [240.0, 1.0, 1.0]);
        assert_eq!(rgb_to_hsv([1.0, 0.0, 0.5])[0], 330.0);
        assert_eq!(rgb_to_hsv([0.4; 3]), [0.0, 0.0, 0.4]);
        // Every colour comes back from its marks as it was, whatever its opacity.
        let mut p = picker(WHITE, &[]);
        for c in [
            0xFFCF_2846,
            0x80FF_A05A,
            0x0000_0000,
            0xFF55_5555,
            0xFF01_0203,
            GOLD,
        ] {
            p.set_colour(c);
            p.colour_of_marks(c >> 24);
            assert_eq!(p.colour(), c, "{c:08X}");
        }
    }

    #[test]
    fn the_colours_picked_last_are_newest_first_once_each_and_eight_at_most() {
        let mut recent = Vec::new();
        for c in 1..=10 {
            remember(&mut recent, c);
        }
        assert_eq!(recent, [10, 9, 8, 7, 6, 5, 4, 3]);
        remember(&mut recent, 6);
        assert_eq!(recent, [6, 10, 9, 8, 7, 5, 4, 3]);
        remember(&mut recent, 6);
        assert_eq!(recent.len(), RECENT);
        assert_eq!(recent[..2], [6, 10]);
    }

    #[test]
    fn the_square_and_the_strips_follow_the_pointer() {
        let mut p = picker(WHITE, &[0xFF12_3456; RECENT]);
        assert!(inside(p.area, p.panel()));
        let (sq, hue, alpha) = (p.square_rect(), p.hue_rect(), p.alpha_rect());
        // Everything in the panel, the hex field's foot on the square's, Done under them.
        let parts = [
            sq,
            hue,
            alpha,
            p.hex_rect(),
            p.done_rect(),
            p.compare_rect(0),
        ];
        let swatches = (0..12).map(|k| p.preset_rect(k));
        let recent = (0..RECENT).map(|k| p.recent_rect(k));
        for r in parts.into_iter().chain(swatches).chain(recent) {
            assert!(inside(p.panel(), r), "{r:?}");
        }
        assert_eq!(p.hex_rect().y + p.hex_rect().h, sq.y + sq.h);
        assert!(p.done_rect().y > sq.y + sq.h && p.compare_rect(1).y + COMPARE < sq.y);
        // The square's upper right: the hue (red) whole and bright.
        let e = p.mouse_down(sq.x + sq.w - 0.1, sq.y);
        assert_eq!(e, Some(PickerEvent::Changed(0xFFFF_0000)));
        assert!(p.dragging() && p.focus() == (Part::Square, false));
        // Dragged on past its lower edge: black, and held there.
        assert_eq!(
            p.pointer(Some((sq.x + 0.5 * sq.w, sq.y + sq.h + 50.0))),
            Some(PickerEvent::Changed(0xFF00_0000))
        );
        assert_eq!(
            p.pointer(Some((sq.x + 0.5 * sq.w, sq.y + sq.h + 80.0))),
            None
        );
        p.pointer(Some((sq.x + sq.w, sq.y)));
        assert_eq!(p.colour(), 0xFFFF_0000);
        assert_eq!(p.mouse_up(sq.x + sq.w, sq.y), None);
        assert!(!p.dragging());
        // Let go, the pointer moves nothing.
        assert_eq!(p.pointer(Some((sq.x, sq.y + sq.h))), None);
        // A third of the hue strip down: green.
        p.mouse_down(hue.x + 5.0, hue.y + hue.h / 3.0);
        p.mouse_up(hue.x + 5.0, hue.y + hue.h / 3.0);
        assert_eq!(p.colour(), 0xFF00_FF00);
        // Half way down the opacity strip: half clear; below it, clear.
        p.mouse_down(alpha.x + 5.0, alpha.y + 0.5 * alpha.h);
        assert_eq!(p.colour(), 0x8000_FF00);
        p.pointer(Some((alpha.x + 5.0, alpha.y + alpha.h + 9.0)));
        p.mouse_up(alpha.x + 5.0, alpha.y + alpha.h + 9.0);
        assert_eq!(p.colour(), 0x0000_FF00);
        assert_eq!(p.hex_text(), "#0000FF00");
        // Black keeps the hue and saturation the marks were at, a grey the hue.
        p.pick(0xFF00_0000);
        assert_eq!(p.hsv, [120.0, 1.0, 0.0]);
        p.pick(0xFF80_8080);
        assert_eq!((p.hsv[0], p.hsv[1]), (120.0, 0.0));
    }

    #[test]
    fn the_hex_field_takes_a_colour_and_shows_what_is_none_without_taking_it() {
        let mut p = picker(WHITE, &[]);
        // Not while it does not have the focus.
        assert_eq!(p.text("ff0000"), None);
        let field = p.hex_rect();
        p.mouse_down(field.x + 10.0, field.y + 10.0);
        p.mouse_up(field.x + 10.0, field.y + 10.0);
        assert!(p.wants_text());
        // Its text all selected, typing replaces it; what a colour is not written with
        // is left out.
        assert_eq!(p.text("f f-0000"), Some(PickerEvent::Changed(0xFFFF_0000)));
        assert_eq!(p.hex_text(), "FF0000");
        assert_eq!(p.text("zz"), None);
        // No colour (five digits): nothing changes, and it shows as typed.
        assert_eq!(p.key(PickerKey::Erase, true), None);
        assert_eq!((p.hex_text(), p.colour()), ("FF000", 0xFFFF_0000));
        assert_eq!(p.text("0"), None);
        p.key(PickerKey::Home, true);
        assert_eq!(p.text("#80"), Some(PickerEvent::Changed(0x80FF_0000)));
        assert_eq!(p.hex_text(), "#80FF0000");
        // Nine characters at most.
        assert_eq!(p.text("1"), None);
        assert_eq!(p.hex_text(), "#80FF0000");
        p.key(PickerKey::End, true);
        p.key(PickerKey::Erase, true);
        p.key(PickerKey::Erase, true);
        assert_eq!(p.text("AA"), Some(PickerEvent::Changed(0x80FF_00AA)));
        p.key(PickerKey::Home, true);
        p.key(PickerKey::Delete, true);
        assert_eq!(p.hex_text(), "80FF00AA");
        // Bad again, then away: it shows the colour.
        p.key(PickerKey::Erase, true);
        p.text("x");
        p.key(PickerKey::End, true);
        p.key(PickerKey::Erase, true);
        assert_eq!(p.colour(), 0x80FF_00AA);
        p.key(PickerKey::Next, true);
        assert_eq!(
            (p.focus(), p.hex_text()),
            ((Part::Presets, true), "#80FF00AA")
        );
        assert!(!p.wants_text());
    }

    #[test]
    fn a_preset_keeps_the_opacity_the_colour_has() {
        // Vanilla's hit colour (30% red): Gold at 30%, not a full-strength flash.
        let mut p = picker(0x4DFF_0000, &[]);
        let r = p.preset_rect(2);
        p.mouse_down(r.x + 3.0, r.y + 3.0);
        let picked = p.mouse_up(r.x + 3.0, r.y + 3.0);
        assert_eq!(
            picked,
            Some(PickerEvent::Changed(0x4D00_0000 | GOLD & 0x00FF_FFFF))
        );
        assert_eq!(p.hex_text(), "#4DFFAA00");
        // A colour picked last is taken as it was; a quite clear colour takes the
        // preset's own opacity.
        let mut p = picker(0x0012_3456, &[0x8065_4321]);
        let r = p.preset_rect(2);
        p.mouse_down(r.x + 3.0, r.y + 3.0);
        assert_eq!(
            p.mouse_up(r.x + 3.0, r.y + 3.0),
            Some(PickerEvent::Changed(GOLD))
        );
        let r = p.recent_rect(0);
        p.mouse_down(r.x + 3.0, r.y + 3.0);
        let recent = p.mouse_up(r.x + 3.0, r.y + 3.0);
        assert_eq!(recent, Some(PickerEvent::Changed(0x8065_4321)));
    }

    #[test]
    fn presets_and_colours_picked_last_are_picked_by_the_pointer_and_the_keys() {
        let mut p = picker(WHITE, &[0xFF12_3456, 0xFF65_4321]);
        let click = |p: &mut ColourPicker, r: Rect| {
            p.mouse_down(r.x + 3.0, r.y + 3.0);
            p.mouse_up(r.x + 3.0, r.y + 3.0)
        };
        assert_eq!(
            {
                let r = p.preset_rect(2);
                click(&mut p, r)
            },
            Some(PickerEvent::Changed(GOLD))
        );
        assert_eq!(p.focus(), (Part::Presets, false));
        // A press that ends elsewhere picks nothing.
        let r = p.preset_rect(0);
        p.mouse_down(r.x + 3.0, r.y + 3.0);
        assert_eq!(p.mouse_up(r.x + 60.0, r.y + 3.0), None);
        assert_eq!(
            {
                let r = p.recent_rect(1);
                click(&mut p, r)
            },
            Some(PickerEvent::Changed(0xFF65_4321))
        );
        // The colour it opened with, beside the colour now, takes it back.
        assert_eq!(
            {
                let r = p.compare_rect(0);
                click(&mut p, r)
            },
            Some(PickerEvent::Changed(WHITE))
        );
        assert_eq!(
            {
                let r = p.compare_rect(1);
                click(&mut p, r)
            },
            None
        );
        // Tab: the square, the strips, the field, the presets, the colours picked last,
        // Done, and round; Shift+Tab back.
        let mut p = picker(WHITE, &[0xFF12_3456]);
        let mut seen = vec![p.focus().0];
        for _ in 0..7 {
            p.key(PickerKey::Next, true);
            seen.push(p.focus().0);
        }
        assert_eq!(seen, [ORDER.to_vec(), vec![Part::Square]].concat());
        assert!(p.focus().1);
        p.key(PickerKey::Previous, true);
        assert_eq!(p.focus().0, Part::Done);
        // Without colours picked last, Tab passes them by.
        let mut q = picker(WHITE, &[]);
        for _ in 0..5 {
            q.key(PickerKey::Next, true);
        }
        assert_eq!(q.focus().0, Part::Done);
        // The arrows move over the presets (Down a row of nine), Enter picks.
        for _ in 0..2 {
            p.key(PickerKey::Previous, true);
        }
        assert_eq!(p.focus().0, Part::Presets);
        assert_eq!(p.preset_at, 1, "it starts on the colour's preset");
        p.key(PickerKey::Right, true);
        p.key(PickerKey::Down, true);
        assert_eq!(p.preset_at, 2 + PER_ROW);
        // (Not past the last.)
        p.key(PickerKey::Down, true);
        p.key(PickerKey::Right, true);
        p.key(PickerKey::Right, true);
        assert_eq!(p.preset_at, 11);
        assert_eq!(p.key(PickerKey::Activate, false), None);
        assert_eq!(
            p.key(PickerKey::Activate, true),
            Some(PickerEvent::Changed(0xFF90_9090))
        );
        p.key(PickerKey::Next, true);
        p.key(PickerKey::Right, true);
        assert_eq!(p.recent_at, 0);
        assert_eq!(
            p.key(PickerKey::Activate, true),
            Some(PickerEvent::Changed(0xFF12_3456))
        );
        // Done closes on Enter let go; Escape, and a click outside, anywhere.
        p.key(PickerKey::Next, true);
        assert_eq!(p.key(PickerKey::Activate, true), None);
        assert_eq!(p.key(PickerKey::Activate, false), Some(PickerEvent::Close));
        assert_eq!(p.key(PickerKey::Back, true), Some(PickerEvent::Close));
        let panel = p.panel();
        assert_eq!(
            p.mouse_down(panel.x - 1.0, panel.y),
            Some(PickerEvent::Close)
        );
        let done = p.done_rect();
        assert_eq!(click(&mut p, done), Some(PickerEvent::Close));
    }

    #[test]
    fn the_arrows_move_the_marks() {
        let mut p = picker(0xFF80_8080, &[]);
        // Right: more saturated (of red, the hue a grey has); Up: brighter.
        assert_eq!(
            p.key(PickerKey::Right, true),
            Some(PickerEvent::Changed(0xFF80_7D7D))
        );
        p.key(PickerKey::Up, true);
        assert!((p.hsv[2] - (128.0 / 255.0 + STEP)).abs() < 1e-6);
        // Not past the edges.
        for _ in 0..80 {
            p.key(PickerKey::Down, true);
        }
        assert_eq!(p.colour(), 0xFF00_0000);
        p.key(PickerKey::Next, true);
        for _ in 0..5 {
            p.key(PickerKey::Down, true);
        }
        assert_eq!(p.hsv[0], 5.0 * HUE_STEP);
        p.key(PickerKey::Next, true);
        p.key(PickerKey::Down, true);
        assert_eq!(p.colour() >> 24, 250);
        for _ in 0..60 {
            p.key(PickerKey::Left, true);
        }
        assert_eq!(p.colour() >> 24, 0);
        // A key let go does nothing.
        assert_eq!(p.key(PickerKey::Right, false), None);
    }

    #[test]
    fn the_panel_paints_its_square_and_strips() {
        let mut p = picker(0x80FF_AA00, &[WHITE]);
        p.set_focus(Part::Hue, true);
        let (mut shapes, mut text) = (ShapeList::new(), TextList::new());
        p.draw(&mut shapes, &mut text, None);
        let painted: Vec<&super::super::Shape> = shapes
            .shapes()
            .iter()
            .filter(|s| s.paint.is_some())
            .collect();
        // The square's two, the hue strip's six, the opacity strip's checkerboard and
        // its gradient, checkerboards under the two translucent colours beside the
        // title.
        assert_eq!(painted.len(), 2 + 6 + 2 + 2);
        let px = |r: Rect| super::super::px_rect(&p.scale, r);
        // The square: white across to the hue's colour, then black down over it.
        let hue = rgba(0xFFFF_AA00);
        assert_eq!(painted[0].rect, px(p.square_rect()));
        assert_eq!(
            (painted[0].fill, painted[0].paint),
            ([1.0; 4], Some(Paint::Across(hue)))
        );
        assert_eq!(painted[1].paint, Some(Paint::Down([0.0, 0.0, 0.0, 1.0])));
        // The hue strip's pieces cover it, red at both ends, the ends round.
        let strip = px(p.hue_rect());
        let pieces = &painted[2..8];
        let top = pieces.iter().map(|s| s.rect[1]).fold(f32::MAX, f32::min);
        let bottom = pieces.iter().map(|s| s.rect[3]).fold(0.0, f32::max);
        assert_eq!((top, bottom), (strip[1], strip[3]));
        assert_eq!(pieces[1].fill, [1.0, 0.0, 0.0, 1.0]);
        assert!(pieces[0].radius > 0.0 && pieces[1].radius > 0.0 && pieces[2].radius == 0.0);
        let Some(Paint::Down(end)) = pieces[0].paint else {
            panic!("{:?}", pieces[0].paint)
        };
        assert_eq!(end, [1.0, 0.0, 0.0, 1.0]);
        // The opacity strip: opaque at the top, clear at the bottom.
        let fade = painted[9];
        assert_eq!(fade.fill, [1.0, 2.0 / 3.0, 0.0, 1.0]);
        assert_eq!(fade.paint, Some(Paint::Down([1.0, 2.0 / 3.0, 0.0, 0.0])));
    }
}
