//! F3 + G's chunk borders (`ChunkBorderRenderer`): about the section the camera's
//! entity is in, from the level's floor to just over its top, the neighbouring chunks'
//! corners in faint red, the chunk's own corners and every 16 blocks up thick and blue,
//! its sides marked every 2 blocks across and up (cyan every 4 across and 8 up, yellow
//! between), and the section's box in blue drawn over everything.

use crate::hitboxes::{ExtraLine, argb_to_abgr};

/// The thick lines' and the thin lines' widths, in pixels (`THICK_WIDTH`, `THIN_WIDTH`:
/// a gizmo's line is as many pixels wide whatever the window's size).
const THICK: f32 = 4.0;
const THIN: f32 = 1.0;
/// `ARGB.colorFromFloat(0.5F, 1.0F, 0.0F, 0.0F)`: the neighbours' corners.
const NEIGHBOUR: u32 = 0x7FFF_0000;
/// `CELL_BORDER`: every 4 blocks across and 8 up.
const CELL_BORDER: u32 = 0xFF00_9B9B;
/// `YELLOW`: the other marks.
const YELLOW: u32 = 0xFFFF_FF00;
/// `MAJOR_LINES` (`colorFromFloat(1.0F, 0.25F, 0.25F, 1.0F)`, each channel floored).
const MAJOR: u32 = 0xFF3F_3FFF;
/// A line whose ends are both this near the camera's plane or behind it is not drawn,
/// and one that crosses it is cut there (`GizmoFeatureRenderer.buildLines`).
const NEAR: f32 = 0.05;

/// What the borders are drawn about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChunkBorders {
    /// The section the camera's entity stands in (`SectionPos.of(blockPosition)`), in
    /// sections.
    pub section: [i32; 3],
    /// The level's lowest block and its highest (`getMinY`, `getMaxY`).
    pub min_y: i32,
    pub max_y: i32,
}

impl ChunkBorders {
    /// About the entity at `position` (its feet), in a level of `min_section` and
    /// `sections` sections.
    pub fn at(position: [f64; 3], min_section: i32, sections: i32) -> ChunkBorders {
        let block = position.map(|c| c.floor() as i32);
        ChunkBorders {
            section: block.map(|c| c >> 4),
            min_y: min_section << 4,
            max_y: ((min_section + sections) << 4) - 1,
        }
    }

    /// Pushes the lines drawn among the world (`lines`) and the section's box drawn over
    /// everything (`on_top`, `setAlwaysOnTop`), from `camera` looking along
    /// `forward`: the opaque lines first, then the faint ones, which are blended over
    /// them (vanilla's translucent gizmos, drawn after the opaque).
    pub fn gather(
        &self,
        camera: [f64; 3],
        forward: [f32; 3],
        lines: &mut Vec<ExtraLine>,
        on_top: &mut Vec<ExtraLine>,
    ) {
        let mut faint = Vec::new();
        let x0 = f64::from(self.section[0] << 4);
        let z0 = f64::from(self.section[2] << 4);
        let (x1, z1) = (x0 + 16.0, z0 + 16.0);
        let (ymin, ymax) = (f64::from(self.min_y), f64::from(self.max_y + 1));
        let line = |out: &mut Vec<ExtraLine>, a: [f64; 3], b: [f64; 3], argb: u32, width: f32| {
            if let Some(ends) = clipped(a, b, camera, forward) {
                out.push(ExtraLine {
                    ends,
                    width,
                    abgr: argb_to_abgr(argb),
                });
            }
        };
        // The four sides at a height.
        let ring = |out: &mut Vec<ExtraLine>, y: f64, colour: u32, width: f32| {
            line(out, [x0, y, z0], [x0, y, z1], colour, width);
            line(out, [x0, y, z1], [x1, y, z1], colour, width);
            line(out, [x1, y, z1], [x1, y, z0], colour, width);
            line(out, [x1, y, z0], [x0, y, z0], colour, width);
        };
        // The corners of the chunks about it, every 16 blocks from -16 to 32.
        for x in (-16..=32).step_by(16) {
            for z in (-16..=32).step_by(16) {
                let (x, z) = (x0 + f64::from(x), z0 + f64::from(z));
                line(&mut faint, [x, ymin, z], [x, ymax, z], NEIGHBOUR, THICK);
            }
        }
        // Its sides, marked every 2 blocks across.
        for x in (2..16).step_by(2) {
            let colour = if x % 4 == 0 { CELL_BORDER } else { YELLOW };
            let x = x0 + f64::from(x);
            line(lines, [x, ymin, z0], [x, ymax, z0], colour, THIN);
            line(lines, [x, ymin, z1], [x, ymax, z1], colour, THIN);
        }
        for z in (2..16).step_by(2) {
            let colour = if z % 4 == 0 { CELL_BORDER } else { YELLOW };
            let z = z0 + f64::from(z);
            line(lines, [x0, ymin, z], [x0, ymax, z], colour, THIN);
            line(lines, [x1, ymin, z], [x1, ymax, z], colour, THIN);
        }
        // And every 2 blocks up, the level's whole height.
        for y in (self.min_y..=self.max_y + 1).step_by(2) {
            let colour = if y % 8 == 0 { CELL_BORDER } else { YELLOW };
            ring(lines, f64::from(y), colour, THIN);
        }
        // Its own corners, thick.
        for x in [x0, x1] {
            for z in [z0, z1] {
                line(lines, [x, ymin, z], [x, ymax, z], MAJOR, THICK);
            }
        }
        // The section's box, over everything.
        let low = [x0, f64::from(self.section[1] << 4), z0];
        let high = low.map(|c| c + 16.0);
        for (a, b) in box_edges(low, high) {
            line(on_top, a, b, MAJOR, THIN);
        }
        // Every 16 blocks up, thick.
        for y in (self.min_y..=self.max_y + 1).step_by(16) {
            ring(lines, f64::from(y), MAJOR, THICK);
        }
        lines.append(&mut faint);
    }
}

