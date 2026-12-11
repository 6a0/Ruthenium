//! Ruthenium's Crosshair module, drawn in the game's crosshair's place
//! (`Hud.extractCrosshair`, client/gui/Hud.java:440): a shape of whole GUI units about the
//! middle unit of the game's own crosshair (its 15 by 15 sprite stands at
//! `(guiWidth - 15) / 2`, Hud.java:447, and its middle is its eighth column and row),
//! in a colour, with an optional dark edge, inverting what is behind it as the game's
//! does or blended over it; and the attack indicator under it as the game draws it, in the
//! crosshair's colour, or not at all.
//!
//! It shows when the game's would (the caller's [`super::HudLayout`] decides that), so
//! never in the third person.

use super::{AttackIndicator, HudSprites, HudView, WHITE};
use crate::draw::DrawList;

/// What the crosshair is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrosshairShape {
    /// The game's own picture (a resource pack's, if it has one), in the colour.
    Sprite,
    /// Four arms about the middle (and the middle too when they have no gap).
    #[default]
    Cross,
    /// The middle alone, as wide as the arms are thick.
    Dot,
    /// A ring as far out as the arms are long.
    Circle,
    /// The four arms and the middle, whatever the gap.
    CrossDot,
    /// The arms but the upper one.
    T,
}

/// The attack indicator under the crosshair (only where the game's Attack Indicator
/// option puts it there).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndicatorStyle {
    /// The game's own pictures, as it draws them.
    #[default]
    Vanilla,
    /// A bar of the same size and place in the crosshair's colour, its ground fainter.
    Tinted,
    Hidden,
}

/// How the Crosshair module draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrosshairStyle {
    pub shape: CrosshairShape,
    /// GUI units between the middle and each arm.
    pub gap: i32,
    /// How long each arm is, and the ring's radius, in GUI units.
    pub length: i32,
    /// How thick the arms and the ring are, and how wide the dot is.
    pub thickness: i32,
    /// `0xAARRGGBB`.
    pub colour: u32,
    /// The colour of a unit wide edge around the shape and the bar (not the sprite).
    pub outline: Option<u32>,
    /// Turns what is behind it to its opposite, as the game's crosshair does
    /// (`RenderPipelines.CROSSHAIR`'s ONE_MINUS_DST_COLOR, ONE_MINUS_SRC_COLOR): the
    /// colour is what is inverted by (white: fully).
    pub invert: bool,
    pub indicator: IndicatorStyle,
}

impl Default for CrosshairStyle {
    /// The game's picture's shape: arms four units long and one thick, no gap.
    fn default() -> CrosshairStyle {
        CrosshairStyle {
            shape: CrosshairShape::Cross,
            gap: 0,
            length: 4,
            thickness: 1,
            colour: WHITE,
            outline: None,
            invert: true,
            indicator: IndicatorStyle::Vanilla,
        }
    }
}

/// The settings' largest values: what the grid has room for.
pub const CROSSHAIR_MAX_GAP: i32 = 10;
pub const CROSSHAIR_MAX_LENGTH: i32 = 15;
pub const CROSSHAIR_MAX_THICKNESS: i32 = 5;
/// From the middle unit to the grid's edge: the arms, the edge around them, and the
/// indicator sixteen units below.
const REACH: i32 = CROSSHAIR_MAX_GAP + CROSSHAIR_MAX_LENGTH + CROSSHAIR_MAX_THICKNESS + 2;

/// Units of the GUI about a middle one, each empty (0) or in a colour.
struct Cells {
    cells: Vec<u32>,
}

impl Cells {
    const SIDE: i32 = 2 * REACH + 1;

    fn new() -> Cells {
        Cells {
            cells: vec![0; (Self::SIDE * Self::SIDE) as usize],
        }
    }

    fn index(dx: i32, dy: i32) -> Option<usize> {
        let (x, y) = (dx + REACH, dy + REACH);
        ((0..Self::SIDE).contains(&x) && (0..Self::SIDE).contains(&y))
            .then(|| (y * Self::SIDE + x) as usize)
    }

    fn get(&self, dx: i32, dy: i32) -> u32 {
        Self::index(dx, dy).map_or(0, |i| self.cells[i])
    }

    fn set(&mut self, dx: i32, dy: i32, colour: u32) {
        if let Some(i) = Self::index(dx, dy) {
            self.cells[i] = colour;
        }
    }

