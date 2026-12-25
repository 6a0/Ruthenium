//! Smooth lighting: the light and the shade of each corner of a quad, blended from the
//! blocks around the face it lies on, as 26.3's `BlockModelLighter` does it
//! (`prepareQuadAmbientOcclusion`). The mesher uses it for blocks that give off no light
//! and whose model has ambient occlusion, when Smooth Lighting is on.
//!
//! A corner's values are the mean of four places: the face's own (the block in front of
//! it, for a face on the block's boundary), the two beside it that meet at the corner, and
//! the one diagonally between those. A quad that covers only part of the face weighs the
//! four corners' values by where its own corners lie.
//!
//! Three rules are ours. Two because the game's make neighbouring faces disagree about the
//! corner they share: what a place without light counts as at a corner ([`blend`]), and
//! where a face inside its block takes its light from ([`FaceLight`]). The third is which way
//! a face is cut into triangles ([`Lit::cuts_across`]), as the game's one way for all leaves
//! streaks.

use super::mesher::STEPS;

/// What the lighter reads of the block at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Cell {
    /// Block and sky light there, 0 to 15, as `LightCoordsUtil.getLightCoords` gives them
    /// for the state there: both 15 for a state drawn at full light, else the block light
    /// not below what the state gives off.
    pub block: u8,
    pub sky: u8,
    pub flags: u8,
}

impl Cell {
    /// `getShadeBrightness` is 0.2 (else 1): a block with a full collision shape, and a
    /// few by their class.
    pub const DARK: u8 = 1;
    /// `isLightPermeable`: not solid to the eye, or it takes no light away.
    pub const PERMEABLE: u8 = 2;
    /// `isSolidRender`.
    pub const SOLID: u8 = 4;

    fn shade(self) -> f32 {
        if self.flags & Cell::DARK != 0 {
            0.2
        } else {
            1.0
        }
    }
}

/// The four directions beside a face, by the direction it looks in
/// (`BlockModelLighter.java:283-560`, each entry's first argument).
const SIDES: [[usize; 4]; 6] = [
    [4, 5, 2, 3],
    [5, 4, 2, 3],
    [1, 0, 5, 4],
    [4, 5, 0, 1],
    [1, 0, 2, 3],
    [0, 1, 2, 3],
];

/// Which vertex takes each of the four blends, by direction (`BlockModelLighter.java:586-591`).
const VERTEX: [[usize; 4]; 6] = [
    [0, 1, 2, 3],
    [2, 3, 0, 1],
    [3, 0, 1, 2],
    [0, 1, 2, 3],
    [3, 0, 1, 2],
    [1, 2, 3, 0],
];

/// For a quad over part of a face: by direction and blend slot, the four weights of the
/// blends as pairs of sizes to multiply (`BlockModelLighter.java:283-560`). A size is one
/// of the quad's bounds (0 to 5: least y, greatest y, least z, greatest z, least x,
/// greatest x) or one minus it (6 to 11).
const WEIGHTS: [[[usize; 8]; 4]; 6] = [
    // down
    [
        [10, 3, 10, 9, 4, 9, 4, 3],
        [10, 2, 10, 8, 4, 8, 4, 2],
        [11, 2, 11, 8, 5, 8, 5, 2],
        [11, 3, 11, 9, 5, 9, 5, 3],
    ],
    // up
    [
        [5, 3, 5, 9, 11, 9, 11, 3],
        [5, 2, 5, 8, 11, 8, 11, 2],
        [4, 2, 4, 8, 10, 8, 10, 2],
        [4, 3, 4, 9, 10, 9, 10, 3],
    ],
    // north
    [
        [1, 10, 1, 4, 7, 4, 7, 10],
        [1, 11, 1, 5, 7, 5, 7, 11],
        [0, 11, 0, 5, 6, 5, 6, 11],
        [0, 10, 0, 4, 6, 4, 6, 10],
    ],
    // south
    [
        [1, 10, 7, 10, 7, 4, 1, 4],
        [0, 10, 6, 10, 6, 4, 0, 4],
        [0, 11, 6, 11, 6, 5, 0, 5],
        [1, 11, 7, 11, 7, 5, 1, 5],
    ],
    // west
    [
        [1, 3, 1, 9, 7, 9, 7, 3],
        [1, 2, 1, 8, 7, 8, 7, 2],
        [0, 2, 0, 8, 6, 8, 6, 2],
        [0, 3, 0, 9, 6, 9, 6, 3],
    ],
    // east
    [
        [6, 3, 6, 9, 0, 9, 0, 3],
        [6, 2, 6, 8, 0, 8, 0, 2],
        [7, 2, 7, 8, 1, 8, 1, 2],
        [7, 3, 7, 9, 1, 9, 1, 3],
    ],
];

