//! A development check of the post effects' passes (`--exercise-post-effects`): a
//! made-up picture is uploaded, and every frame one pass of vanilla's chains (with the
//! chains' own numbers) reads it with the real `post.frag` pipeline into an off-screen
//! target; every pixel that comes back is compared with what vanilla's shaders work out
//! for it on the CPU.
//!
//! The passes are the box blurs (`box_blur.fsh`, filtered between texels), the outline's
//! edges and blurs (`entity_sobel.fsh`, `entity_outline_box_blur.fsh`), the creeper's
//! colour matrix and mosaic (`color_convolve.fsh`, `bits.fsh`), the inversion
//! (`invert.fsh`), the tinted copy (`blit.fsh`), two of the spider's lenses
//! (`rotscale.vsh` with `spiderclip.fsh`) and the plain copy the frame ends with. The
//! picture is not a whole number of mosaic cells either way, has hard and soft edges in
//! its alpha, and no two neighbouring texels alike, so that a pass that reads the wrong
//! texel, or the picture upside down, reads wrong colours.

use std::sync::Arc;

use ruthenium_gpu::{
    Arrival, Encoder, Error, Gpu, Pipelines, Readback, TextureDesc, TextureId, TextureTable,
    UploadRing, vk,
};

use crate::pipelines::PipelineId;
use crate::post::{self, Effect, Mode, OUTLINE_CHAIN, Step};

/// The picture's size: neither a multiple of the mosaic's four.
const WIDTH: u32 = 42;
const HEIGHT: u32 = 26;
const _: () = assert!(!WIDTH.is_multiple_of(4) && !HEIGHT.is_multiple_of(4));
/// Mismatches printed in detail; the rest are only counted.
const PRINTED: u64 = 8;
/// How far a channel may be from the model's: the GPU's filtering between texels and
/// its rounding to bytes.
const TOLERANCE: u8 = 2;
/// How far a spider's lens may be moved to find a pixel's colour: its window lands a
/// float's error from a texel's edge here and there, where either texel is right.
const LENS_SLACK: f32 = 1e-4;

type Rgba = [u8; 4];

/// The weights the effects take brightness by (`color_convolve.fsh`, `bits.fsh`).
const LUMA: [f32; 3] = [0.3, 0.59, 0.11];

/// The passes checked, one a frame in turn, as their chains have them.
fn cases() -> Vec<(&'static str, Step)> {
    let creeper = post::chain(Effect::Creeper);
    let invert = post::chain(Effect::Invert);
    let spider = post::chain(Effect::Spider);
    let blur = post::chain(Effect::Blur);
    vec![
        ("blur across", blur[0]),
        ("blur down", blur[1]),
        ("spider's wide blur", spider[0]),
        ("spider's narrow blur", spider[3]),
        ("outline's edges", OUTLINE_CHAIN[0]),
        ("outline's blur across", OUTLINE_CHAIN[1]),
        ("outline's blur down", OUTLINE_CHAIN[2]),
        ("creeper's colours", creeper[0]),
        ("creeper's mosaic", creeper[1]),
        ("inversion", invert[0]),
        ("inversion's copy", invert[1]),
        ("spider's large lens", spider[4]),
        ("spider's turned lens", spider[5]),
        ("spider's tint", spider[9]),
        ("copy", post::copy_step()),
    ]
}

/// The picture's texels, rows top first: every channel of every texel its own, the
/// alpha solid or clear in blocks of three by five on the left and soft on the right.
fn picture() -> Vec<Rgba> {
    let hash = |x: u32, y: u32, k: u32| {
        let mut h =
            x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ k.wrapping_mul(0xC2B2_AE3D);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        (h & 0xFF) as u8
    };
    let mut out = Vec::with_capacity((WIDTH * HEIGHT) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let a = if x >= 30 {
                hash(x, y, 3)
            } else if (x / 3 + y / 5) % 3 == 0 {
                0
            } else {
                255
            };
            out.push([hash(x, y, 0), hash(x, y, 1), hash(x, y, 2), a]);
        }
    }
    out
}

/// A mistake the model can be told to make, for the tests: the check must catch it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// The picture read upside down (the top-left coordinates taken for vanilla's).
    UpsideDown,
    /// The mosaic's texel at its cell's own corner.
    CellCorner,
}

