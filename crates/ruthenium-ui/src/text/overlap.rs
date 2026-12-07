//! Outlines whose contours overlap, made ready for a distance field. fdsm 0.8 has no overlap
//! support (its `correct_error.rs` says so): a field's texel takes its distance from the
//! nearest edge of the whole outline, so where one contour runs inside another, the hidden
//! edge sets the distance there and the inside of a stroke shows a seam (or, where two
//! strokes overlap by a sliver, a hole). Variable fonts keep their overlaps: Noto Sans
//! CJK's strokes are separate contours laid over each other, and Latin capitals' bars
//! cross their stems.
//!
//! So the hidden parts of the edges are cut away before the field is made: a point of an
//! edge is kept where the outline's fill (non-zero, every contour counted) differs on its
//! two sides, as on the edge of the filled region it is, and dropped where both sides are
//! filled (or both empty). Each edge is tested every half texel and just inside its ends;
//! where the answer changes, the crossing is found by bisection and the curve split there.
//! The two cuts at a crossing are joined into one point, and the pieces end to start into
//! closed contours, the outline of the filled region, which is then coloured as any
//! outline is: the corners the cuts make get their two colours, so the field keeps them
//! sharp. The sign is still taken from the whole outline's fill.
//!
//! This is msdfgen's aim with its `OverlappingContourCombiner` (`core/contour-combiners.cpp`),
//! which combines each contour's own distances by winding instead; that leaves a seam
//! where a stroke covers part of a hole's edge, or where two strokes overlap by less than
//! a texel or two, both common in CJK fonts. Cutting the edges has neither.

use std::sync::atomic::{AtomicBool, Ordering};

use fdsm::bezier::prepared::PreparedComponent;
use fdsm::bezier::{Order, Point, Segment, Vect};
use fdsm::shape::{Contour, Shape};

/// How far apart the points tested along an edge are, in texels.
const STEP: f64 = 0.5;
/// The most points tested along one edge.
const MOST_STEPS: usize = 512;
/// How far to each side of an edge its fill is read, in texels.
const SIDE: f64 = 1e-6;
/// How near a cut's end must come to another piece's end to be joined to it, in texels.
const SNAP: f64 = 1e-3;
/// How far in from each end of an edge it is tested, in texels (a point an edge shares
/// with the next has no side of its own at an acute corner).
const END: f64 = 1e-3;
/// Bisection steps for a crossing (the parameter to within 2^-40).
const BISECTIONS: u32 = 40;

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Whether system fonts' hidden edges are cut away (`--glyph-overlaps`; on by default),
/// for the whole process. Off, their fields are made from the outlines as they are, to
/// measure the cutting's cost against.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether system fonts' hidden edges are cut away.
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// One contour, for reading its fill.
struct Part {
    prepared: PreparedComponent,
    /// `x_min, y_min, x_max, y_max` of its control points.
    bbox: [f64; 4],
}

/// The outline without the parts of its edges that lie inside it (or outside it, where a
/// contour runs through a hole), as closed contours again: none if nothing is hidden.
pub(crate) fn visible(shape: &Shape<Contour>) -> Option<Shape<Contour>> {
    let parts: Vec<Part> = shape
        .contours
        .iter()
        .map(|c| Part {
            prepared: Shape {
                contours: vec![c.clone()],
            }
            .prepare(),
            bbox: c.segments.iter().map(bbox).fold(EMPTY, union),
        })
        .collect();
    let mut kept: Vec<Vec<Piece>> = Vec::with_capacity(shape.contours.len());
    let mut near = Vec::new();
    let mut hidden = false;
    for (i, contour) in shape.contours.iter().enumerate() {
        let mut pieces_of = Vec::new();
        for s in &contour.segments {
            let b = bbox(s);
            // Only the contour itself and those whose box meets this edge's can cover it.
            near.clear();
            near.extend(
                parts
                    .iter()
                    .enumerate()
                    .filter(|&(j, p)| j == i || meets(p.bbox, b))
                    .map(|(_, p)| &p.prepared),
            );
            hidden |= !pieces(s, &near, &mut pieces_of);
        }
        kept.push(pieces_of);
    }
    // Nothing hidden, or (a font no fill rule makes sense of) nothing left.
    if !hidden || kept.iter().all(Vec::is_empty) {
        return None;
    }
    join_cuts(&mut kept);
    Some(loops(kept))
}

