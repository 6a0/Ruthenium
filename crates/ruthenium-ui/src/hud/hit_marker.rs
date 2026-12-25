//! Ruthenium's Hit Indicator: a brief mark about the crosshair's middle when the server
//! has taken one of the player's own hits (its damage event, `ruthenium_sim::hits`), in
//! another colour when the target died of it. A shape of whole GUI units about the
//! middle unit of the game's crosshair (Hud.java:447): four short diagonal strokes, four
//! straight ones, a ring or a diamond; blended over what is behind it, fading out.
//!
//! It shows where the crosshair would (the caller decides that), whatever draws the
//! crosshair.

use ruthenium_sim::hud::HudRecord;

use super::HudView;
use crate::draw::DrawList;

/// What the mark is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HitMarkerShape {
    /// Four diagonal strokes.
    #[default]
    X,
    /// Four strokes up, down and to the sides.
    Plus,
    /// A ring as far out as the strokes reach.
    Circle,
    /// A diamond whose corners are as far out as the strokes reach.
    Diamond,
}

/// How the Hit Indicator module draws its mark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitMarkerStyle {
    pub shape: HitMarkerShape,
    /// GUI units between the middle unit and each stroke, diagonally.
    pub gap: i32,
    /// Each stroke's length in units, diagonally.
    pub length: i32,
    /// 1 to [`HIT_MARKER_MAX_THICKNESS`]: a stroke is the units no further than
    /// `thickness - 1` across from its diagonal.
    pub thickness: i32,
    /// `0xAARRGGBB`.
    pub colour: u32,
    /// The colour after a hit the target died of, if such hits are marked apart.
    pub kill_colour: Option<u32>,
    /// How long it shows, in ticks.
    pub duration: f32,
    /// It fades out over that time, rather than showing whole and going.
    pub fade: bool,
    /// Only the player's own attacks, not its projectiles' or explosions' hits.
    pub melee_only: bool,
}

pub const HIT_MARKER_MAX_GAP: i32 = 10;
pub const HIT_MARKER_MAX_LENGTH: i32 = 10;
pub const HIT_MARKER_MAX_THICKNESS: i32 = 3;

impl Default for HitMarkerStyle {
    /// White strokes of four units, two out from the middle, for 6 ticks; red after a
    /// kill.
    fn default() -> HitMarkerStyle {
        HitMarkerStyle {
            shape: HitMarkerShape::X,
            gap: 2,
            length: 4,
            thickness: 1,
            colour: 0xFFFF_FFFF,
            kill_colour: Some(0xFFFF_3B3B),
            duration: 6.0,
            fade: true,
            melee_only: false,
        }
    }
}

/// Whether a hit is marked `partial` into the HUD's tick: only then does the mark change
/// from frame to frame.
pub fn hit_marker_shows(style: &HitMarkerStyle, hud: &HudRecord, partial: f32) -> bool {
    colour(style, hud, partial).is_some()
}

/// The colour the mark is drawn in now, if it shows.
pub(super) fn colour(style: &HitMarkerStyle, hud: &HudRecord, partial: f32) -> Option<u32> {
    let hits = &hud.hits;
    let landed = if style.melee_only {
        hits.last_melee
    } else {
        hits.last
    }?;
    let age = hud.ticks.wrapping_sub(landed.tick) as f32 + partial;
    if !(0.0..style.duration).contains(&age) {
        return None;
    }
    let colour = match style.kill_colour {
        Some(kill) if landed.killed => kill,
        _ => style.colour,
    };
    if !style.fade {
        return Some(colour);
    }
    let alpha = ((colour >> 24) as f32 * (1.0 - age / style.duration)).round() as u32;
    (alpha > 0).then_some((alpha << 24) | (colour & 0x00FF_FFFF))
}

/// The units the mark of `style` fills, from the middle one, row by row (each once).
pub fn hit_marker_units(style: &HitMarkerStyle) -> Vec<[i32; 2]> {
    let near = style.gap.clamp(0, HIT_MARKER_MAX_GAP) + 1;
    let far = near + style.length.clamp(1, HIT_MARKER_MAX_LENGTH) - 1;
    let t = style.thickness.clamp(1, HIT_MARKER_MAX_THICKNESS);
    let across = t - 1;
    let mut units = Vec::new();
    for y in -far..=far {
        for x in -far..=far {
            let (ax, ay) = (x.abs(), y.abs());
            let on = match style.shape {
                // Within `across` of the diagonal, and within the stroke's square.
                HitMarkerShape::X => {
                    (near..=far).contains(&ax)
                        && (near..=far).contains(&ay)
                        && (ax - ay).abs() <= across
                }
                // As the crosshair's arms: an even thickness leans right and down.
                HitMarkerShape::Plus => {
                    let (lo, hi) = (-(t - 1) / 2, t / 2);
                    let beside = |v: i32| (lo..=hi).contains(&v);
                    ((near..=far).contains(&ax) && beside(y))
                        || ((near..=far).contains(&ay) && beside(x))
                }
                // Its outer edge at the strokes' far end, `t` thick inwards.
                HitMarkerShape::Circle => {
                    let middle = far as f32 - 0.5 * (t - 1) as f32;
                    ((x as f32).hypot(y as f32) - middle).abs() <= 0.5 * t as f32 + 1e-3
                }
                HitMarkerShape::Diamond => (far - t + 1..=far).contains(&(ax + ay)),
            };
            if on {
                units.push([x, y]);
            }
        }
    }
    units
}

