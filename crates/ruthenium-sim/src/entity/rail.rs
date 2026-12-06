//! Where a minecart is drawn on its rails (`OldMinecartBehavior.getPos`, `getPosOffs`), as
//! `AbstractMinecartRenderer` asks while the server moves minecarts the old way: the place on
//! the rail under the minecart, and the places a little ahead and behind along it, which
//! turn the model with the track.

use ruthenium_data::v26_3::blocks::BlockState;
use ruthenium_data::v26_3::registries::Block;
use ruthenium_javamath::mth;

/// `RailShape`, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RailShape {
    NorthSouth,
    EastWest,
    AscendingEast,
    AscendingWest,
    AscendingNorth,
    AscendingSouth,
    SouthEast,
    SouthWest,
    NorthWest,
    NorthEast,
}

impl RailShape {
    pub const ALL: [RailShape; 10] = [
        RailShape::NorthSouth,
        RailShape::EastWest,
        RailShape::AscendingEast,
        RailShape::AscendingWest,
        RailShape::AscendingNorth,
        RailShape::AscendingSouth,
        RailShape::SouthEast,
        RailShape::SouthWest,
        RailShape::NorthWest,
        RailShape::NorthEast,
    ];

    /// The shape of a rail's state (`BaseRailBlock.isRail`: the four rail blocks of
    /// `#minecraft:rails`), or none for any other block.
    pub fn of_state(state: u32) -> Option<RailShape> {
        let state = BlockState::from_id(state)?;
        if !matches!(
            state.block(),
            Block::Rail | Block::PoweredRail | Block::DetectorRail | Block::ActivatorRail
        ) {
            return None;
        }
        let name = state.value("shape")?;
        RailShape::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The shape's name, as its property writes it.
    pub fn name(self) -> &'static str {
        match self {
            RailShape::NorthSouth => "north_south",
            RailShape::EastWest => "east_west",
            RailShape::AscendingEast => "ascending_east",
            RailShape::AscendingWest => "ascending_west",
            RailShape::AscendingNorth => "ascending_north",
            RailShape::AscendingSouth => "ascending_south",
            RailShape::SouthEast => "south_east",
            RailShape::SouthWest => "south_west",
            RailShape::NorthWest => "north_west",
            RailShape::NorthEast => "north_east",
        }
    }

    /// `RailShape.isSlope`.
    pub fn is_slope(self) -> bool {
        matches!(
            self,
            RailShape::AscendingEast
                | RailShape::AscendingWest
                | RailShape::AscendingNorth
                | RailShape::AscendingSouth
        )
    }

    /// `AbstractMinecart.exits`: the two neighbours the rail joins, the higher end of a
    /// slope a block up.
    pub fn exits(self) -> ([i32; 3], [i32; 3]) {
        const WEST: [i32; 3] = [-1, 0, 0];
        const EAST: [i32; 3] = [1, 0, 0];
        const NORTH: [i32; 3] = [0, 0, -1];
        const SOUTH: [i32; 3] = [0, 0, 1];
        let below = |[x, y, z]: [i32; 3]| [x, y - 1, z];
        match self {
            RailShape::NorthSouth => (NORTH, SOUTH),
            RailShape::EastWest => (WEST, EAST),
            RailShape::AscendingEast => (below(WEST), EAST),
            RailShape::AscendingWest => (WEST, below(EAST)),
            RailShape::AscendingNorth => (NORTH, below(SOUTH)),
            RailShape::AscendingSouth => (below(NORTH), SOUTH),
            RailShape::SouthEast => (SOUTH, EAST),
            RailShape::SouthWest => (SOUTH, WEST),
            RailShape::NorthWest => (NORTH, WEST),
            RailShape::NorthEast => (NORTH, EAST),
        }
    }
}

