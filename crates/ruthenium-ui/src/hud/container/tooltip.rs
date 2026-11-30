//! An item's tooltip (`GuiGraphicsExtractor.tooltip` as `setTooltipForNextFrame` asks
//! for a stack's: a line each, a gap under the first, `DefaultTooltipPositioner`,
//! `TooltipRenderUtil`), in the sprites of the stack's `tooltip_style` if it names any.

use ruthenium_assets::Font;
use ruthenium_protocol::text::Lang;
use ruthenium_sim::session::ItemTooltip;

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

    /// The tooltip of the stack under the pointer.
    pub(super) fn tooltip_item(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
        tooltip: &ItemTooltip,
    ) {
        if tooltip.lines.is_empty() {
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
}
