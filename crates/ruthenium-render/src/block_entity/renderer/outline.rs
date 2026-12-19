//! The shapes of glowing entities, for their outline (`OutlineBufferSource`'s part of
//! `FeatureRenderDispatcher`): the parts gathered for an entity with an outline colour
//! drawn again, flat in that colour, into the outline's target.
//!
//! Vanilla puts that target through its chain and lays it over the world screen by
//! screen. Here the chain and the laying over are kept to the tiles of the screen the
//! shapes can reach ([`OutlineRegion`]): the picture is the same texel for texel, as
//! everywhere else the chain's result is nothing. Each entity is placed on the screen
//! as the one box around its parts; with more parts than [`MAX_PLACED_PARTS`] nothing
//! is placed and the chain takes the whole screen, as vanilla's does.
//!
//! The parts are drawn group by group (the same vertices, from the same sides, in one
//! draw), each group's in the order they were gathered: where shapes of two colours
//! lie over each other, the later entity's shows.

use ruthenium_gpu::{FrameData, Pass, TextureId, vk};
use ruthenium_shaders::interface::MODEL_PART;

use super::{
    BlockEntityRenderer, EYES, FastMap, GLINTS, ItemRange, LAYERS, PART_BYTES, RESERVED,
    WATER_MASK, record_colour, write_part,
};
use crate::pipelines::PipelineId;
use crate::terrain::View;
use crate::terrain::world::write_world;

/// The side of a tile of the screen, in pixels.
const TILE: i32 = 32;
/// How many texels from a shape the outline's chain puts anything: the edge is found one
/// texel out, and blurred two across and two down (`post.frag`'s Sobel and outline blur).
const REACH: i32 = 5;
/// How far a part's place on the screen is widened before its tiles are taken: the
/// chain's reach, and two texels for what this arithmetic and the rasteriser's differ by.
const WIDEN: i32 = REACH + 2;
/// More parts than this are not placed: the chain takes the whole screen (a crowd of
/// glowing players fills it anyway, and placing them costs more than it saves).
const MAX_PLACED_PARTS: usize = 2048;
/// More rectangles than this are made fewer: of tiles twice the size, as often as it
/// takes (a pass draws each).
const MAX_RECTS: usize = 32;
/// Nearer than any near plane: where a box that reaches behind the camera is cut.
const NEAREST: f32 = 1.0 / 1024.0;
const _: () = assert!(REACH < TILE);

/// Where on the screen the outline's passes have anything to do this frame, as
/// rectangles of pixels (`[x0, y0, x1, y1]`) that share none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OutlineRegion {
    /// Nothing that glows is in view: no pass is needed.
    Nothing,
    /// Anywhere: the passes take the whole screen.
    Whole,
    /// `shown` holds every texel the chain's result can be more than nothing at, and
    /// is where it is laid over the world. `worked` is `shown` and the tiles around it,
    /// where the shapes' target is cleared and the chain's passes draw: a pass reads up
    /// to [`REACH`] texels beyond what it writes, so what a pass leaves wrong at the
    /// rim of `worked` (it read texels no pass wrote this frame) stays in the outermost
    /// [`REACH`] texels of it, a tile away from `shown`.
    Tiles {
        shown: Vec<[i32; 4]>,
        worked: Vec<[i32; 4]>,
    },
}

/// Where a box is on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Seen {
    /// Out of view, by more than the chain reaches.
    Nowhere,
    /// Within these pixels (`[x0, y0, x1, y1]`, not yet widened; they may lie beyond
    /// the screen).
    Within([f32; 4]),
    /// Not known (numbers that are none).
    Unknown,
}

/// Where the box of half sides `half` about `centre` in a part's own space, placed by
/// `transform` and seen through `view_projection` (columns first, as
/// [`View::view_projection`]), is on a screen of `size` pixels: around every point of
/// it the rasteriser can draw.
fn seen(
    centre: &[f32; 3],
    half: &[f32; 3],
    transform: &[[f32; 4]; 3],
    view_projection: &[f32; 16],
    size: [f32; 2],
) -> Seen {
    // Clip space's x, y and w of the centre, and how far the box reaches along each:
    // a row of the two matrices' product, on the centre and on the half sides.
    let (m, t) = (view_projection, transform);
    let along = |row: usize| -> (f32, f32) {
        let p: [f32; 4] =
            std::array::from_fn(|j| m[row] * t[0][j] + m[4 + row] * t[1][j] + m[8 + row] * t[2][j]);
        (
            p[0] * centre[0] + p[1] * centre[1] + p[2] * centre[2] + p[3] + m[12 + row],
            p[0].abs() * half[0] + p[1].abs() * half[1] + p[2].abs() * half[2],
        )
    };
    let ((x, across), (y, down), (w, deep)) = (along(0), along(1), along(3));
    if !(x + across + y + down + w + deep).is_finite() {
        return Seen::Unknown;
    }
    if w + deep < NEAREST {
        // Wholly behind the camera.
        return Seen::Nowhere;
    }
    if w - deep < NEAREST {
        // It reaches behind the camera: the corners and the cut say where it is.
        let local = [
            centre[0] - half[0],
            centre[1] - half[1],
            centre[2] - half[2],
            centre[0] + half[0],
            centre[1] + half[1],
            centre[2] + half[2],
        ];
        return seen_cut(&local, transform, view_projection, size);
    }
    // All of it is in front: no point's x over its w is less than the least x over
    // the w that makes the least of it, and so on.
    let (near, far) = (1.0 / (w - deep), 1.0 / (w + deep));
    let least = |v: f32| v * if v < 0.0 { near } else { far };
    let most = |v: f32| v * if v < 0.0 { far } else { near };
    Seen::Within([
        (least(x - across) * 0.5 + 0.5) * size[0],
        (least(y - down) * 0.5 + 0.5) * size[1],
        (most(x + across) * 0.5 + 0.5) * size[0],
        (most(y + down) * 0.5 + 0.5) * size[1],
    ])
}

