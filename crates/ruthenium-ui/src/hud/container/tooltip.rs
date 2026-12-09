//! An item's tooltip (`GuiGraphicsExtractor.tooltip` as `setTooltipForNextFrame` asks
//! for a stack's: a line each, a gap under the first, `DefaultTooltipPositioner`,
//! `TooltipRenderUtil`), in the sprites of the stack's `tooltip_style` if it names any.
//!
//! With Ruthenium's Container Preview on, a container item's tooltip shows its slots
//! under its name, where the game puts a tooltip's picture (a bundle's), in place of the
//! lines that list what it holds.

use ruthenium_assets::Font;
use ruthenium_protocol::text::Lang;
use ruthenium_sim::item::Stack;
use ruthenium_sim::session::ItemTooltip;
use std::sync::Arc;

use super::super::text::{HudMemory, Wrap};
use super::super::{HudLayout, HudSprites, WHITE};
use super::ContainerDraw;
use crate::draw::{SpriteInfo, Sprites};

/// A line's height, and the gap under the first of several.
const LINE: i32 = 10;
const GAP: i32 = 2;
/// How far from the pointer a tooltip begins, and how far its sprites reach around
/// its text (`MOUSE_OFFSET`; `PADDING` and `MARGIN`).
const OFFSET: i32 = 12;
const AROUND: i32 = 12;

/// The tooltip styles the packs have sprites for: a style `ns:name` is drawn with
/// `ns:tooltip/name_background` and `ns:tooltip/name_frame`.
#[derive(Debug, Clone, Default)]
pub(in crate::hud) struct TooltipStyles(Vec<(String, SpriteInfo, SpriteInfo)>);

impl TooltipStyles {
    pub(in crate::hud) fn of(sprites: &Sprites) -> TooltipStyles {
        let mut styles = Vec::new();
        for id in sprites.ids() {
            let Some(name) = id
                .path()
                .strip_prefix("tooltip/")
                .and_then(|p| p.strip_suffix("_background"))
            else {
                continue;
            };
            let frame = id.with_path(format!("tooltip/{name}_frame"));
            let style = format!("{}:{name}", id.namespace());
            styles.push((style, *sprites.get(id), *sprites.get(&frame)));
        }
        TooltipStyles(styles)
    }

    fn get(&self, style: &str) -> Option<(&SpriteInfo, &SpriteInfo)> {
        let (_, background, frame) = self.0.iter().find(|s| s.0 == style)?;
        Some((background, frame))
    }
}

/// How large a tooltip of lines so wide is: its widest line, and ten units a line,
/// which for several lines is the gap under the first less the two units nothing is
/// written in under the last.
fn size(widths: impl Iterator<Item = i32>) -> (i32, i32) {
    let (mut w, mut n) = (0, 0);
    for width in widths {
        w = w.max(width);
        n += 1;
    }
    (w, if n == 1 { LINE - GAP } else { LINE * n })
}

/// `DefaultTooltipPositioner`: right of the pointer and above it; left of it where it
/// would leave the screen, and no lower than the screen's edge.
fn place(mouse: (i32, i32), screen: (i32, i32), (w, h): (i32, i32)) -> (i32, i32) {
    let (mut x, mut y) = (mouse.0 + OFFSET, mouse.1 - OFFSET);
    if x + w > screen.0 {
        x = (x - 24 - w).max(4);
    }
    if y + h + 3 > screen.1 {
        y = screen.1 - (h + 3);
    }
    (x, y)
}

/// Where the line `i` is written below a tooltip's top.
fn line_y(i: usize) -> i32 {
    LINE * i as i32 + if i > 0 { GAP } else { 0 }
}

/// A slot of Container Preview's picture: as large as a window's.
const SLOT: i32 = 18;

/// A part of a tooltip with a picture: a line, or the picture (Container Preview's
/// slots, a bundle's).
enum Part {
    Line(Arc<super::super::TextLine>),
    Slots,
}