    /// Fills `x0..x1` by `y0..y1` from the middle.
    fn rect(&mut self, [x0, y0, x1, y1]: [i32; 4], colour: u32) {
        for dy in y0..y1 {
            for dx in x0..x1 {
                self.set(dx, dy, colour);
            }
        }
    }

    /// The units that touch a filled one (sides or corners) and are not filled.
    fn edge(&self, colour: u32) -> Cells {
        let mut edge = Cells::new();
        for dy in -REACH..=REACH {
            for dx in -REACH..=REACH {
                if self.get(dx, dy) != 0 {
                    continue;
                }
                let touches = (-1..=1).any(|y| (-1..=1).any(|x| self.get(dx + x, dy + y) != 0));
                if touches {
                    edge.set(dx, dy, colour);
                }
            }
        }
        edge
    }

    /// The filled units as rows of rectangles, each run of one colour one rectangle:
    /// `(left, top, width, colour)` from the middle, a unit high.
    fn runs(&self) -> Vec<(i32, i32, i32, u32)> {
        let mut out = Vec::new();
        for dy in -REACH..=REACH {
            let mut dx = -REACH;
            while dx <= REACH {
                let colour = self.get(dx, dy);
                let start = dx;
                while dx <= REACH && self.get(dx, dy) == colour {
                    dx += 1;
                }
                if colour != 0 {
                    out.push((start, dy, dx - start, colour));
                }
            }
        }
        out
    }
}

/// `colour` as the inverting blend takes it: its alpha in its red, green and blue (the
/// blend reads no alpha), opaque.
fn premultiplied(colour: u32) -> u32 {
    let a = colour >> 24;
    let channel = |shift: u32| ((((colour >> shift) & 0xFF) * a + 127) / 255) << shift;
    0xFF00_0000 | channel(16) | channel(8) | channel(0)
}

/// `colour` at a third of its strength.
fn fainter(colour: u32) -> u32 {
    (((colour >> 24) / 3) << 24) | (colour & 0x00FF_FFFF)
}

/// The shape's units from the middle one (not the sprite's).
fn shape(style: &CrosshairStyle, cells: &mut Cells) {
    let colour = style.colour;
    let t = style.thickness.clamp(1, CROSSHAIR_MAX_THICKNESS);
    let gap = style.gap.clamp(0, CROSSHAIR_MAX_GAP);
    let length = style.length.clamp(1, CROSSHAIR_MAX_LENGTH);
    // The middle block: an even thickness leans to the right and down.
    let (lo, hi) = (-(t - 1) / 2, t / 2 + 1);
    let middle = [lo, lo, hi, hi];
    let arms = |cells: &mut Cells, up: bool| {
        let (near, far) = (hi + gap, hi + gap + length);
        let (near_lo, far_lo) = (lo - gap - length, lo - gap);
        cells.rect([near, lo, far, hi], colour);
        cells.rect([near_lo, lo, far_lo, hi], colour);
        cells.rect([lo, near, hi, far], colour);
        if up {
            cells.rect([lo, near_lo, hi, far_lo], colour);
        }
    };
    match style.shape {
        CrosshairShape::Sprite => {}
        CrosshairShape::Cross | CrosshairShape::T => {
            arms(cells, style.shape == CrosshairShape::Cross);
            if gap == 0 {
                cells.rect(middle, colour);
            }
        }
        CrosshairShape::CrossDot => {
            arms(cells, true);
            cells.rect(middle, colour);
        }
        CrosshairShape::Dot => cells.rect(middle, colour),
        CrosshairShape::Circle => {
            let half = 0.5 * t as f32 + 1e-3;
            for dy in -REACH..=REACH {
                for dx in -REACH..=REACH {
                    let d = (dx as f32).hypot(dy as f32);
                    if (d - length as f32).abs() <= half {
                        cells.set(dx, dy, colour);
                    }
                }
            }
        }
    }
}

/// The units the crosshair of `style` fills, from the middle one, row by row: for a
/// picture of it. The game's picture (`Sprite`) is pictured by its shape, the default
/// style's arms.
pub fn crosshair_units(style: &CrosshairStyle) -> Vec<[i32; 2]> {
    let mut cells = Cells::new();
    if style.shape == CrosshairShape::Sprite {
        shape(&CrosshairStyle::default(), &mut cells);
    } else {
        shape(style, &mut cells);
    }
    cells
        .runs()
        .into_iter()
        .flat_map(|(x, y, w, _)| (x..x + w).map(move |x| [x, y]))
        .collect()
}