/// The rail block a minecart at `(x, y, z)` runs on: the one it is in, or the one under
/// it; with its block position.
fn rail_under(
    rail_at: &impl Fn([i32; 3]) -> Option<RailShape>,
    [x, y, z]: [f64; 3],
) -> Option<([i32; 3], RailShape)> {
    let (xt, mut yt, zt) = (mth::floor(x), mth::floor(y), mth::floor(z));
    if rail_at([xt, yt - 1, zt]).is_some() {
        yt -= 1;
    }
    Some(([xt, yt, zt], rail_at([xt, yt, zt])?))
}

/// `OldMinecartBehavior.getPos`: the place on the rail under `at` that is drawn as the
/// minecart's, a sixteenth over the rail (or the slope's), or none off the rails.
/// `rail_at` gives the shape of the rail at a block, if it is one.
pub fn rail_position(
    rail_at: &impl Fn([i32; 3]) -> Option<RailShape>,
    at: [f64; 3],
) -> Option<[f64; 3]> {
    let ([xt, yt, zt], shape) = rail_under(rail_at, at)?;
    let [x, _, z] = at;
    let (e0, e1) = shape.exits();
    let base = |t: i32, e: i32, extra: f64| f64::from(t) + extra + f64::from(e) * 0.5;
    let (x0, y0, z0) = (
        base(xt, e0[0], 0.5),
        base(yt, e0[1], 0.0625),
        base(zt, e0[2], 0.5),
    );
    let (x1, y1, z1) = (
        base(xt, e1[0], 0.5),
        base(yt, e1[1], 0.0625),
        base(zt, e1[2], 0.5),
    );
    let x_d = x1 - x0;
    let y_d = (y1 - y0) * 2.0;
    let z_d = z1 - z0;
    let progress = if x_d == 0.0 {
        z - f64::from(zt)
    } else if z_d == 0.0 {
        x - f64::from(xt)
    } else {
        ((x - x0) * x_d + (z - z0) * z_d) * 2.0
    };
    let mut y = y0 + y_d * progress;
    if y_d < 0.0 {
        y += 1.0;
    } else if y_d > 0.0 {
        y += 0.5;
    }
    Some([x0 + x_d * progress, y, z0 + z_d * progress])
}

/// `OldMinecartBehavior.getPosOffs`: [`rail_position`] of the place `offset` along the
/// rail under `at` (a block up the slope where that is past the higher end), or none
/// off the rails.
pub fn rail_position_offset(
    rail_at: &impl Fn([i32; 3]) -> Option<RailShape>,
    at: [f64; 3],
    offset: f64,
) -> Option<[f64; 3]> {
    let ([xt, yt, zt], shape) = rail_under(rail_at, at)?;
    let [mut x, _, mut z] = at;
    let mut y = f64::from(if shape.is_slope() { yt + 1 } else { yt });
    let (e0, e1) = shape.exits();
    let mut x_d = f64::from(e1[0] - e0[0]);
    let mut z_d = f64::from(e1[2] - e0[2]);
    let length = (x_d * x_d + z_d * z_d).sqrt();
    x_d /= length;
    z_d /= length;
    x += x_d * offset;
    z += z_d * offset;
    let past = |e: [i32; 3]| mth::floor(x) - xt == e[0] && mth::floor(z) - zt == e[2];
    if e0[1] != 0 && past(e0) {
        y += f64::from(e0[1]);
    } else if e1[1] != 0 && past(e1) {
        y += f64::from(e1[1]);
    }
    rail_position(rail_at, [x, y, z])
}

/// How `OldMinecartBehavior`'s minecart lies on its rail (`oldExtractState`): where on
/// the rail, and the places 0.3 ahead and behind (each the rail's place where there is
/// none there).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OnRail {
    pub position: [f64; 3],
    pub front: [f64; 3],
    pub back: [f64; 3],
}

