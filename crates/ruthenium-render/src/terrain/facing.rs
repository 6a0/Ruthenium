//! Quads grouped by the way they face, so that a frame can leave out the groups the
//! camera is behind.
//!
//! Every terrain pipeline culls back faces, so a quad seen from behind its plane draws
//! nothing. A quad that lies in a plane across an axis faces one of the six directions;
//! the mesher puts a layer's quads of each direction together ([`group`]), and keeps for
//! each direction the plane its quads are furthest back in ([`Facings::planes`]). When the
//! camera is behind that plane, every quad of the group faces away from it and the group
//! is not drawn ([`shown`]). That changes no pixel: the GPU would have culled each of
//! those triangles. Vanilla draws them all and lets the GPU cull them.
//!
//! Which way a quad faces is taken from its corners as packed, not from the model's
//! face, so a rotated element or a sloping fluid surface is never put in a direction's
//! group: it goes with the quads that are always drawn.
//!
//! Crossed plants stand on the diagonals between the directions, and half of their quads
//! face away from any camera. Where vertices are what a frame waits for (integrated
//! GPUs) the mesher groups them by diagonal as well ([`group_diagonals`]), at the front
//! of the quads that face no one direction, and those the camera is behind are left out
//! too ([`diagonals_shown`]).

use crate::terrain_vertex::{POSITION_BIAS, POSITION_SCALE, VERTEX_BYTES, position_of};

use super::mesher::STEPS;

/// The groups of a layer, in the order they are packed: up, east, south, those facing
/// no one direction, north, west, down. Opposite directions are apart, and each
/// direction is next to those a camera above and to the south-east sees with it, so
/// that what is drawn of a section usually comes in one to three runs ([`runs`]).
#[cfg_attr(not(test), allow(dead_code))]
pub const SLOTS: [Option<usize>; 7] = [Some(1), Some(5), Some(3), None, Some(2), Some(4), Some(0)];

/// A camera within this many blocks of a group's plane draws the group: what the GPU
/// computes from the same numbers is not trusted to agree to the last bit.
const MARGIN: f32 = 1.0 / 256.0;

/// How far off its diagonal a quad may face and still be grouped with it (a slope: about
/// half a degree). Corners are rounded to position codes, and a plant is moved by its
/// place, so hardly any faces it exactly; the narrowest stems are off by 1 in 180.
const SLANT: f32 = 1.0 / SLANT_ONE_IN as f32;
const SLANT_ONE_IN: i64 = 128;

/// How a mesh's solid and cutout quads are grouped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Facings {
    /// Quads of each group ([`SLOTS`]) of the solid and cutout layers.
    pub solid: [u32; 7],
    pub cutout: [u32; 7],
    /// For each direction (by ordinal), in blocks from the section's corner along its
    /// axis, the plane of its quads the camera has to be in front of to see any of
    /// them: the lowest for up, south and east, the highest for down, north and west.
    pub planes: [f32; 6],
    /// Of the cutout quads facing no one direction, how many face south-east, north-east,
    /// north-west and south-west: the group's first, in this order. It goes round, so
    /// that the two a camera is behind are together, or are the first and the last. All 0
    /// if they were not told apart.
    pub diagonals: [u32; 4],
    /// For each diagonal, the plane its quads are furthest back in, in blocks: the lowest
    /// x + z, the lowest x - z, the highest x + z and the highest x - z of their corners.
    pub diagonal_planes: [f32; 4],
}

impl Default for Facings {
    /// No quads.
    fn default() -> Facings {
        Facings {
            solid: [0; 7],
            cutout: [0; 7],
            planes: planes_in_blocks(&no_planes()),
            diagonals: [0; 4],
            diagonal_planes: diagonal_planes_in_blocks(&NO_DIAGONAL_PLANES),
        }
    }
}

/// Maps a direction ordinal (0..6: down, up, north, south, west, east) to its [`SLOTS`]
/// index: up=0, east=1, south=2, none=3, north=4, west=5, down=6.
const SLOT_OF_DIR: [u8; 6] = [6, 0, 4, 2, 5, 1];
/// Maps `(axis, positive_sign)` to direction ordinal: X->(west=4, east=5),
/// Y->(down=0, up=1), Z->(north=2, south=3).
const DIR_OF_AXIS_SIGN: [[usize; 2]; 3] = [[4, 5], [0, 1], [2, 3]];