/// How large a tooltip of parts so large is, and where each begins below its top
/// (`GuiGraphicsExtractor.tooltip` with `extraSpaceAfterFirstLine`: the gap under the
/// first part is not counted, the two units under the last line make up for it).
fn arrange(sizes: &[(i32, i32)]) -> ((i32, i32), Vec<i32>) {
    let (mut w, mut h) = (0, 0);
    let mut tops = Vec::with_capacity(sizes.len());
    for (i, &(width, height)) in sizes.iter().enumerate() {
        tops.push(h + if i > 0 { GAP } else { 0 });
        w = w.max(width);
        h += height;
    }
    if sizes.len() == 1 {
        h -= GAP;
    }
    ((w, h), tops)
}

/// How Container Preview's Tint by Dye colours a dyed shulker box's slots: the slot's
/// sprite multiplied by its dye's `textureDiffuseColor` brought halfway to white. The
/// dye at full strength would leave a black, blue or brown box's slots almost black
/// (the sprite's grey 0x8B times the black dye's 0x1D is 0x10), its bevel and dark items
/// lost in them; halfway keeps every slot at least half its own grey, so what it holds
/// reads as in a window, while the colour still names the box.
fn dye_tint(dye: u32) -> u32 {
    let half = |shift: u32| (255 + ((dye >> shift) & 0xFF)).div_ceil(2) << shift;
    0xFF00_0000 | half(16) | half(8) | half(0)
}

/// How Container Preview's Compact mode writes a merged stack's count where the game's
/// number would not fit a slot: up to three digits (18 units, a slot's width) as the
/// game writes counts; from a thousand in thousands, millions or billions with one
/// decimal below ten of the unit, rounded down so it never says more than there is
/// ("1.7k" for 1728, "12k" past ten thousand, "1.2m" from a million).
fn short_count(n: i32) -> Option<String> {
    match n {
        ..1_000 => None,
        1_000..10_000 => Some(format!("{}.{}k", n / 1_000, n % 1_000 / 100)),
        10_000..1_000_000 => Some(format!("{}k", n / 1_000)),
        1_000_000..10_000_000 => Some(format!("{}.{}m", n / 1_000_000, n % 1_000_000 / 100_000)),
        10_000_000..1_000_000_000 => Some(format!("{}m", n / 1_000_000)),
        _ => Some(format!(
            "{}.{}b",
            n / 1_000_000_000,
            n % 1_000_000_000 / 100_000_000
        )),
    }
}

/// Where and at what scale a slot's short count (`width` units wide at unit scale) sits
/// in the `SLOT`x`SLOT` slot at `(sx, sy)`: at unit scale where it fits, matching the
/// game's count position (`sx + 1 + 19 - 2 - width`, `sy + 1 + 6 + 3`), and scaled down
/// to fit `SLOT` where it is wider (e.g. `"1.7k"` measures 19 units in the default font)
/// so it never overflows the slot's left edge, keeping its right and bottom edges on the
/// slot's (`sx + SLOT`, `sy + SLOT`).
fn place_short_count(sx: i32, sy: i32, width: i32) -> (f32, f32, f32) {
    if width > SLOT {
        let scale = SLOT as f32 / width as f32;
        (sx as f32, (sy + SLOT) as f32 - 8.0 * scale, scale)
    } else {
        ((sx + SLOT - width) as f32, (sy + 1 + 6 + 3) as f32, 1.0)
    }
}

/// How large Container Preview's slots are in a tooltip: a row of `columns` each
/// slot's height, and two units under them, as under a line.
fn slots_size(slots: usize, columns: usize) -> (i32, i32) {
    let rows = slots.div_ceil(columns.max(1)) as i32;
    (columns as i32 * SLOT, rows * SLOT + GAP)
}

impl HudLayout {
    /// A tooltip's ground and frame around text of `w` x `h` at `(x, y)`
    /// (`TooltipRenderUtil.extractTooltipBackground`), in the sprites of `style` if the
    /// packs have them.
    pub(in crate::hud) fn tooltip_box(
        &mut self,
        sprites: &HudSprites,
        style: Option<&str>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let s = &sprites.container;
        let (background, frame) = style
            .and_then(|style| s.tooltip_styles.get(style))
            .unwrap_or((&s.tooltip_background, &s.tooltip_frame));
        let (x0, y0) = (x - AROUND, y - AROUND);
        let (pw, ph) = (w + 2 * AROUND, h + 2 * AROUND);
        self.over
            .blit(background, sprites.texture, x0, y0, pw, ph, WHITE);
        self.over
            .blit(frame, sprites.texture, x0, y0, pw, ph, WHITE);
    }