/// [`seen`] for a box that the camera's plane may cut: `local` is its `[min, max]`.
fn seen_cut(
    local: &[f32; 6],
    transform: &[[f32; 4]; 3],
    view_projection: &[f32; 16],
    size: [f32; 2],
) -> Seen {
    // The corners in clip space: the least corner, and the box's three edges from it.
    let m = view_projection;
    let through = |v: [f32; 3], one: f32| -> [f32; 4] {
        let w = transform.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2] + r[3] * one);
        std::array::from_fn(|row| {
            m[row] * w[0] + m[4 + row] * w[1] + m[8 + row] * w[2] + m[12 + row] * one
        })
    };
    let least = through([local[0], local[1], local[2]], 1.0);
    let edges = [
        through([local[3] - local[0], 0.0, 0.0], 0.0),
        through([0.0, local[4] - local[1], 0.0], 0.0),
        through([0.0, 0.0, local[5] - local[2]], 0.0),
    ];
    let mut clip = [least; 8];
    for (n, c) in clip.iter_mut().enumerate() {
        for (bit, edge) in edges.iter().enumerate() {
            if n >> bit & 1 != 0 {
                for (v, e) in c.iter_mut().zip(edge) {
                    *v += e;
                }
            }
        }
    }
    if clip.iter().flatten().any(|v| !v.is_finite()) {
        return Seen::Unknown;
    }
    // Wholly behind the camera, or wholly beyond one side of the screen by more than
    // the widening: each is a side of a plane in clip space, so the eight corners say
    // it for the box.
    let slack = [
        1.0 + 2.0 * WIDEN as f32 / size[0].max(1.0),
        1.0 + 2.0 * WIDEN as f32 / size[1].max(1.0),
    ];
    if clip.iter().all(|c| c[3] < NEAREST)
        || (0..2).any(|a| {
            clip.iter().all(|c| c[a] + slack[a] * c[3] < 0.0)
                || clip.iter().all(|c| c[a] - slack[a] * c[3] > 0.0)
        })
    {
        return Seen::Nowhere;
    }
    let mut rect = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut take = |x: f32, y: f32, w: f32| {
        let px = (x / w * 0.5 + 0.5) * size[0];
        let py = (y / w * 0.5 + 0.5) * size[1];
        rect = [
            rect[0].min(px),
            rect[1].min(py),
            rect[2].max(px),
            rect[3].max(py),
        ];
    };
    for c in &clip {
        if c[3] >= NEAREST {
            take(c[0], c[1], c[3]);
        }
    }
    // Where an edge crosses the cut, the box that is in front ends.
    for n in 0..8usize {
        for bit in [1usize, 2, 4] {
            if n & bit != 0 {
                continue;
            }
            let (a, b) = (clip[n], clip[n | bit]);
            if (a[3] >= NEAREST) != (b[3] >= NEAREST) {
                let t = (NEAREST - a[3]) / (b[3] - a[3]);
                take(a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), NEAREST);
            }
        }
    }
    if rect.iter().all(|v| v.is_finite()) {
        Seen::Within(rect)
    } else {
        Seen::Unknown
    }
}

/// The most tiles across a screen and down it: a row of them is the bits of a word.
const MOST_TILES: i32 = 128;

/// The tiles of a screen that something was seen in: a row's are bits, the leftmost
/// the lowest.
struct Tiles {
    size: [i32; 2],
    /// The side of a tile in pixels: [`TILE`], or twice that as often as it takes for
    /// the screen to be [`MOST_TILES`] across and down at most.
    tile: i32,
    across: i32,
    down: i32,
    marked: [u128; MOST_TILES as usize],
    any: bool,
}

impl Tiles {
    fn new(size: [u32; 2]) -> Tiles {
        let size = size.map(|s| i32::try_from(s).unwrap_or(i32::MAX / 2).max(1));
        let mut tile = TILE;
        while (size[0] - 1) / tile >= MOST_TILES || (size[1] - 1) / tile >= MOST_TILES {
            tile *= 2;
        }
        Tiles {
            size,
            tile,
            across: (size[0] - 1) / tile + 1,
            down: (size[1] - 1) / tile + 1,
            marked: [0; MOST_TILES as usize],
            any: false,
        }
    }

    /// The bits of the tiles `from..=to` of a row.
    fn bits(from: i32, to: i32) -> u128 {
        (u128::MAX >> (127 - (to - from))) << from
    }

    /// Marks the tiles the chain can reach from these pixels.
    fn mark(&mut self, rect: [f32; 4]) {
        // (A float beyond an `i32` becomes the nearest one.)
        let x0 = (rect[0].floor() as i32).saturating_sub(WIDEN).max(0);
        let y0 = (rect[1].floor() as i32).saturating_sub(WIDEN).max(0);
        let x1 = (rect[2].ceil() as i32)
            .saturating_add(WIDEN)
            .min(self.size[0]);
        let y1 = (rect[3].ceil() as i32)
            .saturating_add(WIDEN)
            .min(self.size[1]);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let bits = Self::bits(x0 / self.tile, (x1 - 1) / self.tile);
        for row in &mut self.marked[(y0 / self.tile) as usize..=((y1 - 1) / self.tile) as usize] {
            *row |= bits;
        }
        self.any = true;
    }

    #[cfg(test)]
    fn is_marked(&self, tx: i32, ty: i32) -> bool {
        self.marked[ty as usize] >> tx & 1 != 0
    }

