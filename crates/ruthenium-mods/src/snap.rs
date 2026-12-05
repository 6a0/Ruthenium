//! Snapping for the HUD editor: a module being dragged takes the place nearest to where
//! it is held at which one of its edges or its middle lines up with an edge or the
//! middle of the screen or of another module. While the editor's grid is on, a module
//! with nothing of that within reach puts its nearer edge on a line of the grid instead.

use crate::place::Rect;

/// A line the dragged module lined up with, to show while it does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Guide {
    /// At `x`, from `y0` down to `y1`.
    Vertical { x: f32, y0: f32, y1: f32 },
    /// At `y`, from `x0` to `x1`.
    Horizontal { y: f32, x0: f32, x1: f32 },
}

/// Where a dragged module goes, and the lines it lined up with (at most one each way).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapped {
    pub x: f32,
    pub y: f32,
    pub guides: Vec<Guide>,
}

/// The nearest line-up along one axis: how far to move, where the line is, and the
/// extent across of what it lines up with (`None`: the screen).
fn nearest(
    own: [f32; 3],
    screen: f32,
    others: impl Iterator<Item = ([f32; 3], [f32; 2])>,
    reach: f32,
) -> Option<(f32, f32, Option<[f32; 2]>)> {
    let mut best: Option<(f32, f32, Option<[f32; 2]>)> = None;
    let mut take = |line: f32, across: Option<[f32; 2]>| {
        for o in own {
            let d = line - o;
            if d.abs() <= reach && best.is_none_or(|b| d.abs() < b.0.abs()) {
                best = Some((d, line, across));
            }
        }
    };
    for line in [0.0, 0.5 * screen, screen] {
        take(line, None);
    }
    for (lines, across) in others {
        for line in lines {
            take(line, Some(across));
        }
    }
    best
}

/// How far a module with these two edges moves for the nearer one to lie on a line of a
/// grid `size` units apart (the lines start at the screen's top left corner).
fn to_grid(edges: [f32; 2], size: f32) -> f32 {
    edges
        .into_iter()
        .map(|e| (e / size).round() * size - e)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0)
}

