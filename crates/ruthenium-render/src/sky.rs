//! The sky: the dome in the sky's colour, the glow of a sunrise or sunset, the sun, the
//! moon in its phase and the stars; the End's sky. Everything is a small mesh around
//! the camera that turns with nothing but the camera, built once, as 26.3's
//! `SkyRenderer` builds them.
//!
//! Vanilla draws the sky first, over the cleared target, and the world over it. Drawn
//! that way here it is the reference; drawn after the world's opaque layers, at the
//! depth nothing but the clear has, it comes to the same picture and the world's own
//! pixels are never shaded twice.

use std::sync::Arc;

use ruthenium_gpu::{
    BufferPool, Error, FrameData, Gpu, Pass, PoolConfig, RangeHandle, SamplerId, TextureId,
    TextureTable, UploadRing, UploadTicket, VertexAttribute, VertexInput, vk,
};
use ruthenium_javamath::mth;

use crate::Made;
use crate::atmosphere::fog_line;
use crate::pipelines::PipelineId;
use crate::terrain::View;

/// Bytes of one sky vertex: a position, a texture coordinate and a colour.
pub const SKY_VERTEX_BYTES: usize = 24;

/// The layout the sky pipelines read: `sky_tex.vert`'s inputs at locations 0, 1 and 2.
pub const SKY_VERTEX: VertexInput = VertexInput {
    stride: SKY_VERTEX_BYTES as u32,
    attributes: &[
        VertexAttribute {
            offset: 0,
            format: vk::Format::R32G32B32_SFLOAT,
        },
        VertexAttribute {
            offset: 12,
            format: vk::Format::R32G32_SFLOAT,
        },
        VertexAttribute {
            offset: 20,
            format: vk::Format::R8G8B8A8_UNORM,
        },
    ],
    per_instance: false,
    instance_stride: 0,
    instance_attributes: &[],
};

/// `sky_tex.frag`'s kinds of draw.
pub(crate) const FOGGED: u32 = 0;
pub(crate) const COLOURED: u32 = 1;
const TEXTURED: u32 = 2;

/// How far out the dome reaches and how high above (or below) the camera its middle
/// is (`SkyRenderer.buildSkyDisc`).
const DOME_RADIUS: f32 = 512.0;
const DOME_HEIGHT: f32 = 16.0;
/// Pre-built clamped dome radii used in `SkyOrder::Late` (`behind = true`) when opaque
/// fog (`fog.a >= 1.0`) reaches `t = 1.0` well inside `DOME_RADIUS`, skipping the outer
/// horizon skirt whose fragments would write `fog.rgb == clear_colour`.
const DOME_CLAMP_RADII: [f32; 7] = [64.0, 128.0, 160.0, 192.0, 256.0, 320.0, 384.0];
/// How far the dark half below the horizon is raised.
const DARK_RAISE: f32 = 12.0;
/// The distance of the sun, the moon and the stars, and half the widths of the first
/// two.
const BODY_DISTANCE: f32 = 100.0;
const SUN_SIZE: f32 = 30.0;
const MOON_SIZE: f32 = 20.0;
/// Stars tried, and the seed they are scattered from.
const STAR_TRIES: usize = 1500;
const STAR_SEED: i64 = 10842;
/// The End's sky: half the side of its box, how often its texture repeats along a
/// side, and the grey it is multiplied by.
const END_HALF: f32 = 100.0;
const END_REPEATS: f32 = 16.0;
const END_GREY: [u8; 4] = [0x28, 0x28, 0x28, 0xFF];
/// The End's flash quad (`SkyRenderer.java:60-61, 140`).
const END_FLASH_DISTANCE: f32 = 100.0;
const END_FLASH_SCALE: f32 = 60.0;
const END_FLASH_MIN_INTENSITY: f32 = 1.0E-5;
const WHITE: [u8; 4] = [255; 4];

/// A picture of the sky, as RGBA8.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkyImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The pictures the sky is drawn from, as the game's files have them
/// (`textures/environment/**`). One that is missing is not drawn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkyImages {
    pub sun: Option<SkyImage>,
    /// The moon's phases, from full through waning and new to waxing.
    pub moon: [Option<SkyImage>; 8],
    pub end_sky: Option<SkyImage>,
    /// The End's flash sprite (`textures/environment/celestial/end_flash.png`,
    /// SkyRenderer.java:49).
    pub end_flash: Option<SkyImage>,
}

/// The files of the moon's phases under `textures/environment/celestial/moon/`, in the
/// order of [`SkyImages::moon`] (`MoonPhase`).
pub const MOON_PHASES: [&str; 8] = [
    "full_moon",
    "waning_gibbous",
    "third_quarter",
    "waning_crescent",
    "new_moon",
    "waxing_crescent",
    "first_quarter",
    "waxing_gibbous",
];

/// When a frame's sky is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SkyOrder {
    /// After the world's opaque layers, only where they left nothing: the same
    /// picture, without shading sky that the world then covers.
    #[default]
    Late,
    /// Before the world, as vanilla draws it: what `Late` is measured against.
    First,
    /// Not at all: the cleared target shows the fog's colour.
    Off,
}

impl SkyOrder {
    pub const ALL: [SkyOrder; 3] = [SkyOrder::Late, SkyOrder::First, SkyOrder::Off];

    pub fn name(self) -> &'static str {
        match self {
            SkyOrder::Late => "late",
            SkyOrder::First => "first",
            SkyOrder::Off => "off",
        }
    }

    pub fn parse(name: &str) -> Option<SkyOrder> {
        SkyOrder::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// What of the sky a frame shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sky {
    /// Nothing: a dimension without one, or a camera that cannot see it.
    None,
    Overworld(OverworldSky),
    End(EndSky),
}

/// The sky over the End (`SkyRenderer.java:107-113, 138-145`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EndSky {
    pub flash: Option<EndFlashSky>,
}

/// The End's flash quad (`SkyRenderer.renderEndFlash`, SkyRenderer.java:228-235).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EndFlashSky {
    pub intensity: f32,
    pub x_angle: f32,
    pub y_angle: f32,
}

/// The sky over a dimension with a sun.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverworldSky {
    pub colour: [f32; 3],
    /// The glow over the horizon where the sun rises or sets; its alpha is its
    /// strength.
    pub sunrise: [f32; 4],
    /// In radians, from straight overhead.
    pub sun_angle: f32,
    pub moon_angle: f32,
    pub star_angle: f32,
    /// 0 (full) to 7.
    pub moon_phase: u8,
    /// How much of the sun and the moon the rain leaves.
    pub rain_brightness: f32,
    pub star_brightness: f32,
    /// The camera is below the horizon: the lower half of the sky is black.
    pub dark_disc: bool,
}

/// A column-major 4 x 4 matrix.
type Matrix = [f32; 16];

const IDENTITY: Matrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// `a` after `b`: the matrix that does `b` first.
fn after(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|i| {
        let (column, row) = (i / 4, i % 4);
        (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum()
    })
}

/// A turn about one axis (0: x, 1: y, 2: z) by `radians`, counter-clockwise seen from
/// the axis's far end.
fn turn(axis: usize, radians: f32) -> Matrix {
    let (s, c) = radians.sin_cos();
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let mut m = IDENTITY;
    m[u * 4 + u] = c;
    m[u * 4 + v] = s;
    m[v * 4 + u] = -s;
    m[v * 4 + v] = c;
    m
}

fn moved(by: [f32; 3]) -> Matrix {
    let mut m = IDENTITY;
    m[12..15].copy_from_slice(&by);
    m
}

fn scaled(by: [f32; 3]) -> Matrix {
    let mut m = IDENTITY;
    (m[0], m[5], m[10]) = (by[0], by[1], by[2]);
    m
}

/// The product of `steps`, the last done first: as a stack of transforms is read.
fn chain(steps: &[Matrix]) -> Matrix {
    steps.iter().fold(IDENTITY, |m, s| after(&m, s))
}

