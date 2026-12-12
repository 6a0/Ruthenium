//! Development: how much of the terrain a frame drew is hidden behind the terrain itself
//! (`--occlusion-probe`). A frame draws its solid and cutout terrain alone and keeps
//! its depths; each drawn section's box is then held against them, on the CPU.
//!
//! A section counts as hidden when every pixel its box's rectangle on the target covers
//! holds something nearer than the box's nearest corner. That is what a perfect test
//! of rectangles hides; the box's own outline would hide a little more. The same test
//! against a pyramid of farthest depths, with the rectangle covered by at most so many
//! texels a side of one level, is what a test on the GPU could do with as many reads.
//!
//! The frame's own test on the GPU ([`ruthenium_gpu::Occlusion`]) draws the boxes
//! against the depths instead. Where it ran, what it left out is checked here: a
//! section it hid has to be behind these depths at every pixel of its box, and the eye
//! outside the box.

use crate::terrain::View;

/// A section a frame drew: its mesh's box in blocks from the camera's block, and how
/// many solid and cutout quads were drawn of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawnSection {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub quads: u32,
}

/// Texels a side that a pyramid test reads at most, for each of [`OcclusionReport::pyramid`].
pub const FOOTPRINTS: [u32; 3] = [8, 4, 2];

/// How far nearer than a box's nearest corner a depth has to be to hide it: the depths
/// are the GPU's and the corner is worked out here.
const NEARER: f32 = 1.0001;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hidden {
    pub sections: u32,
    pub quads: u64,
}

impl Hidden {
    fn add(&mut self, s: &DrawnSection) {
        self.sections += 1;
        self.quads += u64::from(s.quads);
    }
}

/// What [`measure`] found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OcclusionReport {
    /// The sections drawn and their quads.
    pub sections: u32,
    pub quads: u64,
    /// Those whose box is on no pixel of the target.
    pub off_target: Hidden,
    /// Those hidden at every pixel of their rectangle (the ones off the target too).
    pub pixels: Hidden,
    /// Those a pyramid test hides, for each of [`FOOTPRINTS`].
    pub pyramid: [Hidden; 3],
    /// If the frame tested on the GPU which sections are hidden
    /// ([`ruthenium_gpu::Occlusion`]): those it hid, and those of them whose box is
    /// clearly nearer than these depths at some pixel, which it should have drawn.
    pub gpu: Option<(Hidden, Hidden)>,
}

impl std::fmt::Display for OcclusionReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let share = |h: &Hidden| {
            format!(
                "{} sections ({:.0}%), {} quads ({:.0}%)",
                h.sections,
                100.0 * f64::from(h.sections) / f64::from(self.sections.max(1)),
                h.quads,
                100.0 * h.quads as f64 / self.quads.max(1) as f64
            )
        };
        write!(
            f,
            "{} sections, {} quads drawn; off the target {}; hidden by pixels {}",
            self.sections,
            self.quads,
            share(&self.off_target),
            share(&self.pixels)
        )?;
        for (k, h) in FOOTPRINTS.iter().zip(&self.pyramid) {
            write!(f, "; by {k}x{k} texels {}", share(h))?;
        }
        if let Some((hid, wrongly)) = &self.gpu {
            write!(
                f,
                "; the GPU's test hid {}, wrongly {}",
                share(hid),
                share(wrongly)
            )?;
        }
        Ok(())
    }
}

/// A level of the pyramid: the farthest (lowest) depth of each texel's pixels.
struct Level {
    width: usize,
    height: usize,
    depths: Vec<f32>,
}

fn pyramid(width: usize, height: usize, depths: &[f32]) -> Vec<Level> {
    let mut levels = vec![Level {
        width,
        height,
        depths: depths.to_vec(),
    }];
    while levels.last().is_some_and(|l| l.width > 1 || l.height > 1) {
        let last = levels.last().expect("one level");
        let (w, h) = (last.width.div_ceil(2), last.height.div_ceil(2));
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut far = f32::INFINITY;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = (
                        (2 * x + dx).min(last.width - 1),
                        (2 * y + dy).min(last.height - 1),
                    );
                    far = far.min(last.depths[sy * last.width + sx]);
                }
                out[y * w + x] = far;
            }
        }
        levels.push(Level {
            width: w,
            height: h,
            depths: out,
        });
    }
    levels
}

/// Where a box is on the target.
enum Rect {
    /// Some of it is beside or behind the eye: it cannot be judged, and counts as seen.
    Near,
    /// On no pixel.
    Off,
    /// The pixels it covers at most (inclusive), and its nearest corner's depth.
    On {
        x: [usize; 2],
        y: [usize; 2],
        nearest: f32,
    },
}