/// Draws the crosshair of `style` where the game's goes: what inverts into `invert`
/// (the game's crosshair's list), the rest into `over` (blended, drawn after it).
/// Returns whether the game's own attack indicator is still to be drawn (where the
/// game's option puts it).
pub(super) fn draw(
    style: &CrosshairStyle,
    s: &HudSprites,
    v: &HudView<'_>,
    invert: &mut DrawList,
    over: &mut DrawList,
) -> bool {
    // The middle unit: the sprite's eighth column and row (Hud.java:447).
    let (cx, cy) = ((v.width - 15) / 2 + 7, (v.height - 15) / 2 + 7);
    let mut cells = Cells::new();
    shape(style, &mut cells);
    if style.shape == CrosshairShape::Sprite {
        let colour = if style.invert {
            premultiplied(style.colour)
        } else {
            style.colour
        };
        let list = if style.invert {
            &mut *invert
        } else {
            &mut *over
        };
        list.blit(&s.crosshair, s.texture, cx - 7, cy - 7, 15, 15, colour);
    }
    let indicator = v.options.attack_indicator == AttackIndicator::Crosshair;
    if indicator && style.indicator == IndicatorStyle::Tinted {
        // Where the game's stands (Hud.java:458): its bar's two middle rows, and the
        // small cross under it when it is full.
        let h = v.hud;
        let (x, y) = (v.width / 2 - 8 - cx, v.height / 2 - 7 + 16 - cy);
        let full = h.target_alive && h.attack_strength >= 1.0 && h.attack_delay > 5.0;
        if full {
            cells.rect([x, y + 1, x + 16, y + 3], style.colour);
            cells.rect([x + 7, y + 5, x + 10, y + 6], style.colour);
            cells.rect([x + 8, y + 4, x + 9, y + 7], style.colour);
        } else if h.attack_strength < 1.0 {
            let progress = ((h.attack_strength * 17.0) as i32).min(16);
            cells.rect([x, y + 1, x + 16, y + 3], fainter(style.colour));
            cells.rect([x, y + 1, x + progress, y + 3], style.colour);
        }
    }
    let edge = style.outline.map(|colour| cells.edge(colour));
    for (dx, dy, w, colour) in cells.runs() {
        let (x, y) = (cx + dx, cy + dy);
        if style.invert {
            invert.fill(x, y, x + w, y + 1, premultiplied(colour));
        } else {
            over.fill(x, y, x + w, y + 1, colour);
        }
    }
    // (Around the filled units, never over them: it may be drawn before or after them.)
    for (dx, dy, w, colour) in edge.iter().flat_map(Cells::runs) {
        let (x, y) = (cx + dx, cy + dy);
        over.fill(x, y, x + w, y + 1, colour);
    }
    style.indicator == IndicatorStyle::Vanilla
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Instant;

    use ruthenium_assets::Font;
    use ruthenium_assets::meta::GuiScaling;
    use ruthenium_sim::hud::HudRecord;

    use super::*;
    use crate::draw::SpriteInfo;
    use crate::hud::{HudHealth, HudLayout, HudMemory, HudOptions};

    /// Where the game's crosshair picture stands on a GUI of 427 by 240, and its middle.
    const SPRITE: [i32; 2] = [206, 112];
    const MIDDLE: [i32; 2] = [213, 119];

    fn survivor() -> HudRecord {
        HudRecord {
            survival: true,
            health: 20.0,
            attack_strength: 1.0,
            attack_delay: 12.5,
            ..HudRecord::default()
        }
    }

    /// The HUD on a GUI of 427 by 240, the sprites each named by the first of its
    /// coordinates.
    fn lay(hud: &HudRecord, options: HudOptions) -> (HudLayout, Vec<String>) {
        let names = std::cell::RefCell::new(Vec::new());
        let sprites = HudSprites::with(7, |id| {
            let mut names = names.borrow_mut();
            names.push(id.path().to_owned());
            let n = (names.len() - 1) as f32;
            SpriteInfo {
                uv: [n, 0.0, n + 1.0, 1.0],
                width: 16,
                height: 16,
                scaling: GuiScaling::Stretch,
            }
        });
        let view = HudView {
            hud,
            partial: 0.0,
            width: 427,
            height: 240,
            millis: 5000,
            now: Instant::now(),
            options,
            chat: None,
            extras: None,
        };
        let mut layout = HudLayout::new();
        let font = Font::of_glyphs(std::iter::empty());
        let (mut health, mut memory) = (HudHealth::default(), HudMemory::default());
        layout.build(&sprites, &font, &(), &view, &mut health, &mut memory);
        (layout, names.into_inner())
    }

    fn styled(style: CrosshairStyle) -> HudOptions {
        HudOptions {
            crosshair_style: Some(style),
            ..HudOptions::default()
        }
    }

    /// The units a list fills, from the middle unit, each with its colour (a later fill
    /// over an earlier one would show as a second colour: it panics).
    fn units(list: &DrawList) -> BTreeMap<(i32, i32), u32> {
        let mut out = BTreeMap::new();
        for q in list
            .quads()
            .iter()
            .filter(|q| q.texture == crate::NO_TEXTURE)
        {
            let [x0, y0, x1, y1] = q.rect.map(|v| v as i32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let old = out.insert((x - MIDDLE[0], y - MIDDLE[1]), q.color);
                    assert!(old.is_none(), "({x}, {y}) is filled twice");
                }
            }
        }
        out
    }

    /// The units as a picture, a row a line: `#` filled, `.` not.
    fn picture(units: &BTreeMap<(i32, i32), u32>, reach: i32) -> Vec<String> {
        (-reach..=reach)
            .map(|y| {
                (-reach..=reach)
                    .map(|x| {
                        if units.contains_key(&(x, y)) {
                            '#'
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_default_cross_is_the_games_picture_unit_for_unit() {
        let (layout, _) = lay(&survivor(), styled(CrosshairStyle::default()));
        let drawn = units(&layout.crosshair);
        // hud/crosshair.png: arms of four about the middle, a unit thick.
        assert_eq!(
            picture(&drawn, 5),
            [
                "...........",
                ".....#.....",
                ".....#.....",
                ".....#.....",
                ".....#.....",
                ".#########.",
                ".....#.....",
                ".....#.....",
                ".....#.....",
                ".....#.....",
                "...........",
            ]
        );
        // White, inverting, and nothing blended: as the game's.
        assert!(drawn.values().all(|c| *c == WHITE));
        assert!(units(&layout.under).keys().all(|(_, y)| *y > 50));
        // The middle is the sprite's eighth column and row, on an odd GUI as well.
        assert_eq!(MIDDLE, [SPRITE[0] + 7, SPRITE[1] + 7]);
    }

    #[test]
    fn shapes_take_the_gap_the_length_and_the_thickness() {
        let drawn = |style: CrosshairStyle| {
            let (layout, _) = lay(&survivor(), styled(style));
            picture(&units(&layout.crosshair), 4)
        };
        let base = CrosshairStyle {
            gap: 1,
            length: 2,
            ..CrosshairStyle::default()
        };
        // A gap leaves the middle out, unless the dot is asked for.
        assert_eq!(
            drawn(base),
            [
                ".........",
                "....#....",
                "....#....",
                ".........",
                ".##...##.",
                ".........",
                "....#....",
                "....#....",
                ".........",
            ]
        );
        let cross_dot = drawn(CrosshairStyle {
            shape: CrosshairShape::CrossDot,
            ..base
        });
        assert_eq!(cross_dot[4], ".##.#.##.");
        // The T has no upper arm.
        let t = drawn(CrosshairStyle {
            shape: CrosshairShape::T,
            ..base
        });
        assert_eq!(t[1..3], [".........", "........."]);
        assert_eq!(t[6], "....#....");
        // Two units thick: the arms and the dot lean right and down from the middle.
        let thick = drawn(CrosshairStyle {
            shape: CrosshairShape::CrossDot,
            thickness: 2,
            ..base
        });
        assert_eq!(
            thick,
            [
                ".........",
                "....##...",
                "....##...",
                ".........",
                ".##.##.##",
                ".##.##.##",
                ".........",
                "....##...",
                "....##...",
            ]
        );
        let dot = drawn(CrosshairStyle {
            shape: CrosshairShape::Dot,
            thickness: 3,
            ..base
        });
        assert_eq!(dot[3..6], ["...###...", "...###...", "...###..."]);
        assert_eq!(dot.iter().filter(|r| r.contains('#')).count(), 3);
        // A ring of radius three: through the four points three out, closed, hollow.
        let ring = drawn(CrosshairStyle {
            shape: CrosshairShape::Circle,
            length: 3,
            ..base
        });
        assert_eq!(
            ring,
            [
                ".........",
                "...###...",
                "..#...#..",
                ".#.....#.",
                ".#.....#.",
                ".#.....#.",
                "..#...#..",
                "...###...",
                ".........",
            ]
        );
    }

    #[test]
    fn the_colour_inverts_by_its_strength_or_is_blended_with_an_edge_around() {
        let red = CrosshairStyle {
            colour: 0x80FF_0000,
            ..CrosshairStyle::default()
        };
        let (layout, _) = lay(&survivor(), styled(red));
        // Inverting reads no alpha: the colour is weakened by it instead.
        assert!(units(&layout.crosshair).values().all(|c| *c == 0xFF80_0000));
        let blended = CrosshairStyle {
            invert: false,
            outline: Some(0xFF00_0000),
            ..red
        };
        let (layout, _) = lay(&survivor(), styled(blended));
        assert!(layout.crosshair.quads().is_empty());
        let under = units(&layout.under);
        let near: BTreeMap<(i32, i32), u32> = under
            .iter()
            .filter(|((x, y), _)| x.abs() <= 6 && y.abs() <= 6)
            .map(|(k, v)| (*k, *v))
            .collect();
        // The plus in its own colour, every unit beside or across a corner from it
        // black, and nothing else (no unit twice: see `units`).
        assert_eq!(near.values().filter(|c| **c == 0x80FF_0000).count(), 17);
        assert_eq!(near[&(0, 0)], 0x80FF_0000);
        for (&(x, y), &c) in &near {
            let on = (x == 0 && y.abs() <= 4) || (y == 0 && x.abs() <= 4);
            assert_eq!(c == 0x80FF_0000, on, "({x}, {y})");
        }
        assert_eq!(near[&(0, -5)], 0xFF00_0000);
        assert_eq!(near[&(1, -4)], 0xFF00_0000);
        assert_eq!(near[&(1, 1)], 0xFF00_0000);
        assert!(!near.contains_key(&(2, 2)) && !near.contains_key(&(0, -6)));
        // An edge around an inverting crosshair is blended, beside it.
        let (layout, _) = lay(
            &survivor(),
            styled(CrosshairStyle {
                outline: Some(0xFF00_0000),
                ..CrosshairStyle::default()
            }),
        );
        let (inverted, edge) = (units(&layout.crosshair), units(&layout.under));
        assert_eq!(inverted.len(), 17);
        assert!(edge.contains_key(&(1, 1)) && inverted.keys().all(|k| !edge.contains_key(k)));
    }

    #[test]
    fn the_games_picture_can_be_tinted() {
        let sprite = CrosshairStyle {
            shape: CrosshairShape::Sprite,
            colour: 0xFF55_FF55,
            ..CrosshairStyle::default()
        };
        let (layout, names) = lay(&survivor(), styled(sprite));
        let quads = layout.crosshair.quads();
        assert_eq!(quads.len(), 1);
        assert_eq!(names[quads[0].uv[0] as usize], "hud/crosshair");
        assert_eq!(quads[0].rect, [206.0, 112.0, 221.0, 127.0]);
        assert_eq!(quads[0].color, 0xFF55_FF55);
        let (layout, _) = lay(
            &survivor(),
            styled(CrosshairStyle {
                invert: false,
                ..sprite
            }),
        );
        assert!(layout.crosshair.quads().is_empty());
        assert_eq!(layout.under.quads()[0].rect, [206.0, 112.0, 221.0, 127.0]);
    }

    #[test]
    fn the_attack_indicator_is_the_games_or_a_bar_in_the_colour_or_none() {
        let charging = HudRecord {
            attack_strength: 0.5,
            ..survivor()
        };
        let sprites = |options: HudOptions| {
            let (layout, names) = lay(&charging, options);
            layout
                .crosshair
                .quads()
                .iter()
                .filter(|q| q.texture != crate::NO_TEXTURE)
                .map(|q| names[q.uv[0] as usize].clone())
                .collect::<Vec<String>>()
        };
        // The game's own, under a crosshair of the module's.
        assert_eq!(
            sprites(styled(CrosshairStyle::default())),
            [
                "hud/crosshair_attack_indicator_background",
                "hud/crosshair_attack_indicator_progress"
            ]
        );
        let hidden = CrosshairStyle {
            indicator: IndicatorStyle::Hidden,
            ..CrosshairStyle::default()
        };
        assert!(sprites(styled(hidden)).is_empty());
        assert_eq!(units(&lay(&charging, styled(hidden)).0.crosshair).len(), 17);
        // A bar where the game's stands (sixteen units, from x = 205, y = 129), its
        // first eight in the colour and the rest at a third of its strength.
        let tinted = CrosshairStyle {
            indicator: IndicatorStyle::Tinted,
            invert: false,
            colour: 0xFFFF_AA00,
            ..CrosshairStyle::default()
        };
        let (layout, _) = lay(&charging, styled(tinted));
        let bar: BTreeMap<(i32, i32), u32> = units(&layout.under)
            .into_iter()
            .filter(|((_, y), _)| *y > 5 && *y < 20)
            .collect();
        let (x0, y0) = (205 - MIDDLE[0], 129 - MIDDLE[1]);
        assert_eq!(bar.len(), 32);
        for x in 0..16 {
            let lit = if x < 8 { 0xFFFF_AA00 } else { 0x55FF_AA00 };
            assert_eq!(bar[&(x0 + x, y0 + 1)], lit, "{x}");
            assert_eq!(bar[&(x0 + x, y0 + 2)], lit, "{x}");
        }
        assert!(sprites(styled(tinted)).is_empty());
        // As the game's fills it: (int)(strength * 17) units, five at 0.3.
        let early = HudRecord {
            attack_strength: 0.3,
            ..survivor()
        };
        let lit = units(&lay(&early, styled(tinted)).0.under)
            .into_iter()
            .filter(|((_, y), c)| *y == y0 + 1 && *c == 0xFFFF_AA00)
            .count();
        assert_eq!(lit, 5);
        // Full, on something alive: the whole bar and the small cross under it.
        let aimed = HudRecord {
            target_alive: true,
            ..survivor()
        };
        let (layout, _) = lay(&aimed, styled(tinted));
        let full = units(&layout.under);
        assert_eq!(full.len(), 17 + 32 + 5);
        assert!(full.contains_key(&(x0 + 8, y0 + 4)) && full.contains_key(&(x0 + 7, y0 + 5)));
        // At rest, nothing under the crosshair.
        assert_eq!(units(&lay(&survivor(), styled(tinted)).0.under).len(), 17);
        // Not where the game's option puts the indicator beside the hotbar, or nowhere.
        for elsewhere in [AttackIndicator::Hotbar, AttackIndicator::Off] {
            let options = HudOptions {
                attack_indicator: elsewhere,
                ..styled(tinted)
            };
            let (layout, _) = lay(&charging, options);
            let near = units(&layout.under)
                .into_iter()
                .filter(|((_, y), _)| *y < 20)
                .count();
            assert_eq!(near, 17, "{elsewhere:?}");
            let options = HudOptions {
                attack_indicator: elsewhere,
                ..styled(CrosshairStyle::default())
            };
            assert!(sprites(options).is_empty(), "{elsewhere:?}");
        }
    }

    #[test]
    fn it_hides_where_the_games_crosshair_does() {
        let style = styled(CrosshairStyle {
            invert: false,
            outline: Some(0xFF00_0000),
            ..CrosshairStyle::default()
        });
        let spectator = HudRecord {
            spectator: true,
            ..survivor()
        };
        let (layout, _) = lay(&spectator, style);
        assert!(layout.crosshair.quads().is_empty() && layout.under.quads().is_empty());
        let off = HudOptions {
            crosshair: false,
            ..style
        };
        let (layout, _) = lay(&survivor(), off);
        assert!(units(&layout.under).keys().all(|(_, y)| *y > 50));
    }

    /// A picture's units are the shape's: the cross with its middle, the dot as wide as
    /// the arms are thick, the game's picture as the default arms.
    #[test]
    fn its_units_are_the_shapes() {
        let style = |shape| CrosshairStyle {
            shape,
            length: 2,
            ..CrosshairStyle::default()
        };
        let cross = crosshair_units(&style(CrosshairShape::Cross));
        assert_eq!(cross.len(), 9);
        assert!(cross.contains(&[0, 0]) && cross.contains(&[-2, 0]) && cross.contains(&[0, 2]));
        let t = crosshair_units(&style(CrosshairShape::T));
        assert!(!t.contains(&[0, -1]) && t.len() == 7);
        let dot = crosshair_units(&CrosshairStyle {
            thickness: 3,
            ..style(CrosshairShape::Dot)
        });
        assert_eq!(dot.len(), 9);
        let sprite = crosshair_units(&style(CrosshairShape::Sprite));
        assert_eq!(sprite, crosshair_units(&CrosshairStyle::default()));
        assert_eq!(sprite.len(), 17);
    }
}
