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
//! lie over each other, the later entity's shows. (Vanilla's order there is none it
//! keeps: its shapes are drawn render type by render type out of a hash map.)
//!
//! The players of the persistent plan stay in it when they glow (`draw_planned`): the
//! plan's own records are drawn with `model_plan_outline.vert`, which reads a colour
//! for each player and puts the parts of those with none nowhere. The limbs go up
//! once for both passes. Where the glowing players' parts are few, only their records
//! are drawn, one each (`drawn_singly`), in the records' order as well, so both ways
//! make one picture. The plan's shapes are drawn first: a gathered entity's shows over
//! a planned player's. A planned player is placed on the screen as the box around its
//! limbs' boxes (`know_plan`).

use ruthenium_gpu::{FrameData, Pass, TextureId, vk};
use ruthenium_shaders::interface::MODEL_PART;

use super::{
    BlockEntityRenderer, EYES, FastMap, GLINTS, ItemRange, LAYERS, PART_BYTES, RESERVED,
    WATER_MASK, batch_first_quad, batch_layer, batch_source, record_colour, write_part,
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
    /// The players' plan ([`super::PersistentPlayerPlan`]) that `plan_boxes` and
    /// `plan_parts` are of, by its generation (0: none).
    plan_gen: u64,
    /// For each of the plan's limbs the box around every part drawn on it, in the limb's
    /// own space: its least corner, then its most ([`NO_BOX`] with nothing on it).
    plan_boxes: Vec<[f32; 6]>,
    /// How many parts each of the plan's players has.
    plan_parts: Vec<u32>,
    /// Whether the vertices of all the plan's parts were known when the boxes were made.
    plan_known: bool,
    /// Where each of the plan's players' parts begin in `plan_refs` (and, one on, end).
    plan_first: Vec<u32>,
    /// The plan's parts player by player: a part's place among the plan's records, and
    /// the run it is of. A player's are in the order of the records.
    plan_refs: Vec<[u32; 2]>,
    /// How many parts the plan's players that glow this frame have together.
    plan_glowing_parts: usize,
    /// While the glowing players' parts are drawn: where each run's begin in
    /// `plan_instances` (and, one on, end), where a run's next goes, the parts run by
    /// run, and the draws of the group being listed.
    plan_starts: Vec<u32>,
    plan_next: Vec<u32>,
    plan_instances: Vec<u32>,
    plan_draws: Vec<[u32; 5]>,
}

/// With no indirect draws, the plan's glowing players are drawn part by part only up to
/// this many parts; with more, every run is drawn whole (a draw a run).
const MOST_SINGLE_DRAWS: usize = 64;

/// Whether the parts of the plan's glowing players are drawn one by one, and not every
/// run whole with the parts of the players that do not glow put nowhere: while they are
/// a quarter of the plan's `parts` at most (a part is a command to write, against the
/// vertices of three that are not run), and few enough to be a draw each where there
/// are no indirect draws.
fn drawn_singly(glowing_parts: usize, parts: usize, indirect: bool) -> bool {
    glowing_parts
        <= if indirect {
            parts / 4
        } else {
            MOST_SINGLE_DRAWS
        }
}

/// Widens the box `around` (its least corner, then its most) to hold the box of half
/// sides `half` about `centre`.
fn widen(around: &mut [f32; 6], centre: &[f32; 3], half: &[f32; 3]) {
    for a in 0..3 {
        around[a] = around[a].min(centre[a] - half[a]);
        around[3 + a] = around[3 + a].max(centre[a] + half[a]);
    }
}

/// The box `around` (its least corner, then its most) as a centre and half sides that
/// reach both corners; `None` for [`NO_BOX`].
fn middle(around: &[f32; 6]) -> Option<([f32; 3], [f32; 3])> {
    if (0..3).any(|a| around[a] > around[3 + a]) {
        return None;
    }
    let centre: [f32; 3] = std::array::from_fn(|a| (around[a] + around[3 + a]) * 0.5);
    let half = std::array::from_fn(|a| (around[3 + a] - centre[a]).max(centre[a] - around[a]));
    Some((centre, half))
}

