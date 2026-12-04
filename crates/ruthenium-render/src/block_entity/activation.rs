//! The item a totem's pop holds up before the eyes
//! (`ScreenEffectRenderer.renderItemActivationAnimation`): it rises from ten blocks ahead
//! to one, spins and sways to a side, and goes back, over two seconds.
//!
//! Everything here is in the eye's own space, as vanilla's fresh pose stack is under the
//! HUD's projection: x to the right, y up, ahead at negative z. A transform is built as
//! the game builds its pose stack: what is said last is done first.

use ruthenium_javamath::mth;

use super::affine::Affine;

/// `ItemActivation.ANIMATION_LENGTH`.
const LENGTH: f32 = 40.0;

/// Degrees as the game turns its pose stack by them.
fn deg(degrees: f32) -> f32 {
    degrees * 0.017_453_292
}

/// Where the item is drawn from with `ticks` of its 40 left, `partial` of the way to
/// the next tick, swaying towards `off` (each -1 to 1) on a target `aspect` times as
/// wide as it is high. The item's own `fixed` display transform comes after.
pub(crate) fn pose(ticks: i32, partial: f32, off: (f32, f32), aspect: f32) -> Affine {
    let tick = 40 - ticks;
    let scale = (tick as f32 + partial) / LENGTH;
    let ts = scale * scale;
    let tc = scale * ts;
    let smooth = 10.25 * tc * ts - 24.95 * ts * ts + 25.5 * tc - 13.8 * ts + 4.0 * scale;
    // (`3.1415927F`.)
    let pi_scale = smooth * std::f32::consts::PI;
    let sin = |v: f32| mth::sin(f64::from(v));
    let cos = |v: f32| mth::cos(f64::from(v));
    let off_x = off.0 * 0.3 * aspect;
    let off_y = off.1 * 0.3;
    let sway = sin(pi_scale * 2.0).abs();
    let tilt = deg(6.0 * cos(scale * 8.0));
    Affine::IDENTITY
        .translate([off_x * sway, off_y * sway, -10.0 + 9.0 * sin(pi_scale)])
        .scale([0.8; 3])
        .rotate_y(deg(900.0 * sin(pi_scale).abs()))
        .rotate_x(tilt)
        .rotate_z(tilt)
}

/// Like [`pose`], scaled about the item's centre by `scale` (`1.0` = vanilla).
pub(crate) fn pose_scaled(
    ticks: i32,
    partial: f32,
    off: (f32, f32),
    aspect: f32,
    scale: f32,
) -> Affine {
    let m = pose(ticks, partial, off, aspect);
    if scale == 1.0 { m } else { m.scale([scale; 3]) }
}

// (The game's numbers as it writes them, in the shapes its cases have.)
#[cfg(test)]
#[path = "activation_golden.rs"]
#[allow(clippy::type_complexity, clippy::excessive_precision)]
mod golden;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pose_is_the_games_at_every_tick() {
        assert_eq!(golden::CASES.len(), 160);
        let mut worst = 0f32;
        for &(ticks, partial, off, aspect, want) in golden::CASES {
            let got = pose(ticks, partial, (off[0], off[1]), aspect);
            for (i, (g, w)) in got.0.iter().flatten().zip(want).enumerate() {
                // Rotations to a part in 10^5; places (up to ten blocks) to 10^-4.
                let tolerance = if i % 4 == 3 { 1e-4 } else { 1e-5 };
                worst = worst.max((g - w).abs());
                assert!(
                    (g - w).abs() < tolerance,
                    "{ticks} ticks left, partial {partial}, entry {i}: {g} vs {w}"
                );
            }
        }
        eprintln!("worst difference {worst}");
    }

    #[test]
    fn it_comes_from_far_ahead_and_goes_back_there() {
        // At the start it is ten blocks ahead, in the middle; its scale is 0.8 throughout.
        let start = pose(40, 0.0, (1.0, 1.0), 16.0 / 9.0);
        assert_eq!(start.point([0.0; 3]), [0.0, 0.0, -10.0]);
        let length = |m: &Affine, axis: usize| {
            (0..3)
                .map(|r| m.0[r][axis] * m.0[r][axis])
                .sum::<f32>()
                .sqrt()
        };
        for ticks in [40, 31, 20, 9, 1] {
            let m = pose(ticks, 0.5, (0.3, -0.7), 1.0);
            for axis in 0..3 {
                assert!((length(&m, axis) - 0.8).abs() < 1e-5, "{ticks}");
            }
        }
        // It comes as close as a block and a bit, and swings out towards its side.
        let nearest = (1..=40)
            .flat_map(|t| [0.0, 0.5].map(|p| pose(t, p, (1.0, -1.0), 2.0).point([0.0; 3])))
            .min_by(|a, b| b[2].total_cmp(&a[2]))
            .unwrap();
        assert!(nearest[2] > -1.5 && nearest[2] < -0.9, "{nearest:?}");
        let swung = pose(36, 0.0, (1.0, -1.0), 2.0).point([0.0; 3]);
        assert!(swung[0] > 0.1 && swung[1] < -0.05, "{swung:?}");
        // At its end it is back where it began.
        let end = pose(1, 1.0, (1.0, 1.0), 1.0).point([0.0; 3]);
        assert!((end[2] + 10.0).abs() < 0.05, "{end:?}");
    }

    #[test]
    fn pose_scaled_keeps_the_same_path_and_scales_the_item() {
        let base = pose(25, 0.5, (0.4, -0.6), 16.0 / 9.0);
        // Scale 1.0 is bit-for-bit identical to vanilla `pose`.
        assert_eq!(pose_scaled(25, 0.5, (0.4, -0.6), 16.0 / 9.0, 1.0), base);
        let half = pose_scaled(25, 0.5, (0.4, -0.6), 16.0 / 9.0, 0.5);
        // Centre stays on the exact same path.
        assert_eq!(half.point([0.0; 3]), base.point([0.0; 3]));
        // Axis scale is halved (0.8 -> 0.4).
        let length = |m: &Affine, axis: usize| {
            (0..3)
                .map(|r| m.0[r][axis] * m.0[r][axis])
                .sum::<f32>()
                .sqrt()
        };
        for axis in 0..3 {
            assert!((length(&half, axis) - 0.4).abs() < 1e-5);
        }
    }
}