/// The direction a packed quad faces, and the code of its plane along that direction's
/// axis; `None` if it lies in no plane across an axis, or its two triangles do not face
/// the same way.
#[inline]
pub fn classify(quad: &[u8]) -> Option<(usize, u16)> {
    let p = |k: usize| -> [u16; 3] {
        let v = &quad[k * VERTEX_BYTES..];
        [
            u16::from_le_bytes([v[0], v[1]]),
            u16::from_le_bytes([v[2], v[3]]),
            u16::from_le_bytes([v[4], v[5]]),
        ]
    };
    let c0 = p(0);
    let c1 = p(1);
    let c2 = p(2);
    let c3 = p(3);
    let axis = if c0[1] == c1[1] && c0[1] == c2[1] && c0[1] == c3[1] {
        1
    } else if c0[2] == c1[2] && c0[2] == c2[2] && c0[2] == c3[2] {
        2
    } else if c0[0] == c1[0] && c0[0] == c2[0] && c0[0] == c3[0] {
        0
    } else {
        return None;
    };
    let (u, v) = match axis {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    let (u0, v0) = (i64::from(c0[u]), i64::from(c0[v]));
    let (u1, v1) = (i64::from(c1[u]), i64::from(c1[v]));
    let (u2, v2) = (i64::from(c2[u]), i64::from(c2[v]));
    let (u3, v3) = (i64::from(c3[u]), i64::from(c3[v]));
    // The two triangles the shared indices make of a quad: 0 1 2 and 2 3 0.
    let first = (u1 - u0) * (v2 - v0) - (v1 - v0) * (u2 - u0);
    let second = (u3 - u2) * (v0 - v2) - (v3 - v2) * (u0 - u2);
    let pos = if first >= 0 && second >= 0 && first + second > 0 {
        1
    } else if first <= 0 && second <= 0 && first + second < 0 {
        0
    } else {
        return None;
    };
    Some((DIR_OF_AXIS_SIGN[axis][pos], c0[axis]))
}

/// Puts the quads of `layer` (packed, four vertices each) in the order of [`SLOTS`], each
/// group's in the order they were in; counts them into `counts` and widens `planes`
/// (codes, by direction) to take them in. `scratch` is only for the copy.
#[cfg(test)]
pub fn group(
    layer: &mut [u8],
    scratch: &mut Vec<u8>,
    counts: &mut [u32; 7],
    planes: &mut [i32; 6],
) {
    let mut slots = Vec::new();
    group_with(layer, scratch, &mut slots, counts, planes);
}

/// As [`group`], reusing `slots` and avoiding zero-filling `scratch` across calls.
pub fn group_with(
    layer: &mut [u8],
    scratch: &mut Vec<u8>,
    slots: &mut Vec<u8>,
    counts: &mut [u32; 7],
    planes: &mut [i32; 6],
) {
    const QUAD: usize = 4 * VERTEX_BYTES;
    let quad_count = layer.len() / QUAD;
    slots.clear();
    slots.reserve(quad_count);
    *counts = [0; 7];
    for quad in layer.as_chunks::<QUAD>().0 {
        let slot = if let Some((d, code)) = classify(quad) {
            let code = i32::from(code);
            if d & 1 != 0 {
                planes[d] = planes[d].min(code);
            } else {
                planes[d] = planes[d].max(code);
            }
            SLOT_OF_DIR[d]
        } else {
            3
        };
        counts[usize::from(slot)] += 1;
        slots.push(slot);
    }
    put_in_order(layer, scratch, slots, counts);
}

/// Puts the quads of `layer` in the order of their `slots`, which `counts` counts.
fn put_in_order<const N: usize>(
    layer: &mut [u8],
    scratch: &mut Vec<u8>,
    slots: &[u8],
    counts: &[u32; N],
) {
    const QUAD: usize = 4 * VERTEX_BYTES;
    if counts.iter().filter(|&&n| n > 0).count() <= 1 {
        return;
    }
    let mut next = [0usize; N];
    let mut at = 0;
    for (slot, &n) in counts.iter().enumerate() {
        next[slot] = at;
        at += n as usize;
    }
    if scratch.len() < layer.len() {
        scratch.resize(layer.len(), 0);
    }
    let dst = &mut scratch[..layer.len()];
    for (quad, &slot) in layer.as_chunks::<QUAD>().0.iter().zip(slots.iter()) {
        let to = next[usize::from(slot)];
        next[usize::from(slot)] += 1;
        dst[to * QUAD..(to + 1) * QUAD].copy_from_slice(quad);
    }
    layer.copy_from_slice(dst);
}

/// The diagonal a packed quad faces ([`Facings::diagonals`]); `None` if either of its
/// triangles is not upright or is more than [`SLANT`] off it.
fn classify_diagonal(quad: &[u8]) -> Option<usize> {
    let p = |k: usize| -> [i64; 3] {
        let v = &quad[k * VERTEX_BYTES..];
        std::array::from_fn(|i| i64::from(u16::from_le_bytes([v[2 * i], v[2 * i + 1]])))
    };
    let faces = |a: [i64; 3], b: [i64; 3], c: [i64; 3]| {
        let e: [i64; 3] = std::array::from_fn(|i| b[i] - a[i]);
        let f: [i64; 3] = std::array::from_fn(|i| c[i] - a[i]);
        let x = e[1] * f[2] - e[2] * f[1];
        let y = e[2] * f[0] - e[0] * f[2];
        let z = e[0] * f[1] - e[1] * f[0];
        let (along, off) = (x.abs() + z.abs(), (x.abs() - z.abs()).abs());
        if y != 0 || along == 0 || off * SLANT_ONE_IN > along {
            return None;
        }
        Some(match (x > 0, z > 0) {
            (true, true) => 0,
            (true, false) => 1,
            (false, false) => 2,
            (false, true) => 3,
        })
    };
    let (a, b, c, d) = (p(0), p(1), p(2), p(3));
    let first = faces(a, b, c)?;
    (faces(c, d, a) == Some(first)).then_some(first)
}

/// Puts the quads that face a diagonal first among `layer`, the quads of a layer that
/// face no one direction, in the order of [`Facings::diagonals`] and each diagonal's in
/// the order they were in. Counts them, and gives the planes they are furthest back in.
pub fn group_diagonals(
    layer: &mut [u8],
    scratch: &mut Vec<u8>,
    slots: &mut Vec<u8>,
) -> ([u32; 4], [f32; 4]) {
    let mut counts = [0; 5];
    let mut planes = NO_DIAGONAL_PLANES;
    slots.clear();
    for quad in layer.as_chunks::<{ 4 * VERTEX_BYTES }>().0 {
        let slot = classify_diagonal(quad).unwrap_or(4);
        if let Some(plane) = planes.get_mut(slot) {
            for v in quad.as_chunks::<VERTEX_BYTES>().0 {
                let x = i32::from(u16::from_le_bytes([v[0], v[1]]));
                let z = i32::from(u16::from_le_bytes([v[4], v[5]]));
                let at = if slot.is_multiple_of(2) { x + z } else { x - z };
                *plane = if slot < 2 {
                    at.min(*plane)
                } else {
                    at.max(*plane)
                };
            }
        }
        counts[slot] += 1;
        slots.push(slot as u8);
    }
    put_in_order(layer, scratch, slots, &counts);
    let [se, ne, nw, sw, _] = counts;
    ([se, ne, nw, sw], diagonal_planes_in_blocks(&planes))
}

/// The diagonals' planes (in codes) before any quad.
const NO_DIAGONAL_PLANES: [i32; 4] = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];

