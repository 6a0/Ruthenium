//! The order a section's translucent quads are drawn in: farthest from the camera first,
//! as 26.3 sorts them (`VertexSorting.byDistance`, `MeshData.SortState`), and when a
//! section's order is worked out again (`TranslucencyPointOfView`,
//! `LevelRenderer.scheduleResort`).
//!
//! A quad stands for the point half-way between its first and third corners. The quads
//! are sorted by that point's distance from the camera with a stable sort, so quads at
//! the same distance (a fluid's face and its other side) keep the order they were
//! meshed in. Only indices move: the vertices stay where they are.

use ruthenium_javamath::mth;
use ruthenium_sim::scene::SectionKey;

use crate::terrain_vertex::position_code;

/// Quads a section's translucent layer can have with 16-bit indices; more are drawn
/// with 32-bit ones.
pub(crate) const NARROW_QUADS: usize = 1 << 14;

/// Which winding(s) a translucent quad needs based on camera position:
/// - `SIDE_FRONT`: single-sided quad (glass, ice, fluid underside/overlay) — front winding only.
/// - `SIDE_BOTH`: sloped double-sided fluid top — always emit both windings over the 4 vertices.
/// - `2 + slot * 16 + coord`: axis-aligned double-sided fluid face (`UP`, `NORTH`, `SOUTH`,
///   `WEST`, `EAST` at block `coord` in `0..16`) — emit only the camera-facing winding when
///   more than 1 block clear of the plane, or both windings within 1 block.
pub(crate) const SIDE_FRONT: u8 = 0;
pub(crate) const SIDE_BOTH: u8 = 1;

/// Encodes an axis-aligned double-sided fluid face's direction (`1..=5`: UP, NORTH,
/// SOUTH, WEST, EAST) and section-local block coordinate (`0..16`) into a single byte.
pub(crate) fn side_of(direction: usize, coord: i32) -> u8 {
    let slot = match direction {
        1 => 0u8, // UP (+Y)
        2 => 1u8, // NORTH (-Z)
        3 => 2u8, // SOUTH (+Z)
        4 => 3u8, // WEST (-X)
        _ => 4u8, // EAST (+X)
    };
    2 + (slot << 4) + (coord as u8 & 15)
}

/// Where the camera is from a section, along each axis: in a section before it (-1),
/// level with it (0) or after it (1).
pub(crate) type PointOfView = [i8; 3];

/// `TranslucencyPointOfView.of`.
pub(crate) fn point_of_view(camera: [f64; 3], section: SectionKey) -> PointOfView {
    std::array::from_fn(|i| ((mth::floor(camera[i]) >> 4) - section[i]).clamp(-1, 1) as i8)
}

/// `isAxisAligned`: the camera is level with the section along some axis, where every
/// block it moves can change which quad is before which.
pub(crate) fn axis_aligned(pov: PointOfView) -> bool {
    pov.contains(&0)
}

/// Detects when a section's translucent quads all lie on a single non-overlapping plane
/// (either a single `SIDE_FRONT` quad, or any number of coplanar axis-aligned fluid faces
/// sharing the same `side` tag and plane coordinate). Returns that shared `side` tag so
/// [`needs_sort_plane`] can skip redundant resorts.
pub(crate) fn single_plane_side(centres: &[[f32; 3]], sides: &[u8]) -> Option<u8> {
    let &first = sides.first()?;
    if first == SIDE_BOTH {
        return None;
    }
    if first == SIDE_FRONT {
        return (sides.len() == 1).then_some(SIDE_FRONT);
    }
    if sides.iter().any(|&s| s != first) {
        return None;
    }
    let axis = match (first - 2) >> 4 {
        0 => 1, // UP (+Y)
        1 | 2 => 2,
        _ => 0,
    };
    let plane = centres[0][axis];
    if centres.iter().all(|c| c[axis] == plane) {
        Some(first)
    } else {
        None
    }
}