    /// `setTooltipForNextFrame` of these lines at the pointer `mouse` on a screen so large:
    /// with `gap`, two units under the first (an item's, `extraSpaceAfterFirstLine`), in
    /// the sprites of `style` if the packs have them.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::hud) fn tooltip_text(
        &mut self,
        sprites: &HudSprites,
        lines: &[Arc<super::super::TextLine>],
        gap: bool,
        style: Option<&str>,
        mouse: (i32, i32),
        screen: (i32, i32),
    ) {
        if lines.is_empty() {
            return;
        }
        let w = lines.iter().map(|l| l.width).max().unwrap_or(0);
        let n = lines.len() as i32;
        let h = if gap && n != 1 {
            LINE * n
        } else {
            LINE * n - GAP
        };
        let (x, y) = place(mouse, screen, (w, h));
        self.tooltip_box(sprites, style, x, y, w, h);
        for (i, line) in lines.iter().enumerate() {
            let top = if gap { line_y(i) } else { LINE * i as i32 };
            self.styled(line, [0, 0], 1, x, y + top, WHITE, true);
        }
    }

    /// The tooltip of the stack under the pointer.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tooltip_item(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
        stacks: &mut Vec<Stack>,
        tooltip: &ItemTooltip,
    ) {
        if tooltip.lines.is_empty() {
            return;
        }
        let at = (d.mouse, (d.width, d.height));
        if self.tooltip_with_picture(sprites, font, lang, memory, stacks, tooltip, d.preview, at) {
            return;
        }
        // (Laid out once and kept: asking again costs nothing.)
        let mut line =
            |i: usize| memory.lines(&tooltip.lines[i], Wrap::Single, font, lang)[0].clone();
        let count = tooltip.lines.len();
        let (w, h) = size((0..count).map(|i| line(i).width));
        let (x, y) = place(d.mouse, (d.width, d.height), (w, h));
        let s = &sprites.container;
        let (background, frame) = tooltip
            .style
            .as_deref()
            .and_then(|style| s.tooltip_styles.get(style))
            .unwrap_or((&s.tooltip_background, &s.tooltip_frame));
        let (x0, y0) = (x - AROUND, y - AROUND);
        let (pw, ph) = (w + 2 * AROUND, h + 2 * AROUND);
        self.over
            .blit(background, sprites.texture, x0, y0, pw, ph, WHITE);
        self.over
            .blit(frame, sprites.texture, x0, y0, pw, ph, WHITE);
        for i in 0..count {
            self.styled(&line(i), [0, 0], 1, x, y + line_y(i), WHITE, true);
        }
    }

    /// An item's tooltip with a picture under its name, at the pointer `at.0` on a screen
    /// `at.1` large: a bundle's (`ClientBundleTooltip`), or a container's slots with
    /// Container Preview (`preview`) on. Whether it had one (else nothing is drawn): a
    /// container screen's and a dialog's items both come here.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::hud) fn tooltip_with_picture(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        stacks: &mut Vec<Stack>,
        tooltip: &ItemTooltip,
        preview: Option<super::super::ContainerPreviewStyle>,
        at: ((i32, i32), (i32, i32)),
    ) -> bool {
        if tooltip.lines.is_empty() {
            return false;
        }
        if let Some(b) = tooltip.bundle.as_deref() {
            self.tooltip_bundle(sprites, font, lang, memory, at, stacks, tooltip, b);
            return true;
        }
        if let (Some(preview), Some(contents)) = (preview, tooltip.contents.as_deref()) {
            self.tooltip_contents(
                sprites, font, lang, memory, at, stacks, tooltip, preview, contents,
            );
            return true;
        }
        false
    }

    /// A container item's tooltip with Container Preview: its name, its slots with what
    /// they hold under it, then the rest of its lines. The ground and the slots go under
    /// the items, their counts and the text over them.
    #[allow(clippy::too_many_arguments)]
    fn tooltip_contents(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        (mouse, screen): ((i32, i32), (i32, i32)),
        stacks: &mut Vec<Stack>,
        tooltip: &ItemTooltip,
        preview: super::super::ContainerPreviewStyle,
        contents: &ruthenium_sim::tooltip::Contents,
    ) {
        let mut line = |l: &Arc<ruthenium_protocol::nbt::Tag>| {
            memory.lines(l, Wrap::Single, font, lang)[0].clone()
        };
        let mut parts: Vec<Part> = (tooltip.lines.iter().enumerate())
            .filter(|(i, _)| preview.lines || !contents.lines.contains(i))
            .map(|(_, l)| Part::Line(line(l)))
            .collect();
        let (grid, more) = if preview.compact {
            (&contents.merged, &contents.merged_more)
        } else {
            (&contents.slots, &contents.more)
        };
        // (`setTooltipForNextFrame` puts a tooltip's picture second, under the name.)
        let at = parts.len().min(1);
        parts.insert(at, Part::Slots);
        if let Some(more) = more {
            parts.insert(at + 1, Part::Line(line(more)));
        }
        let slots = slots_size(grid.len(), contents.columns);
        let slot_colour = match contents.dye {
            Some(dye) if preview.tint => dye_tint(dye),
            _ => WHITE,
        };
        let sizes: Vec<(i32, i32)> = (parts.iter())
            .map(|p| match p {
                Part::Line(l) => (l.width, LINE),
                Part::Slots => slots,
            })
            .collect();
        let ((w, h), tops) = arrange(&sizes);
        let (x, y) = place(mouse, screen, (w, h));
        let s = &sprites.container;
        let (background, frame) = tooltip
            .style
            .as_deref()
            .and_then(|style| s.tooltip_styles.get(style))
            .unwrap_or((&s.tooltip_background, &s.tooltip_frame));
        let (x0, y0) = (x - AROUND, y - AROUND);
        let (pw, ph) = (w + 2 * AROUND, h + 2 * AROUND);
        self.under
            .blit(background, sprites.texture, x0, y0, pw, ph, WHITE);
        self.under
            .blit(frame, sprites.texture, x0, y0, pw, ph, WHITE);
        for (part, top) in parts.iter().zip(tops) {
            match part {
                Part::Line(l) => self.styled(l, [0, 0], 1, x, y + top, WHITE, true),
                Part::Slots => {
                    for (i, stack) in grid.iter().enumerate() {
                        let column = (i % contents.columns.max(1)) as i32;
                        let row = (i / contents.columns.max(1)) as i32;
                        let (sx, sy) = (x + column * SLOT, y + top + row * SLOT);
                        self.under
                            .blit(&s.slot, sprites.texture, sx, sy, SLOT, SLOT, slot_colour);
                        if stack.is_empty() {
                            continue;
                        }
                        match short_count(stack.count) {
                            None => self.decorations(font, stack, sx + 1, sy + 1, None, 0.0),
                            Some(count) => {
                                // The bars as the game's; the count where it writes it.
                                let one = Stack {
                                    count: 1,
                                    ..stack.clone()
                                };
                                self.decorations(font, &one, sx + 1, sy + 1, None, 0.0);
                                let width = super::super::text_width(font, &count);
                                let (cx, cy, scale) = place_short_count(sx, sy, width);
                                self.text_scaled(
                                    format_args!("{count}"),
                                    cx,
                                    cy,
                                    scale,
                                    WHITE,
                                    true,
                                );
                            }
                        }
                        self.item(stacks, stack.clone(), sx + 1, sy + 1, 0.0);
                    }
                }
            }
        }
    }
}