    /// The marked tiles and the eight around each.
    fn grown(&self) -> [u128; MOST_TILES as usize] {
        let all = Self::bits(0, self.across - 1);
        let wide = self.marked.map(|r| (r | r << 1 | r >> 1) & all);
        let mut out = wide;
        for ty in 0..self.down as usize {
            if ty > 0 {
                out[ty] |= wide[ty - 1];
            }
            if ty + 1 < self.down as usize {
                out[ty] |= wide[ty + 1];
            }
        }
        out
    }

    /// `marked` tiles as rectangles of pixels that share none: each row's runs, a run
    /// that the next row repeats going on down.
    fn rects(&self, marked: &[u128; MOST_TILES as usize]) -> Vec<[i32; 4]> {
        let mut out = Vec::new();
        let mut open: Vec<(i32, i32, i32)> = Vec::new();
        let mut runs: Vec<(i32, i32)> = Vec::new();
        for ty in 0..=self.down {
            runs.clear();
            let mut row = if ty < self.down {
                marked[ty as usize]
            } else {
                0
            };
            while row != 0 {
                let from = row.trailing_zeros() as i32;
                let to = from + (row >> from).trailing_ones() as i32;
                runs.push((from, to));
                row &= !Self::bits(from, to - 1);
            }
            open.retain(|&(a, b, from)| {
                let goes_on = runs.contains(&(a, b));
                if !goes_on {
                    out.push([
                        a * self.tile,
                        from * self.tile,
                        (b * self.tile).min(self.size[0]),
                        (ty * self.tile).min(self.size[1]),
                    ]);
                }
                goes_on
            });
            for &(a, b) in &runs {
                if !open.iter().any(|o| (o.0, o.1) == (a, b)) {
                    open.push((a, b, ty));
                }
            }
        }
        out
    }

    /// The same marks on tiles twice the size: a tile is marked if any of its four was.
    fn coarser(&self) -> Tiles {
        // The even bits of `row`, next to each other.
        fn even(row: u128) -> u128 {
            const MASKS: [u128; 7] = [
                0x5555_5555_5555_5555_5555_5555_5555_5555,
                0x3333_3333_3333_3333_3333_3333_3333_3333,
                0x0f0f_0f0f_0f0f_0f0f_0f0f_0f0f_0f0f_0f0f,
                0x00ff_00ff_00ff_00ff_00ff_00ff_00ff_00ff,
                0x0000_ffff_0000_ffff_0000_ffff_0000_ffff,
                0x0000_0000_ffff_ffff_0000_0000_ffff_ffff,
                0x0000_0000_0000_0000_ffff_ffff_ffff_ffff,
            ];
            let mut row = row & MASKS[0];
            for (n, mask) in MASKS.iter().enumerate().skip(1) {
                row = (row | row >> (1 << (n - 1))) & mask;
            }
            row
        }
        let tile = self.tile * 2;
        let mut marked = [0; MOST_TILES as usize];
        for (ty, row) in self.marked.iter().enumerate() {
            marked[ty / 2] |= even(row | row >> 1);
        }
        Tiles {
            size: self.size,
            tile,
            across: (self.size[0] - 1) / tile + 1,
            down: (self.size[1] - 1) / tile + 1,
            marked,
            any: self.any,
        }
    }

    /// The region of what was marked.
    fn region(&self) -> OutlineRegion {
        if !self.any {
            return OutlineRegion::Nothing;
        }
        let (shown, worked) = (self.rects(&self.marked), self.rects(&self.grown()));
        if shown.len() <= MAX_RECTS && worked.len() <= MAX_RECTS {
            return OutlineRegion::Tiles { shown, worked };
        }
        // Too many: of larger tiles there are fewer (one, in the end).
        self.coarser().region()
    }
}

/// The box around the boxes taken so far, each placed by its part: its sides along the
/// world's axes.
struct Around {
    least: [f32; 3],
    most: [f32; 3],
    /// The sum of every number taken: none, or without end, if one of them was.
    sum: f32,
    taken: bool,
}

impl Default for Around {
    fn default() -> Around {
        Around {
            least: [f32::INFINITY; 3],
            most: [f32::NEG_INFINITY; 3],
            sum: 0.0,
            taken: false,
        }
    }
}

impl Around {
    /// Takes the box of half sides `half` about `centre`, placed by `transform`.
    #[inline]
    fn take(&mut self, centre: &[f32; 3], half: &[f32; 3], transform: &[[f32; 4]; 3]) {
        for (axis, t) in transform.iter().enumerate() {
            let at = t[0] * centre[0] + t[1] * centre[1] + t[2] * centre[2] + t[3];
            let reach = t[0].abs() * half[0] + t[1].abs() * half[1] + t[2].abs() * half[2];
            self.least[axis] = self.least[axis].min(at - reach);
            self.most[axis] = self.most[axis].max(at + reach);
            self.sum += at + reach;
        }
        self.taken = true;
    }

    /// The box, as a centre and half sides a little wider than the arithmetic can be
    /// wrong by; `None` if nothing was taken. Numbers that are none stay none.
    fn is(&self) -> Option<([f32; 3], [f32; 3])> {
        if !self.taken {
            return None;
        }
        let centre: [f32; 3] = std::array::from_fn(|a| (self.least[a] + self.most[a]) * 0.5);
        let half = std::array::from_fn(|a| {
            let half = (self.most[a] - centre[a]).max(centre[a] - self.least[a]);
            // (The sum is added for what it may be, nothing for a number.)
            half + (half + centre[a].abs()) * 1e-5 + 1e-6 + self.sum * 0.0
        });
        Some((centre, half))
    }
}