/// Draws the mark into `over` if a hit is to be marked now.
pub(super) fn draw(style: &HitMarkerStyle, v: &HudView<'_>, over: &mut DrawList) {
    let Some(colour) = colour(style, v.hud, v.partial) else {
        return;
    };
    // The middle unit: the crosshair sprite's eighth column and row (Hud.java:447).
    let (cx, cy) = ((v.width - 15) / 2 + 7, (v.height - 15) / 2 + 7);
    // Each row's runs of units, one fill each.
    let units = hit_marker_units(style);
    let mut k = 0;
    while k < units.len() {
        let [x0, y] = units[k];
        let mut x1 = x0;
        k += 1;
        while k < units.len() && units[k] == [x1 + 1, y] {
            x1 += 1;
            k += 1;
        }
        over.fill(cx + x0, cy + y, cx + x1 + 1, cy + y + 1, colour);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Instant;

    use ruthenium_assets::Font;
    use ruthenium_assets::meta::GuiScaling;
    use ruthenium_sim::hits::Landed;
    use ruthenium_sim::hud::HudRecord;

    use super::*;
    use crate::draw::SpriteInfo;
    use crate::hud::{HudHealth, HudLayout, HudMemory, HudOptions, HudSprites};

    /// The middle unit of a GUI of 427 by 240.
    const MIDDLE: [i32; 2] = [213, 119];

    /// A survivor whose hit on entity 5 came at tick 100 (`killed` or not), by melee or
    /// not, seen at tick `now`.
    fn record(now: i32, melee: bool, killed: bool) -> HudRecord {
        let landed = Landed {
            tick: 100,
            target: 5,
            killed,
        };
        let mut hud = HudRecord {
            survival: true,
            health: 20.0,
            ticks: now,
            ..HudRecord::default()
        };
        hud.hits.last = Some(landed);
        hud.hits.last_melee = melee.then_some(landed);
        hud
    }

    /// The units the HUD fills blended near the middle, with their colours.
    fn marked(
        hud: &HudRecord,
        partial: f32,
        style: Option<HitMarkerStyle>,
    ) -> BTreeMap<(i32, i32), u32> {
        let sprites = HudSprites::with(7, |_| SpriteInfo {
            uv: [0.0, 0.0, 1.0, 1.0],
            width: 16,
            height: 16,
            scaling: GuiScaling::Stretch,
        });
        let view = HudView {
            hud,
            partial,
            width: 427,
            height: 240,
            millis: 5000,
            now: Instant::now(),
            options: HudOptions {
                hit_marker: style,
                ..HudOptions::default()
            },
            chat: None,
            extras: None,
        };
        let mut layout = HudLayout::new();
        let font = Font::of_glyphs(std::iter::empty());
        let (mut health, mut memory) = (HudHealth::default(), HudMemory::default());
        layout.build(&sprites, &font, &(), &view, &mut health, &mut memory);
        let mut out = BTreeMap::new();
        for q in layout
            .under
            .quads()
            .iter()
            .filter(|q| q.texture == crate::NO_TEXTURE)
        {
            let [x0, y0, x1, y1] = q.rect.map(|v| v as i32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let (dx, dy) = (x - MIDDLE[0], y - MIDDLE[1]);
                    if dx.abs() <= 20 && dy.abs() <= 20 {
                        assert!(
                            out.insert((dx, dy), q.color).is_none(),
                            "({dx}, {dy}) twice"
                        );
                    }
                }
            }
        }
        out
    }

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
    fn the_third_person_from_behind_marks_hits_too_but_not_from_in_front() {
        let first = marked(&record(100, true, false), 0.5, None);
        assert!(first.is_empty(), "the module off");
        let shown = marked(
            &record(100, true, false),
            0.5,
            Some(HitMarkerStyle::default()),
        );
        let behind = HudRecord {
            first_person: false,
            ..record(100, true, false)
        };
        assert_eq!(marked(&behind, 0.5, Some(HitMarkerStyle::default())), shown);
        let front = HudRecord {
            camera_front: true,
            ..behind
        };
        assert!(marked(&front, 0.5, Some(HitMarkerStyle::default())).is_empty());
        assert!(!shown.is_empty());
    }

    #[test]
    fn four_strokes_about_the_middle_while_the_hit_is_new() {
        let style = HitMarkerStyle {
            fade: false,
            ..HitMarkerStyle::default()
        };
        let units = marked(&record(100, true, false), 0.5, Some(style));
        assert_eq!(
            picture(&units, 7),
            [
                "...............",
                ".#...........#.",
                "..#.........#..",
                "...#.......#...",
                "....#.....#....",
                "...............",
                "...............",
                "...............",
                "...............",
                "...............",
                "....#.....#....",
                "...#.......#...",
                "..#.........#..",
                ".#...........#.",
                "...............",
            ]
        );
        assert!(units.values().all(|c| *c == 0xFFFF_FFFF));
        // Thicker: the units beside the diagonal, within the stroke's square.
        let thick = marked(
            &record(100, true, false),
            0.0,
            Some(HitMarkerStyle {
                gap: 0,
                length: 3,
                thickness: 2,
                ..style
            }),
        );
        assert_eq!(
            picture(&thick, 4),
            [
                ".........",
                ".##...##.",
                ".###.###.",
                "..##.##..",
                ".........",
                "..##.##..",
                ".###.###.",
                ".##...##.",
                ".........",
            ]
        );
        // Gone once its time is up (6 ticks), and not drawn while the module is off.
        assert_eq!(
            marked(&record(105, true, false), 0.9, Some(style)).len(),
            16
        );
        assert!(marked(&record(106, true, false), 0.0, Some(style)).is_empty());
        assert!(marked(&record(100, true, false), 0.5, None).is_empty());
    }

    #[test]
    fn it_fades_takes_the_kill_colour_and_can_leave_out_ranged_hits() {
        let style = HitMarkerStyle::default();
        let at = |hud: &HudRecord, partial: f32, style: HitMarkerStyle| {
            let units = marked(hud, partial, Some(style));
            units.values().next().copied()
        };
        // Fading over the 6 ticks: half way at 3.
        assert_eq!(at(&record(103, true, false), 0.0, style), Some(0x80FF_FFFF));
        assert_eq!(at(&record(100, true, false), 0.0, style), Some(0xFFFF_FFFF));
        // A kill, in its colour, unless kills are not marked apart.
        assert_eq!(at(&record(100, true, true), 0.0, style), Some(0xFFFF_3B3B));
        let plain = HitMarkerStyle {
            kill_colour: None,
            ..style
        };
        assert_eq!(at(&record(100, true, true), 0.0, plain), Some(0xFFFF_FFFF));
        // An arrow's hit: marked, unless only attacks are.
        assert!(at(&record(100, false, false), 0.0, style).is_some());
        let melee = HitMarkerStyle {
            melee_only: true,
            ..style
        };
        assert_eq!(at(&record(100, false, false), 0.0, melee), None);
        assert!(at(&record(100, true, false), 0.0, melee).is_some());
        // Not before the hit (a record from before it), nor with no hit at all.
        assert_eq!(at(&record(99, true, false), 0.5, style), None);
        assert_eq!(at(&HudRecord::default(), 0.0, style), None);
    }

    /// The straight strokes, the ring and the diamond reach as far as the diagonal strokes
    /// do (here two out from the middle, two long), one unit thick.
    #[test]
    fn the_other_shapes_reach_as_far_as_the_strokes() {
        let shaped = |shape| {
            let style = HitMarkerStyle {
                shape,
                gap: 1,
                length: 2,
                fade: false,
                ..HitMarkerStyle::default()
            };
            picture(&marked(&record(100, true, false), 0.0, Some(style)), 3)
        };
        assert_eq!(
            shaped(HitMarkerShape::Plus),
            [
                "...#...", "...#...", ".......", "##...##", ".......", "...#...", "...#..."
            ]
        );
        assert_eq!(
            shaped(HitMarkerShape::Circle),
            [
                "..###..", ".#...#.", "#.....#", "#.....#", "#.....#", ".#...#.", "..###.."
            ]
        );
        assert_eq!(
            shaped(HitMarkerShape::Diamond),
            [
                "...#...", "..#.#..", ".#...#.", "#.....#", ".#...#.", "..#.#..", "...#..."
            ]
        );
        // Thicker: inwards for the ring and the diamond, beside the line for the strokes.
        let thick = |shape| {
            hit_marker_units(&HitMarkerStyle {
                shape,
                gap: 1,
                length: 2,
                thickness: 2,
                ..HitMarkerStyle::default()
            })
        };
        let diamond = thick(HitMarkerShape::Diamond);
        assert!(
            diamond
                .iter()
                .all(|[x, y]| (2..=3).contains(&(x.abs() + y.abs())))
        );
        assert_eq!(diamond.len(), 4 * 2 + 4 * 3);
        let plus = thick(HitMarkerShape::Plus);
        // (An even thickness leans right and down, as the crosshair's arms do.)
        assert!(plus.contains(&[2, 1]) && plus.contains(&[1, 3]));
        assert!(!plus.contains(&[2, -1]) && !plus.contains(&[-1, 3]));
    }

    #[test]
    fn it_hides_where_the_crosshair_does() {
        let mut spectator = record(100, true, false);
        spectator.spectator = true;
        assert!(marked(&spectator, 0.0, Some(HitMarkerStyle::default())).is_empty());
    }
}
