//! 2D greedy coplanar face merging for uniform-light axis-aligned terrain and flat water
//! quads.
//!
//! Packed 16-byte terrain vertices (`terrain_vertex::Vertex`) that share a plane, facing
//! direction, uniform 4-corner light and colour, and standard 16×16 atlas sprite orientation
//! are merged into larger `W × H` rectangles (`W, H in 1..=16`). Merged quads keep the
//! exact same 16-byte vertex format by encoding `(sprite_x >> 1) | (tile_u << 11)` and
//! `(sprite_y >> 1) | (tile_v << 11)` in `a_uv`, drawn by `TERRAIN_MERGED` pipelines.
//!
//! Water's rectangles are not drawn as one quad each but as fans with a corner at every
//! block of their edge ([`emit_water_fan`]): a long edge beside shorter ones leaves holes.

use crate::terrain_vertex::{POSITION_BIAS, POSITION_SCALE, VERTEX_BYTES};

use super::mesher::STEPS;
use super::sort;

const QUAD_BYTES: usize = 4 * VERTEX_BYTES;
const BLOCK_CODE: u16 = POSITION_SCALE as u16; // 2048
const ORIGIN_CODE: u16 = (POSITION_BIAS * POSITION_SCALE) as u16; // 16384
/// 16 texels in 1/8-texel UV codes.
const SPRITE_16_CODES: u16 = 16 * 8;

/// Merging equivalence key for a single 1×1 cell on a plane.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MergeKey {
    /// Low 11 bits: `sx >> 1`, next 11 bits: `sy >> 1`, top 3 bits: UV `orient`.
    sprite_orient: u32,
    light: u16,
    color: u32,
    /// Translucent winding tag (`0` for solid faces).
    side: u8,
}

/// Decoded eligible 1×1 quad on a section plane.
struct Eligible {
    dir: u8,
    plane_code: u16,
    u: u8,
    v: u8,
    key: MergeKey,
}

#[inline]
fn read_u16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

#[inline]
fn read_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

#[inline]
fn write_u16(b: &mut [u8], at: usize, val: u16) {
    let bytes = val.to_le_bytes();
    b[at] = bytes[0];
    b[at + 1] = bytes[1];
}

#[inline]
fn write_u32(b: &mut [u8], at: usize, val: u32) {
    b[at..at + 4].copy_from_slice(&val.to_le_bytes());
}