pub(crate) fn vertex(out: &mut Vec<u8>, position: [f32; 3], uv: [f32; 2], colour: [u8; 4]) {
    for c in position {
        out.extend_from_slice(&c.to_le_bytes());
    }
    for c in uv {
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(&colour);
}

/// A run of vertices in the sky's buffer: its first vertex and how many.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Piece {
    first: u32,
    count: u32,
}

/// Appends triangles and says where they went.
fn piece(out: &mut Vec<u8>, build: impl FnOnce(&mut Vec<u8>)) -> Piece {
    let first = (out.len() / SKY_VERTEX_BYTES) as u32;
    build(out);
    Piece {
        first,
        count: (out.len() / SKY_VERTEX_BYTES) as u32 - first,
    }
}

/// A fan around its first corner, as the triangles it stands for.
fn fan(out: &mut Vec<u8>, corners: &[([f32; 3], [u8; 4])]) {
    for pair in corners[1..].windows(2) {
        for (position, colour) in [corners[0], pair[0], pair[1]] {
            vertex(out, position, [0.0; 2], colour);
        }
    }
}

/// Four corners as two triangles that share the diagonal from the first to the third.
fn quad(out: &mut Vec<u8>, corners: [([f32; 3], [f32; 2]); 4], colour: [u8; 4]) {
    for i in [0, 1, 2, 2, 3, 0] {
        vertex(out, corners[i].0, corners[i].1, colour);
    }
}

/// The dome over the camera (`up`) or the disc under it: a middle and eight corners
/// on a circle of `radius`, all at one height. The lower one goes round the other way, to
/// face the camera as well.
fn dome_with_radius(out: &mut Vec<u8>, up: bool, radius: f32) {
    let y = if up { DOME_HEIGHT } else { -DOME_HEIGHT };
    let side = if up { radius } else { -radius };
    let mut corners = vec![([0.0, y, 0.0], WHITE)];
    for degrees in (-180..=180).step_by(45) {
        let a = f64::from(degrees as f32 * 0.017_453_292);
        corners.push(([side * mth::cos(a), y, radius * mth::sin(a)], WHITE));
    }
    fan(out, &corners);
}

fn dome(out: &mut Vec<u8>, up: bool) {
    dome_with_radius(out, up, DOME_RADIUS);
}

/// The glow of a sunrise: a cone from an opaque middle 100 blocks out to a transparent
/// rim (`buildSunriseFan`).
fn sunrise(out: &mut Vec<u8>) {
    let mut corners = vec![([0.0, 100.0, 0.0], WHITE)];
    for i in 0..=16 {
        let a = f64::from(i as f32 * std::f32::consts::TAU / 16.0);
        let (s, c) = (mth::sin(a), mth::cos(a));
        corners.push(([s * 120.0, c * 120.0, -c * 40.0], [255, 255, 255, 0]));
    }
    fan(out, &corners);
}

/// A flat square of side 2 around the origin, facing up and down, showing its whole
/// picture; the moon's is turned half round (`buildCelestialQuad`, `buildMoonPhases`).
fn body(out: &mut Vec<u8>, moon: Option<Option<usize>>) {
    let corners = [
        [-1.0, 0.0, -1.0],
        [1.0, 0.0, -1.0],
        [1.0, 0.0, 1.0],
        [-1.0, 0.0, 1.0],
    ];
    let uvs = match moon {
        Some(_) => [[1.0, 1.0], [0.0, 1.0], [0.0, 0.0], [1.0, 0.0]],
        None => [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
    };
    // A phase's cell of the sheet of them.
    let uvs = match moon {
        Some(Some(phase)) => uvs.map(|[u, v]: [f32; 2]| {
            let (column, row) = (phase % MOON_SHEET[0], phase / MOON_SHEET[0]);
            [
                (column as f32 + u) / MOON_SHEET[0] as f32,
                (row as f32 + v) / MOON_SHEET[1] as f32,
            ]
        }),
        _ => uvs,
    };
    quad(out, std::array::from_fn(|i| (corners[i], uvs[i])), WHITE);
}

/// The moon's phases as cells of one picture, this many across and down, along its rows.
const MOON_SHEET: [usize; 2] = [4, 2];

/// Pictures of one size laid out as the cells of one, `across` to a row; `None` unless
/// each is whole, they are all of one size, and the sheet is at most `max` texels a side
/// (the largest texture the GPU takes).
pub(crate) fn sheet_of(pictures: &[&SkyImage], across: usize, max: u32) -> Option<SkyImage> {
    let first = pictures.first()?;
    let (w, h) = (first.width as usize, first.height as usize);
    let whole = |i: &&SkyImage| {
        (i.width as usize, i.height as usize) == (w, h) && i.rgba.len() == w * h * 4
    };
    if w == 0 || h == 0 || across == 0 || !pictures.iter().all(whole) {
        return None;
    }
    let down = pictures.len().div_ceil(across);
    if (w * across).max(h * down) > max as usize {
        return None;
    }
    let mut rgba = vec![0; w * across * h * down * 4];
    for (n, picture) in pictures.iter().enumerate() {
        let (x, y) = (n % across * w, n / across * h);
        for (row, texels) in picture.rgba.chunks_exact(w * 4).enumerate() {
            let at = ((y + row) * w * across + x) * 4;
            rgba[at..at + w * 4].copy_from_slice(texels);
        }
    }
    Some(SkyImage {
        width: (w * across) as u32,
        height: (h * down) as u32,
        rgba,
    })
}

/// `java.util.Random`'s numbers, as the game's single-threaded random source draws them.
struct Random(i64);

impl Random {
    const MASK: i64 = (1 << 48) - 1;

    fn new(seed: i64) -> Random {
        Random((seed ^ 0x5_DEEC_E66D) & Random::MASK)
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(0x5_DEEC_E66D).wrapping_add(0xB)) & Random::MASK;
        (self.0 >> (48 - bits)) as i32
    }

    fn float(&mut self) -> f32 {
        self.next(24) as f32 * 5.960_464_5e-8
    }

    fn double(&mut self) -> f64 {
        let upper = i64::from(self.next(26));
        let lower = i64::from(self.next(27));
        ((upper << 27) + lower) as f64 * 1.110_223_024_625_156_5e-16
    }
}

/// The corners of every star, four each (`buildStars`): small squares 100 blocks out
/// in directions drawn evenly from inside a ball, each facing the middle and turned
/// about its own direction by a random angle.
pub(crate) fn star_corners() -> Vec<[f32; 3]> {
    let mut random = Random::new(STAR_SEED);
    let mut out = Vec::with_capacity(STAR_TRIES * 4);
    for _ in 0..STAR_TRIES {
        let p: [f32; 3] = std::array::from_fn(|_| random.float() * 2.0 - 1.0);
        let size = 0.15 + random.float() * 0.1;
        let length_squared = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        // Outside the ball or too near its middle to have a direction: no star, and
        // no further draw.
        if length_squared <= 0.010_000_001 || length_squared >= 1.0 {
            continue;
        }
        let to_length = 1.0 / length_squared.sqrt() * BODY_DISTANCE;
        let centre = p.map(|c| c * to_length);
        let spin = (random.double() * f64::from(std::f32::consts::PI) * 2.0) as f32;
        // The square's own axes: `ahead` looks from the star at the middle, `left` is
        // level, `above` completes them.
        let inverse =
            1.0 / (centre[0] * centre[0] + centre[1] * centre[1] + centre[2] * centre[2]).sqrt();
        let ahead = centre.map(|c| -c * inverse);
        let level = [ahead[2], 0.0, -ahead[0]];
        let inverse = 1.0 / (level[0] * level[0] + level[2] * level[2]).sqrt();
        let left = level.map(|c| c * inverse);
        let above = [
            ahead[1] * left[2] - ahead[2] * left[1],
            ahead[2] * left[0] - ahead[0] * left[2],
            ahead[0] * left[1] - ahead[1] * left[0],
        ];
        // Turned about `ahead` by minus the spin.
        let (s, c) = (-spin).sin_cos();
        let x_axis: [f32; 3] = std::array::from_fn(|i| left[i] * c + above[i] * s);
        let y_axis: [f32; 3] = std::array::from_fn(|i| above[i] * c - left[i] * s);
        for (x, y) in [(size, -size), (size, size), (-size, size), (-size, -size)] {
            out.push(std::array::from_fn(|i| {
                x_axis[i] * x + y_axis[i] * y + centre[i]
            }));
        }
    }
    out
}