/// Where a quad lies in its block (`prepareQuadShape`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Face {
    min: [f32; 3],
    max: [f32; 3],
    /// It does not cover the whole face.
    pub partial: bool,
    /// It lies flat across its direction, on the block's boundary on that side or
    /// anywhere in a block whose collision shape is the full block: it is lit from the
    /// block in front.
    pub cubic: bool,
    /// How far out in its block it lies: 0 on the side it looks away from, 1 on the side
    /// it looks to.
    out: f32,
}

impl Face {
    pub fn of(positions: &[[f32; 3]; 4], direction: usize, collision_full: bool) -> Face {
        let (mut min, mut max) = ([32.0_f32; 3], [-32.0_f32; 3]);
        for p in positions {
            for a in 0..3 {
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
            }
        }
        let axis = [1, 1, 2, 2, 0, 0][direction];
        let partial = (0..3)
            .filter(|a| *a != axis)
            .any(|a| min[a] >= 1.0e-4 || max[a] <= 0.9999);
        let outside = if direction & 1 == 1 {
            max[axis] > 0.9999
        } else {
            min[axis] < 1.0e-4
        };
        let along = (min[axis] + max[axis]) * 0.5;
        Face {
            min,
            max,
            partial,
            cubic: min[axis] == max[axis] && (outside || collision_full),
            out: if direction & 1 == 1 {
                along
            } else {
                1.0 - along
            }
            .clamp(0.0, 1.0),
        }
    }

    fn sizes(&self) -> [f32; 12] {
        let s = [
            self.min[1],
            self.max[1],
            self.min[2],
            self.max[2],
            self.min[0],
            self.max[0],
        ];
        std::array::from_fn(|i| if i < 6 { s[i] } else { 1.0 - s[i - 6] })
    }
}

/// What a quad's four vertices get.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Lit {
    /// The grey each vertex's colour starts as, the direction's shade included.
    pub grey: [u8; 4],
    /// Block and sky light in sixteenths of a level, 0 to 240.
    pub light: [[u8; 2]; 4],
}

impl Lit {
    /// Whether the quad is better cut into its two triangles from its second corner to its
    /// fourth than from its first to its third, as quads are drawn.
    ///
    /// What the corners get is blended over each triangle by itself. A corner unlike the
    /// other three, on the cut, spreads along it, and around a dark or bright place that is
    /// a streak from block to block: the game cuts every face the same way. So the cut goes
    /// between the two corners across from each other that are the most alike, and between
    /// the brighter two where both pairs are as alike.
    #[inline]
    pub(crate) fn cuts_across(&self) -> bool {
        if self.grey == [self.grey[0]; 4] && self.light == [self.light[0]; 4] {
            return false;
        }
        // About what the light map makes of it by day (`super::lightmap`).
        let level = |sixteenths: u8| {
            let l = f32::from(sixteenths) / 240.0;
            l / (4.0 - 3.0 * l)
        };
        let seen: [f32; 4] = std::array::from_fn(|i| {
            let [block, sky] = self.light[i].map(level);
            f32::from(self.grey[i]) * (sky + 1.4 * block).min(1.0)
        });
        // Less than half a step of 255 is no difference.
        const SAME: f32 = 0.5;
        let along = (seen[0] - seen[2]).abs();
        let across = (seen[1] - seen[3]).abs();
        if (along - across).abs() > SAME {
            across < along
        } else {
            seen[1] + seen[3] > seen[0] + seen[2] + SAME
        }
    }
}

/// Whether one of the places at a corner is lit over 2.
fn any_lit(places: [Cell; 4]) -> bool {
    places.iter().any(|c| c.sky > 2 || c.block > 2)
}