/// Attempts to decode a 64-byte packed quad as a merge-eligible 1×1 axis-aligned face.
/// When `integer_plane` is true, the constant axis coordinate must lie on an integer block
/// boundary (`0..=16`); when false (flat still water), any constant `UP` plane inside
/// `[0..=16]` blocks is accepted.
fn decode_quad(quad: &[u8; QUAD_BYTES], integer_plane: bool, side: u8) -> Option<Eligible> {
    let light = read_u16(quad, 6);
    let color = read_u32(quad, 8);
    let mut pos = [[0u16; 3]; 4];
    let mut uv = [[0u16; 2]; 4];
    for k in 0..4 {
        let base = k * VERTEX_BYTES;
        if k > 0 && (read_u16(quad, base + 6) != light || read_u32(quad, base + 8) != color) {
            return None;
        }
        pos[k] = [
            read_u16(quad, base),
            read_u16(quad, base + 2),
            read_u16(quad, base + 4),
        ];
        uv[k] = [read_u16(quad, base + 12), read_u16(quad, base + 14)];
    }

    // Must lie in a constant plane along one coordinate axis.
    let axis = (0..3).find(|&a| pos.iter().all(|p| p[a] == pos[0][a]))?;
    let plane_code = pos[0][axis];
    let min_code = ORIGIN_CODE;
    let max_code = ORIGIN_CODE + 16 * BLOCK_CODE;
    if plane_code < min_code || plane_code > max_code {
        return None;
    }
    if integer_plane && ((plane_code - ORIGIN_CODE) & (BLOCK_CODE - 1)) != 0 {
        return None;
    }

    let (u_axis, v_axis) = ((axis + 1) % 3, (axis + 2) % 3);
    // Winding sign (identical to `facing::classify`).
    let normal = |a: [u16; 3], b: [u16; 3], d: [u16; 3]| -> i64 {
        (i64::from(b[u_axis]) - i64::from(a[u_axis]))
            * (i64::from(d[v_axis]) - i64::from(a[v_axis]))
            - (i64::from(b[v_axis]) - i64::from(a[v_axis]))
                * (i64::from(d[u_axis]) - i64::from(a[u_axis]))
    };
    let n1 = normal(pos[0], pos[1], pos[2]);
    let n2 = normal(pos[2], pos[3], pos[0]);
    let sign: i8 = if n1 > 0 && n2 > 0 {
        1
    } else if n1 < 0 && n2 < 0 {
        -1
    } else {
        return None;
    };
    let dir = STEPS.iter().position(|s| s[axis] == i32::from(sign))? as u8;

    // Tangent coordinates must form an exact 1×1 integer block square inside [0..=16]^2.
    let mut ub = [0u16; 4];
    let mut vb = [0u16; 4];
    for k in 0..4 {
        let pu = pos[k][u_axis];
        let pv = pos[k][v_axis];
        if pu < min_code
            || pu > max_code
            || pv < min_code
            || pv > max_code
            || ((pu - ORIGIN_CODE) & (BLOCK_CODE - 1)) != 0
            || ((pv - ORIGIN_CODE) & (BLOCK_CODE - 1)) != 0
        {
            return None;
        }
        ub[k] = (pu - ORIGIN_CODE) >> 11;
        vb[k] = (pv - ORIGIN_CODE) >> 11;
    }
    let u_min = *ub.iter().min().unwrap();
    let u_max = *ub.iter().max().unwrap();
    let v_min = *vb.iter().min().unwrap();
    let v_max = *vb.iter().max().unwrap();
    if u_max != u_min + 1 || v_max != v_min + 1 || u_min >= 16 || v_min >= 16 {
        return None;
    }

    // Standard 16×16 sprite with even atlas origin < 4096.
    let min_u = uv.iter().map(|t| t[0]).min().unwrap();
    let max_u = uv.iter().map(|t| t[0]).max().unwrap();
    let min_v = uv.iter().map(|t| t[1]).min().unwrap();
    let max_v = uv.iter().map(|t| t[1]).max().unwrap();
    if max_u - min_u != SPRITE_16_CODES || max_v - min_v != SPRITE_16_CODES {
        return None;
    }
    // `min_u` is in 1/8-texels; divisible by 16 means even whole texel (`sx & 1 == 0`).
    if (min_u & 15) != 0 || (min_v & 15) != 0 {
        return None;
    }
    let sx_half = u32::from(min_u >> 4);
    let sy_half = u32::from(min_v >> 4);
    if sx_half >= 2048 || sy_half >= 2048 {
        return None;
    }

    // Map each of the 4 canonical square corners (du, dv) -> (tu_bit, tv_bit).
    let mut seen_mask = 0u8;
    let mut corner_uv = [(0u8, 0u8); 4]; // indexed by (dv << 1) | du
    for k in 0..4 {
        let du = (ub[k] - u_min) as usize;
        let dv = (vb[k] - v_min) as usize;
        let idx = (dv << 1) | du;
        if (seen_mask & (1 << idx)) != 0 {
            return None;
        }
        seen_mask |= 1 << idx;
        let tu = if uv[k][0] == min_u {
            0
        } else if uv[k][0] == max_u {
            1
        } else {
            return None;
        };
        let tv = if uv[k][1] == min_v {
            0
        } else if uv[k][1] == max_v {
            1
        } else {
            return None;
        };
        corner_uv[idx] = (tu, tv);
    }
    if seen_mask != 0b1111 {
        return None;
    }
    let (u00, v00) = corner_uv[0];
    let (u10, v10) = corner_uv[1];
    let (u01, v01) = corner_uv[2];
    let (u11, v11) = corner_uv[3];
    let orient = if u00 == u01 && u10 == u11 && u00 != u10 && v00 == v10 && v01 == v11 && v00 != v01
    {
        // Case A: tile_u varies along du, tile_v varies along dv.
        (u00 << 1) | (v00 << 2)
    } else if u00 == u10 && u01 == u11 && u00 != u01 && v00 == v01 && v10 == v11 && v00 != v10 {
        // Case B: tile_u varies along dv, tile_v varies along du (90°/270° rotated).
        1 | (u00 << 1) | (v00 << 2)
    } else {
        return None;
    };

    Some(Eligible {
        dir,
        plane_code,
        u: u_min as u8,
        v: v_min as u8,
        key: MergeKey {
            sprite_orient: sx_half | (sy_half << 11) | (u32::from(orient) << 22),
            light,
            color,
            side,
        },
    })
}

/// Emits one merged 64-byte quad covering `[u0..u0+w] × [v0..v0+h]` on `plane_code`.
#[allow(clippy::too_many_arguments)]
fn emit_merged_quad(
    out: &mut Vec<u8>,
    axis: usize,
    sign: i8,
    plane_code: u16,
    u0: u16,
    v0: u16,
    w: u16,
    h: u16,
    key: MergeKey,
) {
    let corners: [(u16, u16); 4] = if sign > 0 {
        [(0, 0), (w, 0), (w, h), (0, h)]
    } else {
        [(0, 0), (0, h), (w, h), (w, 0)]
    };
    emit_merged_points(out, axis, plane_code, u0, v0, w, h, corners, key);
}