/// As [`planes_in_blocks`], for the diagonals.
fn diagonal_planes_in_blocks(codes: &[i32; 4]) -> [f32; 4] {
    std::array::from_fn(|d| match codes[d] {
        i32::MAX => f32::NEG_INFINITY,
        i32::MIN => f32::INFINITY,
        // Both places of a sum are counted from before the section's corner; in a
        // difference that cancels out.
        c if d % 2 == 0 => c as f32 / POSITION_SCALE - 2.0 * POSITION_BIAS,
        c => c as f32 / POSITION_SCALE,
    })
}

/// What [`group`]'s planes start from: no quad of any direction yet.
pub fn no_planes() -> [i32; 6] {
    std::array::from_fn(|d| {
        if STEPS[d].iter().sum::<i32>() > 0 {
            i32::MAX
        } else {
            i32::MIN
        }
    })
}

/// The planes in blocks from the section's corner (a direction without quads gets one no
/// camera is behind).
pub fn planes_in_blocks(codes: &[i32; 6]) -> [f32; 6] {
    std::array::from_fn(|d| match codes[d] {
        i32::MAX => f32::NEG_INFINITY,
        i32::MIN => f32::INFINITY,
        c => position_of(c as u16),
    })
}

/// The directions whose quads a camera at `eye` (in blocks from the section's corner)
/// can see the front of, one bit per ordinal.
#[inline]
pub fn shown(planes: &[f32; 6], eye: [f32; 3]) -> u8 {
    // STEPS order: 0=-Y, 1=+Y, 2=-Z, 3=+Z, 4=-X, 5=+X.
    u8::from(eye[1] <= planes[0] + MARGIN)
        | (u8::from(eye[1] >= planes[1] - MARGIN) << 1)
        | (u8::from(eye[2] <= planes[2] + MARGIN) << 2)
        | (u8::from(eye[2] >= planes[3] - MARGIN) << 3)
        | (u8::from(eye[0] <= planes[4] + MARGIN) << 4)
        | (u8::from(eye[0] >= planes[5] - MARGIN) << 5)
}

/// [`diagonals_shown`] with every diagonal.
pub const ALL_DIAGONALS: u8 = 0b1111;

/// The diagonals whose quads a camera at `eye` (in blocks from the section's corner) can
/// see the front of, one bit each in the order of [`Facings::diagonals`]. One without
/// quads counts as seen.
#[inline]
pub fn diagonals_shown(planes: &[f32; 4], eye: [f32; 3]) -> u8 {
    let (sum, difference) = (eye[0] + eye[2], eye[0] - eye[2]);
    // A quad turned by up to `SLANT` is seen from that much further back for every block
    // the camera is to its side. Corners are within 8 blocks of the section, so no more
    // than 32 to the side of its middle (x + z = 16, x - z = 0).
    let margin = |side: f32| MARGIN + SLANT * (side.abs() + 32.0);
    let (across, along) = (margin(difference), margin(sum - 16.0));
    u8::from(sum >= planes[0] - across)
        | (u8::from(difference >= planes[1] - along) << 1)
        | (u8::from(sum <= planes[2] + across) << 2)
        | (u8::from(difference <= planes[3] + along) << 3)
}

/// Hidden quads a run is drawn through rather than broken in two: discrete GPUs cull
/// ~64 back-facing quads faster than an extra draw (~0.3 ns/quad vs 25 ns/draw), whereas
/// integrated GPUs (~12–14 ns/quad) benefit from breaking runs at 4+ hidden quads.
pub const DRAWN_THROUGH: u32 = 64;
pub const DRAWN_THROUGH_IGPU: u32 = 16;