/// A kept part of an edge, and whether each of its ends is a cut.
struct Piece {
    segment: Segment,
    cut: [bool; 2],
}

/// Moves each cut's end onto the nearest other piece's end within [`SNAP`]: two edges
/// that cross are cut at the same point, but each found it on its own, and a field needs
/// a corner's two edges to share their point exactly (where they tie as nearest, the one
/// more square to the point is taken; two points a rounding apart let the other edge's
/// line, run on past its end, set the distance across a stroke).
fn join_cuts(contours: &mut [Vec<Piece>]) {
    let ends: Vec<(usize, usize, usize)> = contours
        .iter()
        .enumerate()
        .flat_map(|(c, pieces)| (0..pieces.len()).flat_map(move |i| [(c, i, 0), (c, i, 1)]))
        .collect();
    let point = |contours: &[Vec<Piece>], (c, i, e): (usize, usize, usize)| {
        let s = &contours[c][i].segment;
        if e == 0 { s.start() } else { s.end() }
    };
    for &end in &ends {
        let (c, i, e) = end;
        if !contours[c][i].cut[e] {
            continue;
        }
        let p = point(contours, end);
        let nearest = ends
            .iter()
            .filter(|&&other| other != end)
            .map(|&other| point(contours, other))
            .filter(|q| (q - p).norm() <= SNAP)
            .min_by(|a, b| (a - p).norm().total_cmp(&(b - p).norm()));
        if let Some(q) = nearest {
            let s = &mut contours[c][i].segment;
            *s = with_end(s, e, q);
        }
    }
}

/// The pieces joined end to start into closed contours, so that edge colouring sees the
/// corners the cuts make. Where they will not join up (an end with no start on it), each
/// contour's pieces in their order.
fn loops(contours: Vec<Vec<Piece>>) -> Shape<Contour> {
    let key = |p: Point| (p.x.to_bits(), p.y.to_bits());
    let all: Vec<(usize, Segment)> = contours
        .iter()
        .enumerate()
        .flat_map(|(c, pieces)| pieces.iter().map(move |p| (c, p.segment)))
        .collect();
    let mut starts: std::collections::HashMap<(u64, u64), Vec<usize>> = Default::default();
    for (i, (_, s)) in all.iter().enumerate() {
        starts.entry(key(s.start())).or_default().push(i);
    }
    let mut used = vec![false; all.len()];
    let mut out = Shape::default();
    for first in 0..all.len() {
        if used[first] {
            continue;
        }
        let mut contour = Contour::default();
        let mut at = first;
        loop {
            used[at] = true;
            contour.segments.push(all[at].1);
            let end = all[at].1.end();
            if end == all[first].1.start() {
                break;
            }
            // The next piece of the same contour where there is one, else any.
            let next = starts.get(&key(end)).and_then(|c| {
                let free = c.iter().copied().filter(|&n| !used[n]);
                free.clone()
                    .find(|&n| all[n].0 == all[at].0)
                    .or_else(|| free.clone().next())
            });
            match next {
                Some(n) => at = n,
                None => return by_contour(contours),
            }
        }
        out.contours.push(contour);
    }
    out
}

/// Each contour's pieces, as they come.
fn by_contour(contours: Vec<Vec<Piece>>) -> Shape<Contour> {
    Shape {
        contours: contours
            .into_iter()
            .filter(|c| !c.is_empty())
            .map(|c| Contour {
                segments: c.into_iter().map(|p| p.segment).collect(),
            })
            .collect(),
    }
}