/// The vertices some part draws: where they are (their source, first quad and quads)
/// and the box around them in the part's own space (its centre and half sides), if
/// they are known.
#[derive(Clone, Copy)]
struct Drawn {
    key: (u32, u32, u32),
    bounds: Option<([f32; 3], [f32; 3])>,
}

/// A frame's parts with an outline, and what is kept from frame to frame to list them
/// fast. A group is the parts one draw can take: the same vertices, from the same sides
/// (twice the place in `drawn`, and one for both sides).
#[derive(Default)]
pub(super) struct Outlines {
    /// The place in `drawn` of the vertices of every part that had an outline.
    places: FastMap<(u32, u32, u32), u32>,
    drawn: Vec<Drawn>,
    /// By group: how many of this frame's parts are of it, then (while they are drawn)
    /// where its next part goes.
    counts: Vec<u32>,
    /// The groups with parts this frame.
    groups: Vec<u32>,
    /// This frame's parts in the order they were gathered: the instance, the outline's
    /// colour as a record's, the group.
    list: Vec<[u32; 3]>,
    /// The same by group: the instance and the colour.
    ordered: Vec<[u32; 2]>,
}

impl Outlines {
    /// Forgets the vertices: they are others' now.
    pub(super) fn forget(&mut self) {
        *self = Outlines::default();
    }

    /// Empties the frame's list.
    fn begin(&mut self) {
        for &group in &self.groups {
            self.counts[group as usize] = 0;
        }
        self.groups.clear();
        self.list.clear();
    }
}

impl BlockEntityRenderer {
    /// The parts gathered from now on are of an entity with this outline colour
    /// (`0xRRGGBB`), or of none.
    pub(super) fn outline_from(&mut self, colour: Option<u32>) {
        // (Each entity with an outline begins a run of its own: a run is placed on the
        // screen as one box.)
        if colour.is_some() || self.outline_marks.last().and_then(|m| m.1) != colour {
            self.outline_marks.push((self.instances.len(), colour));
        }
    }

    /// The parts with an outline, with its colour as a record's: not glowing eyes
    /// (`RenderTypes.eyes` does not affect the outline).
    fn outlined(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        let ends = self
            .outline_marks
            .iter()
            .skip(1)
            .map(|m| m.0)
            .chain([self.instances.len()]);
        self.outline_marks
            .iter()
            .zip(ends)
            .filter_map(|(&(from, colour), to)| Some((from..to, record_colour(colour?))))
            .flat_map(|(range, colour)| range.map(move |i| (i, colour)))
            // (`RenderTypes.waterMask` has no outline.)
            .filter(|&(i, _)| !matches!(self.instances[i].batch.0, EYES | WATER_MASK))
    }

    /// Whether this frame has the shape of anything glowing to draw.
    pub fn has_outlines(&self) -> bool {
        self.outlined().next().is_some()
    }

    /// The box around the quads a part draws, in its own space (its centre and half
    /// sides); `None` if its vertices are not known here.
    fn outline_bounds(
        &self,
        (source, first, quads): (u32, u32, u32),
    ) -> Option<([f32; 3], [f32; 3])> {
        let range = first as usize..(first as usize).checked_add(quads as usize)?;
        let mut b = [f32::INFINITY; 6];
        b[3..].fill(f32::NEG_INFINITY);
        let mut take = |p: [f32; 3]| {
            for a in 0..3 {
                b[a] = b[a].min(p[a]);
                b[3 + a] = b[3 + a].max(p[a]);
            }
        };
        match source.checked_sub(1) {
            // As `vertices` writes them: sixteenths of a block.
            None => {
                for face in self.models.quads().get(range)? {
                    for [x, y, z, ..] in face.corners {
                        take([x / 16.0, y / 16.0, z / 16.0]);
                    }
                }
            }
            Some(mesh) => {
                let model = match self.block_meshes.get(&mesh) {
                    Some(block) => &**block,
                    None => self.items.as_ref()?.mesh(mesh)?,
                };
                for quad in model.quads.get(range)? {
                    quad.positions.into_iter().for_each(&mut take);
                }
            }
        }
        if quads == 0 {
            // Nothing is drawn: nowhere in particular.
            return Some(([0.0; 3], [0.0; 3]));
        }
        // (Half sides rounded up, so the box is not within the vertices' own.)
        let centre: [f32; 3] = std::array::from_fn(|a| (b[a] + b[3 + a]) * 0.5);
        let half = std::array::from_fn(|a| (b[3 + a] - centre[a]).max(centre[a] - b[a]));
        Some((centre, half))
    }