impl HudLayout {
    /// A bundle's tooltip: its lines with its picture (`ClientBundleTooltip`) under the
    /// name. The ground and the slots' grounds go under the stacks, the rest over them.
    #[allow(clippy::too_many_arguments)]
    fn tooltip_bundle(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        (mouse, screen): ((i32, i32), (i32, i32)),
        stacks: &mut Vec<Stack>,
        tooltip: &ItemTooltip,
        b: &ruthenium_sim::tooltip::bundle::Bundle,
    ) {
        use super::bundle::{self, BarText, Op};
        let mut parts: Vec<Part> = (tooltip.lines.iter())
            .map(|l| Part::Line(memory.lines(l, Wrap::Single, font, lang)[0].clone()))
            .collect();
        // (`setTooltipForNextFrame` puts a tooltip's picture second, under the name.)
        parts.insert(parts.len().min(1), Part::Slots);
        let words = memory.lines(
            &bundle::EMPTY_DESCRIPTION,
            Wrap::Split(bundle::WIDTH),
            font,
            lang,
        );
        let lines = words.len() as i32;
        let sizes: Vec<(i32, i32)> = (parts.iter())
            .map(|p| match p {
                Part::Line(l) => (l.width, LINE),
                Part::Slots => (bundle::WIDTH, bundle::height(b.items.len(), lines)),
            })
            .collect();
        let ((w, h), tops) = arrange(&sizes);
        let (x, y) = place(mouse, screen, (w, h));
        let s = &sprites.container;
        let (background, frame) = tooltip
            .style
            .as_deref()
            .and_then(|style| s.tooltip_styles.get(style))
            .unwrap_or((&s.tooltip_background, &s.tooltip_frame));
        let (x0, y0) = (x - AROUND, y - AROUND);
        let (pw, ph) = (w + 2 * AROUND, h + 2 * AROUND);
        self.under
            .blit(background, sprites.texture, x0, y0, pw, ph, WHITE);
        self.under
            .blit(frame, sprites.texture, x0, y0, pw, ph, WHITE);
        // `GuiGraphicsExtractor.tooltip`: every part's text, then every part's picture.
        let mut at = 0;
        for (part, top) in parts.iter().zip(&tops) {
            match part {
                Part::Line(l) => self.styled(l, [0, 0], 1, x, y + top, WHITE, true),
                Part::Slots => at = *top,
            }
        }
        for op in bundle::bundle_ops(b, (x, y + at, w), lines) {
            match op {
                Op::Sprite(name, sx, sy, sw, sh) => {
                    let info = &s.bundle[bundle::sprite(name)];
                    let list = if bundle::under_items(name) {
                        &mut self.under
                    } else {
                        &mut self.over
                    };
                    list.blit(info, sprites.texture, sx, sy, sw, sh, WHITE);
                }
                Op::Item(i, ix, iy, _) => self.item(stacks, b.items[i].clone(), ix, iy, 0.0),
                Op::Decorations(i, ix, iy) => {
                    self.decorations(font, &b.items[i], ix, iy, None, 0.0);
                }
                Op::Hidden(n, cx, cy) => {
                    let width = super::super::text_width(font, &format!("+{n}"));
                    self.text(format_args!("+{n}"), cx - width / 2, cy, WHITE, true);
                }
                Op::Bar(t, cx, cy) => {
                    let text = match t {
                        BarText::Full => &bundle::FULL,
                        BarText::Empty => &bundle::EMPTY,
                    };
                    let line = memory.lines(text, Wrap::Single, font, lang)[0].clone();
                    self.styled(&line, [0, 0], 1, cx - line.width / 2, cy, WHITE, true);
                }
                Op::Words(wx, wy) => {
                    for (i, line) in words.iter().enumerate() {
                        let ly = wy + i as i32 * bundle::WORDS_LINE;
                        self.styled(line, [0, 0], 1, wx, ly, bundle::DESCRIPTION_COLOUR, true);
                    }
                }
                Op::Name(cx, ny) => {
                    let Some(name) = &b.selected_name else {
                        continue;
                    };
                    let line = memory.lines(name, Wrap::Single, font, lang)[0].clone();
                    let style = b.selected_style.as_deref();
                    let at = (cx - line.width / 2, ny);
                    self.tooltip_text(sprites, &[line], false, style, at, screen);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tooltip_is_as_large_as_its_lines() {
        // One line: eight units. More: ten each, the gap under the first among them.
        assert_eq!(size([40].into_iter()), (40, 8));
        assert_eq!(size([40, 90].into_iter()), (90, 20));
        assert_eq!(size([40, 90, 12, 0].into_iter()), (90, 40));
        assert_eq!([0, 1, 2, 3].map(line_y), [0, 12, 22, 32]);
    }

    #[test]
    fn a_tooltip_with_slots_is_laid_out_as_the_games_with_a_picture() {
        // Lines alone: as `size` and `line_y` have them.
        assert_eq!(arrange(&[(40, LINE)]), ((40, 8), vec![0]));
        assert_eq!(
            arrange(&[(40, LINE), (90, LINE), (12, LINE)]),
            ((90, 30), vec![0, 12, 22])
        );
        // A shulker box's slots under its name, then a line: the gap under the name.
        let slots = slots_size(27, 9);
        assert_eq!(slots, (162, 56));
        assert_eq!(
            arrange(&[(70, LINE), slots, (100, LINE)]),
            ((162, 76), vec![0, 12, 68])
        );
        // A hopper's row, the last part: all of its height counts.
        assert_eq!(slots_size(5, 5), (90, 20));
        assert_eq!(
            arrange(&[(30, LINE), slots_size(5, 5)]),
            ((90, 30), vec![0, 12])
        );
    }

    #[test]
    fn container_preview_tints_gently_and_shortens_large_counts() {
        // Halfway to white: white stays white, black a mid grey.
        assert_eq!(dye_tint(0xFFFFFF), 0xFFFF_FFFF);
        assert_eq!(dye_tint(0x1D1D21), 0xFF8E_8E90);
        assert_eq!(dye_tint(0x3C44AA), 0xFF9E_A2D5);
        // Up to three digits as the game writes them; then thousands, millions, billions,
        // rounded down.
        let counts = [
            1,
            99,
            999,
            1000,
            1728,
            1999,
            9999,
            10_000,
            25_344,
            999_999,
            1_000_000,
            1_290_000,
            9_999_999,
            10_000_000,
            999_999_999,
            1_000_000_000,
            i32::MAX,
        ];
        assert_eq!(
            counts.map(short_count),
            [
                None,
                None,
                None,
                Some("1.0k".to_owned()),
                Some("1.7k".to_owned()),
                Some("1.9k".to_owned()),
                Some("9.9k".to_owned()),
                Some("10k".to_owned()),
                Some("25k".to_owned()),
                Some("999k".to_owned()),
                Some("1.0m".to_owned()),
                Some("1.2m".to_owned()),
                Some("9.9m".to_owned()),
                Some("10m".to_owned()),
                Some("999m".to_owned()),
                Some("1.0b".to_owned()),
                Some("2.1b".to_owned()),
            ]
        );
    }

    #[test]
    fn short_counts_fit_inside_their_slot() {
        let (sx, sy) = (40, 20);
        // Fits at unit scale: right-aligned to the slot's right edge, vanilla y.
        for width in [6, 12, 17, 18] {
            let (cx, cy, scale) = place_short_count(sx, sy, width);
            assert_eq!(scale, 1.0, "width {width}");
            assert_eq!(cx, (sx + SLOT - width) as f32, "width {width}");
            assert_eq!(cy, (sy + 1 + 6 + 3) as f32, "width {width}");
            assert!(cx >= sx as f32, "width {width}");
            assert_eq!(cx + width as f32 * scale, (sx + SLOT) as f32);
        }
        // Wider than 18 units (e.g. "1.7k" = 19, "1.2m" = 20, "100k" = 23, uniform-6 = 24):
        // scaled down so left edge stays at sx and right/bottom edges align with the slot.
        for width in [19, 20, 23, 24, 30] {
            let (cx, cy, scale) = place_short_count(sx, sy, width);
            assert!(scale < 1.0 && scale > 0.0, "width {width}");
            assert_eq!(cx, sx as f32, "width {width}");
            assert!(
                (cx + width as f32 * scale - (sx + SLOT) as f32).abs() < 1e-4,
                "width {width}"
            );
            assert!(cy > sy as f32, "width {width}");
            assert!(
                (cy + 8.0 * scale - (sy + SLOT) as f32).abs() < 1e-4,
                "width {width}"
            );
        }
    }

    #[test]
    fn a_tooltip_stays_on_the_screen() {
        let screen = (320, 240);
        // Right of the pointer and above it.
        assert_eq!(place((100, 100), screen, (50, 30)), (112, 88));
        // What would cross the right edge goes left of the pointer, to the edge at most.
        assert_eq!(place((300, 100), screen, (50, 30)), (238, 88));
        assert_eq!(place((258, 100), screen, (50, 30)), (270, 88));
        assert_eq!(place((259, 100), screen, (50, 30)), (197, 88));
        assert_eq!(place((300, 100), screen, (310, 30)), (4, 88));
        // What would cross the bottom is moved up to it, with three units to spare.
        assert_eq!(place((100, 230), screen, (50, 30)), (112, 207));
        assert_eq!(place((100, 219), screen, (50, 30)), (112, 207));
        assert_eq!(place((100, 218), screen, (50, 30)), (112, 206));
        // The top is not kept from.
        assert_eq!(place((100, 2), screen, (50, 30)), (112, -10));
    }

    #[test]
    fn written_book_tooltip_applies_nick_hider_to_title_and_author() {
        use ruthenium_assets::font::Glyph;
        use ruthenium_assets::meta::GuiScaling;
        use ruthenium_protocol::nbt::{Compound, Tag};
        use ruthenium_protocol::text::nick::NickSwap;
        use std::collections::HashMap;

        let font = Font::of_glyphs((' '..='~').map(|c| {
            (
                c,
                Glyph {
                    advance: 6.0,
                    ..Glyph::MISSING
                },
            )
        }));
        let lang: HashMap<String, String> = [
            ("book.byAuthor", "by %1$s"),
            ("book.generation.0", "Original"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let sprites = HudSprites::with(1, |_| SpriteInfo {
            uv: [0.0, 0.0, 1.0, 1.0],
            width: 16,
            height: 16,
            scaling: GuiScaling::Stretch,
        });

        let mut author = Compound::new();
        author.put("translate", Tag::String("book.byAuthor".into()));
        author.put("with", Tag::List(vec![Tag::String("Developer".into())]));
        author.put("color", Tag::String("gray".into()));
        let mut generation = Compound::new();
        generation.put("translate", Tag::String("book.generation.0".into()));
        generation.put("color", Tag::String("gray".into()));

        let tip = ItemTooltip {
            slot: 0,
            lines: vec![
                Arc::new(Tag::String("Developer's Journal".into())),
                Arc::new(Tag::Compound(author)),
                Arc::new(Tag::Compound(generation)),
            ],
            style: None,
            bundle: None,
            contents: None,
        };
        let mut memory = HudMemory::default();
        let nick = NickSwap::new("Developer", "You").unwrap();
        memory.nick_set(Some(&nick));

        let view = ruthenium_sim::session::ContainerView {
            serial: 1,
            kind: ruthenium_sim::menu::Kind::Inventory,
            title: Some(Arc::new(Tag::String(String::new()))),
            image_width: 176,
            image_height: 166,
            slots: Vec::new(),
            stacks: Vec::new(),
            carried: Stack::empty(),
            data: Vec::new(),
            screen: ruthenium_sim::menu::screen::View {
                left: 0,
                top: 0,
                hovered: None,
                quick_craft: None,
            },
            tooltip: None,
            cooldowns: Vec::new(),
            creative: None,
            recipe_book: None,
            station: None,
            work: None,
        };
        let draw = ContainerDraw {
            view: &view,
            width: 320,
            height: 240,
            mouse: (40, 40),
            background: None,
            recipe_book_background: None,
            partial: 0.0,
            alt_font: None,
            preview: None,
            map_pictures: None,
            gui_banner_pictures: None,
        };

        let mut layout = HudLayout::new();
        let mut stacks = Vec::new();
        layout.tooltip_item(
            &sprites,
            &font,
            &lang,
            &mut memory,
            &draw,
            &mut stacks,
            &tip,
        );
        let shown: Vec<String> = layout.texts[..layout.texts_used]
            .iter()
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect()
            })
            .collect();
        assert_eq!(shown, vec!["You's Journal", "by You", "Original"]);

        // Turning Nick Hider off immediately restores the original title and author.
        memory.nick_set(None);
        layout.clear();
        layout.tooltip_item(
            &sprites,
            &font,
            &lang,
            &mut memory,
            &draw,
            &mut stacks,
            &tip,
        );
        let shown_off: Vec<String> = layout.texts[..layout.texts_used]
            .iter()
            .map(|t| {
                t.line
                    .as_ref()
                    .unwrap()
                    .chars
                    .iter()
                    .map(|(c, _)| *c)
                    .collect()
            })
            .collect();
        assert_eq!(
            shown_off,
            vec!["Developer's Journal", "by Developer", "Original"]
        );
    }
}