/// `seg` with its start (`end` 0) or its end (1) moved to `p`.
fn with_end(seg: &Segment, end: usize, p: Point) -> Segment {
    let mut q = points(seg);
    let at = if end == 0 { 0 } else { q.len() - 1 };
    q[at] = p;
    from_points(&q)
}

/// Pushes the parts of `seg` that are on the edge of the fill of `near` onto `out`;
/// whether that is all of it.
fn pieces(seg: &Segment, near: &[&PreparedComponent], out: &mut Vec<Piece>) -> bool {
    let len = length(seg);
    let steps = ((len / STEP).ceil() as usize).clamp(2, MOST_STEPS);
    // Every half texel, and just inside each end: a stretch hidden at an end may be
    // shorter than a step (where a contour crosses itself near a corner).
    let end = (END / len.max(END)).min(0.25 / steps as f64);
    let at = |k: usize| match k {
        0 => end,
        k if k > steps => 1.0 - end,
        k => (k as f64 - 0.5) / steps as f64,
    };
    let first = on_edge(seg, at(0), near);
    // Where the answer changes, as (parameter, kept after it).
    let mut changes = Vec::new();
    let mut last = first;
    for k in 1..=steps + 1 {
        let now = on_edge(seg, at(k), near);
        if now != last {
            let (mut lo, mut hi) = (at(k - 1), at(k));
            for _ in 0..BISECTIONS {
                let mid = 0.5 * (lo + hi);
                if on_edge(seg, mid, near) == last {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            changes.push((0.5 * (lo + hi), now));
            last = now;
        }
    }
    if changes.is_empty() {
        if first {
            out.push(Piece {
                segment: *seg,
                cut: [false; 2],
            });
        }
        return first;
    }
    // A part too short to have a direction (where the edge only touches another) is
    // left out; the cuts on either side of it are joined instead.
    let mut keep = |t0: f64, t1: f64| {
        if (t1 - t0) * len > SIDE {
            out.push(Piece {
                segment: part(seg, t0, t1),
                cut: [t0 > 0.0, t1 < 1.0],
            });
        }
    };
    let mut from = first.then_some(0.0);
    for (t, kept) in changes {
        match (kept, from) {
            (true, _) => from = Some(t),
            (false, Some(t0)) => {
                keep(t0, t);
                from = None;
            }
            (false, None) => {}
        }
    }
    if let Some(t0) = from {
        keep(t0, 1.0);
    }
    false
}

/// Whether the point of `seg` at `t` is on the edge of the fill of `near`: filled on
/// one side and not the other.
fn on_edge(seg: &Segment, t: f64, near: &[&PreparedComponent]) -> bool {
    let p = seg.get(t);
    let Some(n) = normal(seg, t) else {
        return true;
    };
    let filled = |q: Point| {
        near.iter()
            .map(|c| c.scanline(q.y).cursor().sum_intersections(q.x))
            .sum::<i32>()
            != 0
    };
    filled(p + n * SIDE) != filled(p - n * SIDE)
}

/// A unit normal of `seg` at `t`; none where the curve has no direction (a point).
fn normal(seg: &Segment, t: f64) -> Option<Vect> {
    let mut d = seg.direction_at(t);
    if d.norm_squared() < 1e-24 {
        // A cubic's end with its control point on it: the direction a little way in.
        d = seg.direction_at(if t < 0.5 { t + 1e-3 } else { t - 1e-3 });
    }
    let n = Vect::new(-d.y, d.x);
    let len = n.norm();
    (len > 1e-12).then(|| n / len)
}

/// The part of `seg` from `t0` to `t1`.
fn part(seg: &Segment, t0: f64, t1: f64) -> Segment {
    let p = points(seg);
    let p = if t1 < 1.0 { split(&p, t1).0 } else { p };
    let p = if t0 > 0.0 { split(&p, t0 / t1).1 } else { p };
    from_points(&p)
}

/// The control points of a curve's parts before and after `t` (de Casteljau).
fn split(p: &[Point], t: f64) -> (Vec<Point>, Vec<Point>) {
    let (mut before, mut after) = (vec![p[0]], vec![p[p.len() - 1]]);
    let mut w = p.to_vec();
    while w.len() > 1 {
        w = w.windows(2).map(|a| a[0] + (a[1] - a[0]) * t).collect();
        before.push(w[0]);
        after.push(w[w.len() - 1]);
    }
    after.reverse();
    (before, after)
}

fn points(seg: &Segment) -> Vec<Point> {
    (0..=degree(seg)).map(|i| seg.control_point(i)).collect()
}

fn from_points(p: &[Point]) -> Segment {
    match *p {
        [a, b] => Segment::line(a, b),
        [a, b, c] => Segment::quad(a, b, c),
        [a, b, c, d] => Segment::cubic(a, b, c, d),
        _ => unreachable!("a curve has 2 to 4 control points"),
    }
}

fn degree(seg: &Segment) -> usize {
    match seg.order() {
        Order::Linear => 1,
        Order::Quadratic => 2,
        Order::Cubic => 3,
    }
}

/// The length of a curve's control polygon (no less than the curve's).
fn length(seg: &Segment) -> f64 {
    points(seg).windows(2).map(|a| (a[1] - a[0]).norm()).sum()
}

const EMPTY: [f64; 4] = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];

fn bbox(seg: &Segment) -> [f64; 4] {
    (0..=degree(seg))
        .map(|i| seg.control_point(i))
        .fold(EMPTY, |b, p| {
            [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)]
        })
}

fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// Whether two boxes meet (touching counts, and a little more).
fn meets(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] + SIDE && b[0] <= a[2] + SIDE && a[1] <= b[3] + SIDE && b[1] <= a[3] + SIDE
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::text::{RANGE, msdf};
    use fdsm::bezier::scanline::FillRule;
    use fdsm::shape::Contour;

    /// A rectangle, counterclockwise as seen (y down) or, `hole`, clockwise.
    fn rect(x0: f64, y0: f64, x1: f64, y1: f64, hole: bool) -> Contour {
        let mut p = [
            Point::new(x0, y0),
            Point::new(x0, y1),
            Point::new(x1, y1),
            Point::new(x1, y0),
        ];
        if hole {
            p.reverse();
        }
        Contour {
            segments: (0..4)
                .map(|i| Segment::line(p[i], p[(i + 1) % 4]))
                .collect(),
        }
    }

    fn shape(contours: Vec<Contour>) -> Shape<Contour> {
        Shape { contours }
    }

    /// Samples drawn wrong, a quarter texel apart, as the shader reads the field (the
    /// median of the bilinear channels). Deep is a texel or more from the edge of the
    /// outline's non-zero fill, where the field must say which side by half a texel; by
    /// an edge is a third of a texel to a texel from it, where it must have the right
    /// sign and read no more than a texel and a half.
    #[derive(Debug)]
    pub(crate) struct Misdrawn {
        /// Deep inside, less than half a texel in.
        pub inside: usize,
        /// Deep outside, less than half a texel out.
        pub outside: usize,
        /// Deep inside, read as outside.
        pub flipped: usize,
        /// By an edge, on the wrong side.
        pub edge: usize,
        /// Samples deep inside.
        pub deep: usize,
        /// The least distance found deep inside, in texels.
        pub worst: f64,
    }

    pub(crate) fn misdrawn(shape: &Shape<Contour>, w: u32, h: u32, texels: &[[u8; 3]]) -> Misdrawn {
        let fill = shape.prepare();
        let filled = |x: f64, y: f64| fill.scanline(y).cursor().filled(x, FillRule::Nonzero);
        let texel = |x: i64, y: i64| {
            let (x, y) = (x.clamp(0, i64::from(w) - 1), y.clamp(0, i64::from(h) - 1));
            texels[(y * i64::from(w) + x) as usize].map(|c| f64::from(c) / 255.0)
        };
        let distance = |x: f64, y: f64| {
            let (fx, fy) = (x - 0.5, y - 0.5);
            let (x0, y0) = (fx.floor(), fy.floor());
            let (tx, ty) = (fx - x0, fy - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let mut c = [0.0; 3];
            for (i, c) in c.iter_mut().enumerate() {
                let top = texel(x0, y0)[i] * (1.0 - tx) + texel(x0 + 1, y0)[i] * tx;
                let bottom = texel(x0, y0 + 1)[i] * (1.0 - tx) + texel(x0 + 1, y0 + 1)[i] * tx;
                *c = top * (1.0 - ty) + bottom * ty;
            }
            let m = c[0].min(c[1]).max(c[0].max(c[1]).min(c[2]));
            (m - 0.5) * RANGE
        };
        let around = |x: f64, y: f64, r: f64, inside: bool| {
            (0..16).all(|k| {
                let a = f64::from(k) * std::f64::consts::TAU / 16.0;
                filled(x + r * a.cos(), y + r * a.sin()) == inside
            })
        };
        let mut out = Misdrawn {
            inside: 0,
            outside: 0,
            flipped: 0,
            edge: 0,
            deep: 0,
            worst: f64::INFINITY,
        };
        for j in 1..(h * 4) {
            for i in 1..(w * 4) {
                let (x, y) = (f64::from(i) / 4.0, f64::from(j) / 4.0);
                let inside = filled(x, y);
                let d = distance(x, y);
                if around(x, y, 1.0, inside) {
                    if inside {
                        out.flipped += usize::from(d < 0.0);
                        out.deep += 1;
                        out.worst = out.worst.min(d);
                        out.inside += usize::from(d < 0.5);
                    } else {
                        out.outside += usize::from(d > -0.5);
                    }
                } else if around(x, y, 1.0 / 3.0, inside) && ((d > 0.0) != inside || d.abs() > 1.5)
                {
                    out.edge += 1;
                }
            }
        }
        out
    }

    /// The outline's field, cut or not, and what it draws wrong.
    fn drawn(s: &Shape<Contour>, w: u32, h: u32, cut: bool) -> Misdrawn {
        misdrawn(s, w, h, &msdf(s.clone(), w, h, cut))
    }

    fn assert_right(s: &Shape<Contour>, w: u32, h: u32) {
        let m = drawn(s, w, h, true);
        assert!((m.inside, m.outside, m.edge) == (0, 0, 0), "{m:?}");
    }

    #[test]
    fn overlapping_rectangles_are_one_shape() {
        // Either way round (a CFF font's outer contours go the other way).
        for reversed in [false, true] {
            let s = shape(vec![
                rect(4.0, 4.0, 20.0, 12.0, reversed),
                rect(12.0, 8.0, 28.0, 20.0, reversed),
            ]);
            assert_right(&s, 32, 24);
            // As fdsm makes it, the hidden edges show inside.
            assert!(drawn(&s, 32, 24, false).inside > 0);
        }
    }

    /// The pieces' ends at a crossing are one point, and they join into the outline of
    /// the filled region: one contour for two rectangles or a cross, and for a square
    /// with a hole that a stroke crosses, one outside and the hole's two halves.
    #[test]
    fn crossing_edges_are_cut_at_one_point_and_join_up() {
        let cases = [
            (
                vec![
                    rect(4.0, 4.0, 20.0, 12.0, false),
                    rect(12.0, 8.0, 28.0, 20.0, false),
                ],
                vec![8],
            ),
            (
                vec![
                    rect(4.0, 13.0, 28.0, 19.0, false),
                    rect(13.0, 4.0, 19.0, 28.0, false),
                ],
                vec![12],
            ),
            (
                vec![
                    rect(4.0, 4.0, 28.0, 28.0, false),
                    rect(10.0, 10.0, 22.0, 22.0, true),
                    rect(14.0, 2.0, 18.0, 30.0, false),
                ],
                vec![4, 4, 12],
            ),
        ];
        for (contours, sizes) in cases {
            let cut = visible(&shape(contours)).expect("edges are hidden");
            let mut got: Vec<usize> = cut.contours.iter().map(|c| c.segments.len()).collect();
            got.sort_unstable();
            assert_eq!(got, sizes);
            for c in &cut.contours {
                let n = c.segments.len();
                for i in 0..n {
                    assert_eq!(c.segments[i].end(), c.segments[(i + 1) % n].start());
                }
            }
        }
    }

    #[test]
    fn a_cross_is_one_shape() {
        let s = shape(vec![
            rect(4.0, 13.0, 28.0, 19.0, false),
            rect(13.0, 4.0, 19.0, 28.0, false),
        ]);
        assert_right(&s, 32, 32);
        assert!(drawn(&s, 32, 32, false).inside > 0);
    }

    #[test]
    fn strokes_overlapping_by_a_sliver_have_no_seam() {
        // Overlapping by a third of a texel, and meeting exactly.
        for gap in [-0.3, 0.0] {
            let s = shape(vec![
                rect(4.0, 4.0, 16.0, 20.0, false),
                rect(16.0 + gap, 4.0, 28.0, 20.0, false),
            ]);
            assert_right(&s, 32, 24);
            let plain = drawn(&s, 32, 24, false);
            assert!(plain.inside > 0 && plain.worst < 0.25, "{}", plain.worst);
        }
    }

    #[test]
    fn a_stroke_across_a_hole_covers_its_edge() {
        let s = shape(vec![
            rect(4.0, 4.0, 28.0, 28.0, false),
            rect(10.0, 10.0, 22.0, 22.0, true),
            rect(14.0, 2.0, 18.0, 30.0, false),
        ]);
        assert_right(&s, 32, 32);
        assert!(drawn(&s, 32, 32, false).inside > 0);
    }

    #[test]
    fn outlines_without_overlaps_come_back_as_they_are() {
        let ring = shape(vec![
            rect(4.0, 4.0, 28.0, 28.0, false),
            rect(10.0, 10.0, 22.0, 22.0, true),
            rect(30.0, 4.0, 34.0, 8.0, false),
        ]);
        // Unifont's pixels that touch at a corner get a contour each.
        let pixels = crate::text::unifont::polygons(3, 2, |x, y| (x + y) % 2 == 0);
        let pixels = shape(
            pixels
                .iter()
                .map(|p| {
                    let p: Vec<Point> = p
                        .iter()
                        .map(|&(x, y)| Point::new(f64::from(x) * 3.0, f64::from(y) * 3.0))
                        .collect();
                    Contour {
                        segments: (0..p.len())
                            .map(|i| Segment::line(p[i], p[(i + 1) % p.len()]))
                            .collect(),
                    }
                })
                .collect(),
        );
        assert!(pixels.contours.len() >= 3);
        for s in [ring, pixels] {
            assert!(visible(&s).is_none());
        }
    }

    #[test]
    fn parts_follow_their_curves() {
        let curves = [
            Segment::line(Point::new(1.0, 2.0), Point::new(7.0, -3.0)),
            Segment::quad(
                Point::new(0.0, 0.0),
                Point::new(5.0, 9.0),
                Point::new(10.0, 1.0),
            ),
            Segment::cubic(
                Point::new(0.0, 0.0),
                Point::new(2.0, 8.0),
                Point::new(9.0, -4.0),
                Point::new(10.0, 5.0),
            ),
        ];
        for c in curves {
            for (t0, t1) in [(0.0, 0.3), (0.25, 0.8), (0.6, 1.0), (0.0, 1.0)] {
                let p = part(&c, t0, t1);
                for s in [0.0, 0.2, 0.5, 0.9, 1.0] {
                    let a = p.get(s);
                    let b = c.get(t0 + s * (t1 - t0));
                    assert!((a - b).norm() < 1e-9, "{c:?} {t0}..{t1} at {s}: {a} vs {b}");
                }
            }
        }
    }
}