fn rect(view: &View, s: &DrawnSection, width: usize, height: usize) -> Rect {
    let (mut lo, mut hi, mut nearest) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2], 0.0f32);
    for corner in 0..8 {
        let p = std::array::from_fn(|i| {
            (if corner >> i & 1 == 1 {
                s.max[i]
            } else {
                s.min[i]
            }) + view.offset[i]
        });
        let Some([x, y, depth]) = view.project(p) else {
            return Rect::Near;
        };
        if depth >= 1.0 {
            return Rect::Near;
        }
        let at = [
            (x * 0.5 + 0.5) * width as f32,
            (y * 0.5 + 0.5) * height as f32,
        ];
        for i in 0..2 {
            lo[i] = lo[i].min(at[i]);
            hi[i] = hi[i].max(at[i]);
        }
        nearest = nearest.max(depth);
    }
    let size = [width as f32, height as f32];
    if (0..2).any(|i| hi[i] <= 0.0 || lo[i] >= size[i]) {
        return Rect::Off;
    }
    let span = |i: usize, max: usize| {
        [
            (lo[i].floor().max(0.0) as usize).min(max - 1),
            (hi[i].ceil().max(1.0) as usize - 1).min(max - 1),
        ]
    };
    Rect::On {
        x: span(0, width),
        y: span(1, height),
        nearest,
    }
}

/// Whether every texel of `level` under the pixels is nearer than `nearest`.
fn hides(level: &Level, shift: usize, x: [usize; 2], y: [usize; 2], nearest: f32) -> bool {
    hides_by(level, shift, x, y, nearest * NEARER)
}

/// Whether every texel of `level` under the pixels is nearer than `limit`.
fn hides_by(level: &Level, shift: usize, x: [usize; 2], y: [usize; 2], limit: f32) -> bool {
    (y[0] >> shift..=y[1] >> shift).all(|ty| {
        let row = &level.depths[ty * level.width..(ty + 1) * level.width];
        row[x[0] >> shift..=x[1] >> shift]
            .iter()
            .all(|d| *d > limit)
    })
}

/// How much nearer than the depth at a pixel a box's face has to be there, and how far
/// inside the face's outline the pixel's middle, in pixels, for the box to count as
/// clearly seen at that pixel: the GPU draws the box a little larger and nearer than
/// it is, and its arithmetic is not this one's to the bit.
const CLEARLY: f32 = 1.0001;
const INSIDE: f32 = 0.5;

/// The faces of a box: their corners in order round the face (a corner's bits say
/// which of its coordinates are the greatest), the axis they are across, and whether
/// they are at the greatest coordinate on it.
const FACES: [([usize; 4], usize, bool); 6] = [
    ([0, 4, 6, 2], 0, false),
    ([1, 3, 7, 5], 0, true),
    ([0, 1, 5, 4], 1, false),
    ([2, 6, 7, 3], 1, true),
    ([0, 2, 3, 1], 2, false),
    ([4, 5, 7, 6], 2, true),
];