/// The minecart at `at` (where it is drawn) on its rail, if it is on one.
pub fn on_rail(rail_at: &impl Fn([i32; 3]) -> Option<RailShape>, at: [f64; 3]) -> Option<OnRail> {
    // (`HALF_LENGTH`, a float, widened.)
    const HALF: f64 = 0.30000001192092896;
    let position = rail_position(rail_at, at)?;
    Some(OnRail {
        position,
        front: rail_position_offset(rail_at, at, HALF).unwrap_or(position),
        back: rail_position_offset(rail_at, at, -HALF).unwrap_or(position),
    })
}

/// The rails about a minecart, as many as [`on_rail`] can ask about anywhere between
/// where it was and where it is (the frame draws it between the two): copied out of the
/// level for drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RailPatch {
    origin: [i32; 3],
    size: [i32; 3],
    /// Each block's `RailShape` as its place in [`RailShape::ALL`] and one, or 0.
    shapes: [u8; RailPatch::MOST],
}

impl RailPatch {
    /// Across, up and along.
    const SPAN: [i32; 3] = [6, 8, 6];
    const MOST: usize = (Self::SPAN[0] * Self::SPAN[1] * Self::SPAN[2]) as usize;

    /// The rails a minecart drawn anywhere from `old` to `now` lies on: a block either
    /// side and two below (the rail under the place a little ahead, which may be a
    /// block down). None if it went further in a tick than that holds.
    pub fn around(
        old: [f64; 3],
        now: [f64; 3],
        state_at: impl Fn([i32; 3]) -> u32,
    ) -> Option<RailPatch> {
        let low = [-1, -2, -1];
        let high = [1, 1, 1];
        let origin: [i32; 3] = std::array::from_fn(|i| mth::floor(old[i].min(now[i])) + low[i]);
        let size: [i32; 3] =
            std::array::from_fn(|i| mth::floor(old[i].max(now[i])) + high[i] - origin[i] + 1);
        if (0..3).any(|i| size[i] > Self::SPAN[i]) {
            return None;
        }
        let mut shapes = [0; Self::MOST];
        let mut n = 0;
        for x in 0..size[0] {
            for y in 0..size[1] {
                for z in 0..size[2] {
                    let at = [origin[0] + x, origin[1] + y, origin[2] + z];
                    shapes[n] = RailShape::of_state(state_at(at))
                        .and_then(|s| RailShape::ALL.iter().position(|a| *a == s))
                        .map_or(0, |i| i as u8 + 1);
                    n += 1;
                }
            }
        }
        Some(RailPatch {
            origin,
            size,
            shapes,
        })
    }