/// The mean of the light of the four places at a corner, in sixteenths. Where one of them
/// is lit over 2, a dark place (the inside of a block, mostly) counts as the dimmest lit
/// one, and one without sky light takes the least sky light there is.
///
/// Not the game's rule: `LightCoordsUtil.smoothBlend` has the dark place count as the
/// centre, which is another place for each of the faces that meet at the corner. Where a
/// server sends light that jumps between neighbours (Hypixel's lobbies: 15 beside 6), the
/// faces beside a solid block then get hard edges. Here the four places count alike, so
/// all the faces at a corner give it the same light.
fn blend(around: [Cell; 3], centre: Cell) -> [u8; 2] {
    let places = [around[0], around[1], around[2], centre];
    let lit = any_lit(places);
    let least = |of: fn(&Cell) -> u8, counts: fn(&Cell) -> bool| {
        places.iter().filter(|c| counts(c)).map(of).min()
    };
    let least_block = least(|c| c.block, |c| c.block > 0 || c.sky > 0).unwrap_or(0);
    let least_sky = least(|c| c.sky, |c| c.sky > 0).unwrap_or(0);
    let (mut block, mut sky) = (0, 0);
    for c in places {
        let (mut b, mut s) = (c.block, c.sky);
        if lit && s == 0 {
            if b == 0 {
                b = least_block;
            }
            s = least_sky;
        }
        block += u32::from(b);
        sky += u32::from(s);
    }
    [(block * 4) as u8, (sky * 4) as u8]
}

/// A quad's own light raises both lights of a vertex, counted in whole levels
/// (`LightCoordsUtil.lightCoordsWithEmission`): the fractions of a blend are lost.
pub(crate) fn with_emission(light: [u8; 2], emission: u8) -> [u8; 2] {
    if emission == 0 {
        return light;
    }
    light.map(|l| (l >> 4).max(emission) << 4)
}

/// The three places beside the one at `base` that meet at each corner of a face looking in
/// `direction`, in the order of the four blends: a side of the second pair of [`SIDES`], one
/// of the first, and the diagonal between them.
#[inline(always)]
fn corners_around(
    direction: usize,
    base: [i32; 3],
    cell: &mut impl FnMut([i32; 3]) -> Cell,
    is_permeable: &mut impl FnMut([i32; 3]) -> bool,
) -> [[Cell; 3]; 4] {
    let add = |a: [i32; 3], b: [i32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let steps = SIDES[direction].map(|d| STEPS[d]);
    let sides = steps.map(|s| cell(add(base, s)));
    // What is in front of each side decides whether the diagonals are looked at.
    let open = steps.map(|s| is_permeable(add(add(base, s), STEPS[direction])));
    let mut diagonal = |i: usize, j: usize| {
        if open[i] || open[j] {
            cell(add(add(base, steps[i]), steps[j]))
        } else {
            // The first side's, for the second side's corners too.
            sides[0]
        }
    };
    [
        [sides[3], sides[0], diagonal(0, 3)],
        [sides[2], sides[0], diagonal(0, 2)],
        [sides[2], sides[1], diagonal(1, 2)],
        [sides[3], sides[1], diagonal(1, 3)],
    ]
}

/// Pre-weighted four-corner smooth AO and light values for a face of a block, reusable
/// across consecutive quads sharing `(face.cubic, direction)` on the same block.
///
/// A face inside its block (the top of a snow layer or a slab) lies between two levels of
/// places: its own block's and that of the block in front. Its light goes from the one's to
/// the other's with how far out it lies ([`FaceLight::light_at`]). Not the game's rule: there
/// the centre is the block in front and the other three places are the own block's
/// neighbours, so the faces that meet at a corner each mix the two levels another way. Where
/// the light of the levels is not alike (along the edge of a shadow, in the light Hypixel's
/// lobbies send), single blocks of a snow cover then stand out with hard edges. The shade is
/// the game's, from the own block's level.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FaceLight {
    shades: [f32; 4],
    /// At the level of the block in front for a cubic face, of the own block for others.
    lights: [[u8; 2]; 4],
    /// For a face inside its block, at the level of the block in front.
    front: Option<[[u8; 2]; 4]>,
}

impl FaceLight {
    /// Computes the four-corner smooth lighting for `(cubic, direction)` using `cell` for
    /// light+AO neighbours and state-only `is_permeable` for the four diagonal-gate probes
    /// (avoiding light reads on those probes and skipping `own` on cubic faces).
    #[inline]
    pub(crate) fn compute(
        cubic: bool,
        direction: usize,
        cell: impl FnMut([i32; 3]) -> Cell,
        is_permeable: impl FnMut([i32; 3]) -> bool,
    ) -> FaceLight {
        FaceLight::compute_with(cubic, direction, cell, is_permeable, blend, true)
    }