/// Canonical world-space plane identifier for a section whose translucent quads all lie
/// on a single axis-aligned fluid plane (`single_plane >= 2`). Disjoint sections sharing
/// the exact same key lie on the same mathematical plane and never overlap on screen from
/// any perspective camera. The plane is the one that is drawn, by its position code: a
/// merged surface's height is read back from its vertices, an unmerged one's is the
/// fluid's own, which is not the same number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CoplanarKey {
    axis: u8,
    section: i32,
    code: u16,
}

/// Computes the canonical [`CoplanarKey`] for a section's translucent quads, if they all
/// lie on one axis-aligned fluid plane (`single_plane >= 2`).
pub(crate) fn coplanar_key(
    section: SectionKey,
    single_plane: Option<u8>,
    centres: &[[f32; 3]],
) -> Option<CoplanarKey> {
    let side = single_plane?;
    if side < 2 {
        return None;
    }
    let axis = match (side - 2) >> 4 {
        0 => 1usize, // UP (+Y)
        1 | 2 => 2,  // NORTH/SOUTH (Z)
        _ => 0,      // WEST/EAST (X)
    };
    let code = position_code(centres.first()?[axis])?;
    Some(CoplanarKey {
        axis: axis as u8,
        section: section[axis],
        code,
    })
}

/// Like [`needs_sort`], but never sorts single-plane sections (such as flat ocean water):
/// their quads don't overlap, and both windings of them are drawn from the start
/// ([`Sorter::indices`]). Were only the one facing the camera drawn, the surface would be
/// missing from when the camera crosses it until its turn to be sorted again comes.
pub(crate) fn needs_sort_plane(
    camera: [f64; 3],
    section: SectionKey,
    sorted_at: [i32; 3],
    sorted_from: PointOfView,
    single_plane: Option<u8>,
) -> bool {
    if single_plane.is_some() {
        return false;
    }
    needs_sort(camera, section, sorted_at, sorted_from)
}

/// Whether a section's quads are sorted again: its order was made for the camera in
/// the block `sorted_at` with the point of view `sorted_from`, and the camera is at
/// `camera` now. They are when the point of view is another, or when the camera is in
/// another block and level with the section along some axis. (Vanilla asks the second
/// of the frame before, not of the section's last sort, so a section that comes into
/// view keeps a stale order until the camera next leaves its block; and it also
/// schedules sections near the camera on every block, whose task then does nothing
/// unless one of the two holds.)
pub(crate) fn needs_sort(
    camera: [f64; 3],
    section: SectionKey,
    sorted_at: [i32; 3],
    sorted_from: PointOfView,
) -> bool {
    let pov = point_of_view(camera, section);
    pov != sorted_from || (axis_aligned(pov) && camera.map(mth::floor) != sorted_at)
}

/// The camera in blocks from a section's corner, as the sort has it
/// (`createVertexSorting`).
pub(crate) fn eye(camera: [f64; 3], section: SectionKey) -> [f32; 3] {
    std::array::from_fn(|i| (camera[i] - f64::from(section[i] << 4)) as f32)
}

/// The point a quad is sorted by (`MeshData.decodeQuadCentroids`): half-way between its
/// first and its third corner.
pub(crate) fn centre(first: [f32; 3], third: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| (first[i] + third[i]) / 2.0)
}

/// Sorts quads; keeps its scratch memory between sorts.
#[derive(Debug, Default)]
pub(crate) struct Sorter {
    /// Packed `((!dist.to_bits() as u64) << 32) | (idx as u64)` keys for allocation-free
    /// unstable sort with exact descending-distance, ascending-index tie order.
    keys: Vec<u64>,
    order: Vec<u32>,
}

impl Sorter {
    /// The quads with these centres in the order they are drawn in from `eye` (both in
    /// blocks from the section's corner): the farthest first.
    pub fn order(&mut self, centres: &[[f32; 3]], eye: [f32; 3]) -> &[u32] {
        self.keys.clear();
        self.keys.reserve(centres.len());
        // `Vector3f.distanceSquared`: x's square added to the sum of the other two.
        // Squared distances are non-negative finite floats (or +inf), so inverted bit
        // order matches `f32::total_cmp` descending; the low 32 bits preserve original
        // index order on ties without heap-allocating merge sort scratch.
        for (i, c) in centres.iter().enumerate() {
            let (dx, dy, dz) = (eye[0] - c[0], eye[1] - c[1], eye[2] - c[2]);
            let d2 = dx * dx + (dy * dy + dz * dz);
            let bits = if d2.is_nan() { 0u32 } else { !d2.to_bits() };
            self.keys.push((u64::from(bits) << 32) | (i as u64));
        }
        self.keys.sort_unstable();
        self.order.clear();
        self.order.extend(self.keys.iter().map(|&k| k as u32));
        &self.order
    }