/// Lists a plan's records player by player. `parts` is how many each player has, and
/// `records` every record's place, run and player, in the order of the records.
/// `first[player]..first[player + 1]` of `refs` are then a player's, each its place and
/// its run, in that order still. `next` is worked with.
fn by_player(
    parts: &[u32],
    records: impl Iterator<Item = (u32, u32, usize)>,
    first: &mut Vec<u32>,
    next: &mut Vec<u32>,
    refs: &mut Vec<[u32; 2]>,
) {
    first.clear();
    first.reserve(parts.len() + 1);
    let mut total = 0u32;
    for &of_player in parts {
        first.push(total);
        total += of_player;
    }
    first.push(total);
    next.clear();
    next.extend_from_slice(&first[..parts.len()]);
    refs.clear();
    refs.resize(total as usize, [0; 2]);
    for (place, run, player) in records {
        if let Some(at) = next.get_mut(player)
            && *at < first[player + 1]
        {
            refs[*at as usize] = [place, run];
            *at += 1;
        }
    }
}

/// Lists the records of the players with an outline colour (`outline`, 0 for none) run
/// by run, from [`by_player`]'s `first` and `refs`: `starts[run]..starts[run + 1]` of
/// `instances` are then the places of a run's. They are in the order of the records
/// where a run's records are in the order of their players, as a plan's are (its parts
/// are sorted into runs player after player). `next` is worked with.
fn by_run(
    outline: &[u32],
    first: &[u32],
    refs: &[[u32; 2]],
    runs: usize,
    starts: &mut Vec<u32>,
    next: &mut Vec<u32>,
    instances: &mut Vec<u32>,
) {
    let glowing = || {
        outline
            .iter()
            .enumerate()
            .filter(|&(_, &colour)| colour != 0)
            .flat_map(|(player, _)| &refs[first[player] as usize..first[player + 1] as usize])
            .filter(|&&[_, run]| (run as usize) < runs)
    };
    starts.clear();
    starts.resize(runs + 1, 0);
    for &[_, run] in glowing() {
        starts[run as usize + 1] += 1;
    }
    for run in 0..runs {
        starts[run + 1] += starts[run];
    }
    next.clear();
    next.extend_from_slice(&starts[..runs]);
    instances.clear();
    instances.resize(starts[runs] as usize, 0);
    for &[place, run] in glowing() {
        let at = &mut next[run as usize];
        instances[*at as usize] = place;
        *at += 1;
    }
}

/// The box around nothing: its least corner is beyond its most.
const NO_BOX: [f32; 6] = [
    f32::INFINITY,
    f32::INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
];