    /// [`FaceLight::compute`] with the rule that blends a corner's light, and whether a
    /// face inside its block is lit from two levels: the tests put the game's rules there to
    /// compare the rest with it.
    #[inline]
    fn compute_with(
        cubic: bool,
        direction: usize,
        mut cell: impl FnMut([i32; 3]) -> Cell,
        mut is_permeable: impl FnMut([i32; 3]) -> bool,
        blend: impl Fn([Cell; 3], Cell) -> [u8; 2],
        two_levels: bool,
    ) -> FaceLight {
        let ahead = STEPS[direction];
        let shades = |corners: &[[Cell; 3]; 4], centre: Cell| {
            corners.map(|[a, b, c]| (a.shade() + b.shade() + c.shade() + centre.shade()) * 0.25)
        };
        let front = cell(ahead);
        if cubic {
            let corners = corners_around(direction, ahead, &mut cell, &mut is_permeable);
            return FaceLight {
                shades: shades(&corners, front),
                lights: corners.map(|c| blend(c, front)),
                front: None,
            };
        }
        let own = cell([0; 3]);
        let corners = corners_around(direction, [0; 3], &mut cell, &mut is_permeable);
        let shades = shades(&corners, own);
        if !two_levels {
            let centre = if front.flags & Cell::SOLID == 0 {
                front
            } else {
                own
            };
            return FaceLight {
                shades,
                lights: corners.map(|c| blend(c, centre)),
                front: None,
            };
        }
        let mut lights = corners.map(|c| blend(c, own));
        let further = corners_around(direction, ahead, &mut cell, &mut is_permeable);
        let mut fronts = further.map(|c| blend(c, front));
        for k in 0..4 {
            // A level without light at a corner says nothing of it. What a solid block holds
            // is no light: the game does not look there for a centre either.
            let lit = |c: [Cell; 3], centre: Cell| {
                any_lit([c[0], c[1], c[2], centre].map(|p| {
                    if p.flags & Cell::SOLID == 0 {
                        p
                    } else {
                        Cell::default()
                    }
                }))
            };
            match (lit(corners[k], own), lit(further[k], front)) {
                (true, false) => fronts[k] = lights[k],
                (false, true) => lights[k] = fronts[k],
                _ => {}
            }
        }
        FaceLight {
            shades,
            lights,
            front: Some(fronts),
        }
    }

    /// The light of each blend for a face that lies `out` in its block ([`Face::out`]).
    #[inline]
    fn light_at(&self, out: f32) -> [[f32; 2]; 4] {
        let near = self.lights.map(|l| l.map(f32::from));
        let Some(front) = self.front else {
            return near;
        };
        std::array::from_fn(|k| {
            std::array::from_fn(|c| near[k][c] + (f32::from(front[k][c]) - near[k][c]) * out)
        })
    }

    /// Fast path for cubic faces of the whole block (`face.cubic && !face.partial`): skips
    /// partial-weight evaluation and avoids constructing a [`Face`] from vertex positions.
    #[inline]
    pub(crate) fn apply_full(&self, direction: usize, shade: f32) -> Lit {
        debug_assert!(self.front.is_none(), "a face inside its block has a depth");
        let mut out = Lit::default();
        let verts = VERTEX[direction];
        for slot in 0..4 {
            let v = verts[slot];
            let g = ((self.shades[slot] * 255.0).floor() as i32 & 0xFF) as f32;
            out.grey[v] = ((g * shade) as i32).clamp(0, 255) as u8;
            out.light[v] = self.lights[slot];
        }
        out
    }

    /// Evaluates this face's corner lighting onto `face` with directional `shade`.
    #[inline]
    pub(crate) fn apply(&self, face: &Face, direction: usize, shade: f32) -> Lit {
        let mut out = Lit::default();
        let grey = |level: f32| ((level * 255.0).floor() as i32 & 0xFF) as f32;
        let scaled = |g: f32| ((g * shade) as i32).clamp(0, 255) as u8;
        let lights = self.light_at(face.out);
        if face.partial {
            let sizes = face.sizes();
            for (slot, pairs) in WEIGHTS[direction].iter().enumerate() {
                let w: [f32; 4] =
                    std::array::from_fn(|k| sizes[pairs[2 * k]] * sizes[pairs[2 * k + 1]]);
                let level = self.shades[0] * w[0]
                    + self.shades[1] * w[1]
                    + self.shades[2] * w[2]
                    + self.shades[3] * w[3];
                let channel = |c: usize| {
                    let l = |k: usize| lights[k][c];
                    (l(0) * w[0] + l(1) * w[1] + l(2) * w[2] + l(3) * w[3]) as i32 as u8
                };
                let v = VERTEX[direction][slot];
                out.grey[v] = scaled(grey(level.clamp(0.0, 1.0)));
                out.light[v] = [channel(0), channel(1)];
            }
        } else {
            for slot in 0..4 {
                let v = VERTEX[direction][slot];
                out.grey[v] = scaled(grey(self.shades[slot]));
                out.light[v] = lights[slot].map(|l| l.round() as u8);
            }
        }
        out
    }
}