/// Maps a 6-bit `shown` direction bitmask (`0=-Y, 1=+Y, 2=-Z, 3=+Z, 4=-X, 5=+X`) to a
/// 7-bit [`SLOTS`] visibility mask (`0=+Y, 1=+X, 2=+Z, 3=unassigned, 4=-Z, 5=-X, 6=-Y`).
const SHOWN_TO_SLOT_MASK: [u8; 64] = {
    let mut lut = [0u8; 64];
    let mut shown = 0usize;
    while shown < 64 {
        let mut mask = 1u8 << 3;
        if shown & (1 << 1) != 0 {
            mask |= 1 << 0;
        }
        if shown & (1 << 5) != 0 {
            mask |= 1 << 1;
        }
        if shown & (1 << 3) != 0 {
            mask |= 1 << 2;
        }
        if shown & (1 << 2) != 0 {
            mask |= 1 << 4;
        }
        if shown & (1 << 4) != 0 {
            mask |= 1 << 5;
        }
        if shown & (1 << 0) != 0 {
            mask |= 1 << 6;
        }
        lut[shown] = mask;
        shown += 1;
    }
    lut
};

/// Stack-allocated runs of quads to draw for one layer (at most 4 disjoint runs out of
/// 7 slots: slots 0, 2, 4, 6; and 6 with the diagonals' 4 slots more).
#[derive(Clone, Copy, Debug)]
pub struct Runs {
    items: [(u32, u32); 6],
    idx: u8,
    len: u8,
}

impl Iterator for Runs {
    type Item = (u32, u32);