    /// The indices that draw the quads in that order, two triangles each over the
    /// quad's first diagonal: 16 bits each for up to [`NARROW_QUADS`] quads, else 32.
    /// Axis-aligned double-sided fluid faces (`sides`) emit only the camera-facing
    /// winding when the camera is more than 1 block clear of the face's plane, and both
    /// windings over the same 4 vertices within 1 block (or for sloped fluid tops, or when
    /// all the quads lie in one plane: they are not sorted again).
    /// Returns the number of indices written.
    pub fn indices(
        &mut self,
        centres: &[[f32; 3]],
        sides: &[u8],
        eye: [f32; 3],
        out: &mut Vec<u8>,
    ) -> u32 {
        debug_assert_eq!(centres.len(), sides.len());
        let wide = centres.len() > NARROW_QUADS;
        let eye_block = [
            eye[0].floor() as i32,
            eye[1].floor() as i32,
            eye[2].floor() as i32,
        ];
        out.clear();
        out.reserve(index_bytes(centres.len()));
        let one_plane = single_plane_side(centres, sides).is_some_and(|s| s > SIDE_BOTH);
        let mut count = 0u32;
        for &quad in self.order(centres, eye) {
            let side = sides[quad as usize];
            let (front, back) = if side == SIDE_FRONT {
                (true, false)
            } else if side == SIDE_BOTH || one_plane {
                (true, true)
            } else {
                let tag = side - 2;
                let slot = tag >> 4;
                let b = i32::from(tag & 15);
                let (axis, sign) = match slot {
                    0 => (1, 1),  // UP (+Y)
                    1 => (2, -1), // NORTH (-Z)
                    2 => (2, 1),  // SOUTH (+Z)
                    3 => (0, -1), // WEST (-X)
                    _ => (0, 1),  // EAST (+X)
                };
                let delta = (eye_block[axis] - b) * sign;
                if delta > 1 {
                    (true, false)
                } else if delta < -1 {
                    (false, true)
                } else {
                    (true, true)
                }
            };
            let base = quad * 4;
            let mut emit = |corners: [u32; 6]| {
                if wide {
                    let mut buf = [0u8; 24];
                    for (slot, c) in buf.as_chunks_mut::<4>().0.iter_mut().zip(corners) {
                        *slot = (base + c).to_le_bytes();
                    }
                    out.extend_from_slice(&buf);
                } else {
                    let mut buf = [0u8; 12];
                    for (slot, c) in buf.as_chunks_mut::<2>().0.iter_mut().zip(corners) {
                        *slot = ((base + c) as u16).to_le_bytes();
                    }
                    out.extend_from_slice(&buf);
                }
                count += 6;
            };
            if front {
                emit([0, 1, 2, 2, 3, 0]);
            }
            if back {
                emit([0, 3, 2, 2, 1, 0]);
            }
        }
        count
    }
}