/// Lights a quad of the block at the origin that looks in `direction`. `cell` gives the
/// block at a place relative to it, and `shade` is what the dimension's cardinal light
/// leaves of a face looking the quad's way.
pub(crate) fn smooth(
    face: &Face,
    direction: usize,
    shade: f32,
    cell: impl FnMut([i32; 3]) -> Cell,
) -> Lit {
    let cell = std::cell::RefCell::new(cell);
    FaceLight::compute(
        face.cubic,
        direction,
        |o| (cell.borrow_mut())(o),
        |o| (cell.borrow_mut())(o).flags & Cell::PERMEABLE != 0,
    )
    .apply(face, direction, shade)
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("smooth_golden.rs");

    /// The generator the golden values' program draws its cases from.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32 % n
        }
    }

    const SHADES: [[f32; 6]; 2] = [
        [0.5, 1.0, 0.8, 0.8, 0.6, 0.6],
        [0.9, 0.9, 0.8, 0.8, 0.6, 0.6],
    ];

    /// The game's own rule for a corner's light (`LightCoordsUtil.smoothBlend`), which
    /// [`blend`] departs from: where the centre is lit over 2, a dark place counts as the
    /// centre, and one without sky light takes the centre's.
    fn game_blend(around: [Cell; 3], centre: Cell) -> [u8; 2] {
        let lit = centre.sky > 2 || centre.block > 2;
        let (mut block, mut sky) = (u32::from(centre.block), u32::from(centre.sky));
        for c in around {
            let (mut b, mut s) = (c.block, c.sky);
            if lit && s == 0 {
                if b == 0 {
                    b = centre.block;
                }
                s = centre.sky;
            }
            block += u32::from(b);
            sky += u32::from(s);
        }
        [(block * 4) as u8, (sky * 4) as u8]
    }

    /// One made-up case: blocks and light in the 5 x 5 x 5 around a block, and a quad of
    /// it; what the vertices get.
    fn case(rng: &mut Rng) -> [u8; 12] {
        let kinds_n = PALETTE.len() as u32;
        let mut kinds = [0usize; 125];
        for k in &mut kinds {
            let r = rng.below(100);
            *k = match r {
                0..45 => 0,
                45..70 => 1,
                _ => 2 + rng.below(kinds_n - 2) as usize,
            };
        }
        let mut light = [(0u8, 0u8); 125];
        for l in &mut light {
            let r = rng.below(4);
            let block = if r == 0 { 0 } else { rng.below(16) as u8 };
            let sky = if r < 2 { 0 } else { rng.below(16) as u8 };
            *l = (block, sky);
        }
        kinds[62] = 1 + rng.below(kinds_n - 1) as usize;
        let direction = rng.below(6) as usize;
        let nether = rng.below(4) == 0;
        let shade_direction = if rng.below(5) == 0 {
            rng.below(6) as usize
        } else {
            direction
        };
        let emission = if rng.below(6) == 0 {
            rng.below(16) as u8
        } else {
            0
        };
        let shape = rng.below(7);
        let axis = [1, 1, 2, 2, 0, 0][direction];
        let ua = if axis == 0 { 1 } else { 0 };
        let va = if axis == 2 { 1 } else { 2 };
        let mut p = [[0.0_f32; 3]; 4];
        if shape == 5 {
            for corner in &mut p {
                for c in corner {
                    *c = rng.below(33) as f32 / 16.0 - 0.5;
                }
            }
        } else {
            let (mut u, mut v) = ([0.0_f32, 1.0], [0.0_f32, 1.0]);
            let outer = (direction & 1) as f32;
            let mut depth = outer;
            let mut rect = |rng: &mut Rng, n: u32, by: f32, less: f32| {
                u = [
                    rng.below(n) as f32 / by - less,
                    rng.below(n) as f32 / by - less,
                ];
                v = [
                    rng.below(n) as f32 / by - less,
                    rng.below(n) as f32 / by - less,
                ];
            };
            match shape {
                1 => depth = rng.below(17) as f32 / 16.0,
                2 => rect(rng, 17, 16.0, 0.0),
                3 => {
                    rect(rng, 1001, 1000.0, 0.0);
                    depth = rng.below(1001) as f32 / 1000.0;
                }
                4 => {
                    depth = 1.0 - outer;
                    if rng.below(2) == 0 {
                        rect(rng, 17, 16.0, 0.0);
                    }
                }
                6 => {
                    rect(rng, 49, 16.0, 1.0);
                    depth = rng.below(49) as f32 / 16.0 - 1.0;
                }
                _ => {}
            }
            let corners = [(u[0], v[0]), (u[0], v[1]), (u[1], v[1]), (u[1], v[0])];
            for (corner, (cu, cv)) in p.iter_mut().zip(corners) {
                corner[axis] = depth;
                corner[ua] = cu;
                corner[va] = cv;
            }
        }
        let face = Face::of(&p, direction, PALETTE[kinds[62]].0 & 16 != 0);
        let cell = |o: [i32; 3]| {
            assert!(o.iter().all(|c| c.abs() <= 2), "read at {o:?}");
            let i = (o[0] + 2 + 5 * (o[1] + 2) + 25 * (o[2] + 2)) as usize;
            let (flags, emits) = PALETTE[kinds[i]];
            let (block, sky) = light[i];
            if flags & 8 != 0 {
                Cell {
                    block: 15,
                    sky: 15,
                    flags: flags & 7,
                }
            } else {
                Cell {
                    block: block.max(emits),
                    sky,
                    flags: flags & 7,
                }
            }
        };
        let lit = FaceLight::compute_with(
            face.cubic,
            direction,
            cell,
            |o| cell(o).flags & Cell::PERMEABLE != 0,
            game_blend,
            false,
        )
        .apply(
            &face,
            direction,
            SHADES[usize::from(nether)][shade_direction],
        );
        let mut out = [0; 12];
        for v in 0..4 {
            let l = with_emission(lit.light[v], emission);
            out[3 * v..3 * v + 3].copy_from_slice(&[lit.grey[v], l[0], l[1]]);
        }
        out
    }

    /// With the game's rules for a corner's light in place of ours: the places read, the
    /// shade, the weights and the vertices.
    #[test]
    fn corners_are_lit_as_the_game_lights_them() {
        let mut rng = Rng(0x5275_7468_656e_6975);
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut wrong = Vec::new();
        for c in 0..CASES {
            let got = case(&mut rng);
            if let Some(want) = FIRST.get(c) {
                assert_eq!(got, *want, "case {c}");
            }
            for b in got {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
            if c % BATCH == BATCH - 1 {
                if hash != HASHES[c / BATCH] {
                    wrong.push(c / BATCH);
                }
                hash = 0xcbf2_9ce4_8422_2325;
            }
        }
        assert!(
            wrong.is_empty(),
            "{} batches differ, the first {}",
            wrong.len(),
            wrong[0]
        );
    }

    #[test]
    fn open_air_is_full_brightness_and_a_wall_beside_darkens_two_corners() {
        // The top of a block in the open: every place around is lit 15 by the sky.
        let open = |o: [i32; 3]| Cell {
            block: 0,
            sky: if o[1] >= 1 { 15 } else { 0 },
            flags: if o[1] >= 1 {
                Cell::PERMEABLE
            } else {
                Cell::DARK | Cell::SOLID
            },
        };
        let top = [
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0],
        ];
        let face = Face::of(&top, 1, true);
        assert!(face.cubic && !face.partial);
        let lit = smooth(&face, 1, 1.0, open);
        assert_eq!(lit.grey, [255; 4]);
        assert_eq!(lit.light, [[0, 240]; 4]);
        // A wall along the east: the two eastern corners lose light and brightness.
        let walled = |o: [i32; 3]| if o[0] >= 1 { open([0, 0, 0]) } else { open(o) };
        let lit = smooth(&face, 1, 1.0, walled);
        // Vertices 0 and 1 are the western ones (x 0).
        assert_eq!([lit.grey[0], lit.grey[1]], [255; 2]);
        assert!(lit.grey[2] < 255 && lit.grey[3] < 255);
        assert_eq!(lit.light[0], [0, 240]);
        // The dark places count as the lit ones beside them: no light is lost.
        assert_eq!(lit.light[2], [0, 240]);
    }

    #[test]
    fn a_quad_is_cut_between_the_corners_most_alike() {
        let sky = |s: [u8; 4]| Lit {
            grey: [255; 4],
            light: s.map(|s| [0, s]),
        };
        for odd in 0..4 {
            // One corner darker or brighter than the rest is left to one triangle.
            for (rest, one) in [(240, 100), (100, 240)] {
                let mut s = [rest; 4];
                s[odd] = one;
                assert_eq!(sky(s).cuts_across(), odd % 2 == 0, "{s:?}");
                // The same by the shade of blocks around.
                let shaded = Lit {
                    grey: s,
                    light: [[0, 240]; 4],
                };
                assert_eq!(shaded.cuts_across(), odd % 2 == 0, "{s:?}");
            }
        }
        // Two and two across from each other: between the brighter ones.
        assert!(sky([100, 240, 100, 240]).cuts_across());
        assert!(!sky([240, 100, 240, 100]).cuts_across());
        // One light, or one that changes evenly, is the same picture either way.
        assert!(!sky([240; 4]).cuts_across());
        assert!(!sky([100, 100, 240, 240]).cuts_across());
        assert!(!sky([100, 240, 240, 100]).cuts_across());
        // Block light counts as sky light does.
        let lamp = |b: [u8; 4]| Lit {
            grey: [255; 4],
            light: b.map(|b| [b, 0]),
        };
        assert!(lamp([160, 40, 40, 40]).cuts_across());
        assert!(!lamp([40, 160, 40, 40]).cuts_across());
    }

    /// The light the faces of a floor give the corners they share: for each corner, what
    /// each open square around it says. `at` is the light over a square, none for a log
    /// standing there.
    fn floor_corners(
        at: impl Fn(i32, i32) -> Option<(u8, u8)>,
        blend: fn([Cell; 3], Cell) -> [u8; 2],
    ) -> Vec<Vec<[u8; 2]>> {
        const SIZE: i32 = 8;
        let mut corners = vec![Vec::new(); ((SIZE + 1) * (SIZE + 1)) as usize];
        for x in 0..SIZE {
            for z in 0..SIZE {
                if at(x, z).is_none() {
                    continue;
                }
                let cell = |o: [i32; 3]| {
                    let open = |(block, sky)| Cell {
                        block,
                        sky,
                        flags: Cell::PERMEABLE,
                    };
                    let solid = Cell {
                        block: 0,
                        sky: 0,
                        flags: Cell::DARK | Cell::SOLID,
                    };
                    match o[1] {
                        ..=0 => solid,
                        1 => at(x + o[0], z + o[2]).map_or(solid, open),
                        _ => open((0, 15)),
                    }
                };
                let light = FaceLight::compute_with(
                    true,
                    1,
                    cell,
                    |o| cell(o).flags & Cell::PERMEABLE != 0,
                    blend,
                    true,
                )
                .apply_full(1, 1.0)
                .light;
                for (l, (dx, dz)) in light.iter().zip([(0, 0), (0, 1), (1, 1), (1, 0)]) {
                    corners[((x + dx) + (z + dz) * (SIZE + 1)) as usize].push(*l);
                }
            }
        }
        corners
    }

    fn agree(corners: &[Vec<[u8; 2]>]) -> bool {
        corners.iter().all(|c| c.windows(2).all(|p| p[0] == p[1]))
    }

    /// The light a server sends can jump between neighbours: the squares around a tree in
    /// Hypixel's SkyWars lobby are lit 6 or so beside one lit 15, and the game's rule
    /// draws that one as a bright square with hard edges.
    #[test]
    fn faces_that_meet_at_a_corner_give_it_the_same_light() {
        let lobby = |x: i32, z: i32| match (x, z) {
            (3, 4) | (4, 3) | (2, 4) | (3, 5) => None,
            (3, 3) | (1, 3) => Some((0, 15)),
            _ => Some((0, 6)),
        };
        assert!(!agree(&floor_corners(lobby, game_blend)));
        assert!(agree(&floor_corners(lobby, blend)));
        let mut rng = Rng(0x534e_4f57);
        for _ in 0..500 {
            let places: Vec<Option<(u8, u8)>> = (0..100)
                .map(|_| match rng.below(4) {
                    0 => None,
                    1 => Some((rng.below(16) as u8, 0)),
                    _ => Some((rng.below(16) as u8, rng.below(16) as u8)),
                })
                .collect();
            let at = |x: i32, z: i32| places[((x + 1) + (z + 1) * 10) as usize];
            assert!(agree(&floor_corners(at, blend)), "{places:?}");
        }
    }

    /// The top of a snow layer `height` high at `at` in a cover of them, for a level of sky
    /// light at the snow and one above it.
    fn snow_top(
        height: f32,
        at: [i32; 2],
        sky: &impl Fn(i32, i32, i32) -> u8,
        two_levels: bool,
    ) -> Lit {
        let cell = |o: [i32; 3]| Cell {
            block: 0,
            sky: if o[1] < 0 {
                0
            } else {
                sky(at[0] + o[0], o[1], at[1] + o[2])
            },
            flags: if o[1] < 0 {
                Cell::DARK | Cell::SOLID
            } else {
                Cell::PERMEABLE
            },
        };
        let top = [
            [0.0, height, 0.0],
            [0.0, height, 1.0],
            [1.0, height, 1.0],
            [1.0, height, 0.0],
        ];
        let face = Face::of(&top, 1, false);
        FaceLight::compute_with(
            face.cubic,
            1,
            cell,
            |o| cell(o).flags & Cell::PERMEABLE != 0,
            blend,
            two_levels,
        )
        .apply(&face, 1, 1.0)
    }

    /// Hypixel's main lobby: along the edge of a shadow the light at the snow and the light
    /// above it end on different blocks, and the game's rule draws those blocks as darker
    /// and brighter tiles.
    #[test]
    fn a_snow_cover_has_no_edges_where_the_light_above_it_differs() {
        // Lit 15 to one side of a diagonal, 6 to the other; one block further on above.
        let shadow = |x: i32, y: i32, z: i32| if x + y > z { 15 } else { 6 };
        let agree = |height: f32, two_levels: bool| {
            (-4..4).all(|x| {
                (-4..4).all(|z| {
                    let here = snow_top(height, [x, z], &shadow, two_levels).light;
                    let east = snow_top(height, [x + 1, z], &shadow, two_levels).light;
                    let south = snow_top(height, [x, z + 1], &shadow, two_levels).light;
                    // Corners: 0 north-west, 1 south-west, 2 south-east, 3 north-east.
                    here[3] == east[0]
                        && here[2] == east[1]
                        && here[1] == south[0]
                        && here[2] == south[3]
                })
            })
        };
        for layers in 1..8 {
            let height = layers as f32 / 8.0;
            assert!(!agree(height, false), "{layers} layers");
            assert!(agree(height, true), "{layers} layers");
        }
    }

    #[test]
    fn a_face_inside_its_block_is_lit_between_the_two_levels() {
        let sky = |_: i32, y: i32, _: i32| if y == 0 { 5 } else { 13 };
        let top = |height| snow_top(height, [0, 0], &sky, true).light;
        assert_eq!(top(0.0), [[0, 80]; 4]);
        assert_eq!(top(0.5), [[0, 144]; 4]);
        assert_eq!(top(0.875), [[0, 192]; 4]);
        // On the block's side it is the block in front's, as a full block's top is.
        assert_eq!(top(1.0), [[0, 208]; 4]);
        // A level without light (a slab under a ceiling, a stair in a wall) takes none away.
        let under = |_: i32, y: i32, _: i32| if y == 0 { 5 } else { 0 };
        assert_eq!(snow_top(0.5, [0, 0], &under, true).light, [[0, 80]; 4]);
        let sunk = |_: i32, y: i32, _: i32| if y == 0 { 0 } else { 13 };
        assert_eq!(snow_top(0.5, [0, 0], &sunk, true).light, [[0, 208]; 4]);
        // The same for the faces that look down, from the other end of the block.
        let cell = |o: [i32; 3]| Cell {
            block: 0,
            sky: if o[1] == 0 { 5 } else { 13 },
            flags: Cell::PERMEABLE,
        };
        let bottom = [
            [0.0, 0.25, 0.0],
            [1.0, 0.25, 0.0],
            [1.0, 0.25, 1.0],
            [0.0, 0.25, 1.0],
        ];
        let face = Face::of(&bottom, 0, false);
        assert_eq!(smooth(&face, 0, 1.0, cell).light, [[0, 176]; 4]);
    }

    #[test]
    fn a_dark_place_counts_as_the_dimmest_lit_one() {
        let c = |block, sky| Cell {
            block,
            sky,
            flags: 0,
        };
        let dark = c(0, 0);
        assert_eq!(blend([dark, c(0, 6), c(0, 15)], c(0, 6)), [0, 4 * 33]);
        assert_eq!(blend([dark, dark, dark], c(0, 15)), [0, 240]);
        // A lamp is lit without sky light: it keeps its own and takes the least there is.
        assert_eq!(blend([c(15, 0), dark, c(4, 9)], c(2, 12)), [92, 4 * 39]);
        // Nothing lit over 2: the dark stays dark.
        assert_eq!(blend([dark, dark, c(0, 1)], c(0, 2)), [0, 12]);
    }

    #[test]
    fn a_quads_own_light_rounds_a_blend_down_to_whole_levels() {
        assert_eq!(with_emission([100, 37], 0), [100, 37]);
        assert_eq!(with_emission([100, 37], 3), [96, 48]);
        assert_eq!(with_emission([240, 0], 15), [240, 240]);
    }
}