    /// The rail at a block (none outside the patch).
    pub fn at(&self, p: [i32; 3]) -> Option<RailShape> {
        let d: [i32; 3] = std::array::from_fn(|i| p[i] - self.origin[i]);
        if (0..3).any(|i| d[i] < 0 || d[i] >= self.size[i]) {
            return None;
        }
        let n = (d[0] * self.size[1] + d[1]) * self.size[2] + d[2];
        let s = self.shapes[n as usize];
        (s > 0).then(|| RailShape::ALL[usize::from(s - 1)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_holds_every_rail_the_minecart_is_drawn_over() {
        // Rails everywhere, each shaped by where it is.
        let shape =
            |p: [i32; 3]| RailShape::ALL[(7 * p[0] + 5 * p[1] + 3 * p[2]).rem_euclid(10) as usize];
        let state = |p: [i32; 3]| {
            Block::Rail
                .default_state()
                .with("shape", shape(p).name())
                .unwrap()
                .id()
        };
        let whole = |p: [i32; 3]| Some(shape(p));
        // Paths over many columns, straight and sloped rails under and in them.
        let mut lower = 0;
        for n in 0..40 {
            let f = f64::from(n);
            let old = [3.2 + f * 0.37, 70.9 + (f * 0.13) % 1.0, -4.1 - f * 0.29];
            let now = [old[0] + 1.7, old[1] + 0.4, old[2] + 1.05];
            let patch = RailPatch::around(old, now, state).unwrap();
            for i in 0..=20 {
                let t = f64::from(i) / 20.0;
                let at: [f64; 3] = std::array::from_fn(|k| old[k] + (now[k] - old[k]) * t);
                let got = on_rail(&|p| patch.at(p), at);
                assert_eq!(got, on_rail(&whole, at), "{at:?}");
                // (Those that find the rail ahead two blocks below where they are.)
                lower += usize::from(got.is_some_and(|r| r.front[1] < at[1].floor() - 1.0));
            }
        }
        assert!(lower > 10, "{lower}");
        let patch = RailPatch::around([0.5; 3], [0.5; 3], state).unwrap();
        assert_eq!(patch.at([100, 0, 0]), None);
        // Too far in a tick: no patch.
        assert_eq!(RailPatch::around([0.0; 3], [9.0, 0.0, 0.0], state), None);
    }

    #[test]
    fn rail_states_say_their_shape() {
        let rail = Block::Rail.default_state();
        assert_eq!(RailShape::of_state(rail.id()), Some(RailShape::NorthSouth));
        let curve = rail.with("shape", "north_east").unwrap();
        assert_eq!(RailShape::of_state(curve.id()), Some(RailShape::NorthEast));
        let powered = Block::PoweredRail
            .default_state()
            .with("shape", "ascending_west")
            .unwrap();
        assert_eq!(
            RailShape::of_state(powered.id()),
            Some(RailShape::AscendingWest)
        );
        assert_eq!(RailShape::of_state(Block::Stone.default_state().id()), None);
        assert_eq!(RailShape::of_state(u32::MAX), None);
    }

    /// Every case against the game's own `OldMinecartBehavior` in a level of one or two
    /// rails, to the bit.
    #[test]
    fn minecarts_lie_on_their_rails_as_the_games() {
        let blocks = [
            Block::Rail,
            Block::PoweredRail,
            Block::DetectorRail,
            Block::ActivatorRail,
        ];
        let mut some = 0;
        for (n, ((shape, block), (other, other_shape), at, want)) in
            super::super::rail_golden::RAILS.iter().enumerate()
        {
            let state = blocks[*block as usize]
                .default_state()
                .with("shape", RailShape::ALL[*shape as usize].name())
                .unwrap();
            let other_state = (*other_shape >= 0).then(|| {
                Block::Rail
                    .default_state()
                    .with("shape", RailShape::ALL[*other_shape as usize].name())
                    .unwrap()
            });
            let other_at = [other[0], 64 + other[1], other[2]];
            let rail_at = |p: [i32; 3]| {
                if p == [0, 64, 0] {
                    RailShape::of_state(state.id())
                } else if p == other_at {
                    other_state.and_then(|s| RailShape::of_state(s.id()))
                } else {
                    None
                }
            };
            let got = [
                rail_position(&rail_at, *at),
                rail_position_offset(&rail_at, *at, 0.30000001192092896),
                rail_position_offset(&rail_at, *at, -0.30000001192092896),
            ];
            assert_eq!(&got, want, "case {n}");
            some += got.iter().flatten().count();
        }
        assert!(some > 300, "{some}");
    }

    #[test]
    fn the_ends_stand_in_for_what_is_off_the_rails() {
        // A straight rail ending at the block's edge: ahead of the minecart is off the
        // track, so its place on the rail stands in.
        let rail_at = |p: [i32; 3]| (p == [0, 64, 0]).then_some(RailShape::EastWest);
        let r = on_rail(&rail_at, [0.9, 64.0, 0.5]).unwrap();
        assert_eq!(r.position, [0.9, 64.0625, 0.5]);
        assert_eq!(r.front, r.position);
        assert!((r.back[0] - 0.6).abs() < 1e-6, "{r:?}");
        assert_eq!(on_rail(&rail_at, [1.5, 64.0, 0.5]), None);
    }
}