    /// Lists this frame's parts with an outline for [`Self::draw_outlines`], and says
    /// where on a screen of `size` pixels they can show, seen through `view`: the whole
    /// screen if `tiled` is off. After the gathering.
    pub(crate) fn outline_region(
        &mut self,
        view: &View,
        size: [u32; 2],
        tiled: bool,
    ) -> OutlineRegion {
        let mut o = std::mem::take(&mut self.outlines);
        o.begin();
        // Drawn from both sides where the layer is (`RenderTypes.outline` keeps the
        // part's culling).
        let both_sides = LAYERS.map(|p| !p.desc().cull_back);
        let ends = self
            .outline_marks
            .iter()
            .skip(1)
            .map(|m| m.0)
            .chain([self.instances.len()]);
        let runs = self
            .outline_marks
            .iter()
            .zip(ends)
            .filter_map(|(&(from, colour), to)| Some((from..to, record_colour(colour?))));
        let most: usize = runs.clone().map(|(range, _)| range.len()).sum();
        let mut tiles = (tiled && most <= MAX_PLACED_PARTS).then(|| Tiles::new(size));
        let pixels = [size[0] as f32, size[1] as f32];
        for (range, colour) in runs {
            // The box around the run's parts, in blocks from the eye.
            let mut around = Around::default();
            for i in range {
                let p = &self.instances[i];
                // Not glowing eyes (`RenderTypes.eyes` does not affect the outline), nor
                // `RenderTypes.waterMask`, which has none.
                if matches!(p.batch.0, EYES | WATER_MASK) {
                    continue;
                }
                let key = (p.source, p.batch.2, p.quads);
                let place = match o.places.get(&key) {
                    Some(&place) => place,
                    None => {
                        let place = o.drawn.len() as u32;
                        o.drawn.push(Drawn {
                            key,
                            bounds: self.outline_bounds(key),
                        });
                        o.counts.extend([0, 0]);
                        o.places.insert(key, place);
                        place
                    }
                };
                let group = place * 2 + u32::from(both_sides[usize::from(p.batch.0)]);
                if o.counts[group as usize] == 0 {
                    o.groups.push(group);
                }
                o.counts[group as usize] += 1;
                o.list.push([i as u32, colour, group]);
                if tiles.is_none() || key.2 == 0 {
                    continue;
                }
                let drawn = &mut o.drawn[place as usize];
                if drawn.bounds.is_none() {
                    // (Vertices that came since.)
                    drawn.bounds = self.outline_bounds(key);
                }
                match drawn.bounds {
                    Some((centre, half)) => around.take(&centre, &half, &p.transform.0),
                    None => tiles = None,
                }
            }
            if let Some(marked) = &mut tiles
                && let Some((centre, half)) = around.is()
            {
                const UNMOVED: [[f32; 4]; 3] = [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ];
                match seen(&centre, &half, &UNMOVED, &view.view_projection, pixels) {
                    Seen::Nowhere => {}
                    Seen::Within(rect) => marked.mark(rect),
                    Seen::Unknown => tiles = None,
                }
            }
        }
        let region = match &tiles {
            _ if o.list.is_empty() => OutlineRegion::Nothing,
            None => OutlineRegion::Whole,
            Some(tiles) => tiles.region(),
        };
        self.outlines = o;
        region
    }

    /// Draws the shapes of what glows into `pass`, the outline's target cleared to
    /// nothing, with no depth: seen through everything (`RenderTypes.outline`'s
    /// `rendertype_outline`: the texture's clear texels left out, the rest the colour).
    /// After [`Self::outline_region`], which lists them, and before [`Self::draw`],
    /// which orders the parts.
    ///
    /// # Safety
    /// As [`Self::draw`].
    pub unsafe fn draw_outlines(
        &mut self,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        let mut o = std::mem::take(&mut self.outlines);
        // SAFETY: as this function's.
        unsafe { self.draw_listed(&mut o, pass, frame_data, view, lightmap, indices) };
        // The list is of this frame's parts only.
        o.begin();
        self.outlines = o;
    }