    #[inline]
    fn next(&mut self) -> Option<(u32, u32)> {
        if self.idx < self.len {
            let item = self.items[usize::from(self.idx)];
            self.idx += 1;
            Some(item)
        } else {
            None
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = usize::from(self.len - self.idx);
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for Runs {}

/// The runs of quads to draw of a layer grouped as `counts`, given the directions
/// `shown` lets through: (first quad, quads). Groups next to each other are one run, and
/// so are two drawn groups with no more than [`DRAWN_THROUGH`] hidden quads between them.
#[cfg(test)]
pub fn runs(counts: &[u32; 7], shown: u8) -> Runs {
    runs_with(counts, shown, DRAWN_THROUGH)
}

/// Like [`runs`], with an explicit `drawn_through` threshold (see [`DRAWN_THROUGH_IGPU`]).
#[inline]
pub fn runs_with(counts: &[u32; 7], shown: u8, drawn_through: u32) -> Runs {
    let slot_mask = SHOWN_TO_SLOT_MASK[(shown & 0x3F) as usize];
    runs_of(counts, u16::from(slot_mask), drawn_through)
}

/// Like [`runs_with`], for a cutout layer whose quads facing no one direction start with
/// `diagonals` ([`Facings::diagonals`]), of which those in `diagonals_shown` are drawn.
#[inline]
pub fn runs_with_diagonals(
    counts: &[u32; 7],
    diagonals: &[u32; 4],
    shown: u8,
    diagonals_shown: u8,
    drawn_through: u32,
) -> Runs {
    if diagonals_shown == ALL_DIAGONALS {
        return runs_with(counts, shown, drawn_through);
    }
    let [up, east, south, slanted, north, west, down] = *counts;
    let [se, ne, nw, sw] = *diagonals;
    let other = slanted - (se + ne + nw + sw);
    let counts = [up, east, south, se, ne, nw, sw, other, north, west, down];
    let slots = u16::from(SHOWN_TO_SLOT_MASK[(shown & 0x3F) as usize]);
    let mask = (slots & 0b111) | (u16::from(diagonals_shown) << 3) | ((slots & !0b111) << 4);
    runs_of(&counts, mask, drawn_through)
}

/// The runs of the groups `counts` that `slot_mask` has a bit for.
#[inline]
fn runs_of<const N: usize>(counts: &[u32; N], slot_mask: u16, drawn_through: u32) -> Runs {
    let mut items = [(0u32, 0u32); 6];
    if slot_mask == (1 << N) - 1 {
        let total = counts.iter().sum();
        let len = if total > 0 {
            items[0] = (0, total);
            1
        } else {
            0
        };
        return Runs { items, idx: 0, len };
    }
    // Single-span fast path for occluded `rest` sections (`drawn_through == u32::MAX`):
    // emit one contiguous span from the first visible non-empty slot to the last.
    if drawn_through == u32::MAX {
        let mut first = 0u32;
        let mut start = u32::MAX;
        let mut end = 0u32;
        let mut s = 0usize;
        while s < N {
            let n = counts[s];
            if n > 0 && (slot_mask & (1u16 << s)) != 0 {
                if start == u32::MAX {
                    start = first;
                }
                end = first + n;
            }
            first += n;
            s += 1;
        }
        let len = if start != u32::MAX {
            items[0] = (start, end - start);
            1
        } else {
            0
        };
        return Runs { items, idx: 0, len };
    }
    let mut len = 0u8;
    let mut slot = 0usize;
    let mut first = 0u32;
    while slot < N {
        // Skip leading hidden or empty slots.
        while slot < N && (counts[slot] == 0 || (slot_mask & (1u16 << slot)) == 0) {
            first += counts[slot];
            slot += 1;
        }
        if slot == N {
            break;
        }
        let start = first;
        let mut end = first;
        while slot < N {
            let n = counts[slot];
            if n > 0 && (slot_mask & (1u16 << slot)) != 0 {
                first += n;
                end = first;
                slot += 1;
                continue;
            }
            // Hidden quads up to the next drawn group: drawn through if few.
            let mut next = slot;
            let mut hidden = 0u32;
            while next < N && (counts[next] == 0 || (slot_mask & (1u16 << next)) == 0) {
                hidden += counts[next];
                next += 1;
            }
            if hidden > drawn_through || next == N {
                // Skip past trailing hidden slots when `next == N` or break for a new run.
                if next == N {
                    slot = N;
                }
                break;
            }
            first += hidden;
            slot = next;
        }
        items[usize::from(len)] = (start, end - start);
        len += 1;
    }
    Runs { items, idx: 0, len }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_vertex::{Vertex, position_code};

    fn quad(corners: [[f32; 3]; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        for c in corners {
            Vertex {
                position: c.map(|x| position_code(x).expect("in range")),
                block_light: 0,
                sky_light: 0,
                colour: [255; 4],
                uv: [0; 2],
            }
            .pack(&mut out);
        }
        out
    }

    /// A unit block's face at `at`, as the mesher's lone-block test sees them facing
    /// out: the corners of vanilla's `FaceInfo`, wound so that (1 - 0) x (2 - 0) points out.
    fn face(direction: usize, at: [f32; 3]) -> Vec<u8> {
        let [x, y, z] = at;
        let (x1, y1, z1) = (x + 1.0, y + 1.0, z + 1.0);
        let corners = match direction {
            0 => [[x, y, z1], [x, y, z], [x1, y, z], [x1, y, z1]],
            1 => [[x, y1, z], [x, y1, z1], [x1, y1, z1], [x1, y1, z]],
            2 => [[x1, y1, z], [x1, y, z], [x, y, z], [x, y1, z]],
            3 => [[x, y1, z1], [x, y, z1], [x1, y, z1], [x1, y1, z1]],
            4 => [[x, y1, z], [x, y, z], [x, y, z1], [x, y1, z1]],
            _ => [[x1, y1, z1], [x1, y, z1], [x1, y, z], [x1, y1, z]],
        };
        quad(corners)
    }

    /// How far a camera at `eye` is in front of either of a packed quad's triangles (less
    /// than 0: behind both), by their normals against the way to the eye, in f64.
    fn ahead(quad: &[u8], eye: [f32; 3]) -> f64 {
        let p = |k: usize| -> [f64; 3] {
            let v = &quad[k * VERTEX_BYTES..];
            std::array::from_fn(|i| {
                f64::from(position_of(u16::from_le_bytes([v[2 * i], v[2 * i + 1]])))
            })
        };
        let ahead = |[a, b, c]: [[f64; 3]; 3]| {
            let (e, f) = (
                [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
                [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
            );
            let n = [
                e[1] * f[2] - e[2] * f[1],
                e[2] * f[0] - e[0] * f[2],
                e[0] * f[1] - e[1] * f[0],
            ];
            let to_eye = std::array::from_fn::<f64, 3, _>(|i| f64::from(eye[i]) - a[i]);
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if length == 0.0 {
                return f64::NEG_INFINITY;
            }
            (n[0] * to_eye[0] + n[1] * to_eye[1] + n[2] * to_eye[2]) / length
        };
        ahead([p(0), p(1), p(2)]).max(ahead([p(2), p(3), p(0)]))
    }

    /// Whole numbers that look random, the same ones every run.
    fn numbers(seed: u32) -> impl FnMut() -> u32 {
        let mut state = seed;
        move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        }
    }

    /// An upright quad around `at`, `half` blocks to each side of it, whose front looks
    /// `degrees` from south to east; its upper edge is `lean` further ahead.
    fn upright(at: [f32; 3], half: f32, degrees: f32, lean: f32) -> Vec<u8> {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let corner = |side: f32, up: f32| {
            [
                at[0] + side * half * cos + up * lean * sin,
                at[1] + up,
                at[2] - side * half * sin + up * lean * cos,
            ]
        };
        quad([
            corner(-1.0, 1.0),
            corner(-1.0, 0.0),
            corner(1.0, 0.0),
            corner(1.0, 1.0),
        ])
    }

    #[test]
    fn a_blocks_faces_face_their_own_directions_in_their_own_planes() {
        for (d, step) in STEPS.iter().enumerate() {
            let (direction, code) = classify(&face(d, [3.0, 4.0, 5.0])).expect("facing");
            assert_eq!(direction, d);
            let axis = step.iter().position(|&s| s != 0).unwrap();
            let plane = [3.0, 4.0, 5.0][axis] + if step[axis] > 0 { 1.0 } else { 0.0 };
            assert_eq!(position_of(code), plane, "direction {d}");
        }
    }

    #[test]
    fn a_slanted_quad_and_a_folded_one_face_no_direction() {
        // A plant's cross: a diagonal plane.
        let cross = quad([
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
        ]);
        assert_eq!(classify(&cross), None);
        // In one plane, but its triangles face away from each other.
        let bow = quad([
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
        ]);
        assert_eq!(classify(&bow), None);
        // The same with one triangle larger than the other.
        let uneven = quad([
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [2.0, 0.0, 1.0],
        ]);
        assert_eq!(classify(&uneven), None);
        // A water surface sloping down to one side.
        let slope = quad([
            [0.0, 0.9, 0.0],
            [0.0, 0.9, 1.0],
            [1.0, 0.5, 1.0],
            [1.0, 0.5, 0.0],
        ]);
        assert_eq!(classify(&slope), None);
    }

    #[test]
    fn grouping_keeps_each_groups_quads_in_their_order_and_counts_them() {
        let made = [
            (4, 0.0),
            (1, 0.0),
            (9, 0.0),
            (4, 3.0),
            (0, 2.0),
            (1, 7.0),
            (9, 1.0),
            (5, 2.0),
        ];
        let mut layer = Vec::new();
        let cross = |at: f32| {
            quad([
                [at, 1.0, 0.0],
                [at, 0.0, 0.0],
                [at + 1.0, 0.0, 1.0],
                [at + 1.0, 1.0, 1.0],
            ])
        };
        for &(d, at) in &made {
            layer.extend(if d == 9 {
                cross(at)
            } else {
                face(d, [at, at, at])
            });
        }
        let original = layer.clone();
        let (mut counts, mut planes, mut scratch) = ([0; 7], no_planes(), Vec::new());
        group(&mut layer, &mut scratch, &mut counts, &mut planes);
        // up, east, south, none, north, west, down
        assert_eq!(counts, [2, 1, 0, 2, 0, 2, 1]);
        let q = 4 * VERTEX_BYTES;
        let old = |i: usize| &original[i * q..(i + 1) * q];
        let order = [1, 5, 7, 2, 6, 0, 3, 4];
        for (to, &from) in order.iter().enumerate() {
            assert_eq!(&layer[to * q..(to + 1) * q], old(from), "quad {to}");
        }
        let blocks = planes_in_blocks(&planes);
        assert_eq!(blocks[1], 1.0, "the lowest of the up faces' planes");
        assert_eq!(blocks[4], 3.0, "the highest of the west faces' planes");
        assert_eq!(blocks[5], 3.0);
        assert_eq!(blocks[0], 2.0);
        assert_eq!(blocks[2], f32::INFINITY, "no north faces: always shown");
        assert_eq!(blocks[3], f32::NEG_INFINITY, "no south faces: always shown");
    }

    #[test]
    fn two_groups_are_put_in_order_too() {
        let mut layer = face(0, [1.0, 1.0, 1.0]);
        layer.extend(face(1, [2.0, 2.0, 2.0]));
        let original = layer.clone();
        let (mut counts, mut planes, mut scratch) = ([0; 7], no_planes(), Vec::new());
        group(&mut layer, &mut scratch, &mut counts, &mut planes);
        assert_eq!(counts, [1, 0, 0, 0, 0, 0, 1]);
        let q = 4 * VERTEX_BYTES;
        assert_eq!(&layer[..q], &original[q..], "up first");
        assert_eq!(&layer[q..], &original[..q], "down last");
    }

    #[test]
    fn a_hidden_group_has_only_quads_seen_from_behind() {
        // Faces in every direction at many places, cameras all round and close to the
        // planes: whatever `shown` leaves out faces away from the camera.
        let mut next = numbers(0x2545_f491);
        let mut layer = Vec::new();
        for _ in 0..300 {
            let d = (next() % 6) as usize;
            let at = std::array::from_fn(|_| (next() % 15) as f32 + (next() % 4) as f32 / 4.0);
            layer.extend(face(d, at));
        }
        let (mut counts, mut planes, mut scratch) = ([0; 7], no_planes(), Vec::new());
        group(&mut layer, &mut scratch, &mut counts, &mut planes);
        let planes = planes_in_blocks(&planes);
        let mut hidden = 0;
        for _ in 0..2000 {
            // Whole and quarter blocks, and a hair either side of them (where the
            // planes are).
            let eye: [f32; 3] = std::array::from_fn(|_| {
                (next() % 40) as f32 - 12.0
                    + (next() % 4) as f32 / 4.0
                    + [0.0, 1e-3, -1e-3][(next() % 3) as usize]
            });
            let bits = shown(&planes, eye);
            let mut first = 0;
            for (slot, &n) in counts.iter().enumerate() {
                let drawn = SLOTS[slot].is_none_or(|d| bits & (1 << d) != 0);
                for i in first..first + n {
                    let q =
                        &layer[i as usize * 4 * VERTEX_BYTES..(i as usize + 1) * 4 * VERTEX_BYTES];
                    if !drawn {
                        hidden += 1;
                        assert!(ahead(q, eye) <= 0.0, "a quad facing {eye:?} left out");
                    }
                }
                first += n;
            }
        }
        assert!(
            hidden > 100_000,
            "the test hid too little to mean anything: {hidden}"
        );
    }

    #[test]
    fn upright_quads_near_a_diagonal_are_grouped_by_it() {
        let at = [3.1, 4.0, 5.2];
        for (diagonal, degrees) in [45.0f32, 135.0, 225.0, 315.0].into_iter().enumerate() {
            let of = |half, off, lean| classify_diagonal(&upright(at, half, degrees + off, lean));
            // A plant's half, a flower's stem, and what rounding may leave of an angle.
            assert_eq!(of(0.636, 0.0, 0.0), Some(diagonal));
            assert_eq!(of(1.0 / 32.0, 0.0, 0.0), Some(diagonal));
            assert_eq!(of(0.636, 0.4, 0.0), Some(diagonal));
            // Turned further, or leaning.
            assert_eq!(of(0.636, 0.6, 0.0), None);
            assert_eq!(of(0.636, -0.6, 0.0), None);
            assert_eq!(of(0.636, 0.0, 0.01), None);
        }
        assert_eq!(classify_diagonal(&face(5, [1.0; 3])), None);
        // Upright on a diagonal, but folded: its triangles face away from each other.
        let bow = quad([
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [1.0, 0.0, 1.0],
        ]);
        assert_eq!(classify_diagonal(&bow), None);
        // A triangle, with two corners in one place, has no second way to face.
        let triangle = quad([
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
        ]);
        assert_eq!(classify_diagonal(&triangle), None);
    }

    #[test]
    fn a_hidden_diagonal_has_only_quads_seen_from_behind() {
        const QUAD: usize = 4 * VERTEX_BYTES;
        let mut next = numbers(0x1b87_3593);
        let mut part = move || (next() >> 8) as f32 / (1u32 << 24) as f32;
        let (mut far, mut far_hidden) = (0, 0);
        for _ in 0..4000 {
            // Few quads, so that the planes are close to them: plants moved by their
            // place, stems, models larger than a block, quads turned off the diagonal or
            // leaning, one or both sides of each.
            let mut layer = Vec::new();
            for _ in 0..1 + (part() * 6.0) as usize {
                let at = [part() * 17.0 - 0.5, part() * 15.0, part() * 17.0 - 0.5];
                let half = [1.0 / 32.0, 0.25, 0.636, 3.0][(part() * 4.0) as usize];
                let off = [0.0, 0.0, 0.3, -0.3, 0.45, 2.0][(part() * 6.0) as usize];
                let lean = if part() < 0.1 { 0.3 } else { 0.0 };
                let degrees = 45.0 + 90.0 * (part() * 4.0).floor() + off;
                let mut front = upright(at, half, degrees, lean);
                if part() < 0.5 {
                    // Cut the other way.
                    front.rotate_left(VERTEX_BYTES);
                }
                layer.extend(front);
                if part() < 0.7 {
                    layer.extend(upright(at, half, degrees + 180.0, -lean));
                }
            }
            let original = layer.clone();
            let (counts, planes) = group_diagonals(&mut layer, &mut Vec::new(), &mut Vec::new());
            // The same quads, each diagonal's together and in their order, the others last.
            let slot = |q: &[u8; QUAD]| classify_diagonal(q).unwrap_or(4);
            let mut sorted = original.as_chunks::<QUAD>().0.to_vec();
            sorted.sort_by_key(slot);
            assert_eq!(layer.as_chunks::<QUAD>().0, sorted);
            for (d, &n) in counts.iter().enumerate() {
                assert_eq!(n as usize, sorted.iter().filter(|q| slot(q) == d).count());
            }

            for _ in 0..40 {
                // Anywhere in and around the section, far away, or up to 500 blocks along
                // a quad's plane and next to nothing before or behind it.
                let (is_far, eye) = match (part() * 3.0) as usize {
                    0 => (
                        false,
                        std::array::from_fn(|_| (part() * 160.0).floor() / 4.0 - 12.0),
                    ),
                    1 => {
                        let (sin, cos) = (part() * std::f32::consts::TAU).sin_cos();
                        let away = 60.0 + part() * 400.0;
                        (
                            true,
                            [8.0 + sin * away, part() * 80.0 - 40.0, 8.0 + cos * away],
                        )
                    }
                    _ => {
                        let q = &sorted[(part() * sorted.len() as f32) as usize];
                        let p = |k: usize, axis: usize| {
                            let at = k * VERTEX_BYTES + 2 * axis;
                            position_of(u16::from_le_bytes([q[at], q[at + 1]]))
                        };
                        // Two corners across from each other.
                        let (x, z) = (p(2, 0) - p(0, 0), p(2, 2) - p(0, 2));
                        let length = x.hypot(z);
                        let along = (part() - 0.5) * 1000.0 / length;
                        let before = [0.0, 1e-3, 1e-2, 0.1, 1.0][(part() * 5.0) as usize]
                            * (part() - 0.5).signum()
                            / length;
                        (
                            false,
                            [
                                p(0, 0) + x * along + z * before,
                                p(0, 1),
                                p(0, 2) + z * along - x * before,
                            ],
                        )
                    }
                };
                let shown = diagonals_shown(&planes, eye);
                for q in &sorted {
                    let d = slot(q);
                    if is_far && d < 4 {
                        far += 1;
                    }
                    if d < 4 && shown & (1 << d) == 0 {
                        far_hidden += u32::from(is_far);
                        assert!(
                            ahead(q, eye) < -f64::from(MARGIN) / 2.0,
                            "a quad {} before {eye:?} left out",
                            ahead(q, eye)
                        );
                    }
                }
            }
        }
        // From afar all but the quads close to edge-on: half of all are seen from behind.
        assert!(
            far > 100_000 && f64::from(far_hidden) > 0.45 * f64::from(far),
            "{far_hidden} of {far} left out"
        );
    }

    #[test]
    fn the_diagonals_runs_cover_what_is_shown_and_little_else() {
        let mut next = numbers(0x9e37_79b9);
        for _ in 0..200_000 {
            let mut count = || [0, 1, 9, 16, 17, 70][(next() >> 8) as usize % 6];
            let split: [u32; 11] = std::array::from_fn(|_| count());
            let [up, east, south, se, ne, nw, sw, other, north, west, down] = split;
            let slanted = se + ne + nw + sw + other;
            let counts = [up, east, south, slanted, north, west, down];
            let (shown, diagonals) = ((next() >> 8) as u8 & 0x3f, (next() >> 8) as u8 & 0xf);
            // By quad: whether it is of a group that is drawn.
            let drawn: Vec<bool> = split
                .iter()
                .enumerate()
                .flat_map(|(slot, &n)| {
                    let on = match slot {
                        3..7 => diagonals & (1 << (slot - 3)) != 0,
                        7 => true,
                        _ => {
                            let direction = SLOTS[if slot < 3 { slot } else { slot - 4 }];
                            shown & (1 << direction.expect("not the middle one")) != 0
                        }
                    };
                    std::iter::repeat_n(on, n as usize)
                })
                .collect();
            for through in [DRAWN_THROUGH_IGPU, DRAWN_THROUGH, u32::MAX] {
                let runs =
                    runs_with_diagonals(&counts, &[se, ne, nw, sw], shown, diagonals, through);
                let mut end = 0;
                for (i, (start, n)) in runs.enumerate() {
                    assert!(n > 0 && start >= end, "runs are apart and in order");
                    assert!(
                        i == 0 || start - end > through,
                        "too few hidden to stop for"
                    );
                    assert!(!drawn[end as usize..start as usize].contains(&true));
                    end = start + n;
                    // It neither starts nor ends with quads that are hidden.
                    assert!(drawn[start as usize] && drawn[end as usize - 1]);
                }
                assert!(!drawn[end as usize..].contains(&true));
            }
        }
    }

    #[test]
    fn runs_draw_through_a_few_hidden_quads_but_not_many() {
        let all = 0b11_1111;
        // Up and down drawn, everything between hidden.
        let ud = (1 << 1) | (1 << 0);
        let few = [100, 10, 10, 0, 10, 10, 100];
        assert_eq!(runs(&few, ud).collect::<Vec<_>>(), [(0, 240)]);
        let many = [100, 30, 30, 0, 30, 30, 100];
        assert_eq!(runs(&many, ud).collect::<Vec<_>>(), [(0, 100), (220, 100)]);
        // Hidden quads at the end are not drawn, however few.
        assert_eq!(
            runs(&[5, 1, 0, 0, 0, 0, 0], 1 << 1).collect::<Vec<_>>(),
            [(0, 5)]
        );
        // Nor at the start.
        assert_eq!(
            runs(&[1, 5, 0, 0, 0, 0, 0], 1 << 5).collect::<Vec<_>>(),
            [(1, 5)]
        );
        assert_eq!(runs(&many, all).collect::<Vec<_>>(), [(0, 320)]);
    }

    #[test]
    fn runs_join_neighbouring_groups_and_step_over_empty_ones() {
        let all = 0b11_1111;
        let counts = [3, 200, 0, 4, 100, 0, 5];
        assert_eq!(runs(&counts, all).collect::<Vec<_>>(), [(0, 312)]);
        // Up, east and south (empty) with the unassigned: one run.
        let ues = (1 << 1) | (1 << 5) | (1 << 3);
        assert_eq!(runs(&counts, ues).collect::<Vec<_>>(), [(0, 207)]);
        // Down, west (empty) and north: the unassigned, then north to down.
        let dwn = (1 << 0) | (1 << 4) | (1 << 2);
        assert_eq!(runs(&counts, dwn).collect::<Vec<_>>(), [(203, 109)]);
        // Up and north only: the five hidden quads after north are not drawn.
        let un = (1 << 1) | (1 << 2);
        assert_eq!(runs(&counts, un).collect::<Vec<_>>(), [(0, 3), (203, 104)]);
        assert_eq!(runs(&[0; 7], all).count(), 0);
        assert_eq!(runs(&[0, 4, 0, 0, 0, 0, 0], 0).count(), 0);
    }
}