/// The picture as vanilla's shaders read it: places from its bottom left.
struct Source<'a> {
    texels: &'a [Rgba],
}

impl Source<'_> {
    /// The texel at `i` from the bottom left, the nearest edge's outside.
    fn texel(&self, i: [i64; 2]) -> [f32; 4] {
        let x = i[0].clamp(0, i64::from(WIDTH) - 1) as u32;
        let y = i[1].clamp(0, i64::from(HEIGHT) - 1) as u32;
        let row = HEIGHT - 1 - y;
        self.texels[(row * WIDTH + x) as usize].map(|c| f32::from(c) / 255.0)
    }

    /// The texel whose square holds `p`.
    fn nearest(&self, p: [f32; 2]) -> [f32; 4] {
        self.texel([
            (p[0] * WIDTH as f32).floor() as i64,
            (p[1] * HEIGHT as f32).floor() as i64,
        ])
    }

    /// The four texels around `p`, mixed by how near their centres are.
    fn linear(&self, p: [f32; 2]) -> [f32; 4] {
        let tx = p[0] * WIDTH as f32 - 0.5;
        let ty = p[1] * HEIGHT as f32 - 0.5;
        let (x0, y0) = (tx.floor(), ty.floor());
        let (fx, fy) = (tx - x0, ty - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let a = self.texel([x0, y0]);
        let b = self.texel([x0 + 1, y0]);
        let c = self.texel([x0, y0 + 1]);
        let d = self.texel([x0 + 1, y0 + 1]);
        std::array::from_fn(|k| {
            let bottom = a[k] + (b[k] - a[k]) * fx;
            let top = c[k] + (d[k] - c[k]) * fx;
            bottom + (top - bottom) * fy
        })
    }

    fn read(&self, step: &Step, p: [f32; 2]) -> [f32; 4] {
        if step.linear {
            self.linear(p)
        } else {
            self.nearest(p)
        }
    }

    /// `box_blur.fsh`'s sum: every other place between texels from the far side, and
    /// the last texel at half weight.
    fn boxed(&self, step: &Step, at: [f32; 2], dir: [f32; 2], radius: f32) -> [f32; 4] {
        let size = [WIDTH as f32, HEIGHT as f32];
        let mut sum = [0.0; 4];
        let mut add = |a: f32, weight: f32| {
            let p = [at[0] + dir[0] / size[0] * a, at[1] + dir[1] / size[1] * a];
            let c = self.read(step, p);
            for k in 0..4 {
                sum[k] += c[k] * weight;
            }
        };
        let mut a = 0.5 - radius;
        while a <= radius {
            add(a, 1.0);
            a += 2.0;
        }
        add(radius, 0.5);
        sum
    }
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Brightness kept, the colour pushed from it by `amount`.
fn saturate(c: [f32; 3], amount: f32) -> [f32; 3] {
    let y = dot3(c, LUMA);
    c.map(|v| y + (v - y) * amount)
}

fn to_bytes(c: [f32; 4]) -> Rgba {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The colour vanilla's pass `step` gives the pixel whose centre is at `at` (from the
/// bottom left) and `pixel` (from the top left), with the spider's lens moved by
/// `nudge`.
fn shade(
    src: &Source,
    step: &Step,
    at: [f32; 2],
    pixel: [u32; 2],
    nudge: [f32; 2],
    fault: Fault,
) -> [f32; 4] {
    let [p0, p1, p2, p3] = step.params;
    match step.mode {
        Mode::BoxBlur => {
            let radius = p0[2];
            src.boxed(step, at, [p0[0], p0[1]], radius)
                .map(|v| v / (radius + 0.5))
        }
        Mode::OutlineBlur => {
            let s = src.boxed(step, at, [p0[0], p0[1]], 2.0);
            [s[0] / 2.5, s[1] / 2.5, s[2] / 2.5, s[3]]
        }
        Mode::Sobel => {
            let (dx, dy) = (1.0 / WIDTH as f32, 1.0 / HEIGHT as f32);
            let c = src.read(step, at);
            let n = [
                [at[0] - dx, at[1]],
                [at[0] + dx, at[1]],
                [at[0], at[1] - dy],
                [at[0], at[1] + dy],
            ]
            .map(|p| src.read(step, p));
            let mut edge = 0.0;
            let mut colour: [f32; 3] = std::array::from_fn(|k| c[k] * c[3]);
            for t in n {
                edge += (c[3] - t[3]).abs();
                for k in 0..3 {
                    colour[k] += t[k] * t[3];
                }
            }
            [
                colour[0] * 0.2,
                colour[1] * 0.2,
                colour[2] * 0.2,
                edge.clamp(0.0, 1.0),
            ]
        }
        Mode::Convolve => {
            let c = src.read(step, at);
            let c = [c[0], c[1], c[2]];
            let m = [p0, p1, p2].map(|row| dot3(c, [row[0], row[1], row[2]]));
            let [r, g, b] = saturate(m, p3[0]);
            [r, g, b, 1.0]
        }
        Mode::Bits => {
            let levels = p0[0];
            let size = p0[1] as i64;
            let texel = [
                (at[0] * WIDTH as f32).floor() as i64,
                (at[1] * HEIGHT as f32).floor() as i64,
            ];
            let back = if fault == Fault::CellCorner { 0 } else { 1 };
            let c = src.texel(texel.map(|t| t / size * size - back));
            let c = [c[0], c[1], c[2]].map(|v| v - (v * levels).fract() / levels);
            let [r, g, b] = saturate(c, p0[2]);
            [r, g, b, 1.0]
        }
        Mode::Invert => {
            let c = src.read(step, at);
            let mix = |v: f32| v + (1.0 - v - v) * p0[0];
            [mix(c[0]), mix(c[1]), mix(c[2]), 1.0]
        }
        Mode::Blit => {
            let c = src.read(step, at);
            std::array::from_fn(|k| c[k] * p0[k])
        }
        Mode::Spider => {
            let (s, c) = p1[0].to_radians().sin_cos();
            let lens = [
                (at[0] * c - at[1] * s) * p0[0] + p0[2] + nudge[0],
                (at[1] * c + at[0] * s) * p0[1] + p0[3] + nudge[1],
            ];
            let inside = src.read(step, lens);
            let around = src.nearest(at);
            let (cut, fade) = (p2, p3);
            let mix = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
                std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
            };
            let mut o = inside;
            if lens[0] < cut[0] || lens[1] < cut[1] || lens[0] > cut[2] || lens[1] > cut[3] {
                o = around;
            }
            if lens[0] < fade[0] {
                o = mix(around, o, (cut[0] - lens[0]) / (cut[0] - fade[0]));
            }
            if lens[1] < fade[1] {
                o = mix(around, o, (cut[1] - lens[1]) / (cut[1] - fade[1]));
            }
            if lens[0] > fade[2] {
                o = mix(around, o, (cut[2] - lens[0]) / (cut[2] - fade[2]));
            }
            if lens[1] > fade[3] {
                o = mix(around, o, (cut[3] - lens[1]) / (cut[3] - fade[3]));
            }
            [o[0], o[1], o[2], 1.0]
        }
        Mode::Copy => {
            let row = if fault == Fault::UpsideDown {
                HEIGHT - 1 - pixel[1]
            } else {
                pixel[1]
            };
            src.texels[(row * WIDTH + pixel[0]) as usize].map(|v| f32::from(v) / 255.0)
        }
    }
}

/// What each pixel of a pass may read, rows top first: one colour, or for a spider's
/// lens those of the window nudged a hair each way.
fn expected(step: &Step, texels: &[Rgba], fault: Fault) -> Vec<Vec<Rgba>> {
    let src = Source { texels };
    let nudges: &[[f32; 2]] = if step.mode == Mode::Spider {
        &[
            [0.0, 0.0],
            [LENS_SLACK, 0.0],
            [-LENS_SLACK, 0.0],
            [0.0, LENS_SLACK],
            [0.0, -LENS_SLACK],
        ]
    } else {
        &[[0.0, 0.0]]
    };
    let mut out = Vec::with_capacity((WIDTH * HEIGHT) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let down = (y as f32 + 0.5) / HEIGHT as f32;
            let at = [
                (x as f32 + 0.5) / WIDTH as f32,
                if fault == Fault::UpsideDown {
                    down
                } else {
                    1.0 - down
                },
            ];
            let mut allowed: Vec<Rgba> = nudges
                .iter()
                .map(|&n| to_bytes(shade(&src, step, at, [x, y], n, fault)))
                .collect();
            allowed.dedup();
            out.push(allowed);
        }
    }
    out
}