/// A box's twelve edges (`CuboidGizmo.emit`'s order).
fn box_edges(l: [f64; 3], h: [f64; 3]) -> [([f64; 3], [f64; 3]); 12] {
    [
        ([l[0], l[1], l[2]], [h[0], l[1], l[2]]),
        ([l[0], l[1], l[2]], [l[0], h[1], l[2]]),
        ([l[0], l[1], l[2]], [l[0], l[1], h[2]]),
        ([h[0], l[1], l[2]], [h[0], h[1], l[2]]),
        ([h[0], h[1], l[2]], [l[0], h[1], l[2]]),
        ([l[0], h[1], l[2]], [l[0], h[1], h[2]]),
        ([l[0], h[1], h[2]], [l[0], l[1], h[2]]),
        ([l[0], l[1], h[2]], [h[0], l[1], h[2]]),
        ([h[0], l[1], h[2]], [h[0], l[1], l[2]]),
        ([l[0], h[1], h[2]], [h[0], h[1], h[2]]),
        ([h[0], l[1], h[2]], [h[0], h[1], h[2]]),
        ([h[0], h[1], l[2]], [h[0], h[1], h[2]]),
    ]
}

/// A line's ends from the camera, cut where it crosses the plane `NEAR` in front of the
/// camera; `None` when it lies wholly behind that.
fn clipped(a: [f64; 3], b: [f64; 3], camera: [f64; 3], forward: [f32; 3]) -> Option<[[f32; 3]; 2]> {
    let rel = |p: [f64; 3]| std::array::from_fn::<f32, 3, _>(|i| (p[i] - camera[i]) as f32);
    let (mut a, mut b) = (rel(a), rel(b));
    let depth = |p: [f32; 3]| p[0] * forward[0] + p[1] * forward[1] + p[2] * forward[2];
    let (da, db) = (depth(a), depth(b));
    let (behind_a, behind_b) = (da < NEAR, db < NEAR);
    if behind_a && behind_b {
        return None;
    }
    if behind_a || behind_b {
        let denom = db - da;
        if denom.abs() < 1.0e-9 {
            return None;
        }
        let t = ((NEAR - da) / denom).clamp(0.0, 1.0);
        let cut = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        if behind_a {
            a = cut;
        } else {
            b = cut;
        }
    }
    Some([a, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All the lines, nothing cut: the camera far in front, looking at them.
    fn all(b: &ChunkBorders) -> (Vec<ExtraLine>, Vec<ExtraLine>) {
        let (mut lines, mut on_top) = (Vec::new(), Vec::new());
        b.gather([8.0, 0.0, -1.0e6], [0.0, 0.0, 1.0], &mut lines, &mut on_top);
        (lines, on_top)
    }

    #[test]
    fn they_are_about_the_section_of_the_entity_and_the_level_height() {
        let b = ChunkBorders::at([-0.5, 70.2, 31.9], -4, 24);
        assert_eq!(b.section, [-1, 4, 1]);
        assert_eq!((b.min_y, b.max_y), (-64, 319));
        let (lines, on_top) = all(&b);
        let camera = [8.0, 0.0, -1.0e6];
        let world = |l: &ExtraLine| {
            l.ends.map(|e| {
                [
                    e[0] as f64 + camera[0],
                    e[1] as f64 + camera[1],
                    e[2] as f64 + camera[2],
                ]
            })
        };
        // 16 faint corners, 7 marks on each of 4 sides, rings every 2 blocks up
        // (-64 to 320: 193 of them), 4 thick corners, rings every 16 up (25).
        let thin_rings = (-64..=320).step_by(2).count();
        let thick_rings = (-64..=320).step_by(16).count();
        assert_eq!((thin_rings, thick_rings), (193, 25));
        assert_eq!(
            lines.len(),
            16 + 7 * 4 + thin_rings * 4 + 4 + thick_rings * 4
        );
        // The faint ones last, blended over the rest.
        let faint = &lines[lines.len() - 16..];
        assert!(
            faint
                .iter()
                .all(|l| l.abgr == argb_to_abgr(NEIGHBOUR) && l.width == THICK)
        );
        let f = world(&faint[0]);
        assert_eq!(f[0], [-32.0, -64.0, 0.0]);
        assert_eq!(f[1], [-32.0, 320.0, 0.0]);
        // The section's box, over everything: 16 wide from (-16, 64, 16).
        assert_eq!(on_top.len(), 12);
        assert!(
            on_top
                .iter()
                .all(|l| l.abgr == argb_to_abgr(MAJOR) && l.width == THIN)
        );
        let corners: Vec<_> = on_top.iter().flat_map(world).collect();
        for c in &corners {
            assert!([-16.0, 0.0].contains(&c[0]), "{c:?}");
            assert!([64.0, 80.0].contains(&c[1]), "{c:?}");
            assert!([16.0, 32.0].contains(&c[2]), "{c:?}");
        }
    }

    #[test]
    fn the_marks_are_cyan_every_4_across_and_8_up_and_yellow_between() {
        let b = ChunkBorders::at([0.0, 0.0, 0.0], -4, 24);
        let (lines, _) = all(&b);
        let colour = |c: u32| argb_to_abgr(c);
        // The side marks: x = 2, 4, ... 14 on the north side first.
        let side: Vec<u32> = lines.iter().take(28).step_by(2).map(|l| l.abgr).collect();
        let want: Vec<u32> = (2..16)
            .step_by(2)
            .chain((2..16).step_by(2))
            .map(|x| colour(if x % 4 == 0 { CELL_BORDER } else { YELLOW }))
            .collect();
        assert_eq!(side, want);
        // The rings, 4 lines each from y = -64 up: cyan where y is a multiple of 8.
        let rings: Vec<u32> = lines[28..28 + 193 * 4]
            .iter()
            .step_by(4)
            .map(|l| l.abgr)
            .collect();
        let want: Vec<u32> = (-64..=320)
            .step_by(2)
            .map(|y: i32| colour(if y % 8 == 0 { CELL_BORDER } else { YELLOW }))
            .collect();
        assert_eq!(rings, want);
        assert!(lines[28..28 + 193 * 4].iter().all(|l| l.width == THIN));
        // Vanilla's widths, in pixels.
        assert_eq!((THICK, THIN), (4.0, 1.0));
        // Then the thick blue: 4 corners and 25 rings.
        let thick = &lines[28 + 193 * 4..lines.len() - 16];
        assert_eq!(thick.len(), 4 + 25 * 4);
        assert!(
            thick
                .iter()
                .all(|l| l.abgr == colour(MAJOR) && l.width == THICK)
        );
        assert_eq!(colour(MAJOR), 0xFFFF_3F3F);
        assert_eq!(colour(NEIGHBOUR), 0x7F00_00FF);
    }

    #[test]
    fn lines_behind_the_camera_are_cut_or_left_out() {
        let forward = [0.0, -1.0, 0.0];
        // Looking straight down from y = 100: the part above the eyes is cut off.
        let cut = clipped(
            [0.0, 0.0, 0.0],
            [0.0, 320.0, 0.0],
            [0.0, 100.0, 0.0],
            forward,
        )
        .unwrap();
        assert_eq!(cut[0], [0.0, -100.0, 0.0]);
        assert!((cut[1][1] + NEAR).abs() < 1e-4);
        assert_eq!(
            clipped(
                [0.0, 200.0, 0.0],
                [5.0, 320.0, 0.0],
                [0.0, 100.0, 0.0],
                forward
            ),
            None
        );
        // In front, untouched.
        let whole = clipped(
            [1.0, 0.0, 0.0],
            [1.0, 50.0, 0.0],
            [0.0, 100.0, 0.0],
            forward,
        )
        .unwrap();
        assert_eq!(whole, [[1.0, -100.0, 0.0], [1.0, -50.0, 0.0]]);
    }
}