/// The End's sky: a box of six faces around the camera (`buildEndSky`). Each is the
/// floor turned into place.
fn end_box(out: &mut Vec<u8>) {
    let quarter = std::f32::consts::FRAC_PI_2;
    let turns = [
        IDENTITY,
        turn(0, quarter),
        turn(0, -quarter),
        turn(0, std::f32::consts::PI),
        turn(2, quarter),
        turn(2, -quarter),
    ];
    let floor = [
        ([-END_HALF, -END_HALF, -END_HALF], [0.0, 0.0]),
        ([-END_HALF, -END_HALF, END_HALF], [0.0, END_REPEATS]),
        ([END_HALF, -END_HALF, END_HALF], [END_REPEATS, END_REPEATS]),
        ([END_HALF, -END_HALF, -END_HALF], [END_REPEATS, 0.0]),
    ];
    for m in turns {
        let face = floor.map(|(p, uv)| {
            let at: [f32; 3] =
                std::array::from_fn(|row| m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2]);
            (at, uv)
        });
        quad(out, face, END_GREY);
    }
}

/// Where each mesh is in the buffer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Pieces {
    dome: Piece,
    dark: Piece,
    sunrise: Piece,
    sun: Piece,
    moon: Piece,
    stars: Piece,
    end: Piece,
    dome_clamps: [Piece; DOME_CLAMP_RADII.len()],
    /// The moon again, for its phases in one picture ([`moon_sheet`]): each reads its
    /// own cell of it.
    moon_cells: [Piece; 8],
}

impl Pieces {
    /// Whether `piece` is the sun or the moon, in whichever way the moon is drawn: a
    /// square that is often out of view as a whole.
    fn is_body(&self, piece: Piece) -> bool {
        piece == self.sun || piece == self.moon || self.moon_cells.contains(&piece)
    }
}

/// Every mesh of the sky, packed, and where each is.
fn meshes() -> (Vec<u8>, Pieces) {
    let mut out = Vec::new();
    let pieces = Pieces {
        dome: piece(&mut out, |o| dome(o, true)),
        dark: piece(&mut out, |o| dome(o, false)),
        sunrise: piece(&mut out, sunrise),
        sun: piece(&mut out, |o| body(o, None)),
        moon: piece(&mut out, |o| body(o, Some(None))),
        stars: piece(&mut out, |o| {
            for star in star_corners().as_chunks::<4>().0 {
                quad(o, star.map(|p| (p, [0.0; 2])), WHITE);
            }
        }),
        end: piece(&mut out, end_box),
        dome_clamps: DOME_CLAMP_RADII.map(|r| piece(&mut out, |o| dome_with_radius(o, true, r))),
        moon_cells: std::array::from_fn(|phase| piece(&mut out, |o| body(o, Some(Some(phase))))),
    };
    (out, pieces)
}

/// How `pieces.dome` can be clamped in `SkyOrder::Late` when opaque fog (`fog.a >= 1.0`)
/// saturates to `clear_colour` before `DOME_RADIUS`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum DomeClamp {
    /// Every fragment of the dome saturates to `fog.rgb == clear_colour`: skip drawing.
    Skip,
    /// Draw a smaller pre-built dome scaled in XZ so `length(a_position) * fog_scale`
    /// reproduces the full dome's affine `t(r)` gradient bit-identically up to `t >= 1.0`.
    Clamped(Piece, Matrix),
    /// Draw the full 512-block dome unchanged.
    Full,
}

fn clamped_dome(pieces: &Pieces, fog: [f32; 4], fog_end: f32, behind: bool) -> DomeClamp {
    if !behind || fog[3] < 1.0 || !fog_end.is_finite() {
        return DomeClamp::Full;
    }
    if fog_end <= DOME_HEIGHT {
        return DomeClamp::Skip;
    }
    // Smallest pre-built dome whose rim length strictly exceeds `fog_end` (with a 0.25-block
    // FP safety margin so `clamp(t_rim, 0, 1) == 1.0` strictly at the clipped rim).
    let l_full = DOME_RADIUS.hypot(DOME_HEIGHT);
    for (idx, &rk) in DOME_CLAMP_RADII.iter().enumerate() {
        let lk = rk.hypot(DOME_HEIGHT);
        if lk >= fog_end + 0.25 {
            let r_screen = DOME_RADIUS * (lk - DOME_HEIGHT) / (l_full - DOME_HEIGHT);
            let xz_scale = r_screen / rk;
            return DomeClamp::Clamped(pieces.dome_clamps[idx], scaled([xz_scale, 1.0, xz_scale]));
        }
    }
    DomeClamp::Full
}

/// One draw of the sky, before it is recorded.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Draw {
    piece: Piece,
    /// Which of the three blends: 0 covers, 1 blends over, 2 adds light.
    blend: usize,
    model: Matrix,
    colour: [f32; 4],
    kind: u32,
    texture: TextureId,
    sampler: SamplerId,
}

/// The pictures a frame can draw from: those that have arrived.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Pictures {
    sun: Option<TextureId>,
    moon: [Option<TextureId>; 8],
    /// The phases are cells of one picture ([`SkyPictures::moon_sheet`]).
    moon_sheet: bool,
    end_sky: Option<TextureId>,
    end_flash: Option<TextureId>,
}

/// The draws of `sky` into `draws`, in the order they are blended.
fn plan(sky: &Sky, pieces: &Pieces, pictures: &Pictures, draws: &mut Vec<Draw>) {
    draws.clear();
    let none = TextureId::MISSING;
    match *sky {
        Sky::None => {}
        Sky::End(end) => {
            if let Some(texture) = pictures.end_sky {
                draws.push(Draw {
                    piece: pieces.end,
                    blend: 1,
                    model: IDENTITY,
                    colour: [1.0; 4],
                    kind: TEXTURED,
                    texture,
                    sampler: SamplerId::NearestRepeat,
                });
            }
            // `SkyRenderer.renderEndFlash` (SkyRenderer.java:140-143, 228-235, 360-378):
            // same celestial quad and additive pipeline as the sun, scaled to 60 at 100
            // blocks distance along `(x_angle, y_angle)`.
            if let Some(flash) = end.flash
                && flash.intensity > END_FLASH_MIN_INTENSITY
                && let Some(texture) = pictures.end_flash
            {
                let model = chain(&[
                    turn(1, (180.0 - flash.y_angle).to_radians()),
                    turn(0, (-90.0 - flash.x_angle).to_radians()),
                    moved([0.0, END_FLASH_DISTANCE, 0.0]),
                    scaled([END_FLASH_SCALE, 1.0, END_FLASH_SCALE]),
                ]);
                draws.push(Draw {
                    piece: pieces.sun,
                    blend: 2,
                    model,
                    colour: [flash.intensity; 4],
                    kind: TEXTURED,
                    texture,
                    sampler: SamplerId::NearestClamp,
                });
            }
        }
        Sky::Overworld(s) => {
            let flat = |piece, blend, model, colour, kind| Draw {
                piece,
                blend,
                model,
                colour,
                kind,
                texture: none,
                sampler: SamplerId::NearestClamp,
            };
            let [r, g, b] = s.colour;
            draws.push(flat(pieces.dome, 0, IDENTITY, [r, g, b, 1.0], FOGGED));
            let glow = s.sunrise[3];
            if glow > 0.001 {
                // Over the horizon on the side the sun is on, as tall as it is strong.
                let side = if mth::sin(f64::from(s.sun_angle)) < 0.0 {
                    180.0_f32
                } else {
                    0.0
                };
                let model = chain(&[
                    turn(0, 90.0_f32.to_radians()),
                    turn(2, (side + 90.0).to_radians()),
                    scaled([1.0, 1.0, glow]),
                ]);
                draws.push(flat(pieces.sunrise, 1, model, s.sunrise, COLOURED));
            }
            // The sun rises in the east and sets in the west, and the moon and the
            // stars turn about the same axis.
            let east = turn(1, (-90.0_f32).to_radians());
            let light = [1.0, 1.0, 1.0, s.rain_brightness];
            let across = |angle: f32, size: f32| {
                chain(&[
                    east,
                    turn(0, angle),
                    moved([0.0, BODY_DISTANCE, 0.0]),
                    scaled([size, 1.0, size]),
                ])
            };
            let body = |piece, model, texture| Draw {
                piece,
                blend: 2,
                model,
                colour: light,
                kind: TEXTURED,
                texture,
                sampler: SamplerId::NearestClamp,
            };
            if let Some(texture) = pictures.sun {
                draws.push(body(pieces.sun, across(s.sun_angle, SUN_SIZE), texture));
            }
            let phase = usize::from(s.moon_phase.min(7));
            if let Some(texture) = pictures.moon[phase] {
                let piece = if pictures.moon_sheet {
                    pieces.moon_cells[phase]
                } else {
                    pieces.moon
                };
                draws.push(body(piece, across(s.moon_angle, MOON_SIZE), texture));
            }
            if s.star_brightness > 0.0 {
                let model = chain(&[east, turn(0, s.star_angle)]);
                draws.push(flat(
                    pieces.stars,
                    2,
                    model,
                    [s.star_brightness; 4],
                    COLOURED,
                ));
            }
            if s.dark_disc {
                draws.push(flat(
                    pieces.dark,
                    0,
                    moved([0.0, DARK_RAISE, 0.0]),
                    [0.0, 0.0, 0.0, 1.0],
                    FOGGED,
                ));
            }
        }
    }
}