    /// [`Self::draw_outlines`] of the parts `o` lists.
    unsafe fn draw_listed(
        &mut self,
        o: &mut Outlines,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        let vertices = (range.buffer, range.offset);
        if o.list.is_empty() {
            return;
        }
        // The parts group by group, each group's as they were gathered: the groups from
        // the front's to both sides', by their vertices.
        let Outlines {
            drawn,
            counts,
            groups,
            list,
            ordered,
            ..
        } = o;
        groups.sort_unstable_by_key(|&g| (g & 1, drawn[(g >> 1) as usize].key));
        let mut next = 0u32;
        for &group in groups.iter() {
            next += std::mem::replace(&mut counts[group as usize], next);
        }
        ordered.clear();
        ordered.resize(list.len(), [0; 2]);
        for &[instance, colour, group] in list.iter() {
            let at = &mut counts[group as usize];
            ordered[*at as usize] = [instance, colour];
            *at += 1;
        }
        let Some((world, matrix)) = write_world(frame_data, view, [1.0; 2], lightmap) else {
            return;
        };
        let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED)
            / u64::from(MODEL_PART.bytes());
        let count = ordered.len().min(room as usize);
        let Some((first, bytes)) = frame_data.alloc(count as u32 * MODEL_PART.words(), 4) else {
            return;
        };
        let colour_at = MODEL_PART.offset("colour") as usize * 4;
        for (&[instance, colour], record) in ordered[..count]
            .iter()
            .zip(bytes.as_chunks_mut::<PART_BYTES>().0)
        {
            write_part(
                record,
                &self.instances[instance as usize],
                [0; GLINTS.len()],
                &self.lightmap_rgb,
            );
            record[colour_at..colour_at + 4].copy_from_slice(&colour.to_ne_bytes());
        }
        let mut push = [0u8; 16];
        for (n, word) in [world, matrix, first, 1].into_iter().enumerate() {
            push[n * 4..n * 4 + 4].copy_from_slice(&word.to_ne_bytes());
        }
        // SAFETY: the push constants are model_outline.vert's and point at the records
        // written just above; the vertices are ready (`ready`, or an item's range that
        // is), every draw reads its part's own quads in pieces the shared indices
        // reach; the textures are of the table and have arrived (`gather`).
        unsafe {
            pass.bind_index_buffer(indices.0, indices.1);
            let mut bound = u32::MAX;
            let mut end = 0usize;
            for &group in groups.iter() {
                // (A group's count is where it ends by now.)
                let at = end;
                end = counts[group as usize] as usize;
                let run = end.min(count).saturating_sub(at);
                if run == 0 {
                    continue;
                }
                let (source, first_quad, quads) = drawn[(group >> 1) as usize].key;
                let faces = group & 1 != 0;
                if source != bound {
                    let from = match source.checked_sub(1) {
                        None => Some(vertices),
                        Some(mesh) => match self.item_ranges.get(&mesh) {
                            Some(&ItemRange::Ready {
                                buffer,
                                base_vertex,
                                ..
                            }) => Some((
                                buffer,
                                base_vertex as u64 * u64::from(super::MODEL_VERTEX.stride),
                            )),
                            _ => None,
                        },
                    };
                    let Some((buffer, offset)) = from else {
                        continue;
                    };
                    pass.bind_vertex_buffer(buffer, offset);
                    bound = source;
                }
                let pipeline = if faces {
                    PipelineId::ModelOutlineFaces
                } else {
                    PipelineId::ModelOutline
                };
                const QUADS_PER_DRAW: u32 = 1 << 14;
                let mut done = 0u32;
                while done < quads {
                    let piece = (quads - done).min(QUADS_PER_DRAW);
                    pass.draw_indexed_instances(
                        pipeline.index(),
                        &push,
                        piece * 6,
                        0,
                        ((first_quad + done) * 4) as i32,
                        at as u32,
                        run as u32,
                    );
                    self.stats.draws += 1;
                    done += piece;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A generator of what the tests vary (a 64-bit LCG's high bits, 0 to 1).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }

        fn between(&mut self, a: f32, b: f32) -> f32 {
            a + (b - a) * self.next()
        }
    }

    const NEAR: f32 = 0.05;
    const SIZE: [f32; 2] = [1280.0, 720.0];

    /// A camera at the origin looking along -z: 70 degrees up and down, an endless far
    /// side, columns first.
    fn projection() -> [f32; 16] {
        let f = 1.0 / (35.0f32.to_radians()).tan();
        let mut m = [0.0; 16];
        m[0] = f / (SIZE[0] / SIZE[1]);
        m[5] = -f;
        m[11] = -1.0;
        m[14] = NEAR;
        m
    }

    fn turn(rng: &mut Rng, offset: [f32; 3]) -> [[f32; 4]; 3] {
        let (a, b) = (
            rng.between(0.0, std::f32::consts::TAU),
            rng.between(0.0, std::f32::consts::TAU),
        );
        let (sa, ca, sb, cb) = (a.sin(), a.cos(), b.sin(), b.cos());
        let s = rng.between(0.3, 3.0);
        [
            [ca * s, -sa * cb * s, sa * sb * s, offset[0]],
            [sa * s, ca * cb * s, -ca * sb * s, offset[1]],
            [0.0, sb * s, cb * s, offset[2]],
        ]
    }

    /// Every point of a box that the rasteriser can draw is within the pixels the box
    /// is said to be seen in, or beyond the screen by more than the widening if it is
    /// said to be seen nowhere: boxes before the camera, around it and behind it.
    #[test]
    fn a_box_is_seen_where_its_points_are() {
        let mut rng = Rng(0x0171_13E5);
        let vp = projection();
        let (mut within, mut nowhere, mut cut) = (0, 0, 0);
        for _ in 0..4000 {
            let mut local = [0.0f32; 6];
            for a in 0..3 {
                local[a] = rng.between(-1.5, 1.0);
                local[3 + a] = local[a] + rng.between(0.0, 2.0);
            }
            let far = if rng.next() < 0.25 {
                rng.between(-3.0, 3.0)
            } else {
                rng.between(-40.0, 6.0)
            };
            let offset = [
                rng.between(-1.2, 1.2) * far.abs().max(2.0),
                rng.between(-1.2, 1.2) * far.abs().max(2.0),
                far,
            ];
            let t = turn(&mut rng, offset);
            let centre: [f32; 3] = std::array::from_fn(|a| (local[a] + local[3 + a]) * 0.5);
            let half: [f32; 3] =
                std::array::from_fn(|a| (local[3 + a] - centre[a]).max(centre[a] - local[a]));
            let found = seen(&centre, &half, &t, &vp, SIZE);
            assert_ne!(found, Seen::Unknown);
            let mut behind = false;
            for n in 0..300 {
                // Corners first, then points on and in the box.
                let p: [f32; 3] = std::array::from_fn(|a| {
                    if n < 8 {
                        local[if n >> a & 1 == 0 { a } else { 3 + a }]
                    } else {
                        let f = rng.next();
                        let f = if rng.next() < 0.3 { f.round() } else { f };
                        local[a] + (local[3 + a] - local[a]) * f
                    }
                });
                let w = t.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]);
                let clip: [f32; 4] = std::array::from_fn(|row| {
                    vp[row] * w[0] + vp[4 + row] * w[1] + vp[8 + row] * w[2] + vp[12 + row]
                });
                // What the near plane cuts away is not drawn.
                if clip[3] < NEAR {
                    behind = true;
                    continue;
                }
                let px = (clip[0] / clip[3] * 0.5 + 0.5) * SIZE[0];
                let py = (clip[1] / clip[3] * 0.5 + 0.5) * SIZE[1];
                match found {
                    Seen::Within(r) => {
                        let slack = 1e-3 * (px.abs() + py.abs()).max(1.0);
                        assert!(
                            px >= r[0] - slack
                                && px <= r[2] + slack
                                && py >= r[1] - slack
                                && py <= r[3] + slack,
                            "{px} {py} not in {r:?}"
                        );
                    }
                    Seen::Nowhere => {
                        let w = WIDEN as f32 - 0.5;
                        assert!(
                            px < -w || px > SIZE[0] + w || py < -w || py > SIZE[1] + w,
                            "{px} {py} is in view"
                        );
                    }
                    Seen::Unknown => unreachable!(),
                }
            }
            match found {
                Seen::Within(_) if behind => cut += 1,
                Seen::Within(_) => within += 1,
                _ => nowhere += 1,
            }
        }
        // The cases are all met.
        assert!(
            within > 500 && nowhere > 500 && cut > 100,
            "{within} {nowhere} {cut}"
        );
        // Numbers that are none are not placed.
        let mut bad = [[0.0f32; 4]; 3];
        bad[0][3] = f32::NAN;
        assert_eq!(seen(&[0.0; 3], &[0.0; 3], &bad, &vp, SIZE), Seen::Unknown);
    }

    /// The box around placed boxes holds every point of each.
    #[test]
    fn the_box_around_holds_every_part() {
        let mut rng = Rng(0xA20);
        for _ in 0..500 {
            let mut around = Around::default();
            assert!(around.is().is_none());
            let mut points = Vec::new();
            for _ in 0..rng.between(1.0, 6.0) as usize {
                let centre: [f32; 3] = std::array::from_fn(|_| rng.between(-2.0, 2.0));
                let half: [f32; 3] = std::array::from_fn(|_| rng.between(0.0, 1.5));
                let offset = std::array::from_fn(|_| rng.between(-60.0, 60.0));
                let t = turn(&mut rng, offset);
                around.take(&centre, &half, &t);
                for n in 0..27 {
                    let p: [f32; 3] = std::array::from_fn(|a| {
                        centre[a] + half[a] * ((n / 3usize.pow(a as u32) % 3) as f32 - 1.0)
                    });
                    points.push(t.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]));
                }
            }
            let (centre, half) = around.is().unwrap();
            for p in points {
                for a in 0..3 {
                    assert!(
                        (p[a] - centre[a]).abs() <= half[a],
                        "{p:?} {centre:?} {half:?}"
                    );
                }
            }
            // And is not much wider than they are.
            assert!(half.iter().all(|h| *h < 60.0 + 3.0 * 3.0 * 2.0 + 1.0));
        }
        // Numbers that are none stay none.
        let mut bad = Around::default();
        bad.take(
            &[0.0; 3],
            &[1.0; 3],
            &[[1.0, 0.0, 0.0, f32::NAN], [0.0; 4], [0.0; 4]],
        );
        let (centre, half) = bad.is().unwrap();
        assert_eq!(
            seen(
                &centre,
                &half,
                &[
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0]
                ],
                &projection(),
                SIZE
            ),
            Seen::Unknown
        );
        let mut endless = Around::default();
        endless.take(
            &[0.0; 3],
            &[1.0; 3],
            &[[f32::INFINITY, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4]],
        );
        let (centre, half) = endless.is().unwrap();
        assert_eq!(
            seen(
                &centre,
                &half,
                &[
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0]
                ],
                &projection(),
                SIZE
            ),
            Seen::Unknown
        );
    }

    /// A box right before the camera is seen in the pixels of its own corners.
    #[test]
    fn a_box_in_front_is_seen_in_its_corners_pixels() {
        let t = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, -10.0],
        ];
        let Seen::Within(r) = seen(&[0.0; 3], &[1.0, 1.0, 0.0], &t, &projection(), SIZE) else {
            panic!("not seen");
        };
        // One block at ten blocks: tan(35 degrees) * 10 is half the screen's height.
        let half = SIZE[1] / 2.0 / (35.0f32.to_radians().tan() * 10.0);
        for (got, want) in r.iter().zip([
            SIZE[0] / 2.0 - half,
            SIZE[1] / 2.0 - half,
            SIZE[0] / 2.0 + half,
            SIZE[1] / 2.0 + half,
        ]) {
            assert!((got - want).abs() < 0.01, "{r:?}");
        }
    }

    fn marked(rng: &mut Rng, size: [u32; 2], rects: usize) -> Tiles {
        let mut tiles = Tiles::new(size);
        for _ in 0..rects {
            let x = rng.between(-100.0, size[0] as f32 + 100.0);
            let y = rng.between(-100.0, size[1] as f32 + 100.0);
            let (w, h) = (rng.between(0.0, 90.0), rng.between(0.0, 200.0));
            tiles.mark([x, y, x + w, y + h]);
        }
        tiles
    }

    /// How often each pixel of the screen is in `rects`.
    fn painted(size: [u32; 2], rects: &[[i32; 4]]) -> Vec<u8> {
        let mut out = vec![0u8; (size[0] * size[1]) as usize];
        for r in rects {
            assert!(r[0] >= 0 && r[1] >= 0 && r[2] <= size[0] as i32 && r[3] <= size[1] as i32);
            assert!(r[0] < r[2] && r[1] < r[3], "{r:?}");
            for y in r[1]..r[3] {
                for x in r[0]..r[2] {
                    out[(y as u32 * size[0] + x as u32) as usize] += 1;
                }
            }
        }
        out
    }

    /// The rectangles hold every pixel of a marked tile once and no other pixel; what is
    /// marked holds what was seen, widened; what is worked holds every pixel within a
    /// tile of what is shown, so the passes' rim is outside what is shown.
    #[test]
    fn rectangles_hold_the_marked_tiles_once_and_their_rim() {
        let mut rng = Rng(0x71_1E5);
        for (round, size) in [
            [1280u32, 720],
            [1920, 1080],
            [333, 217],
            [32, 32],
            [31, 65],
            [4100, 40],
            [1, 1],
        ]
        .into_iter()
        .cycle()
        .take(60)
        .enumerate()
        {
            let count = 1 + round % 7 * 3;
            let mut tiles = Tiles::new(size);
            let mut wanted = vec![false; (size[0] * size[1]) as usize];
            for _ in 0..count {
                let x = rng.between(-100.0, size[0] as f32 + 100.0);
                let y = rng.between(-100.0, size[1] as f32 + 100.0);
                let r = [
                    x,
                    y,
                    x + rng.between(0.0, 90.0),
                    y + rng.between(0.0, 200.0),
                ];
                tiles.mark(r);
                for py in (r[1].floor() as i32 - WIDEN).max(0)
                    ..(r[3].ceil() as i32 + WIDEN).min(size[1] as i32)
                {
                    for px in (r[0].floor() as i32 - WIDEN).max(0)
                        ..(r[2].ceil() as i32 + WIDEN).min(size[0] as i32)
                    {
                        wanted[(py as u32 * size[0] + px as u32) as usize] = true;
                    }
                }
            }
            let region = tiles.region();
            if !wanted.contains(&true) {
                assert_eq!(region, OutlineRegion::Nothing);
                continue;
            }
            let OutlineRegion::Tiles { shown, worked } = region else {
                panic!("{region:?}");
            };
            let (shown, worked) = (painted(size, &shown), painted(size, &worked));
            for y in 0..size[1] as i32 {
                for x in 0..size[0] as i32 {
                    let at = (y as u32 * size[0] + x as u32) as usize;
                    assert!(shown[at] <= 1 && worked[at] <= 1, "{x} {y} drawn twice");
                    assert!(!wanted[at] || shown[at] == 1, "{x} {y} left out");
                    assert_eq!(
                        shown[at] == 1,
                        tiles.is_marked(x / tiles.tile, y / tiles.tile),
                        "{x} {y}"
                    );
                    let t = tiles.tile;
                    if shown[at] == 1 {
                        for (dx, dy) in [
                            (-t, 0),
                            (t, 0),
                            (0, -t),
                            (0, t),
                            (-t, -t),
                            (t, t),
                            (-t, t),
                            (t, -t),
                            (0, 0),
                        ] {
                            let (nx, ny) = (
                                (x + dx).clamp(0, size[0] as i32 - 1),
                                (y + dy).clamp(0, size[1] as i32 - 1),
                            );
                            assert_eq!(worked[(ny as u32 * size[0] + nx as u32) as usize], 1);
                        }
                    }
                }
            }
        }
    }

    /// Nothing seen is no region; too many rectangles become the one around them, the
    /// worked one a tile wider than the shown one.
    #[test]
    fn nothing_and_too_much() {
        let mut rng = Rng(7);
        assert_eq!(Tiles::new([640, 480]).region(), OutlineRegion::Nothing);
        let mut off = Tiles::new([640, 480]);
        off.mark([-500.0, 10.0, -400.0, 20.0]);
        off.mark([700.0, 10.0, 800.0, 20.0]);
        assert_eq!(off.region(), OutlineRegion::Nothing);
        // A chequered screen: a rectangle a tile.
        let size = [3840u32, 2160];
        let mut many = Tiles::new(size);
        for ty in (0..many.down).step_by(2) {
            for tx in (ty / 2 % 2..many.across).step_by(2) {
                let at = [(tx * many.tile + 10) as f32, (ty * many.tile + 10) as f32];
                many.mark([at[0], at[1], at[0] + 1.0, at[1] + 1.0]);
            }
        }
        assert!(many.rects(&many.marked).len() > MAX_RECTS);
        let OutlineRegion::Tiles { shown, worked } = many.region() else {
            panic!();
        };
        assert!(shown.len() <= MAX_RECTS && worked.len() <= MAX_RECTS);
        // Every pixel that was marked is still shown, and what is worked is around it.
        let (shown, worked) = (painted(size, &shown), painted(size, &worked));
        for y in 0..size[1] as i32 {
            for x in 0..size[0] as i32 {
                let at = (y as u32 * size[0] + x as u32) as usize;
                assert!(shown[at] <= 1 && worked[at] <= 1);
                if many.is_marked(x / many.tile, y / many.tile) {
                    assert_eq!(shown[at], 1, "{x} {y}");
                }
                if shown[at] == 1 {
                    for (dx, dy) in [(-TILE, 0), (TILE, 0), (0, -TILE), (0, TILE)] {
                        let (nx, ny) = (
                            (x + dx).clamp(0, size[0] as i32 - 1),
                            (y + dy).clamp(0, size[1] as i32 - 1),
                        );
                        assert_eq!(worked[(ny as u32 * size[0] + nx as u32) as usize], 1);
                    }
                }
            }
        }
        // Tiles twice the size hold the marks of their four.
        let mut rng2 = Rng(99);
        for size in [[1920u32, 1080], [333, 217], [4096, 4096], [33, 31]] {
            let fine = marked(&mut rng2, size, 9);
            let coarse = fine.coarser();
            assert_eq!(coarse.tile, fine.tile * 2);
            for ty in 0..coarse.down {
                for tx in 0..coarse.across {
                    let any = (0..4).any(|n| {
                        let (fx, fy) = (tx * 2 + n % 2, ty * 2 + n / 2);
                        fx < fine.across && fy < fine.down && fine.is_marked(fx, fy)
                    });
                    assert_eq!(coarse.is_marked(tx, ty), any, "{size:?} {tx} {ty}");
                }
            }
            assert_eq!(
                coarse.marked[coarse.down as usize..],
                [0; 128][coarse.down as usize..]
            );
        }
        // Tiles are larger on a screen that would have more than a word's worth of them.
        assert_eq!(Tiles::new([4096, 2160]).tile, TILE);
        assert_eq!(Tiles::new([4097, 2160]).tile, 2 * TILE);
        assert_eq!(Tiles::new([1000, 20000]).tile, 8 * TILE);
        assert!(Tiles::new([1000, 20000]).down <= MOST_TILES);
        // A few scattered things stay a few rectangles.
        let few = marked(&mut rng, [1920, 1080], 5);
        let OutlineRegion::Tiles { shown, .. } = few.region() else {
            panic!();
        };
        assert!(shown.len() <= 5 * 9, "{}", shown.len());
    }
}