/// Emits one 64-byte quad of the merged kind whose four corners are any four points of the
/// rectangle `[u0..u0+w] × [v0..v0+h]` on `plane_code`, each given as its distance from the
/// rectangle's origin. A corner's place in the tiled sprite follows from its place in the
/// rectangle, so every quad cut out of one rectangle shows the same picture as the
/// rectangle whole.
#[allow(clippy::too_many_arguments)]
fn emit_merged_points(
    out: &mut Vec<u8>,
    axis: usize,
    plane_code: u16,
    u0: u16,
    v0: u16,
    w: u16,
    h: u16,
    points: [(u16, u16); 4],
    key: MergeKey,
) {
    let (u_axis, v_axis) = ((axis + 1) % 3, (axis + 2) % 3);
    let sx_half = (key.sprite_orient & 0x7FF) as u16;
    let sy_half = ((key.sprite_orient >> 11) & 0x7FF) as u16;
    let orient = (key.sprite_orient >> 22) as u8;
    let swap = (orient & 1) != 0;
    let flip_u = (orient & 2) != 0;
    let flip_v = (orient & 4) != 0;
    let mut quad = [0u8; QUAD_BYTES];
    for (k, (du, dv)) in points.into_iter().enumerate() {
        let mut p = [0u16; 3];
        p[axis] = plane_code;
        p[u_axis] = ORIGIN_CODE + (u0 + du) * BLOCK_CODE;
        p[v_axis] = ORIGIN_CODE + (v0 + dv) * BLOCK_CODE;
        let (tile_u, tile_v) = if !swap {
            (
                if !flip_u { du } else { w - du },
                if !flip_v { dv } else { h - dv },
            )
        } else {
            (
                if !flip_u { dv } else { h - dv },
                if !flip_v { du } else { w - du },
            )
        };
        let uv_x = sx_half | (tile_u << 11);
        let uv_y = sy_half | (tile_v << 11);
        let base = k * VERTEX_BYTES;
        write_u16(&mut quad, base, p[0]);
        write_u16(&mut quad, base + 2, p[1]);
        write_u16(&mut quad, base + 4, p[2]);
        write_u16(&mut quad, base + 6, key.light);
        write_u32(&mut quad, base + 8, key.color);
        write_u16(&mut quad, base + 12, uv_x);
        write_u16(&mut quad, base + 14, uv_y);
    }
    out.extend_from_slice(&quad);
}

/// Whether a rectangle of water is worth cutting into a fan (see [`emit_water_fan`]): the
/// fan has one quad for every two blocks of the rectangle's edge, so it is fewer quads than
/// the blocks themselves from 2 × 3 on, and never for a row of single blocks.
fn fan_pays(w: usize, h: usize) -> bool {
    w >= 2 && h >= 2 && w + h < w * h
}

/// Emits a rectangle of flat water, `[u0..u0+w] × [v0..v0+h]` on `plane_code`, as a fan
/// around a point inside it, with a corner at every block along its edge: `w + h` quads.
///
/// One quad over the whole rectangle would be fewer, and leaves holes. Beside a merged
/// rectangle lie smaller ones and single blocks, in this section and in the next, whose
/// corners fall in the middle of its long edge. The GPU fills two triangles without a gap
/// only where they share both ends of an edge: a corner that merely lies on another
/// triangle's edge is not exactly on it once both are rounded to the screen, and now and
/// then a pixel between them belongs to neither. That showed as single pixels of sky or of
/// seabed in the sea, others in every frame. With a corner at every block, every edge here
/// is one that the neighbours have too, whatever they are.
#[allow(clippy::too_many_arguments)]
fn emit_water_fan(
    verts: &mut Vec<u8>,
    centres: &mut Vec<[f32; 3]>,
    sides: &mut Vec<u8>,
    plane_code: u16,
    y_blocks: f32,
    (u0, v0): (u16, u16),
    (w, h): (u16, u16),
    key: MergeKey,
) {
    // Around the edge in the order of a quad's corners: (0, 0), (w, 0), (w, h), (0, h).
    let around = |i: u16| -> (u16, u16) {
        let i = i % (2 * (w + h));
        if i < w {
            (i, 0)
        } else if i < w + h {
            (w, i - w)
        } else if i < 2 * w + h {
            (2 * w + h - i, h)
        } else {
            (0, 2 * (w + h) - i)
        }
    };
    let middle = (w / 2, h / 2);
    for i in (0..2 * (w + h)).step_by(2) {
        // The two triangles of a quad are its corners 0, 1, 2 and 2, 3, 0: both hold the
        // middle and one block of the edge.
        let points = [
            around(i),
            around(i + 1),
            middle,
            around(i + 2 * (w + h) - 1),
        ];
        emit_merged_points(verts, 1, plane_code, u0, v0, w, h, points, key);
        let (lo, hi) = points
            .iter()
            .fold(((u16::MAX, u16::MAX), (0, 0)), |(lo, hi), p| {
                (
                    (lo.0.min(p.0), lo.1.min(p.1)),
                    (hi.0.max(p.0), hi.1.max(p.1)),
                )
            });
        // For `axis = 1` (UP), `u_axis = 2` (Z), `v_axis = 0` (X).
        centres.push(sort::centre(
            [f32::from(v0 + lo.1), y_blocks, f32::from(u0 + lo.0)],
            [f32::from(v0 + hi.1), y_blocks, f32::from(u0 + hi.0)],
        ));
        sides.push(key.side);
    }
}