/// Draws the sky.
#[derive(Debug)]
pub(crate) struct SkyRenderer {
    pool: BufferPool,
    range: RangeHandle,
    /// The meshes until they are staged, and their upload after.
    bytes: Vec<u8>,
    upload: Option<UploadTicket>,
    ready: bool,
    pieces: Pieces,
    sun: Option<TextureId>,
    moon: [Option<TextureId>; 8],
    moon_sheet: bool,
    end_sky: Option<TextureId>,
    end_flash: Option<TextureId>,
    draws: Vec<Draw>,
    last_plan: Option<(Sky, Pictures)>,
}

/// Bytes of the sky's push constants: `mat4 transform` followed by `enabled`, `kind`,
/// `texture`, `sampler_id`, `color`, `fog_color`, `fog_end`, and `fog_scale`.
pub(crate) const SKY_PUSH_BYTES: usize = 120;
pub(crate) const PUSH_ENABLED: usize = 64;
pub(crate) const PUSH_KIND: usize = 68;
pub(crate) const PUSH_TEXTURE: usize = 72;
pub(crate) const PUSH_SAMPLER: usize = 76;
pub(crate) const PUSH_COLOUR: usize = 80;
pub(crate) const PUSH_FOG_COLOUR: usize = 96;
pub(crate) const PUSH_FOG_END: usize = 112;
pub(crate) const PUSH_FOG_SCALE: usize = 116;

/// The sky's push constants for one draw with its combined `transform`.
fn sky_push_of(
    transform: &[f32; 16],
    draw: &Draw,
    fog: [f32; 4],
    fog_end: f32,
) -> [u8; SKY_PUSH_BYTES] {
    sky_push(
        transform,
        draw.kind,
        draw.texture,
        draw.sampler,
        draw.colour,
        fog,
        fog_end,
    )
}

pub(crate) fn sky_push(
    transform: &[f32; 16],
    kind: u32,
    texture: TextureId,
    sampler: SamplerId,
    colour: [f32; 4],
    fog: [f32; 4],
    fog_end: f32,
) -> [u8; SKY_PUSH_BYTES] {
    let mut push = [0u8; SKY_PUSH_BYTES];
    let mut put = |at: usize, word: [u8; 4]| push[at..at + 4].copy_from_slice(&word);
    for (i, c) in transform.iter().enumerate() {
        put(i * 4, c.to_ne_bytes());
    }
    put(PUSH_ENABLED, 1u32.to_ne_bytes());
    put(PUSH_KIND, kind.to_ne_bytes());
    put(PUSH_TEXTURE, texture.index().to_ne_bytes());
    put(PUSH_SAMPLER, sampler.index().to_ne_bytes());
    for i in 0..4 {
        put(PUSH_COLOUR + i * 4, colour[i].to_ne_bytes());
        put(PUSH_FOG_COLOUR + i * 4, fog[i].to_ne_bytes());
    }
    put(PUSH_FOG_END, fog_end.to_ne_bytes());
    // The fog towards the dome's rim: from none at the camera to all at its end.
    put(PUSH_FOG_SCALE, fog_line([0.0, fog_end])[0].to_ne_bytes());
    push
}

/// The textures of the sun's, the moon's phases', the End sky's and the End flash's pictures.
#[derive(Clone, Copy)]
pub(crate) struct SkyPictures {
    sun: Option<TextureId>,
    moon: [Option<TextureId>; 8],
    /// The phases are one texture, each a cell of it ([`sheet_of`], [`MOON_SHEET`]): as
    /// they are made on a texture table of few slots.
    moon_sheet: bool,
    end_sky: Option<TextureId>,
    end_flash: Option<TextureId>,
}

impl SkyPictures {
    /// Makes the pictures' textures (see [`Made::picture`]): a full upload ring or
    /// texture table is an error, the textures made so far in `made`.
    pub(crate) fn make(
        made: &mut Made,
        textures: &mut TextureTable,
        uploads: &mut UploadRing,
        images: &SkyImages,
    ) -> Result<SkyPictures, Error> {
        let few_slots = textures.path() == ruthenium_gpu::TextureTablePath::Fixed;
        let largest = textures.max_dimension();
        let mut picture =
            |image: &Option<SkyImage>| made.picture(textures, uploads, image.as_ref());
        let sun = picture(&images.sun)?;
        let mut moon = [None; 8];
        // On a table of few slots (the fixed one) the phases are one picture, if they
        // can be: eight slots less in every world, and in what a reload makes anew.
        let phases: Vec<&SkyImage> = images.moon.iter().flatten().collect();
        let sheet = (few_slots && phases.len() == moon.len())
            .then(|| sheet_of(&phases, MOON_SHEET[0], largest))
            .flatten();
        let moon_sheet = sheet.is_some();
        if let Some(sheet) = sheet {
            moon = [picture(&Some(sheet))?; 8];
        } else {
            for (m, image) in moon.iter_mut().zip(&images.moon) {
                *m = picture(image)?;
            }
        }
        Ok(SkyPictures {
            sun,
            moon,
            moon_sheet,
            end_sky: picture(&images.end_sky)?,
            end_flash: picture(&images.end_flash)?,
        })
    }

    pub(crate) fn destroy(self, textures: &mut TextureTable) {
        // (The phases can be one sheet: one texture, to destroy once.)
        let moon = if self.moon_sheet { 1 } else { self.moon.len() };
        let ids = [self.sun, self.end_sky, self.end_flash]
            .into_iter()
            .chain(self.moon.into_iter().take(moon));
        for id in ids.flatten() {
            textures.destroy(id);
        }
    }
}