/// Whether `pixels` (RGBA, rows top first) reads what `expected` allows within
/// [`TOLERANCE`]. Says what is wrong while `printed` is below [`PRINTED`].
fn compare(what: &str, frame: u64, expected: &[Vec<Rgba>], pixels: &[u8], printed: u64) -> bool {
    let wrong = expected.iter().enumerate().find_map(|(i, allowed)| {
        let got: Rgba = pixels[i * 4..i * 4 + 4].try_into().expect("4 bytes");
        let near = |want: &Rgba| {
            got.iter()
                .zip(want)
                .all(|(&g, &w)| g.abs_diff(w) <= TOLERANCE)
        };
        (!allowed.iter().any(near)).then_some((i, got, allowed))
    });
    if let Some((i, got, allowed)) = wrong {
        if printed < PRINTED {
            let (x, y) = (i as u32 % WIDTH, i as u32 / WIDTH);
            eprintln!(
                "[post-check] frame {frame}, {what}: pixel ({x}, {y}) reads {got:?}, must be one of {allowed:?} within {TOLERANCE}"
            );
        }
        return false;
    }
    true
}

/// What the check has seen so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct PostCheckReport {
    /// Passes drawn, read back and compared.
    pub compared: u64,
    /// How many of them had a wrong pixel.
    pub mismatches: u64,
    /// The passes there are.
    pub passes: usize,
}