/// Bytes of the indices of so many translucent quads.
pub(crate) fn index_bytes(quads: usize) -> usize {
    quads * 6 * if quads > NARROW_QUADS { 4 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_vertex::position_of;

    #[test]
    fn the_point_of_view_is_the_cameras_section_from_the_sections() {
        let section = [2, -1, 0];
        // Blocks 32..48, -16..0, 0..16.
        assert_eq!(point_of_view([40.0, -8.0, 8.0], section), [0, 0, 0]);
        assert_eq!(point_of_view([31.99, -8.0, 16.0], section), [-1, 0, 1]);
        assert_eq!(point_of_view([48.0, -16.01, -0.01], section), [1, -1, -1]);
        assert_eq!(point_of_view([1000.0, 300.0, -1000.0], section), [1, 1, -1]);
        assert!(axis_aligned([0, 1, -1]) && axis_aligned([1, 1, 0]));
        assert!(!axis_aligned([1, -1, 1]));
    }

    #[test]
    fn a_section_is_sorted_again_when_the_view_changes_or_the_camera_moves_beside_it() {
        let section = [0, 0, 0];
        let sorted = |camera: [f64; 3]| (camera.map(mth::floor), point_of_view(camera, section));
        // Level with the section along y: every block the camera enters sorts again.
        let (at, from) = sorted([40.5, 8.5, 40.5]);
        assert!(!needs_sort([40.9, 8.9, 40.1], section, at, from));
        assert!(needs_sort([41.0, 8.5, 40.5], section, at, from));
        assert!(needs_sort([40.5, 9.0, 40.5], section, at, from));
        // Diagonally off along all three: only another point of view does.
        let (at, from) = sorted([40.5, 30.5, 40.5]);
        assert!(!needs_sort([45.5, 35.5, 20.5], section, at, from));
        assert!(needs_sort([45.5, 15.5, 20.5], section, at, from));
        assert!(needs_sort([15.5, 30.5, 40.5], section, at, from));
    }

    #[test]
    fn the_eye_is_taken_from_the_sections_corner_in_double_precision() {
        // Far from the origin the difference is still exact before it is rounded once.
        let camera = [30_000_000.3, 70.7, -29_999_999.9];
        let e = eye(camera, [1_875_000, 4, -1_875_000]);
        assert!(
            (e[0] - 0.3).abs() < 1e-6 && (e[1] - 6.7).abs() < 1e-5 && (e[2] - 0.1).abs() < 1e-6
        );
    }

    #[test]
    fn the_farthest_quad_comes_first_and_ties_keep_their_order() {
        let centres = [
            [0.5, 0.5, 0.5],
            [0.5, 0.5, 3.5],
            [0.5, 0.5, 1.5],
            // The same place as the second: after it.
            [0.5, 0.5, 3.5],
            [0.5, 0.5, 2.5],
        ];
        let mut s = Sorter::default();
        assert_eq!(s.order(&centres, [0.5, 0.5, -4.0]), [1, 3, 4, 2, 0]);
        assert_eq!(s.order(&centres, [0.5, 0.5, 20.0]), [0, 2, 4, 1, 3]);
        // From between them: by distance, not by side.
        assert_eq!(s.order(&centres, [0.5, 0.5, 2.4]), [0, 1, 3, 2, 4]);
        assert_eq!(s.order(&[], [0.0; 3]), [0u32; 0]);
    }

    #[test]
    fn small_offsets_on_two_axes_break_a_distant_tie() {
        // At 4096² the step between floats is two. Adding each one's square to
        // the large square separately would round both offsets away.
        let centres = [[0.0; 3], [0.0, 1.0, 1.0]];
        assert_eq!(
            Sorter::default().order(&centres, [4096.0, 0.0, 0.0]),
            [1, 0]
        );
    }

    #[test]
    fn indices_draw_each_quad_as_two_triangles_in_the_sorted_order() {
        let centres = [[0.0, 0.0, 1.0], [0.0, 0.0, 5.0]];
        let sides = [SIDE_FRONT; 2];
        let mut s = Sorter::default();
        let mut bytes = Vec::new();
        assert_eq!(s.indices(&centres, &sides, [0.0; 3], &mut bytes), 12);
        let words: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        assert_eq!(words, [4, 5, 6, 6, 7, 4, 0, 1, 2, 2, 3, 0]);
        assert_eq!(bytes.len(), index_bytes(2));
        // Double-sided flat top at y = 5 over another at y = 0: front only when
        // eye.y >= 7, back only when eye.y < 4, and both windings within 1 block.
        let tops = [side_of(1, 5), side_of(1, 0)];
        let two = [[0.5, 5.8, 0.5], [0.5, 0.8, 0.5]];
        let below = [4, 5, 6, 6, 7, 4];
        let read_u16s = |b: &[u8]| -> Vec<u16> {
            b.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect()
        };
        let (front, back) = ([0, 1, 2, 2, 3, 0], [0, 3, 2, 2, 1, 0]);
        assert_eq!(s.indices(&two, &tops, [0.5, 8.0, 0.5], &mut bytes), 12);
        assert_eq!(read_u16s(&bytes), [below, front].concat());
        assert_eq!(s.indices(&two, &tops, [0.5, 3.5, 0.5], &mut bytes), 12);
        assert_eq!(read_u16s(&bytes), [below, back].concat());
        assert_eq!(s.indices(&two, &tops, [0.5, 5.5, 0.5], &mut bytes), 18);
        assert_eq!(read_u16s(&bytes), [below, front, back].concat());
        // All in one plane they are not sorted again when the camera crosses it: both
        // windings from wherever the camera is.
        for y in [100.0, 8.0, 5.5, 3.5, -100.0] {
            let eye = [0.5, y, 0.5];
            assert_eq!(s.indices(&two[..1], &tops[..1], eye, &mut bytes), 12);
            assert_eq!(read_u16s(&bytes), [front, back].concat());
        }
        let crossed = |plane| needs_sort_plane([0.5, 3.5, 0.5], [0; 3], [0, 8, 0], [0; 3], plane);
        assert!(!crossed(single_plane_side(&two[..1], &tops[..1])));
        assert!(crossed(single_plane_side(&two, &tops)));
        // More quads than 16 bits can name the corners of: 32-bit indices.
        let many = vec![[0.0_f32; 3]; NARROW_QUADS + 1];
        let many_sides = vec![SIDE_FRONT; NARROW_QUADS + 1];
        s.indices(
            &many[..NARROW_QUADS],
            &many_sides[..NARROW_QUADS],
            [0.0; 3],
            &mut bytes,
        );
        assert_eq!(bytes.len(), NARROW_QUADS * 12);
        assert_eq!(
            &bytes[bytes.len() - 4..bytes.len() - 2],
            &u16::MAX.to_le_bytes()
        );
        s.indices(&many, &many_sides, [0.0; 3], &mut bytes);
        assert_eq!(bytes.len(), (NARROW_QUADS + 1) * 24);
        assert_eq!(bytes.len(), index_bytes(NARROW_QUADS + 1));
        let last = u32::from_le_bytes(bytes[bytes.len() - 8..bytes.len() - 4].try_into().unwrap());
        assert_eq!(last, NARROW_QUADS as u32 * 4 + 3);
        assert_eq!(index_bytes(NARROW_QUADS), NARROW_QUADS * 12);
    }

    #[test]
    fn coplanar_key_matches_exact_horizontal_plane_across_sections() {
        let up = side_of(1, 14);
        let water_a = [[0.5, 14.888_889, 0.5], [12.5, 14.888_889, 8.5]];
        let water_b = [[3.5, 14.888_889, 1.5]];
        let lower_water = [[3.5, 14.5, 1.5]];
        let single_a = single_plane_side(&water_a, &[up, up]);
        let single_b = single_plane_side(&water_b, &[up]);
        let single_low = single_plane_side(&lower_water, &[up]);
        let key_a = coplanar_key([0, 3, 0], single_a, &water_a);
        let key_b = coplanar_key([5, 3, -2], single_b, &water_b);
        let key_other_y = coplanar_key([5, 4, -2], single_b, &water_b);
        let key_low = coplanar_key([5, 3, -2], single_low, &lower_water);
        assert!(key_a.is_some());
        assert_eq!(key_a, key_b);
        assert_ne!(key_a, key_other_y);
        assert_ne!(key_a, key_low);
        // The same surface merged: its height comes from its vertices.
        let height = position_of(position_code(14.888_889).unwrap());
        assert_ne!(height, 14.888_889);
        let merged = [[2.0, height, 2.0], [6.0, height, 2.0]];
        let single_merged = single_plane_side(&merged, &[up, up]);
        assert_eq!(coplanar_key([1, 3, 0], single_merged, &merged), key_a);
        assert_eq!(coplanar_key([0, 3, 0], Some(SIDE_FRONT), &water_b), None);
        assert_eq!(coplanar_key([0, 3, 0], None, &water_b), None);
    }
}