/// Reusable scratch storage for greedy merging on a mesh worker thread (zero per-section
/// heap allocations after warm-up).
#[derive(Default)]
pub(crate) struct MergeScratch {
    /// Per `(dir, slice)` index list of eligible quads: `(dir * 17 + slice) -> Vec<(u, v, quad_idx, MergeKey)>`.
    /// Stored flat as `(bucket, u, v, quad_idx, MergeKey)` sorted by bucket only when non-empty.
    entries: Vec<(u16, u8, u8, u32, MergeKey)>,
    /// Bitset marking original solid quads consumed into `merged_out`.
    #[cfg(test)]
    consumed: Vec<u64>,
    /// Temp output for translucent water merging.
    water_verts: Vec<u8>,
    water_centres: Vec<[f32; 3]>,
    water_sides: Vec<u8>,
}

impl MergeScratch {
    /// Greedily merges coplanar uniform-light axis-aligned solid quads (`W * H >= 2`) from
    /// `solid` into `merged_out`, compacting `solid` in place to leave only unmerged quads.
    /// Returns the number of merged quads emitted into `merged_out`.
    #[cfg(test)]
    pub fn merge_solid(&mut self, solid: &mut Vec<u8>, merged_out: &mut Vec<u8>) -> u32 {
        merged_out.clear();
        let quad_count = solid.len() / QUAD_BYTES;
        if quad_count < 2 {
            return 0;
        }
        self.entries.clear();
        for (idx, quad) in solid.as_chunks::<QUAD_BYTES>().0.iter().enumerate() {
            if let Some(e) = decode_quad(quad, true, 0) {
                let slice = (e.plane_code - ORIGIN_CODE) >> 11;
                let bucket = u16::from(e.dir) * 17 + slice;
                self.entries.push((bucket, e.u, e.v, idx as u32, e.key));
            }
        }
        if self.entries.len() < 2 {
            return 0;
        }
        self.entries.sort_unstable_by_key(|e| e.0);

        let words = quad_count.div_ceil(64);
        self.consumed.clear();
        self.consumed.resize(words, 0);
        let mut any_merged = false;
        let mut merged_quads = 0u32;

        let mut start = 0;
        while start < self.entries.len() {
            let bucket = self.entries[start].0;
            let mut end = start + 1;
            while end < self.entries.len() && self.entries[end].0 == bucket {
                end += 1;
            }
            if end - start >= 2 {
                let dir = (bucket / 17) as usize;
                let slice = bucket % 17;
                let axis = [1, 1, 2, 2, 0, 0][dir];
                let sign: i8 = if STEPS[dir][axis] > 0 { 1 } else { -1 };
                let plane_code = ORIGIN_CODE + slice * BLOCK_CODE;

                let mut grid: [Option<(MergeKey, u32)>; 256] = [None; 256];
                let mut dup = [false; 256];
                for &(_, u, v, idx, key) in &self.entries[start..end] {
                    let cell = usize::from(v) * 16 + usize::from(u);
                    if grid[cell].is_some() || dup[cell] {
                        // Two overlapping solid quads at the same cell: keep both unmerged.
                        grid[cell] = None;
                        dup[cell] = true;
                    } else {
                        grid[cell] = Some((key, idx));
                    }
                }
                for v0 in 0..16usize {
                    let mut u0 = 0usize;
                    while u0 < 16 {
                        let Some((key, first_idx)) = grid[v0 * 16 + u0] else {
                            u0 += 1;
                            continue;
                        };
                        let mut w = 1usize;
                        while u0 + w < 16 && grid[v0 * 16 + u0 + w].is_some_and(|(k, _)| k == key) {
                            w += 1;
                        }
                        let mut h = 1usize;
                        'grow_h: while v0 + h < 16 {
                            let row = (v0 + h) * 16;
                            for du in 0..w {
                                if !grid[row + u0 + du].is_some_and(|(k, _)| k == key) {
                                    break 'grow_h;
                                }
                            }
                            h += 1;
                        }
                        if w * h >= 2 {
                            any_merged = true;
                            merged_quads += 1;
                            for dv in 0..h {
                                let row = (v0 + dv) * 16;
                                for du in 0..w {
                                    let idx = grid[row + u0 + du].take().unwrap().1 as usize;
                                    self.consumed[idx >> 6] |= 1u64 << (idx & 63);
                                }
                            }
                            emit_merged_quad(
                                merged_out, axis, sign, plane_code, u0 as u16, v0 as u16, w as u16,
                                h as u16, key,
                            );
                        } else {
                            let _ = first_idx;
                            grid[v0 * 16 + u0] = None;
                        }
                        u0 += w;
                    }
                }
            }
            start = end;
        }