impl PostCheckReport {
    /// Every pass was compared at least once, and none was wrong.
    pub fn passed(&self) -> bool {
        self.compared >= self.passes as u64 && self.mismatches == 0
    }
}

/// See the module docs.
#[derive(Debug)]
pub(crate) struct PostCheck {
    gpu: Arc<Gpu>,
    target: Readback,
    picture: TextureId,
    texels: Vec<Rgba>,
    cases: Vec<(&'static str, Step)>,
    /// What each pass must read, once it was drawn.
    pictures: Vec<Option<Vec<Vec<Rgba>>>>,
    /// The pass each frame drawn drew: `(frame, case)`.
    drawn: Option<(u64, usize)>,
    next: usize,
    report: PostCheckReport,
}

fn extent() -> vk::Extent2D {
    vk::Extent2D {
        width: WIDTH,
        height: HEIGHT,
    }
}

impl PostCheck {
    pub fn new(
        gpu: Arc<Gpu>,
        format: vk::Format,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
    ) -> Result<PostCheck, Error> {
        let target = Readback::new(gpu.clone(), format, extent())?;
        let texels = picture();
        let picture = textures.create_with(
            uploads,
            TextureDesc::rgba8(WIDTH, HEIGHT),
            &[texels.as_flattened()],
            Arrival::NextFrame,
        )?;
        let cases = cases();
        Ok(PostCheck {
            gpu,
            target,
            picture,
            texels,
            pictures: vec![None; cases.len()],
            report: PostCheckReport {
                passes: cases.len(),
                ..PostCheckReport::default()
            },
            cases,
            drawn: None,
            next: 0,
        })
    }

    pub fn report(&self) -> PostCheckReport {
        self.report
    }