/// A part's place that is the world's own.
const UNMOVED: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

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
        self.plan_glows() || self.outlined().next().is_some()
    }

    /// Whether players drawn from the plan glow this frame: their shapes are drawn from
    /// the plan's own records ([`Self::draw_planned`]), with no parts gathered for them.
    fn plan_glows(&self) -> bool {
        let plan = &self.player_plan;
        plan.active_this_frame && plan.glowing > 0 && !plan.parts.is_empty()
    }

    /// The place in `o.drawn` of the vertices `key` names (their source, first quad
    /// and quads), which is made if it is not there.
    fn outline_place(&self, o: &mut Outlines, key: (u32, u32, u32)) -> u32 {
        if let Some(&place) = o.places.get(&key) {
            return place;
        }
        let place = o.drawn.len() as u32;
        o.drawn.push(Drawn {
            key,
            bounds: self.outline_bounds(key),
        });
        o.counts.extend([0, 0]);
        o.places.insert(key, place);
        place
    }

    /// Brings what `o` keeps of the players' plan up to the plan: a box for each limb,
    /// a count of parts for each player. Once a plan, and again while the vertices of
    /// one of its parts are not known.
    fn know_plan(&self, o: &mut Outlines) {
        let plan = &self.player_plan;
        if o.plan_gen == plan.plan_gen && o.plan_known {
            return;
        }
        o.plan_gen = plan.plan_gen;
        o.plan_known = true;
        o.plan_boxes.clear();
        o.plan_boxes.resize(plan.limbs.len(), NO_BOX);
        o.plan_parts.clear();
        o.plan_parts.resize(plan.players.len(), 0);
        for &(batch, start, len, meta, ..) in &plan.runs {
            if matches!(batch_layer(batch), EYES | WATER_MASK) {
                continue;
            }
            let Some(parts) = plan.parts.get(start as usize..(start + len) as usize) else {
                o.plan_known = false;
                continue;
            };
            for p in parts {
                if let Some(n) = o.plan_parts.get_mut(usize::from(p.player_idx)) {
                    *n += 1;
                }
            }
            let key = (batch_source(batch), batch_first_quad(batch), meta.quads);
            if key.2 == 0 {
                continue;
            }
            let place = self.outline_place(o, key) as usize;
            if o.drawn[place].bounds.is_none() {
                // (Vertices that came since.)
                o.drawn[place].bounds = self.outline_bounds(key);
            }
            let Some((centre, half)) = o.drawn[place].bounds else {
                o.plan_known = false;
                continue;
            };
            for p in parts {
                let Some(around) = o.plan_boxes.get_mut(p.limb_idx as usize) else {
                    o.plan_known = false;
                    continue;
                };
                widen(around, &centre, &half);
            }
        }
        let records = plan
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| !matches!(batch_layer(run.0), EYES | WATER_MASK))
            .filter_map(|(run, &(_, start, len, ..))| {
                let parts = plan.parts.get(start as usize..(start + len) as usize)?;
                Some((run as u32, start, parts))
            })
            .flat_map(|(run, start, parts)| {
                (start..)
                    .zip(parts)
                    .map(move |(part, p)| (part, run, usize::from(p.player_idx)))
            });
        by_player(
            &o.plan_parts,
            records,
            &mut o.plan_first,
            &mut o.plan_next,
            &mut o.plan_refs,
        );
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
        let plan_glows = self.plan_glows();
        o.plan_glowing_parts = 0;
        let mut placed = tiled && most <= MAX_PLACED_PARTS;
        if plan_glows {
            // The plan's players that glow count with their parts, as if gathered.
            self.know_plan(&mut o);
            o.plan_glowing_parts = self
                .player_plan
                .outline
                .iter()
                .zip(&o.plan_parts)
                .filter(|&(&colour, _)| colour != 0)
                .map(|(_, &parts)| parts as usize)
                .sum();
            placed &= o.plan_known && most + o.plan_glowing_parts <= MAX_PLACED_PARTS;
        }
        let mut tiles = placed.then(|| Tiles::new(size));
        let pixels = [size[0] as f32, size[1] as f32];
        if plan_glows && let Some(marked) = &mut tiles {
            // Each of the plan's glowing players as the box around its limbs' boxes.
            let plan = &self.player_plan;
            let mut unknown = false;
            for (player, _) in plan.outline.iter().enumerate().filter(|&(_, &c)| c != 0) {
                let held = plan
                    .held_limb_slots
                    .get(player)
                    .copied()
                    .unwrap_or([u32::MAX; 2]);
                let limbs = (0..6).map(|limb| limb * plan.player_stride + player).chain(
                    held.into_iter()
                        .filter(|&h| h != u32::MAX)
                        .map(|h| h as usize),
                );
                let mut around = Around::default();
                for limb in limbs {
                    let (Some(b), Some(transform)) = (o.plan_boxes.get(limb), plan.limbs.get(limb))
                    else {
                        continue;
                    };
                    // (Nothing may be drawn on it.)
                    if let Some((centre, half)) = middle(b) {
                        around.take(&centre, &half, &transform.0);
                    }
                }
                let Some((centre, half)) = around.is() else {
                    continue;
                };
                match seen(&centre, &half, &UNMOVED, &view.view_projection, pixels) {
                    Seen::Nowhere => {}
                    Seen::Within(rect) => marked.mark(rect),
                    Seen::Unknown => {
                        unknown = true;
                        break;
                    }
                }
            }
            if unknown {
                tiles = None;
            }
        }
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
                let place = self.outline_place(&mut o, key);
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
                match seen(&centre, &half, &UNMOVED, &view.view_projection, pixels) {
                    Seen::Nowhere => {}
                    Seen::Within(rect) => marked.mark(rect),
                    Seen::Unknown => tiles = None,
                }
            }
        }
        let region = match &tiles {
            _ if o.list.is_empty() && !plan_glows => OutlineRegion::Nothing,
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
        // SAFETY: as this function's. (The plan's players first: where shapes of two
        // colours lie over each other, a gathered entity's shows over theirs.)
        unsafe {
            self.draw_planned(&mut o, pass, frame_data, view, lightmap, indices);
            self.draw_listed(&mut o, pass, frame_data, view, lightmap, indices);
        }
        // The list is of this frame's parts only.
        o.begin();
        self.outlines = o;
    }

    /// [`Self::draw_outlines`] of the players that glow among those drawn from the plan
    /// ([`super::PersistentPlayerPlan`]): the plan's own records as the instances, a run of
    /// them a draw, the limbs they are placed by and a colour for each player in the
    /// frame's data. A player that does not glow has no colour, and its parts are
    /// nowhere. The world's pass reads the limbs where they were put here.
    ///
    /// Where few of the plan's players glow, only their parts are drawn, each a draw of
    /// one instance (together an indirect draw a group of runs), in the order of the
    /// records as well: the picture is the same either way, the vertices of the players
    /// that do not glow are not run.
    unsafe fn draw_planned(
        &mut self,
        o: &mut Outlines,
        pass: &mut Pass<'_>,
        frame_data: &mut FrameData,
        view: &View,
        lightmap: TextureId,
        indices: (vk::Buffer, u64),
    ) {
        if !self.plan_glows() {
            return;
        }
        let Some(range) = self.pool.resolve(self.range).filter(|_| self.ready) else {
            return;
        };
        let vertices = (range.buffer, range.offset);
        let plan = &self.player_plan;
        // (What `o` keeps of the plan is this plan's: [`Self::outline_region`] saw to it.)
        let o_of_plan = o.plan_gen == plan.plan_gen && o.plan_first.len() == plan.players.len() + 1;
        let glowing_parts = o.plan_glowing_parts;
        let limb_words = (plan.limbs.len() * 12) as u32;
        let words = limb_words + plan.outline.len() as u32;
        let placed = write_world(frame_data, view, [1.0; 2], lightmap).and_then(|(_, matrix)| {
            let room = (frame_data.capacity() - frame_data.used()).saturating_sub(RESERVED);
            if room < u64::from(words) * 4 {
                return None;
            }
            let records = self.player_plan_buf.ensure(
                &self.gpu,
                frame_data.slot(),
                &plan.parts,
                plan.plan_gen,
            )?;
            let (limbs_at, bytes) = frame_data.alloc(words, 4)?;
            Some((matrix, records, limbs_at, bytes))
        });
        let Some((matrix, records, limbs_at, bytes)) = placed else {
            self.stats.overflowed += plan.parts.len() as u64;
            return;
        };
        let (limbs, colours) = bytes.split_at_mut(limb_words as usize * 4);
        // SAFETY: an `Affine` is twelve `f32` with nothing between them (48 bytes,
        // asserted beside the plan's buffer), and `limbs` is as many bytes as the plan's.
        unsafe {
            std::ptr::copy_nonoverlapping(
                plan.limbs.as_ptr().cast::<u8>(),
                limbs.as_mut_ptr(),
                limbs.len(),
            );
        }
        for (word, colour) in colours.as_chunks_mut::<4>().0.iter_mut().zip(&plan.outline) {
            *word = colour.to_ne_bytes();
        }
        self.plan_limbs_at = Some(limbs_at);
        let mut push = [0u8; 16];
        for (n, word) in [matrix, limbs_at, limbs_at + limb_words, 1]
            .into_iter()
            .enumerate()
        {
            push[n * 4..n * 4 + 4].copy_from_slice(&word.to_ne_bytes());
        }
        let both_sides = LAYERS.map(|p| !p.desc().cull_back);
        // Only the glowing players' parts where they are few: listed run by run, each
        // run's in the order of the records.
        let Outlines {
            plan_first,
            plan_refs,
            plan_starts,
            plan_next,
            plan_instances,
            plan_draws,
            ..
        } = o;
        let single = o_of_plan && drawn_singly(glowing_parts, plan.parts.len(), self.indirect);
        if single {
            by_run(
                &plan.outline,
                plan_first,
                plan_refs,
                plan.runs.len(),
                plan_starts,
                plan_next,
                plan_instances,
            );
        }
        let indirect = self.indirect;
        let draws = &mut self.stats.draws;
        // The draws listed for one pipeline and one buffer of vertices, drawn.
        let mut flush = |pass: &mut Pass<'_>,
                         frame_data: &mut FrameData,
                         listed: &mut Vec<[u32; 5]>,
                         pipeline: PipelineId| {
            if listed.is_empty() {
                return;
            }
            // SAFETY: as the draws below; the commands are written before they are read.
            unsafe {
                // (On the fixed texture table these pipelines draw one instance per draw,
                // which the pass does with draws it is given one by one.)
                if indirect
                    && listed.len() >= 2
                    && !pass.one_instance_per_draw(pipeline.index())
                    && let Some((at, bytes)) = frame_data.alloc_draw_commands(listed.len() as u32)
                {
                    for (command, draw) in bytes.as_chunks_mut::<20>().0.iter_mut().zip(&*listed) {
                        for (word, value) in command.as_chunks_mut::<4>().0.iter_mut().zip(draw) {
                            *word = value.to_ne_bytes();
                        }
                    }
                    pass.draw_indexed_indirect(
                        pipeline.index(),
                        &push,
                        frame_data.buffer(),
                        at,
                        listed.len() as u32,
                    );
                    *draws += 1;
                } else {
                    for draw in &*listed {
                        pass.draw_indexed_instances(
                            pipeline.index(),
                            &push,
                            draw[0],
                            draw[2],
                            draw[3] as i32,
                            draw[4],
                            draw[1],
                        );
                        *draws += 1;
                    }
                }
            }
            listed.clear();
        };
        plan_draws.clear();
        // SAFETY: the push constants are model_plan_outline.vert's and point at the limbs
        // and colours written just above; `records` holds the plan's parts, which a run
        // and every part listed of it are within; the vertices are ready (`ready`, or an
        // item's range that is), every draw reads its run's quads in pieces the shared
        // indices reach; the textures are those the world's pass draws the same parts
        // with.
        unsafe {
            pass.bind_index_buffer(indices.0, indices.1);
            pass.bind_instance_buffer(records, 0);
            let mut bound = u32::MAX;
            let mut listed_for = PipelineId::ModelPlanOutline;
            for (run, &(batch, start, len, meta, ..)) in plan.runs.iter().enumerate() {
                let layer = batch_layer(batch);
                if matches!(layer, EYES | WATER_MASK) || len == 0 {
                    continue;
                }
                let instances: &[u32] = if single {
                    &plan_instances[plan_starts[run] as usize..plan_starts[run + 1] as usize]
                } else {
                    &[]
                };
                if single && instances.is_empty() {
                    continue;
                }
                let (source, first_quad) = (batch_source(batch), batch_first_quad(batch));
                let pipeline = if both_sides.get(usize::from(layer)).copied().unwrap_or(true) {
                    PipelineId::ModelPlanOutlineFaces
                } else {
                    PipelineId::ModelPlanOutline
                };
                if source != bound || pipeline != listed_for {
                    flush(pass, frame_data, plan_draws, listed_for);
                    listed_for = pipeline;
                }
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
                const QUADS_PER_DRAW: u32 = 1 << 14;
                let mut done = 0u32;
                while done < meta.quads {
                    let piece = (meta.quads - done).min(QUADS_PER_DRAW);
                    let vertex = (first_quad + done) * 4;
                    if single {
                        plan_draws.extend(
                            instances
                                .iter()
                                .map(|&part| [piece * 6, 1, 0, vertex, part]),
                        );
                    } else {
                        plan_draws.push([piece * 6, len, 0, vertex, start]);
                    }
                    done += piece;
                }
            }
            flush(pass, frame_data, plan_draws, listed_for);
        }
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
    fn a_plans_glowing_players_are_listed_run_by_run_in_the_records_order() {
        // Three runs of a plan of four players, as its records lie: each run's in the
        // order of the players; the second player has no part in the last run.
        let runs: [&[usize]; 3] = [&[0, 1, 2, 3], &[0, 0, 1, 2, 2, 3], &[0, 2, 3]];
        let records = || {
            runs.iter()
                .enumerate()
                .flat_map(|(run, players)| players.iter().map(move |&p| (run as u32, p)))
                .zip(0u32..)
                .map(|((run, player), place)| (place, run, player))
        };
        let mut parts = vec![0u32; 4];
        for (_, _, player) in records() {
            parts[player] += 1;
        }
        assert_eq!(parts, [4, 2, 4, 3]);
        let (mut first, mut next, mut refs) = (Vec::new(), Vec::new(), Vec::new());
        // (Room that was another plan's is no part of this one's.)
        first.extend([9, 9]);
        refs.extend([[7, 7]; 20]);
        by_player(&parts, records(), &mut first, &mut next, &mut refs);
        assert_eq!(first, [0, 4, 6, 10, 13]);
        assert_eq!(refs[..4], [[0, 0], [4, 1], [5, 1], [10, 2]]);
        assert_eq!(refs[4..6], [[1, 0], [6, 1]]);
        assert_eq!(refs[6..10], [[2, 0], [7, 1], [8, 1], [11, 2]]);
        assert_eq!(refs[10..], [[3, 0], [9, 1], [12, 2]]);
        // A record of a player the counts do not know, or one more than a player's
        // count, is left out and takes no other's place.
        let more = records().chain([(13, 2, 1), (14, 2, 9)]);
        let before = refs.clone();
        by_player(&parts, more, &mut first, &mut next, &mut refs);
        assert_eq!(refs, before);

        let (mut starts, mut instances) = (Vec::new(), vec![5u32; 3]);
        let mut list = |outline: [u32; 4]| {
            by_run(
                &outline,
                &first,
                &refs,
                3,
                &mut starts,
                &mut next,
                &mut instances,
            );
            (0..3)
                .map(|run| instances[starts[run] as usize..starts[run + 1] as usize].to_vec())
                .collect::<Vec<_>>()
        };
        // The first and the third player glow: their parts only, each run's as the
        // records lie.
        assert_eq!(
            list([0xFF00_00FF, 0, 0xFFFF_0000, 0]),
            [vec![0, 2], vec![4, 5, 7, 8], vec![10, 11]]
        );
        assert_eq!(list([0, 0xFF00_0000, 0, 0]), [vec![1], vec![6], vec![]]);
        assert_eq!(list([0; 4]), [Vec::<u32>::new(), vec![], vec![]]);
        let all = list([1, 2, 3, 4]);
        assert_eq!(all.concat(), (0..13).collect::<Vec<u32>>());
    }

    #[test]
    fn few_glowing_parts_are_drawn_one_by_one() {
        // A quarter of the plan's parts at most, with indirect draws.
        assert!(drawn_singly(0, 0, true));
        assert!(drawn_singly(100, 400, true));
        assert!(!drawn_singly(101, 400, true));
        assert!(!drawn_singly(1, 3, true));
        // Without them each part is a draw: a few only, whatever the plan.
        assert!(drawn_singly(MOST_SINGLE_DRAWS, 100_000, false));
        assert!(!drawn_singly(MOST_SINGLE_DRAWS + 1, 100_000, false));
        assert!(drawn_singly(MOST_SINGLE_DRAWS, 4, false));
    }

    #[test]
    fn a_limbs_box_holds_the_boxes_of_its_parts() {
        let mut around = NO_BOX;
        assert_eq!(middle(&around), None);
        widen(&mut around, &[1.0, 2.0, 3.0], &[0.5, 0.25, 1.0]);
        assert_eq!(around, [0.5, 1.75, 2.0, 1.5, 2.25, 4.0]);
        assert_eq!(middle(&around), Some(([1.0, 2.0, 3.0], [0.5, 0.25, 1.0])));
        // A second box only widens it; one within it changes nothing.
        widen(&mut around, &[-1.0, 2.0, 5.0], &[0.5, 0.125, 0.5]);
        assert_eq!(around, [-1.5, 1.75, 2.0, 1.5, 2.25, 5.5]);
        widen(&mut around, &[0.0, 2.0, 3.0], &[0.25, 0.125, 0.5]);
        assert_eq!(around, [-1.5, 1.75, 2.0, 1.5, 2.25, 5.5]);
        let (centre, half) = middle(&around).unwrap();
        assert_eq!(centre, [0.0, 2.0, 3.75]);
        assert_eq!(half, [1.5, 0.25, 1.75]);
        // The half sides reach both corners whatever the rounding of the centre.
        let odd = [0.1f32, 0.0, 0.0, 0.7, 0.0, 0.0];
        let (c, h) = middle(&odd).unwrap();
        assert!(c[0] - h[0] <= odd[0] && c[0] + h[0] >= odd[3]);
        // A box with no depth is a box; one whose least is beyond its most is none.
        assert!(middle(&[0.0; 6]).is_some());
        assert_eq!(middle(&[0.0, 0.0, 1.0, 1.0, 1.0, 0.0]), None);
    }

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
