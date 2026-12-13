//! 2D greedy coplanar face merging for uniform-light axis-aligned terrain and flat water
//! quads.
//!
//! Packed 16-byte terrain vertices (`terrain_vertex::Vertex`) that share a plane, facing
//! direction, uniform 4-corner light and colour, and standard 16×16 atlas sprite orientation
//! are merged into larger `W × H` rectangles (`W, H in 1..=16`). Merged quads keep the
//! exact same 16-byte vertex format by encoding `(sprite_x >> 1) | (tile_u << 11)` and
//! `(sprite_y >> 1) | (tile_v << 11)` in `a_uv`, drawn by `TERRAIN_MERGED` pipelines.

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
    let dir = STEPS
        .iter()
        .position(|s| s[axis] == i32::from(sign))? as u8;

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
    let (u_axis, v_axis) = ((axis + 1) % 3, (axis + 2) % 3);
    let sx_half = (key.sprite_orient & 0x7FF) as u16;
    let sy_half = ((key.sprite_orient >> 11) & 0x7FF) as u16;
    let orient = (key.sprite_orient >> 22) as u8;
    let swap = (orient & 1) != 0;
    let flip_u = (orient & 2) != 0;
    let flip_v = (orient & 4) != 0;

    let corners: [(u16, u16); 4] = if sign > 0 {
        [(0, 0), (1, 0), (1, 1), (0, 1)]
    } else {
        [(0, 0), (0, 1), (1, 1), (1, 0)]
    };
    let mut quad = [0u8; QUAD_BYTES];
    for (k, (cu, cv)) in corners.into_iter().enumerate() {
        let mut p = [0u16; 3];
        p[axis] = plane_code;
        p[u_axis] = ORIGIN_CODE + (u0 + cu * w) * BLOCK_CODE;
        p[v_axis] = ORIGIN_CODE + (v0 + cv * h) * BLOCK_CODE;
        let (tile_u, tile_v) = if !swap {
            (
                if !flip_u { cu * w } else { (1 - cu) * w },
                if !flip_v { cv * h } else { (1 - cv) * h },
            )
        } else {
            (
                if !flip_u { cv * h } else { (1 - cv) * h },
                if !flip_v { cu * w } else { (1 - cu) * w },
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
                        while u0 + w < 16
                            && grid[v0 * 16 + u0 + w].is_some_and(|(k, _)| k == key)
                        {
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
                                merged_out,
                                axis,
                                sign,
                                plane_code,
                                u0 as u16,
                                v0 as u16,
                                w as u16,
                                h as u16,
                                key,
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
        // Only merge genuinely large flat water surfaces (e.g., oceans/lakes/wide rivers)
        // so small puddles stay on the lean unmerged pipeline without pipeline switching.
        if quad_count < 64 || sides.len() != quad_count {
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
                    // For `axis = 1` (UP), `u_axis = 2` (Z), `v_axis = 0` (X).
                    emit_merged_quad(
                        &mut self.water_verts,
                        1,
                        1,
                        plane_code,
                        u0 as u16,
                        v0 as u16,
                        w as u16,
                        h as u16,
                        key,
                    );
                    self.water_centres.push(sort::centre(
                        [v0 as f32, y_blocks, u0 as f32],
                        [(v0 + h) as f32, y_blocks, (u0 + w) as f32],
                    ));
                    self.water_sides.push(key.side);
                    u0 += w;
                }
            }
            start = end;
        }

        if self.water_sides.len() * 8 > quad_count {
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
        assert_eq!(facing::classify(&merged), Some((1, position_code(5.0).unwrap())));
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

    #[test]
    fn merges_flat_16x16_ocean_water_into_single_quad() {
        let level = 14.0 + 8.0_f32 / 9.0 - 0.001;
        let mut translucent = Vec::new();
        let mut centres = Vec::new();
        let mut sides = Vec::new();
        let side = sort::side_of(1, 14);
        for x in 0..16 {
            for z in 0..16 {
                translucent.extend_from_slice(&make_up_quad(
                    x,
                    level,
                    z,
                    128,
                    256,
                    0,
                    240,
                    [63, 118, 228, 255],
                ));
                centres.push([f32::from(x) + 0.5, level, f32::from(z) + 0.5]);
                sides.push(side);
            }
        }
        let mut scratch = MergeScratch::default();
        assert!(scratch.merge_translucent_water(&mut translucent, &mut centres, &mut sides));
        assert_eq!(translucent.len(), QUAD_BYTES);
        assert_eq!(centres.len(), 1);
        assert_eq!(sides, vec![side]);
        assert_eq!(centres[0][0], 8.0);
        assert_eq!(centres[0][2], 8.0);
    }
}