/// A pixel at which the box of `s` is clearly nearer than `depths`, if there is one:
/// the pixel, the depth of the box's face there and the depth there. A box with a
/// corner beside or behind the eye is not judged.
fn clearly_seen(
    view: &View,
    s: &DrawnSection,
    width: usize,
    height: usize,
    depths: &[f32],
) -> Option<(usize, usize, f32, f32)> {
    let mut corners = [[0.0f32; 3]; 8];
    for (c, out) in corners.iter_mut().enumerate() {
        let p = std::array::from_fn(|i| {
            (if c >> i & 1 == 1 { s.max[i] } else { s.min[i] }) + view.offset[i]
        });
        let [x, y, depth] = view.project(p)?;
        if depth >= 1.0 {
            return None;
        }
        *out = [
            (x * 0.5 + 0.5) * width as f32,
            (y * 0.5 + 0.5) * height as f32,
            depth,
        ];
    }
    for (face, axis, greatest) in FACES {
        // Only the faces towards the eye, which is where the offset puts the origin.
        let plane = if greatest { s.max[axis] } else { s.min[axis] } + view.offset[axis];
        if (greatest && plane >= 0.0) || (!greatest && plane <= 0.0) {
            continue;
        }
        let q = face.map(|c| corners[c]);
        let area: f32 = (0..4)
            .map(|i| {
                let (a, b) = (q[i], q[(i + 1) % 4]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum();
        if area.abs() < 1.0 {
            continue;
        }
        let sign = area.signum();
        // A depth is the same in every direction across a flat face: from three corners.
        let e = [1, 2].map(|i| std::array::from_fn::<f32, 3, _>(|k| q[i][k] - q[0][k]));
        let det = e[0][0] * e[1][1] - e[0][1] * e[1][0];
        if det.abs() < 1e-6 {
            continue;
        }
        let across = (e[0][2] * e[1][1] - e[1][2] * e[0][1]) / det;
        let down = (e[0][0] * e[1][2] - e[1][0] * e[0][2]) / det;
        let span = |k: usize, size: usize| {
            let lo = q.iter().map(|c| c[k]).fold(f32::INFINITY, f32::min);
            let hi = q.iter().map(|c| c[k]).fold(f32::NEG_INFINITY, f32::max);
            (lo.floor().max(0.0) as usize).min(size)..(hi.ceil().max(0.0) as usize).min(size)
        };
        for py in span(1, height) {
            for px in span(0, width) {
                let c = [px as f32 + 0.5, py as f32 + 0.5];
                let inside = (0..4).all(|i| {
                    let (a, b) = (q[i], q[(i + 1) % 4]);
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    sign * (dx * (c[1] - a[1]) - dy * (c[0] - a[0]))
                        >= INSIDE * (dx * dx + dy * dy).sqrt()
                });
                if !inside {
                    continue;
                }
                let depth = q[0][2] + across * (c[0] - q[0][0]) + down * (c[1] - q[0][1]);
                let there = depths[py * width + px];
                if depth > there * CLEARLY {
                    return Some((px, py, depth, there));
                }
            }
        }
    }
    None
}

/// Holds the sections' boxes against a frame's depths (rows top first, `width` a row,
/// 1 at the near plane), as `view` saw them.
///
/// `gpu` is what the frame's own test on the GPU found, a word a section (0: hidden), if
/// it tested: the depths are then of what it drew, and the box of every section it hid
/// has to be behind them at every pixel. Those of which a pixel is clearly not, and any
/// the eye is in, are counted, and the first few described on stderr.
pub fn measure(
    width: u32,
    height: u32,
    depths: &[f32],
    view: &View,
    sections: &[DrawnSection],
    gpu: Option<&[u32]>,
) -> OcclusionReport {
    let (width, height) = (width as usize, height as usize);
    let mut report = OcclusionReport::default();
    if width == 0 || height == 0 || depths.len() < width * height {
        return report;
    }
    let levels = pyramid(width, height, depths);
    report.gpu = gpu.map(|_| Default::default());
    for (i, s) in sections.iter().enumerate() {
        report.sections += 1;
        report.quads += u64::from(s.quads);
        let rect = rect(view, s, width, height);
        if let (Some((hid, wrongly)), Some(0)) = (&mut report.gpu, gpu.and_then(|g| g.get(i))) {
            hid.add(s);
            // The eye is where the offset puts the origin: a box it is in is seen from
            // inside, whatever the depths are.
            let around = (0..3)
                .all(|k| s.min[k] + view.offset[k] <= 0.0 && s.max[k] + view.offset[k] >= 0.0);
            let seen = if around {
                Some("the eye is in its box".to_owned())
            } else {
                clearly_seen(view, s, width, height, depths).map(|(x, y, depth, there)| {
                    format!(
                        "at pixel {x}, {y} its box's depth is {depth:e}, the depth there {there:e}"
                    )
                })
            };
            if let Some(what) = seen {
                wrongly.add(s);
                if wrongly.sections <= 8 {
                    eprintln!(
                        "[ruthenium] occlusion probe: section {i} {:?}..{:?} ({} quads) wrongly hidden: {what}",
                        s.min, s.max, s.quads
                    );
                }
            }
        }
        match rect {
            Rect::Near => {}
            Rect::Off => {
                report.off_target.add(s);
                report.pixels.add(s);
                for h in &mut report.pyramid {
                    h.add(s);
                }
            }
            Rect::On { x, y, nearest } => {
                if hides(&levels[0], 0, x, y, nearest) {
                    report.pixels.add(s);
                }
                for (k, h) in FOOTPRINTS.iter().zip(&mut report.pyramid) {
                    let fits = |shift: usize| {
                        (x[1] >> shift) - (x[0] >> shift) < *k as usize
                            && (y[1] >> shift) - (y[0] >> shift) < *k as usize
                    };
                    let shift = (0..levels.len())
                        .find(|l| fits(*l))
                        .unwrap_or(levels.len() - 1);
                    if hides(&levels[shift], shift, x, y, nearest) {
                        h.add(s);
                    }
                }
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 64;
    const H: u32 = 64;

    /// A camera at the origin looking north (towards -z), and the depth of a wall
    /// across the view that many blocks away.
    fn view() -> View {
        View::eye_space(70.0, 1.0)
    }

    fn depth_at(view: &View, blocks: f32) -> f32 {
        view.project([0.0, 0.0, -blocks]).expect("in front")[2]
    }

    fn cube(z: f32, quads: u32) -> DrawnSection {
        DrawnSection {
            min: [-1.0, -1.0, -z - 2.0],
            max: [1.0, 1.0, -z],
            quads,
        }
    }

    #[test]
    fn a_wall_hides_what_is_behind_it_and_nothing_in_front() {
        let view = view();
        let wall = vec![depth_at(&view, 10.0); (W * H) as usize];
        let sections = [cube(20.0, 7), cube(5.0, 11)];
        let r = measure(W, H, &wall, &view, &sections, None);
        assert_eq!((r.sections, r.quads), (2, 18));
        let behind = Hidden {
            sections: 1,
            quads: 7,
        };
        assert_eq!(r.pixels, behind);
        assert_eq!(r.pyramid, [behind; 3]);
        assert_eq!(r.off_target, Hidden::default());
    }

    #[test]
    fn what_the_gpu_hid_has_to_be_behind_the_depths_at_every_pixel_of_its_box() {
        let view = view();
        let mut wall = vec![depth_at(&view, 10.0); (W * H) as usize];
        let wrongly = |wall: &[f32], s: DrawnSection| {
            let r = measure(W, H, wall, &view, &[s], Some(&[0]));
            let (hid, wrongly) = r.gpu.expect("tested");
            assert_eq!(hid.sections, 1);
            wrongly.sections
        };
        // Behind the wall: rightly hidden. Before it: not.
        assert_eq!(wrongly(&wall, cube(20.0, 7)), 0);
        assert_eq!(wrongly(&wall, cube(5.0, 7)), 1);
        // A section the GPU drew is never counted.
        let drawn = measure(W, H, &wall, &view, &[cube(5.0, 7)], Some(&[1]));
        assert_eq!(drawn.gpu, Some((Hidden::default(), Hidden::default())));
        // One pixel of sky in the middle, where the cube behind is, shows it.
        wall[(H / 2 * W + W / 2) as usize] = 0.0;
        assert_eq!(wrongly(&wall, cube(20.0, 7)), 1);
        // A pixel of sky beside its box does not.
        let mut beside = vec![depth_at(&view, 10.0); (W * H) as usize];
        beside[(H / 2 * W + 1) as usize] = 0.0;
        assert_eq!(wrongly(&beside, cube(20.0, 7)), 0);
    }

    #[test]
    fn a_hole_in_the_wall_shows_what_is_behind_it() {
        let view = view();
        let mut wall = vec![depth_at(&view, 10.0); (W * H) as usize];
        // One pixel of sky in the middle, where the cube behind is.
        wall[(H / 2 * W + W / 2) as usize] = 0.0;
        let r = measure(W, H, &wall, &view, &[cube(20.0, 7)], None);
        assert_eq!(r.pixels, Hidden::default());
        assert_eq!(r.pyramid, [Hidden::default(); 3]);
    }

    #[test]
    fn coarse_texels_hide_no_more_than_pixels_do() {
        let view = view();
        // A wall with a column of sky just beside the box's rectangle: every pixel of
        // the rectangle hides the box, but the texels a coarse level covers it with
        // reach into the sky.
        let mut wall = vec![depth_at(&view, 5.0); (W * H) as usize];
        let wide = DrawnSection {
            min: [-3.0, -3.0, -12.0],
            max: [3.0, 3.0, -10.0],
            quads: 3,
        };
        let Rect::On { x, .. } = rect(&view, &wide, W as usize, H as usize) else {
            panic!("on the target");
        };
        let beside = x[0] - 1;
        assert_eq!(
            beside >> 4,
            x[0] >> 4,
            "in the rectangle's first texel of 16 pixels"
        );
        for row in wall.as_chunks_mut::<{ W as usize }>().0 {
            row[beside] = 0.0;
        }
        let r = measure(W, H, &wall, &view, &[wide], None);
        assert_eq!(r.pixels.sections, 1, "{r}");
        for h in r.pyramid {
            assert!(h.sections <= r.pixels.sections);
        }
        assert_eq!(r.pyramid[2].sections, 0, "{r}");
    }

    #[test]
    fn a_box_around_the_eye_counts_as_seen_and_one_beside_the_target_as_off_it() {
        let view = view();
        let wall = vec![depth_at(&view, 10.0); (W * H) as usize];
        let around = DrawnSection {
            min: [-1.0, -1.0, -1.0],
            max: [1.0, 1.0, 1.0],
            quads: 5,
        };
        let beside = DrawnSection {
            min: [500.0, -1.0, -22.0],
            max: [502.0, 1.0, -20.0],
            quads: 9,
        };
        let r = measure(W, H, &wall, &view, &[around, beside], None);
        assert_eq!(r.off_target.quads, 9);
        assert_eq!(r.pixels.quads, 9);
        // Had the GPU hidden both, the one around the eye would be wrongly so.
        let r = measure(W, H, &wall, &view, &[around, beside], Some(&[0, 0]));
        let (hid, wrongly) = r.gpu.expect("tested");
        assert_eq!((hid.sections, wrongly.sections, wrongly.quads), (2, 1, 5));
    }
}