/// Where `moving` goes among `others` on a screen of `screen`: within `reach` units of a
/// line-up it takes it, each way on its own; else, with a `grid` of so many units, its
/// nearer edge goes onto the grid's nearest line.
pub fn snap(
    moving: Rect,
    others: &[Rect],
    screen: [f32; 2],
    reach: f32,
    grid: Option<f32>,
) -> Snapped {
    let across = |r: &Rect| [r.x, r.x + 0.5 * r.w, r.right()];
    let down = |r: &Rect| [r.y, r.y + 0.5 * r.h, r.bottom()];
    let mut out = Snapped {
        x: moving.x,
        y: moving.y,
        guides: Vec::new(),
    };
    let x = nearest(
        across(&moving),
        screen[0],
        others.iter().map(|o| (across(o), [o.y, o.bottom()])),
        reach,
    );
    let y = nearest(
        down(&moving),
        screen[1],
        others.iter().map(|o| (down(o), [o.x, o.right()])),
        reach,
    );
    let grid = grid.filter(|g| *g > 0.0);
    match (x, grid) {
        (Some((d, _, _)), _) => out.x += d,
        (None, Some(g)) => out.x += to_grid([moving.x, moving.right()], g),
        (None, None) => {}
    }
    match (y, grid) {
        (Some((d, _, _)), _) => out.y += d,
        (None, Some(g)) => out.y += to_grid([moving.y, moving.bottom()], g),
        (None, None) => {}
    }
    // The lines reach from the module, where it now is, to what it lined up with.
    if let Some((_, line, with)) = x {
        let (y0, y1) = match with {
            None => (0.0, screen[1]),
            Some([a, b]) => (a.min(out.y), b.max(out.y + moving.h)),
        };
        out.guides.push(Guide::Vertical { x: line, y0, y1 });
    }
    if let Some((_, line, with)) = y {
        let (x0, x1) = match with {
            None => (0.0, screen[0]),
            Some([a, b]) => (a.min(out.x), b.max(out.x + moving.w)),
        };
        out.guides.push(Guide::Horizontal { y: line, x0, x1 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: [f32; 2] = [480.0, 270.0];

    fn rect(x: f32, y: f32) -> Rect {
        Rect {
            x,
            y,
            w: 40.0,
            h: 12.0,
        }
    }

    #[test]
    fn edges_and_the_middle_of_the_screen_take_a_module_near_them() {
        // Two units from the left edge, far from anything up and down.
        let s = snap(rect(2.0, 100.0), &[], SCREEN, 3.0, None);
        assert_eq!((s.x, s.y), (0.0, 100.0));
        assert_eq!(
            s.guides,
            [Guide::Vertical {
                x: 0.0,
                y0: 0.0,
                y1: 270.0
            }]
        );
        // Its middle near the screen's, its bottom near the screen's.
        let s = snap(rect(221.5, 256.0), &[], SCREEN, 3.0, None);
        assert_eq!((s.x, s.y), (220.0, 258.0));
        assert_eq!(s.guides.len(), 2);
        assert_eq!(
            s.guides[1],
            Guide::Horizontal {
                y: 270.0,
                x0: 0.0,
                x1: 480.0
            }
        );
        // Out of reach: where it is held.
        let s = snap(rect(4.0, 100.0), &[], SCREEN, 3.0, None);
        assert_eq!((s.x, s.y, s.guides.len()), (4.0, 100.0, 0));
    }

    #[test]
    fn other_modules_take_it_edge_to_edge_and_middle_to_middle() {
        let other = rect(100.0, 50.0);
        // Under the other, a unit to the right of its left edge: left edges line up, and
        // its top takes the other's bottom.
        let s = snap(rect(101.0, 63.5), &[other], SCREEN, 3.0, None);
        assert_eq!((s.x, s.y), (100.0, 62.0));
        assert_eq!(
            s.guides,
            [
                Guide::Vertical {
                    x: 100.0,
                    y0: 50.0,
                    y1: 74.0
                },
                Guide::Horizontal {
                    y: 62.0,
                    x0: 100.0,
                    x1: 140.0
                }
            ]
        );
        // Beside it: its left edge on the other's right, the middles level.
        let s = snap(rect(141.0, 51.0), &[other], SCREEN, 3.0, None);
        assert_eq!((s.x, s.y), (140.0, 50.0));
        // The nearest wins: half a unit from the other's left edge, two from the
        // screen's third... there is no such line; one and a half from the screen's edge.
        let near_edge = rect(1.0, 50.0);
        let s = snap(rect(1.5, 80.0), &[near_edge], SCREEN, 3.0, None);
        assert_eq!(s.x, 1.0);
    }

    #[test]
    fn the_grid_takes_the_nearer_edge_where_nothing_else_is_near() {
        // Far from the screen's lines and from the other: the left edge is 2 from a
        // line of 8 (at 104), and so is the right edge (from 144): the left goes, the
        // first of the two; down, the top is 1 past 96, nearer than the bottom.
        let other = rect(300.0, 200.0);
        let s = snap(rect(102.0, 97.0), &[other], SCREEN, 3.0, Some(8.0));
        assert_eq!((s.x, s.y, s.guides.len()), (104.0, 96.0, 0));
        // The right edge nearer a line than the left: it goes onto it.
        let s = snap(rect(103.0, 98.0), &[other], SCREEN, 3.0, Some(16.0));
        assert_eq!((s.x + 40.0, s.y), (144.0, 96.0));
        // Within reach of the other's left edge, that wins across; down, the grid takes
        // the bottom edge (2.5 from 160).
        let s = snap(rect(301.5, 150.5), &[other], SCREEN, 3.0, Some(32.0));
        assert_eq!((s.x, s.y), (300.0, 148.0));
        assert_eq!(s.guides.len(), 1);
        // No grid (or none of any size): where it is held.
        for grid in [None, Some(0.0)] {
            let s = snap(rect(102.0, 97.0), &[other], SCREEN, 3.0, grid);
            assert_eq!((s.x, s.y), (102.0, 97.0));
        }
    }
}