impl SkyRenderer {
    /// Builds the meshes, and takes the pictures' textures (destroyed if it fails). Not
    /// on a frame's path.
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        textures: &mut TextureTable,
        pictures: SkyPictures,
    ) -> Result<SkyRenderer, Error> {
        SkyRenderer::with_pictures(gpu, &pictures).inspect_err(|_| pictures.destroy(textures))
    }

    fn with_pictures(gpu: &Arc<Gpu>, pictures: &SkyPictures) -> Result<SkyRenderer, Error> {
        let (bytes, pieces) = meshes();
        let page = (bytes.len() as u64).next_power_of_two().max(1 << 16);
        let mut pool = BufferPool::new(
            gpu.clone(),
            PoolConfig {
                page_bytes: page,
                budget_bytes: page,
                low_watermark: 0,
                high_watermark: page,
                release_after: u32::MAX,
                granule: 8,
            },
            vk::BufferUsageFlags::VERTEX_BUFFER,
        );
        pool.grow_now()?;
        let range = pool
            .alloc(bytes.len() as u64, 8)
            .map_err(|e| Error::Unsupported(format!("no room for the sky's meshes: {e:?}")))?;
        let SkyPictures {
            sun,
            moon,
            moon_sheet,
            end_sky,
            end_flash,
        } = *pictures;
        Ok(SkyRenderer {
            pool,
            range,
            bytes,
            upload: None,
            ready: false,
            pieces,
            sun,
            moon,
            moon_sheet,
            end_sky,
            end_flash,
            draws: Vec::new(),
            last_plan: None,
        })
    }

    /// Takes a resource reload's pictures of the sun, the moon, the End's sky and its
    /// flash in place of the ones it has (destroyed); the meshes stay.
    pub(crate) fn replace_pictures(&mut self, textures: &mut TextureTable, pictures: SkyPictures) {
        let old = SkyPictures {
            sun: self.sun,
            moon: self.moon,
            moon_sheet: self.moon_sheet,
            end_sky: self.end_sky,
            end_flash: self.end_flash,
        };
        old.destroy(textures);
        SkyPictures {
            sun: self.sun,
            moon: self.moon,
            moon_sheet: self.moon_sheet,
            end_sky: self.end_sky,
            end_flash: self.end_flash,
        } = pictures;
        self.last_plan = None;
    }

    /// Stages the meshes, until that has worked once: before the frame's
    /// `UploadRing::record`.
    pub fn stage(&mut self, uploads: &mut UploadRing) {
        if self.upload.is_none()
            && let Some(range) = self.pool.resolve(self.range)
        {
            // Full for now: the next frame tries again.
            self.upload = uploads
                .upload_buffer(range.buffer, range.offset, &self.bytes)
                .ok();
            if self.upload.is_some() {
                self.bytes = Vec::new();
            }
        }
    }

    /// Notes whether the meshes can be read: after the frame's `UploadRing::record`.
    pub fn note_ready(&mut self, uploads: &UploadRing) {
        if !self.ready {
            self.ready = self.upload.is_some_and(|t| uploads.is_ready(t));
        }
    }

    /// Draws `sky` into `pass`, which has a depth attachment: over whatever is there,
    /// or with `behind` only where nothing has written its depth. `fog` is the fog's
    /// colour and `fog_end` where the sky's fog is complete.
    ///
    /// # Safety
    /// `pass` is of the frame being recorded, whose `UploadRing::record` and
    /// [`Self::note_ready`] have run.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        textures: &TextureTable,
        view: &View,
        sky: &Sky,
        fog: [f32; 4],
        fog_end: f32,
        behind: bool,
    ) {
        profiling::scope!("sky_draw");
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        let usable = |id: Option<TextureId>| id.filter(|t| textures.is_ready(*t));
        let pictures = Pictures {
            sun: usable(self.sun),
            moon: self.moon.map(usable),
            moon_sheet: self.moon_sheet,
            end_sky: usable(self.end_sky),
            end_flash: usable(self.end_flash),
        };
        if self.last_plan != Some((*sky, pictures)) {
            plan(sky, &self.pieces, &pictures, &mut self.draws);
            self.last_plan = Some((*sky, pictures));
        }
        if self.draws.is_empty() {
            return;
        }
        let pipelines = if behind {
            [
                PipelineId::SkyFlatBehind,
                PipelineId::SkyBlendBehind,
                PipelineId::SkyGlowBehind,
            ]
        } else {
            [
                PipelineId::SkyFlat,
                PipelineId::SkyBlend,
                PipelineId::SkyGlow,
            ]
        };
        // SAFETY: the vertex buffer's copy can be read (`ready`), and every draw reads
        // vertices inside what was copied; the textures are of the table and have arrived
        // (`plan`).
        let _ = frame_data;
        // Sun, moon, and end flash are unit quads `[-1, 0, -1]..[1, 0, 1]` in model space:
        // skip drawing them when all 4 corners lie strictly outside any single frustum plane.
        let quad_visible = |m: &Matrix| -> bool {
            const CORNERS: [[f32; 3]; 4] = [
                [-1.0, 0.0, -1.0],
                [1.0, 0.0, -1.0],
                [1.0, 0.0, 1.0],
                [-1.0, 0.0, 1.0],
            ];
            let mut out = 0b1_1111u8; // bits: -x, +x, -y, +y, behind (w <= 0)
            for [px, py, pz] in CORNERS {
                let x = m[0] * px + m[4] * py + m[8] * pz + m[12];
                let y = m[1] * px + m[5] * py + m[9] * pz + m[13];
                let w = m[3] * px + m[7] * py + m[11] * pz + m[15];
                let mut c = 0u8;
                if w <= 0.0 {
                    c |= 0b1_0000;
                }
                if x < -w {
                    c |= 0b0_0001;
                }
                if x > w {
                    c |= 0b0_0010;
                }
                if y < -w {
                    c |= 0b0_0100;
                }
                if y > w {
                    c |= 0b0_1000;
                }
                out &= c;
                if out == 0 {
                    return true;
                }
            }
            false
        };
        unsafe {
            pass.bind_vertex_buffer(range.buffer, range.offset);
            for d in &self.draws {
                let mut piece = d.piece;
                let mut model = d.model;
                if piece == self.pieces.dome {
                    match clamped_dome(&self.pieces, fog, fog_end, behind) {
                        DomeClamp::Skip => continue,
                        DomeClamp::Clamped(p, m) => {
                            piece = p;
                            model = if model == IDENTITY {
                                m
                            } else {
                                after(&model, &m)
                            };
                        }
                        DomeClamp::Full => {}
                    }
                }
                let transform = after(&view.view_projection, &model);
                if self.pieces.is_body(piece) && !quad_visible(&transform) {
                    continue;
                }
                pass.draw_vertices(
                    pipelines[d.blend].index(),
                    &sky_push_of(&transform, d, fog, fog_end),
                    piece.first,
                    piece.count,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(m: &Matrix, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|row| {
            m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row]
        })
    }

    fn close(a: [f32; 3], b: [f32; 3], within: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= within)
    }

    /// The vertices of a piece: position, texture coordinate, colour.
    fn vertices(bytes: &[u8], piece: Piece) -> Vec<([f32; 3], [f32; 2], [u8; 4])> {
        let float = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
        bytes
            .chunks(SKY_VERTEX_BYTES)
            .skip(piece.first as usize)
            .take(piece.count as usize)
            .map(|v| {
                (
                    std::array::from_fn(|i| float(&v[i * 4..i * 4 + 4])),
                    std::array::from_fn(|i| float(&v[12 + i * 4..16 + i * 4])),
                    v[20..24].try_into().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn turns_go_counter_clockwise_about_their_axes() {
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!(close(
            apply(&turn(0, quarter), [0.0, 1.0, 0.0]),
            [0.0, 0.0, 1.0],
            1e-6
        ));
        assert!(close(
            apply(&turn(1, quarter), [0.0, 0.0, 1.0]),
            [1.0, 0.0, 0.0],
            1e-6
        ));
        assert!(close(
            apply(&turn(2, quarter), [1.0, 0.0, 0.0]),
            [0.0, 1.0, 0.0],
            1e-6
        ));
        // A chain's last step is done first: scaled, then moved.
        let m = chain(&[moved([0.0, 10.0, 0.0]), scaled([2.0, 3.0, 4.0])]);
        assert_eq!(apply(&m, [1.0, 1.0, 1.0]), [2.0, 13.0, 4.0]);
        let other = chain(&[scaled([2.0, 3.0, 4.0]), moved([0.0, 10.0, 0.0])]);
        assert_eq!(apply(&other, [1.0, 1.0, 1.0]), [2.0, 33.0, 4.0]);
    }

    #[test]
    fn the_stars_are_the_games() {
        // What 26.3's own random source and matrices give (research/tools/StarGolden):
        // 780 of the 1500 tries are stars; the first six stars' corners; and the sums
        // of every corner's coordinates and of their sizes.
        let stars = star_corners();
        assert_eq!(stars.len(), 780 * 4);
        let first: [[f32; 3]; 24] = [
            [-53.2247, 70.0560, 47.5324],
            [-53.0685, 70.0037, 47.7835],
            [-53.2690, 69.7954, 47.8649],
            [-53.4253, 69.8478, 47.6138],
            [-96.9452, -18.1247, 16.5303],
            [-96.8228, -18.5197, 16.8076],
            [-96.8366, -18.8086, 16.4023],
            [-96.9590, -18.4136, 16.1249],
            [-98.8290, 9.6915, 11.7895],
            [-98.7680, 9.9266, 12.1009],
            [-98.7696, 9.6116, 12.3392],
            [-98.8306, 9.3764, 12.0278],
            [49.7843, 61.2451, 61.4057],
            [50.0122, 60.9006, 61.5629],
            [49.7039, 60.8383, 61.8734],
            [49.4760, 61.1828, 61.7162],
            [-48.6572, 30.4923, -81.8704],
            [-48.3497, 30.6280, -82.0018],
            [-48.4204, 30.9435, -81.8415],
            [-48.7279, 30.8078, -81.7101],
            [3.8311, 57.6360, 81.6303],
            [4.1664, 57.8597, 81.4555],
            [4.4498, 57.5787, 81.6394],
            [4.1144, 57.3550, 81.8143],
        ];
        for (i, want) in first.iter().enumerate() {
            assert!(close(stars[i], *want, 2e-4), "corner {i}: {:?}", stars[i]);
        }
        let sum: [f64; 3] =
            std::array::from_fn(|a| stars.iter().map(|c| f64::from(c[a])).sum::<f64>());
        for (got, want) in sum.iter().zip([6383.723, -5206.500, 624.726]) {
            assert!((got - want).abs() < 0.05, "{sum:?}");
        }
        let sizes: f64 = stars.iter().flatten().map(|c| f64::from(c.abs())).sum();
        assert!((sizes - 467_386.083).abs() < 0.5, "{sizes}");
    }

    /// Pictures of one size become the cells of one, and a moon's phase reads its cell.
    #[test]
    fn the_moons_phases_can_be_one_sheet() {
        let picture = |n: u8| SkyImage {
            width: 2,
            height: 1,
            rgba: vec![n; 8],
        };
        let pictures: Vec<SkyImage> = (0..8).map(picture).collect();
        let all: Vec<&SkyImage> = pictures.iter().collect();
        let sheet = sheet_of(&all, MOON_SHEET[0], 16384).unwrap();
        assert_eq!((sheet.width, sheet.height), (8, 2));
        let texel = |x: usize, y: usize| sheet.rgba[(y * 8 + x) * 4];
        assert_eq!(
            [texel(0, 0), texel(1, 0), texel(2, 0), texel(7, 0)],
            [0, 0, 1, 3]
        );
        assert_eq!([texel(0, 1), texel(3, 1), texel(6, 1)], [4, 5, 7]);
        // Under one another, as the stages of a block's cracks.
        let column = sheet_of(&all[..3], 1, 16384).unwrap();
        assert_eq!((column.width, column.height), (2, 3));
        assert_eq!(column.rgba[2 * 8], 2);
        // Not of one size, or not whole: no sheet.
        let odd = SkyImage {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
        assert!(sheet_of(&[&pictures[0], &odd], 2, 16384).is_none());
        assert!(sheet_of(&[], 2, 16384).is_none());
        // One larger than the GPU takes stays separate pictures, which it does take.
        let (width, height) = (sheet.width, sheet.height);
        let largest = width.max(height);
        assert!(sheet_of(&all, MOON_SHEET[0], largest).is_some());
        assert!(sheet_of(&all, MOON_SHEET[0], largest - 1).is_none());
        assert!(sheet_of(&all[..3], 1, column.height - 1).is_none());
        // The sixth phase is the second cell of the second row.
        let (bytes, pieces) = meshes();
        let whole = vertices(&bytes, pieces.moon);
        let cell = vertices(&bytes, pieces.moon_cells[5]);
        for (w, c) in whole.iter().zip(&cell) {
            assert_eq!(w.0, c.0);
            assert_eq!(c.1, [(1.0 + w.1[0]) / 4.0, (1.0 + w.1[1]) / 2.0]);
        }
        // Drawn from the sheet, a phase is its own piece of the mesh.
        let mut pictures = all_pictures();
        let moon_of = |p: &Pictures| {
            let sky = Sky::Overworld(OverworldSky {
                moon_phase: 5,
                ..noon()
            });
            planned(&sky, p).iter().map(|d| d.piece).collect::<Vec<_>>()
        };
        assert!(moon_of(&pictures).contains(&pieces.moon));
        // Either is left out while it is out of view.
        assert!(pieces.is_body(pieces.moon) && pieces.is_body(pieces.moon_cells[5]));
        assert!(!pieces.is_body(pieces.stars));
        pictures.moon_sheet = true;
        assert!(moon_of(&pictures).contains(&pieces.moon_cells[5]));
        assert!(!moon_of(&pictures).contains(&pieces.moon));
    }

    #[test]
    fn the_meshes_are_whole_triangles_where_the_pieces_say() {
        let (bytes, pieces) = meshes();
        assert_eq!(bytes.len() % SKY_VERTEX_BYTES, 0);
        let counts = [
            (pieces.dome, 8 * 3),
            (pieces.dark, 8 * 3),
            (pieces.sunrise, 16 * 3),
            (pieces.sun, 6),
            (pieces.moon, 6),
            (pieces.stars, 780 * 6),
            (pieces.end, 6 * 6),
        ];
        let cells = pieces.moon_cells.map(|p| (p, 6));
        // One after the other, with nothing between.
        let mut next = 0;
        for (piece, count) in counts {
            assert_eq!((piece.first, piece.count), (next, count));
            next += count;
        }
        for piece in pieces.dome_clamps {
            assert_eq!((piece.first, piece.count), (next, 8 * 3));
            next += 8 * 3;
        }
        for (piece, count) in cells {
            assert_eq!((piece.first, piece.count), (next, count));
            next += count;
        }
        assert_eq!(next as usize * SKY_VERTEX_BYTES, bytes.len());
        // The dome: its middle 16 blocks up, its rim 512 out, eight slices that meet
        // the rim at every eighth of a turn; the dark disc the same below.
        for (piece, y) in [(pieces.dome, 16.0), (pieces.dark, -16.0)] {
            let v = vertices(&bytes, piece);
            let mut rim = std::collections::BTreeSet::new();
            for triangle in v.chunks(3) {
                assert_eq!(triangle[0].0, [0.0, y, 0.0]);
                for (p, ..) in &triangle[1..] {
                    assert_eq!(p[1], y);
                    assert!(((p[0] * p[0] + p[2] * p[2]).sqrt() - 512.0).abs() < 0.05);
                    rim.insert(((p[0] / 64.0).round() as i32, (p[2] / 64.0).round() as i32));
                }
            }
            assert_eq!(rim.len(), 8);
        }
        // The glow: an opaque middle 100 out, a transparent rim.
        let glow = vertices(&bytes, pieces.sunrise);
        for triangle in glow.chunks(3) {
            assert_eq!((triangle[0].0, triangle[0].2), ([0.0, 100.0, 0.0], WHITE));
            for (p, _, colour) in &triangle[1..] {
                assert_eq!(*colour, [255, 255, 255, 0]);
                assert!(((p[0] * p[0] + p[1] * p[1]).sqrt() - 120.0).abs() < 0.01);
                assert!((p[2] + p[1] / 3.0).abs() < 0.01);
            }
        }
        // The sun shows its picture as it is, the moon's turned half round.
        let (sun, moon) = (vertices(&bytes, pieces.sun), vertices(&bytes, pieces.moon));
        assert_eq!((sun[0].0, sun[0].1), ([-1.0, 0.0, -1.0], [0.0, 0.0]));
        assert_eq!((sun[2].0, sun[2].1), ([1.0, 0.0, 1.0], [1.0, 1.0]));
        assert_eq!((moon[0].0, moon[0].1), ([-1.0, 0.0, -1.0], [1.0, 1.0]));
        assert_eq!((moon[1].0, moon[1].1), ([1.0, 0.0, -1.0], [0.0, 1.0]));
        // The End's box: six faces, each flat 100 out along one axis, each way once,
        // its picture sixteen times across.
        let end = vertices(&bytes, pieces.end);
        let mut faces = std::collections::BTreeSet::new();
        for face in end.chunks(6) {
            let flat: Vec<(usize, i32)> = (0..3)
                .filter(|&a| {
                    face.iter()
                        .all(|(p, ..)| (p[a] - face[0].0[a]).abs() < 1e-3)
                })
                .map(|a| (a, face[0].0[a].round() as i32))
                .collect();
            assert_eq!(flat.len(), 1, "{face:?}");
            assert_eq!(flat[0].1.abs(), 100);
            faces.insert(flat[0]);
            assert!(face.iter().all(|(_, uv, colour)| {
                *colour == END_GREY && uv.iter().all(|c| *c == 0.0 || *c == 16.0)
            }));
        }
        assert_eq!(faces.len(), 6);
    }

    fn noon() -> OverworldSky {
        OverworldSky {
            colour: [0.4, 0.6, 1.0],
            sunrise: [0.0; 4],
            sun_angle: 0.0,
            moon_angle: std::f32::consts::PI,
            star_angle: 0.0,
            moon_phase: 0,
            rain_brightness: 1.0,
            star_brightness: 0.0,
            dark_disc: false,
        }
    }

    fn planned(sky: &Sky, pictures: &Pictures) -> Vec<Draw> {
        let (_, pieces) = meshes();
        let mut draws = Vec::new();
        plan(sky, &pieces, pictures, &mut draws);
        draws
    }

    fn all_pictures() -> Pictures {
        Pictures {
            sun: Some(TextureId::MISSING),
            moon: [Some(TextureId::MISSING); 8],
            moon_sheet: false,
            end_sky: Some(TextureId::MISSING),
            end_flash: Some(TextureId::MISSING),
        }
    }

    #[test]
    fn a_clear_noon_is_the_dome_the_sun_and_the_moon() {
        let (_, pieces) = meshes();
        let draws = planned(&Sky::Overworld(noon()), &all_pictures());
        let what: Vec<(Piece, usize, u32)> =
            draws.iter().map(|d| (d.piece, d.blend, d.kind)).collect();
        assert_eq!(
            what,
            [
                (pieces.dome, 0, FOGGED),
                (pieces.sun, 2, TEXTURED),
                (pieces.moon, 2, TEXTURED)
            ]
        );
        assert_eq!(draws[0].colour, [0.4, 0.6, 1.0, 1.0]);
        assert_eq!(draws[0].model, IDENTITY);
        // The sun stands overhead, 100 blocks up and 60 across; the moon underfoot,
        // 40 across.
        assert!(close(
            apply(&draws[1].model, [0.0; 3]),
            [0.0, 100.0, 0.0],
            1e-3
        ));
        assert!(close(
            apply(&draws[1].model, [1.0, 0.0, 1.0]),
            [-30.0, 100.0, 30.0],
            1e-3
        ));
        assert!(close(
            apply(&draws[2].model, [0.0; 3]),
            [0.0, -100.0, 0.0],
            1e-3
        ));
        let across = apply(&draws[2].model, [1.0, 0.0, 1.0]);
        assert!((across[0].abs() - 20.0).abs() < 1e-3 && (across[2].abs() - 20.0).abs() < 1e-3);
        // Nothing of the sun without its picture; the dome stays.
        let bare = planned(&Sky::Overworld(noon()), &Pictures::default());
        assert_eq!(bare.len(), 1);
        assert_eq!(planned(&Sky::None, &all_pictures()), []);
    }

    #[test]
    fn the_sun_sets_in_the_west() {
        let evening = OverworldSky {
            sun_angle: 80.0_f32.to_radians(),
            ..noon()
        };
        let draws = planned(&Sky::Overworld(evening), &all_pictures());
        let sun = apply(&draws[1].model, [0.0; 3]);
        // Ten degrees over the horizon, towards -x.
        assert!(close(sun, [-98.4808, 17.3648, 0.0], 1e-3), "{sun:?}");
        let morning = OverworldSky {
            sun_angle: 280.0_f32.to_radians(),
            ..noon()
        };
        let draws = planned(&Sky::Overworld(morning), &all_pictures());
        assert!(close(
            apply(&draws[1].model, [0.0; 3]),
            [98.4808, 17.3648, 0.0],
            1e-3
        ));
    }

    #[test]
    fn a_sunset_glows_on_the_suns_side_as_tall_as_it_is_strong() {
        let (_, pieces) = meshes();
        let glow = [1.0, 0.6, 0.2, 0.5];
        let evening = OverworldSky {
            sunrise: glow,
            sun_angle: 80.0_f32.to_radians(),
            ..noon()
        };
        let draws = planned(&Sky::Overworld(evening), &all_pictures());
        assert_eq!(
            (draws[1].piece, draws[1].blend, draws[1].kind),
            (pieces.sunrise, 1, COLOURED)
        );
        assert_eq!(draws[1].colour, glow);
        // Its middle lies on the horizon in the west; its rim's top, 40 back from the
        // fan's plane, stands half of that up.
        assert!(close(
            apply(&draws[1].model, [0.0, 100.0, 0.0]),
            [-100.0, 0.0, 0.0],
            1e-3
        ));
        let top = apply(&draws[1].model, [0.0, 120.0, -40.0]);
        assert!(close(top, [-120.0, 20.0, 0.0], 1e-3), "{top:?}");
        // In the east in the morning.
        let morning = OverworldSky {
            sunrise: glow,
            sun_angle: 280.0_f32.to_radians(),
            ..noon()
        };
        let draws = planned(&Sky::Overworld(morning), &all_pictures());
        assert!(close(
            apply(&draws[1].model, [0.0, 100.0, 0.0]),
            [100.0, 0.0, 0.0],
            1e-3
        ));
        // Too faint to draw.
        let faint = OverworldSky {
            sunrise: [1.0, 0.6, 0.2, 0.001],
            ..noon()
        };
        assert_eq!(planned(&Sky::Overworld(faint), &all_pictures()).len(), 3);
    }

    #[test]
    fn a_rainy_night_below_the_horizon_draws_everything_in_order() {
        let (_, pieces) = meshes();
        let night = OverworldSky {
            sunrise: [0.5, 0.5, 0.5, 0.25],
            moon_phase: 5,
            rain_brightness: 0.25,
            star_brightness: 0.5,
            star_angle: std::f32::consts::FRAC_PI_2,
            dark_disc: true,
            ..noon()
        };
        let mut pictures = all_pictures();
        let draws = planned(&Sky::Overworld(night), &pictures);
        let order: Vec<Piece> = draws.iter().map(|d| d.piece).collect();
        assert_eq!(
            order,
            [
                pieces.dome,
                pieces.sunrise,
                pieces.sun,
                pieces.moon,
                pieces.stars,
                pieces.dark
            ]
        );
        // The rain dims the sun and the moon; the stars are as bright as they are.
        assert_eq!(draws[2].colour, [1.0, 1.0, 1.0, 0.25]);
        assert_eq!(draws[3].colour, [1.0, 1.0, 1.0, 0.25]);
        assert_eq!(
            (draws[4].colour, draws[4].blend, draws[4].kind),
            ([0.5; 4], 2, COLOURED)
        );
        // A star overhead at midnight has turned a quarter towards the west.
        assert!(close(
            apply(&draws[4].model, [0.0, 100.0, 0.0]),
            [-100.0, 0.0, 0.0],
            1e-3
        ));
        // The dark half: black, raised 12 blocks, fogged like the dome.
        assert_eq!(
            (draws[5].colour, draws[5].kind),
            ([0.0, 0.0, 0.0, 1.0], FOGGED)
        );
        assert_eq!(apply(&draws[5].model, [0.0, -16.0, 0.0]), [0.0, -4.0, 0.0]);
        // The moon is drawn from its phase's picture, and not without it.
        pictures.moon[5] = None;
        let draws = planned(&Sky::Overworld(night), &pictures);
        assert!(draws.iter().all(|d| d.piece != pieces.moon));
    }

    #[test]
    fn the_end_is_its_box() {
        let (_, pieces) = meshes();
        let plain = Sky::End(EndSky::default());
        let draws = planned(&plain, &all_pictures());
        assert_eq!(draws.len(), 1);
        let d = draws[0];
        assert_eq!((d.piece, d.blend, d.kind), (pieces.end, 1, TEXTURED));
        assert_eq!(
            (d.sampler, d.colour, d.model),
            (SamplerId::NearestRepeat, [1.0; 4], IDENTITY)
        );
        assert_eq!(planned(&plain, &Pictures::default()), []);
    }

    #[test]
    fn the_end_flash_quad_draws_above_threshold_with_vanilla_transform() {
        let (_, pieces) = meshes();
        // At or below 1e-5: no flash quad is emitted (`SkyRenderer.java:140`).
        let faint = Sky::End(EndSky {
            flash: Some(EndFlashSky {
                intensity: 1.0E-5,
                x_angle: 0.0,
                y_angle: 0.0,
            }),
        });
        assert_eq!(planned(&faint, &all_pictures()).len(), 1);

        // Above 1e-5: drawn after the End box using the additive celestial pipeline.
        let active = Sky::End(EndSky {
            flash: Some(EndFlashSky {
                intensity: 0.75,
                x_angle: -60.0,
                y_angle: 0.0,
            }),
        });
        let draws = planned(&active, &all_pictures());
        assert_eq!(draws.len(), 2);
        let flash = draws[1];
        assert_eq!(
            (flash.piece, flash.blend, flash.kind, flash.sampler),
            (pieces.sun, 2, TEXTURED, SamplerId::NearestClamp)
        );
        assert_eq!(flash.colour, [0.75; 4]);
        // At x_angle = -60 (60 deg up), y_angle = 0 (south, +Z), centre is at 100 * (0, sin 60, cos 60).
        let centre = apply(&flash.model, [0.0; 3]);
        assert!(
            close(
                centre,
                [
                    0.0,
                    100.0 * 60.0_f32.to_radians().sin(),
                    100.0 * 60.0_f32.to_radians().cos(),
                ],
                1e-3
            ),
            "{centre:?}"
        );
        // Scale is 60 in X and Z (half-extent 60 -> 120 across).
        let edge = apply(&flash.model, [1.0, 0.0, 0.0]);
        let dx = edge[0] - centre[0];
        let dy = edge[1] - centre[1];
        let dz = edge[2] - centre[2];
        assert!(((dx * dx + dy * dy + dz * dz).sqrt() - 60.0).abs() < 1e-3);

        // At y_angle = 90 (west, -X), x_angle = 0: centre sits at (-100, 0, 0).
        let west = Sky::End(EndSky {
            flash: Some(EndFlashSky {
                intensity: 0.5,
                x_angle: 0.0,
                y_angle: 90.0,
            }),
        });
        let w_draws = planned(&west, &all_pictures());
        assert!(close(
            apply(&w_draws[1].model, [0.0; 3]),
            [-100.0, 0.0, 0.0],
            1e-3
        ));

        // Without the end_flash texture, only the End box draws.
        let mut no_flash_tex = all_pictures();
        no_flash_tex.end_flash = None;
        assert_eq!(planned(&active, &no_flash_tex).len(), 1);
    }

    #[test]
    fn the_orders_have_names() {
        for order in SkyOrder::ALL {
            assert_eq!(SkyOrder::parse(order.name()), Some(order));
        }
        assert_eq!(SkyOrder::default(), SkyOrder::Late);
        assert_eq!(SkyOrder::parse("never"), None);
        // The push constants, where sky_tex.vert and sky_tex.frag declare them.
        let m: [f32; 16] = std::array::from_fn(|i| i as f32 + 1.0);
        let push = sky_push(
            &m,
            TEXTURED,
            TextureId::MISSING,
            SamplerId::NearestRepeat,
            [0.1, 0.2, 0.3, 0.4],
            [0.5, 0.6, 0.7, 0.8],
            192.0,
        );
        assert_eq!(push.len(), 120);
        let float = |at: usize| f32::from_ne_bytes(push[at..at + 4].try_into().unwrap());
        for (i, &v) in m.iter().enumerate() {
            assert_eq!(float(i * 4), v);
        }
        assert_eq!(push[64..68], 1u32.to_ne_bytes());
        assert_eq!(push[68..72], TEXTURED.to_ne_bytes());
        assert_eq!(push[72..76], TextureId::MISSING.index().to_ne_bytes());
        assert_eq!(push[76..80], SamplerId::NearestRepeat.index().to_ne_bytes());
        assert_eq!(
            [float(80), float(84), float(88), float(92)],
            [0.1, 0.2, 0.3, 0.4]
        );
        assert_eq!(
            [float(96), float(100), float(104), float(108)],
            [0.5, 0.6, 0.7, 0.8]
        );
        assert_eq!(float(112), 192.0);
        assert_eq!(float(116), 1.0 / 192.0);
    }

    #[test]
    fn clamped_dome_matches_full_dome_fog_gradient_exactly() {
        let (bytes, pieces) = meshes();
        let opaque_fog = [0.7, 0.8, 1.0, 1.0];
        // Not behind or translucent fog: never clamped.
        assert_eq!(
            clamped_dome(&pieces, opaque_fog, 192.0, false),
            DomeClamp::Full
        );
        assert_eq!(
            clamped_dome(&pieces, [0.7, 0.8, 1.0, 0.5], 192.0, true),
            DomeClamp::Full
        );
        // Fog saturates even at the zenith: dome skipped completely.
        assert_eq!(
            clamped_dome(&pieces, opaque_fog, 16.0, true),
            DomeClamp::Skip
        );
        assert_eq!(
            clamped_dome(&pieces, opaque_fog, 0.0, true),
            DomeClamp::Skip
        );
        // Typical view distances: clamped dome reproduces full dome's affine t(r) exactly.
        let l_full = DOME_RADIUS.hypot(DOME_HEIGHT);
        for fog_end in [128.0_f32, 192.0, 256.0, 384.0] {
            let DomeClamp::Clamped(piece, model) = clamped_dome(&pieces, opaque_fog, fog_end, true)
            else {
                panic!("expected clamped dome for fog_end={fog_end}");
            };
            let v = vertices(&bytes, piece);
            let rim_pos = v[1].0;
            let rim_len = rim_pos[0].hypot(rim_pos[2]).hypot(rim_pos[1]);
            assert!(rim_len / fog_end >= 1.0, "rim must saturate fog");
            let screen_rim = apply(&model, rim_pos);
            let r_screen = screen_rim[0].hypot(screen_rim[2]);
            assert!(r_screen < DOME_RADIUS);
            for frac in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
                let r = r_screen * frac;
                let t_clamped = (DOME_HEIGHT + frac * (rim_len - DOME_HEIGHT)) / fog_end;
                let t_full = (DOME_HEIGHT + (r / DOME_RADIUS) * (l_full - DOME_HEIGHT)) / fog_end;
                assert!(
                    (t_clamped - t_full).abs() < 1e-6,
                    "fog_end={fog_end} r={r}: clamped={t_clamped} vs full={t_full}"
                );
            }
        }
    }
}