        if any_merged {
            let mut write = 0usize;
            for idx in 0..quad_count {
                if (self.consumed[idx >> 6] & (1u64 << (idx & 63))) == 0 {
                    if write != idx {
                        solid.copy_within(
                            idx * QUAD_BYTES..(idx + 1) * QUAD_BYTES,
                            write * QUAD_BYTES,
                        );
                    }
                    write += 1;
                }
            }
            solid.truncate(write * QUAD_BYTES);
        }
        merged_quads
    }

    /// Greedily merges a section's translucent layer when **every** translucent quad is an
    /// eligible flat horizontal `UP` fluid quad (e.g., open oceans, lakes, rivers).
    /// Returns `true` if the translucent buffer was replaced with merged quads (strictly
    /// fewer quads than the input), updating `centres` and `sides` to match.
    pub fn merge_translucent_water(
        &mut self,
        translucent: &mut Vec<u8>,
        centres: &mut Vec<[f32; 3]>,
        sides: &mut Vec<u8>,
    ) -> bool {
        let quad_count = translucent.len() / QUAD_BYTES;
        // Merged and unmerged translucent sections share one unified pipeline, so even
        // small flat water surfaces (4+ quads) benefit from merging.
        if quad_count < 4 || sides.len() != quad_count {
            return false;
        }
        self.entries.clear();
        for (idx, (quad, &side)) in translucent
            .as_chunks::<QUAD_BYTES>()
            .0
            .iter()
            .zip(sides.iter())
            .enumerate()
        {
            let Some(e) = decode_quad(quad, false, side) else {
                return false;
            };
            // Only flat UP faces (`dir == 1`).
            if e.dir != 1 {
                return false;
            }
            self.entries
                .push((e.plane_code, e.u, e.v, idx as u32, e.key));
        }
        self.entries.sort_unstable_by_key(|e| e.0);

        self.water_verts.clear();
        self.water_centres.clear();
        self.water_sides.clear();

        let mut start = 0;
        while start < self.entries.len() {
            let plane_code = self.entries[start].0;
            let mut end = start + 1;
            while end < self.entries.len() && self.entries[end].0 == plane_code {
                end += 1;
            }
            let y_blocks = f32::from(plane_code) / POSITION_SCALE - POSITION_BIAS;
            let mut grid: [Option<MergeKey>; 256] = [None; 256];
            for &(_, u, v, _, key) in &self.entries[start..end] {
                let cell = usize::from(v) * 16 + usize::from(u);
                if grid[cell].is_some() {
                    // Duplicate overlapping quad on same plane: bail out to unmerged path.
                    return false;
                }
                grid[cell] = Some(key);
            }
            for v0 in 0..16usize {
                let mut u0 = 0usize;
                while u0 < 16 {
                    let Some(key) = grid[v0 * 16 + u0] else {
                        u0 += 1;
                        continue;
                    };
                    let mut w = 1usize;
                    while u0 + w < 16 && grid[v0 * 16 + u0 + w] == Some(key) {
                        w += 1;
                    }
                    let mut h = 1usize;
                    'grow_h: while v0 + h < 16 {
                        let row = (v0 + h) * 16;
                        for du in 0..w {
                            if grid[row + u0 + du] != Some(key) {
                                break 'grow_h;
                            }
                        }
                        h += 1;
                    }
                    for dv in 0..h {
                        let row = (v0 + dv) * 16;
                        for du in 0..w {
                            grid[row + u0 + du] = None;
                        }
                    }
                    if fan_pays(w, h) {
                        emit_water_fan(
                            &mut self.water_verts,
                            &mut self.water_centres,
                            &mut self.water_sides,
                            plane_code,
                            y_blocks,
                            (u0 as u16, v0 as u16),
                            (w as u16, h as u16),
                            key,
                        );
                    } else {
                        // Too narrow for a fan: its blocks one by one, as they came.
                        for (cu, cv) in
                            (0..w).flat_map(|du| (0..h).map(move |dv| (u0 + du, v0 + dv)))
                        {
                            emit_merged_quad(
                                &mut self.water_verts,
                                1,
                                1,
                                plane_code,
                                cu as u16,
                                cv as u16,
                                1,
                                1,
                                key,
                            );
                            // For `axis = 1` (UP), `u_axis = 2` (Z), `v_axis = 0` (X).
                            self.water_centres.push(sort::centre(
                                [cv as f32, y_blocks, cu as f32],
                                [(cv + 1) as f32, y_blocks, (cu + 1) as f32],
                            ));
                            self.water_sides.push(key.side);
                        }
                    }
                    u0 += w;
                }
            }
            start = end;
        }

        if self.water_sides.len() * 2 > quad_count {
            return false;
        }
        translucent.clear();
        translucent.extend_from_slice(&self.water_verts);
        centres.clear();
        centres.extend_from_slice(&self.water_centres);
        sides.clear();
        sides.extend_from_slice(&self.water_sides);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::facing;
    use crate::terrain_vertex::{Vertex, position_code, uv_code};

    #[allow(clippy::too_many_arguments)]
    fn make_up_quad(
        x: u16,
        y: f32,
        z: u16,
        sx: u16,
        sy: u16,
        block_light: u8,
        sky_light: u8,
        colour: [u8; 4],
    ) -> [u8; QUAD_BYTES] {
        let yc = position_code(y).unwrap();
        let x0 = position_code(f32::from(x)).unwrap();
        let x1 = position_code(f32::from(x + 1)).unwrap();
        let z0 = position_code(f32::from(z)).unwrap();
        let z1 = position_code(f32::from(z + 1)).unwrap();
        let u0 = uv_code(f32::from(sx)).unwrap();
        let u1 = uv_code(f32::from(sx + 16)).unwrap();
        let v0 = uv_code(f32::from(sy)).unwrap();
        let v1 = uv_code(f32::from(sy + 16)).unwrap();
        // Standard UP winding (CCW viewed from +Y): (x0,z0), (x0,z1), (x1,z1), (x1,z0).
        let verts = [
            Vertex {
                position: [x0, yc, z0],
                block_light,
                sky_light,
                colour,
                uv: [u0, v0],
            },
            Vertex {
                position: [x0, yc, z1],
                block_light,
                sky_light,
                colour,
                uv: [u0, v1],
            },
            Vertex {
                position: [x1, yc, z1],
                block_light,
                sky_light,
                colour,
                uv: [u1, v1],
            },
            Vertex {
                position: [x1, yc, z0],
                block_light,
                sky_light,
                colour,
                uv: [u1, v0],
            },
        ];
        let mut buf = Vec::with_capacity(QUAD_BYTES);
        for v in verts {
            v.pack(&mut buf);
        }
        buf.try_into().unwrap()
    }

    #[test]
    fn merges_uniform_solid_floor_and_preserves_facing_and_uv_tiles() {
        let mut solid = Vec::new();
        for x in 0..4 {
            for z in 0..3 {
                solid.extend_from_slice(&make_up_quad(x, 5.0, z, 32, 64, 0, 240, [255; 4]));
            }
        }
        // Plus one different-light block that must stay unmerged.
        solid.extend_from_slice(&make_up_quad(10, 5.0, 10, 32, 64, 0, 128, [255; 4]));
        let mut merged = Vec::new();
        let mut scratch = MergeScratch::default();
        let count = scratch.merge_solid(&mut solid, &mut merged);
        assert_eq!(count, 1);
        assert_eq!(merged.len(), QUAD_BYTES);
        assert_eq!(solid.len(), QUAD_BYTES);
        // Facing classification must agree: UP (1) at plane y = 5.0.
        assert_eq!(
            facing::classify(&merged),
            Some((1, position_code(5.0).unwrap()))
        );
        // Check packed sprite origin (32 >> 1 = 16, 64 >> 1 = 32) and tile extents (4, 3).
        let mut max_tu = 0;
        let mut max_tv = 0;
        for k in 0..4 {
            let base = k * VERTEX_BYTES;
            let uv_x = read_u16(&merged, base + 12);
            let uv_y = read_u16(&merged, base + 14);
            assert_eq!(uv_x & 0x7FF, 16);
            assert_eq!(uv_y & 0x7FF, 32);
            max_tu = max_tu.max(uv_x >> 11);
            max_tv = max_tv.max(uv_y >> 11);
        }
        assert_eq!((max_tu, max_tv), (4, 3));
    }

    const LEVEL: f32 = 14.0 + 8.0_f32 / 9.0 - 0.001;

    /// The section's flat water over the blocks `wet` says are water, merged.
    fn merged_water(wet: impl Fn(u16, u16) -> bool) -> (bool, Vec<u8>, Vec<[f32; 3]>, Vec<u8>) {
        merged_water_laid(wet, false)
    }

    /// The same with the sprite as `make_up_quad` lays it, or `turned`: its two axes
    /// exchanged.
    fn merged_water_laid(
        wet: impl Fn(u16, u16) -> bool,
        turned: bool,
    ) -> (bool, Vec<u8>, Vec<[f32; 3]>, Vec<u8>) {
        let mut translucent = Vec::new();
        let mut centres = Vec::new();
        let mut sides = Vec::new();
        let side = sort::side_of(1, 14);
        for x in 0..16 {
            for z in 0..16 {
                if !wet(x, z) {
                    continue;
                }
                let mut quad = make_up_quad(x, LEVEL, z, 128, 256, 0, 240, [63, 118, 228, 255]);
                if turned {
                    // The corners (x0, z1) and (x1, z0) take each other's place in the sprite.
                    let (first, third) = (VERTEX_BYTES + 12, 3 * VERTEX_BYTES + 12);
                    for k in 0..4 {
                        quad.swap(first + k, third + k);
                    }
                }
                translucent.extend_from_slice(&quad);
                centres.push([f32::from(x) + 0.5, LEVEL, f32::from(z) + 0.5]);
                sides.push(side);
            }
        }
        let mut scratch = MergeScratch::default();
        let merged = scratch.merge_translucent_water(&mut translucent, &mut centres, &mut sides);
        (merged, translucent, centres, sides)
    }

    /// A corner of a merged quad: where it is in the section (x, z, in blocks) and in the
    /// tiled sprite.
    type Corner = ([i32; 2], [i32; 2]);

    /// The triangles the GPU draws for merged quads: corners 0, 1, 2 and 2, 3, 0 of each.
    fn triangles(quads: &[u8]) -> Vec<[Corner; 3]> {
        let mut out = Vec::new();
        for quad in quads.as_chunks::<QUAD_BYTES>().0 {
            let corner = |k: usize| -> Corner {
                let at = k * VERTEX_BYTES;
                let block = |code: u16| i32::from(code - ORIGIN_CODE) / i32::from(BLOCK_CODE);
                assert_eq!((read_u16(quad, at) - ORIGIN_CODE) % BLOCK_CODE, 0);
                assert_eq!((read_u16(quad, at + 4) - ORIGIN_CODE) % BLOCK_CODE, 0);
                (
                    [block(read_u16(quad, at)), block(read_u16(quad, at + 4))],
                    [
                        i32::from(read_u16(quad, at + 12) >> 11),
                        i32::from(read_u16(quad, at + 14) >> 11),
                    ],
                )
            };
            out.push([corner(0), corner(1), corner(2)]);
            out.push([corner(2), corner(3), corner(0)]);
        }
        out
    }

    /// Twice a triangle's area, positive when its corners turn the way a block's own
    /// upward face does.
    fn doubled_area(t: &[Corner; 3]) -> i32 {
        let [a, b, c] = [t[0].0, t[1].0, t[2].0];
        // (x0, z0), (x0, z1), (x1, z1) is the turn of an upward face.
        (b[1] - a[1]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[1] - a[1])
    }

    /// What the GPU needs to fill merged water without a hole and without drawing a pixel
    /// twice: every block that is water covered once, and no corner lying in the middle of
    /// another triangle's edge.
    fn assert_watertight(quads: &[u8], wet: impl Fn(u16, u16) -> bool) {
        let triangles = triangles(quads);
        let mut area = 0;
        for t in &triangles {
            let a = doubled_area(t);
            assert!(a > 0, "a triangle with no area or turned over: {t:?}");
            area += a;
        }
        let blocks = (0..16)
            .flat_map(|x| (0..16).map(move |z| (x, z)))
            .filter(|&(x, z)| wet(x, z))
            .count() as i32;
        assert_eq!(area, 2 * blocks, "the triangles' area is the water's");
        // A point in every block: in one triangle if the block is water, in none if not.
        // It is a 17th and a 19th of a block from the block's corner, counted in 323rds:
        // no line between two corners of blocks in a section passes through such a point,
        // so it is never on an edge.
        for x in 0..16u16 {
            for z in 0..16u16 {
                let p = [323 * i32::from(x) + 19, 323 * i32::from(z) + 17];
                let inside = triangles
                    .iter()
                    .filter(|t| {
                        (0..3).all(|k| {
                            let (a, b) = (t[k].0, t[(k + 1) % 3].0);
                            let (a, b) = ([323 * a[0], 323 * a[1]], [323 * b[0], 323 * b[1]]);
                            (b[1] - a[1]) * (p[0] - a[0]) - (b[0] - a[0]) * (p[1] - a[1]) > 0
                        })
                    })
                    .count();
                assert_eq!(inside, usize::from(wet(x, z)), "block {x} {z}");
            }
        }
        // No corner in the middle of an edge, of any triangle.
        let corners: Vec<[i32; 2]> = triangles.iter().flatten().map(|c| c.0).collect();
        for t in &triangles {
            for k in 0..3 {
                let (a, b) = (t[k].0, t[(k + 1) % 3].0);
                for p in &corners {
                    let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                    let along = (p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1]);
                    let whole = (b[0] - a[0]).pow(2) + (b[1] - a[1]).pow(2);
                    assert!(
                        cross != 0 || along <= 0 || along >= whole,
                        "the corner {p:?} lies within the edge {a:?} to {b:?}"
                    );
                }
            }
        }
    }

    /// The sprite repeats block by block: a corner's place in it is its place in the
    /// section, but for where the rectangle begins. Its first axis goes with x as
    /// `make_up_quad` lays it, and with z when it is `turned`.
    fn assert_tiled(quads: &[u8], turned: bool) {
        let (first, second) = if turned { (1, 0) } else { (0, 1) };
        for t in &triangles(quads) {
            let shift = [t[0].1[0] - t[0].0[first], t[0].1[1] - t[0].0[second]];
            for (at, tile) in t {
                assert_eq!([tile[0] - at[first], tile[1] - at[second]], shift, "{t:?}");
                assert!((0..=16).contains(&tile[0]) && (0..=16).contains(&tile[1]));
            }
        }
    }

    #[test]
    fn a_sections_sea_is_a_fan_with_a_corner_at_every_block_of_its_edge() {
        let (merged, quads, centres, sides) = merged_water(|_, _| true);
        assert!(merged);
        // One quad for every two blocks of the edge: 32, where the blocks were 256.
        assert_eq!(quads.len(), 32 * QUAD_BYTES);
        assert_eq!(centres.len(), 32);
        assert_eq!(sides, vec![sort::side_of(1, 14); 32]);
        assert_watertight(&quads, |_, _| true);
        assert_tiled(&quads, false);
        // Every block along the section's edge has a triangle of its own there, so the
        // next section's water meets it corner for corner whatever that is merged into.
        let triangles = triangles(&quads);
        for i in 0..16 {
            for edge in [
                [[0, i], [0, i + 1]],
                [[16, i], [16, i + 1]],
                [[i, 0], [i + 1, 0]],
                [[i, 16], [i + 1, 16]],
            ] {
                assert!(
                    triangles
                        .iter()
                        .any(|t| edge.iter().all(|p| t.iter().any(|c| c.0 == *p))),
                    "no triangle on {edge:?}"
                );
            }
        }
        // The quads' centres are where the quads are.
        assert!(centres.iter().all(|c| (c[1] - LEVEL).abs() < 0.001
            && (0.0..=16.0).contains(&c[0])
            && (0.0..=16.0).contains(&c[2])));
        assert!(centres.iter().any(|c| c[0] <= 4.0) && centres.iter().any(|c| c[0] >= 12.0));
    }

    #[test]
    fn water_merged_beside_water_left_alone_shares_every_corner() {
        // A shore across the section, a pillar in the sea and a pond of one block: large
        // rectangles, narrow ones and single blocks side by side.
        let wet = |x: u16, z: u16| (x + z / 3 < 13 && (x, z) != (5, 6)) || (x, z) == (15, 15);
        let (merged, quads, centres, sides) = merged_water(wet);
        assert!(merged);
        assert_eq!(centres.len(), quads.len() / QUAD_BYTES);
        assert_eq!(sides.len(), centres.len());
        assert_watertight(&quads, wet);
        assert_tiled(&quads, false);
        // And with the sprite laid the other way.
        let (merged, turned, ..) = merged_water_laid(wet, true);
        assert!(merged);
        assert_eq!(turned.len(), quads.len());
        assert_watertight(&turned, wet);
        assert_tiled(&turned, true);
    }

    #[test]
    fn a_fan_is_made_only_where_it_is_fewer_quads() {
        assert!(!fan_pays(1, 16) && !fan_pays(16, 1) && !fan_pays(2, 2));
        assert!(fan_pays(2, 3) && fan_pays(3, 2) && fan_pays(3, 3) && fan_pays(16, 16));
        // A canal two blocks wide gains too little to be merged at all, and stays as it was.
        let (merged, quads, ..) = merged_water(|x, _| x < 2);
        assert!(!merged);
        assert_eq!(quads.len(), 32 * QUAD_BYTES);
        // Three wide: a fan of 19 quads for its 48 blocks.
        let (merged, quads, ..) = merged_water(|x, _| x < 3);
        assert!(merged);
        assert_eq!(quads.len(), 19 * QUAD_BYTES);
        assert_watertight(&quads, |x, _| x < 3);
    }
}