    /// Compares what has come back and draws the next pass. `completed` is a frame the
    /// GPU has finished; call it after `textures.begin_frame` for the frame `encoder`
    /// records, whose number is `frame`.
    pub fn step(
        &mut self,
        encoder: &mut Encoder<'_>,
        completed: u64,
        frame: u64,
        textures: &TextureTable,
        pipelines: &Pipelines,
    ) -> Result<(), Error> {
        if let Some((_, pixels)) = self.target.take(completed)
            && let Some((drawn, case)) = self.drawn.take()
        {
            let (what, step) = self.cases[case];
            let texels = &self.texels;
            let expected =
                self.pictures[case].get_or_insert_with(|| expected(&step, texels, Fault::None));
            let ok = compare(what, drawn, expected, pixels, self.report.mismatches);
            self.report.compared += 1;
            self.report.mismatches += u64::from(!ok);
        }
        if self.target.format() != pipelines.format() {
            self.target = Readback::new(self.gpu.clone(), pipelines.format(), extent())?;
            self.drawn = None;
        }
        if !textures.is_ready(self.picture) || self.target.pending() {
            return Ok(());
        }
        let case = self.next;
        self.next = (self.next + 1) % self.cases.len();
        let (_, step) = self.cases[case];
        let picture = self.picture;
        let push = post::push(&step, |_| picture, [WIDTH as f32, HEIGHT as f32]);
        let mut pass = encoder.readback_pass(pipelines, &mut self.target);
        // SAFETY: the push constants are post.frag's, which reads no frame data; the
        // texture it names is the check's own picture, which has arrived.
        unsafe { pass.draw(PipelineId::Post.index(), &push, 3, 1) };
        pass.finish();
        self.drawn = Some((frame, case));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture a pass would read with the model's `fault`, as bytes.
    fn drawn_with(step: &Step, fault: Fault) -> Vec<u8> {
        expected(step, &picture(), fault)
            .into_iter()
            .flat_map(|allowed| allowed[0])
            .collect()
    }

    #[test]
    fn every_pass_of_every_chain_kind_is_checked() {
        let modes: Vec<Mode> = cases().iter().map(|c| c.1.mode).collect();
        for m in [
            Mode::BoxBlur,
            Mode::OutlineBlur,
            Mode::Sobel,
            Mode::Convolve,
            Mode::Bits,
            Mode::Invert,
            Mode::Blit,
            Mode::Spider,
            Mode::Copy,
        ] {
            assert!(modes.contains(&m), "{m:?}");
        }
        // Filtered and not.
        assert!(cases().iter().any(|c| c.1.linear));
        assert!(cases().iter().any(|c| !c.1.linear));
    }

    #[test]
    fn the_right_picture_passes_and_mistakes_fail() {
        for (what, step) in cases() {
            let good = expected(&step, &picture(), Fault::None);
            assert!(
                compare(what, 0, &good, &drawn_with(&step, Fault::None), PRINTED),
                "{what}"
            );
            // Upside down, every pass reads wrong.
            assert!(
                !compare(
                    what,
                    0,
                    &good,
                    &drawn_with(&step, Fault::UpsideDown),
                    PRINTED
                ),
                "{what} upside down"
            );
        }
        let mosaic = cases()
            .into_iter()
            .find(|c| c.1.mode == Mode::Bits)
            .unwrap()
            .1;
        let good = expected(&mosaic, &picture(), Fault::None);
        assert!(!compare(
            "mosaic",
            0,
            &good,
            &drawn_with(&mosaic, Fault::CellCorner),
            PRINTED
        ));
    }

    #[test]
    fn the_picture_has_what_the_passes_need() {
        let p = picture();
        // Alpha solid, clear and between.
        assert!(p.iter().any(|t| t[3] == 0) && p.iter().any(|t| t[3] == 255));
        assert!(p.iter().any(|t| t[3] > 0 && t[3] < 255));
        // No texel the same as the one beside or below it.
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let t = p[(y * WIDTH + x) as usize];
                if x + 1 < WIDTH {
                    assert_ne!(&t[..3], &p[(y * WIDTH + x + 1) as usize][..3]);
                }
                if y + 1 < HEIGHT {
                    assert_ne!(&t[..3], &p[((y + 1) * WIDTH + x) as usize][..3]);
                }
            }
        }
    }

    #[test]
    fn the_model_reads_vanillas_numbers() {
        // The inversion at 0.8: black reads 0.8, white 0.2.
        let step = cases()
            .into_iter()
            .find(|c| c.1.mode == Mode::Invert)
            .unwrap()
            .1;
        let texels = vec![[0, 255, 0, 255]; (WIDTH * HEIGHT) as usize];
        let e = expected(&step, &texels, Fault::None);
        assert_eq!(e[0], [[204, 51, 204, 255]]);
        // A copy is the picture.
        let copy = post::copy_step();
        let p = picture();
        let e = expected(&copy, &p, Fault::None);
        assert!(e.iter().zip(&p).all(|(a, t)| a == &[*t]));
    }
}
