//! The camera's place when it is not in its entity's eyes: the views Toggle Perspective
//! (F5) cycles through (`CameraType`), and how far behind (or before) the eyes a
//! detached camera stands, pulled in where blocks are in the way
//! (`Camera.alignWithEntity`, `Camera.getMaxZoom`).
//!
//! The view is the game thread's, cycled in its ticks as `Minecraft.handleKeybinds` does
//! and published with each frame (vanilla keeps it in `Options` and never saves it); the
//! main thread places the camera from the frame for each frame it draws.

use crate::entity::Entity;

/// `CameraType`: in the eyes, behind them, or before them looking back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraType {
    #[default]
    FirstPerson,
    ThirdPersonBack,
    ThirdPersonFront,
}

impl CameraType {
    /// `isFirstPerson`.
    pub fn is_first_person(self) -> bool {
        self == CameraType::FirstPerson
    }

    /// `isMirrored`: the camera is turned round to face the entity.
    pub fn is_mirrored(self) -> bool {
        self == CameraType::ThirdPersonFront
    }

    /// `cycle`: the next view, the first person again after the front one.
    pub fn cycle(self) -> CameraType {
        match self {
            CameraType::FirstPerson => CameraType::ThirdPersonBack,
            CameraType::ThirdPersonBack => CameraType::ThirdPersonFront,
            CameraType::ThirdPersonFront => CameraType::FirstPerson,
        }
    }
}

/// `Camera.DEFAULT_CAMERA_DISTANCE`, which the `camera_distance` attribute starts at too
/// (Attributes.java:36).
pub const DEFAULT_DISTANCE: f32 = 4.0;

/// How far from the eyes a detached camera would stand (`alignWithEntity`,
/// Camera.java:268-283): the camera entity's scale times its `camera_distance`, or the
/// same of the living entity it rides when that is farther. Each is `(scale, distance)`;
/// an entity that isn't living is at scale 1 and [`DEFAULT_DISTANCE`].
pub fn camera_distance(entity: (f32, f32), mount: Option<(f32, f32)>) -> f32 {
    let own = entity.0 * entity.1;
    let mount = mount.map_or(own, |(scale, distance)| scale * distance);
    own.max(mount)
}

/// An entity's `(getScale, camera_distance)` if it is living (`None`: it isn't). The
/// attribute is what the server sent of a rideable one's (which keeps its attributes),
/// else its type's default.
pub(crate) fn entity_distance(e: &Entity) -> Option<(f32, f32)> {
    if !e.info().living {
        return None;
    }
    let distance = match e.body.as_deref() {
        Some(b) => b.attributes.camera_distance.value(),
        None => e
            .default_attribute("minecraft:camera_distance")
            .unwrap_or(f64::from(DEFAULT_DISTANCE)),
    };
    Some((e.scale.value() as f32, distance as f32))
}

/// The direction a camera turned to `y_rot` and `x_rot` looks along (`setRotation`'s
/// `forwards`: (0, 0, -1) turned by `rotationYXZ(π - yRot, -xRot, 0)`).
pub fn forwards(y_rot: f32, x_rot: f32) -> [f32; 3] {
    let (y, x) = (y_rot * 0.017453292, x_rot * 0.017453292);
    [-y.sin() * x.cos(), -x.sin(), y.cos() * x.cos()]
}

/// `Camera.getMaxZoom` (Camera.java:290-307): `distance`, shortened to the nearest point
/// of a block that any of eight rays meets on its way back from the eyes. The rays start
/// at the corners of a cube a fifth of a block wide about `eyes` and run `distance`
/// along `-forwards`; `clip` says where a ray from its first point to its second meets a
/// block (`ClipContext.Block.VISUAL`, no fluid), if it does. Distances are measured from
/// the eyes, as floats.
pub fn max_zoom(
    eyes: [f64; 3],
    forwards: [f32; 3],
    mut distance: f32,
    clip: impl Fn([f64; 3], [f64; 3]) -> Option<[f64; 3]>,
) -> f32 {
    for i in 0..8 {
        let corner = [i & 1, i >> 1 & 1, i >> 2 & 1].map(|b| (b * 2 - 1) as f32 * 0.1);
        let from: [f64; 3] = std::array::from_fn(|k| eyes[k] + f64::from(corner[k]));
        let back = -f64::from(distance);
        let to = std::array::from_fn(|k| from[k] + f64::from(forwards[k]) * back);
        if let Some(hit) = clip(from, to) {
            let away = (0..3).map(|k| (hit[k] - eyes[k]).powi(2)).sum::<f64>() as f32;
            if away < distance * distance {
                distance = away.sqrt();
            }
        }
    }
    distance
}

/// Where the camera is and how it is turned for `camera`, from the camera entity's eyes
/// and turn (`alignWithEntity` once the eyes are placed): there in the first person;
/// else turned round for the front view (`setRotation(yRot + 180, -xRot)`), then moved
/// back along its view by `distance` ([`camera_distance`]) or as far as the blocks allow
/// ([`max_zoom`]; `move(-zoom, 0, 0)`).
pub fn place(
    camera: CameraType,
    eyes: [f64; 3],
    y_rot: f32,
    x_rot: f32,
    distance: f32,
    clip: impl Fn([f64; 3], [f64; 3]) -> Option<[f64; 3]>,
) -> ([f64; 3], f32, f32) {
    if camera.is_first_person() {
        return (eyes, y_rot, x_rot);
    }
    let (y_rot, x_rot) = if camera.is_mirrored() {
        (y_rot + 180.0, -x_rot)
    } else {
        (y_rot, x_rot)
    };
    let ahead = forwards(y_rot, x_rot);
    let zoom = max_zoom(eyes, ahead, distance, clip);
    let position = std::array::from_fn(|k| eyes[k] + f64::from(-ahead[k] * zoom));
    (position, y_rot, x_rot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_cycles_through_the_three_and_back() {
        let mut c = CameraType::default();
        assert!(c.is_first_person() && !c.is_mirrored());
        c = c.cycle();
        assert_eq!(c, CameraType::ThirdPersonBack);
        assert!(!c.is_first_person() && !c.is_mirrored());
        c = c.cycle();
        assert_eq!(c, CameraType::ThirdPersonFront);
        assert!(!c.is_first_person() && c.is_mirrored());
        assert_eq!(c.cycle(), CameraType::FirstPerson);
    }

    #[test]
    fn the_distance_is_the_farther_of_the_entitys_and_its_mounts() {
        assert_eq!(camera_distance((1.0, 4.0), None), 4.0);
        // A small player keeps close; on a happy ghast (8 blocks) it stands back.
        assert_eq!(camera_distance((0.5, 4.0), None), 2.0);
        assert_eq!(camera_distance((0.5, 4.0), Some((1.0, 8.0))), 8.0);
        // A large player on a small mount keeps its own.
        assert_eq!(camera_distance((2.0, 4.0), Some((0.5, 4.0))), 8.0);
    }

    #[test]
    fn the_view_looks_south_at_no_turn_and_down_at_ninety() {
        assert_eq!(forwards(0.0, 0.0).map(|c| c.round()), [-0.0, -0.0, 1.0]);
        let west = forwards(90.0, 0.0);
        assert!((west[0] + 1.0).abs() < 1e-6 && west[2].abs() < 1e-6);
        let down = forwards(0.0, 90.0);
        assert!((down[1] + 1.0).abs() < 1e-6);
    }

    /// A clip against a wall at `z = wall` (the rays run south to north here): where a
    /// ray from `from` to `to` crosses it.
    fn wall_at(wall: f64) -> impl Fn([f64; 3], [f64; 3]) -> Option<[f64; 3]> {
        move |from, to| {
            if (from[2] - wall) * (to[2] - wall) > 0.0 {
                return None;
            }
            let t = (wall - from[2]) / (to[2] - from[2]);
            Some(std::array::from_fn(|k| from[k] + (to[k] - from[k]) * t))
        }
    }

    #[test]
    fn a_wall_behind_pulls_the_camera_in_to_its_nearest_ray() {
        let eyes = [0.5, 65.62, 0.5];
        // Looking south (+z), the camera goes north (-z); nothing there: the whole way.
        let ahead = forwards(0.0, 0.0);
        assert_eq!(max_zoom(eyes, ahead, 4.0, |_, _| None), 4.0);
        // A wall 2 blocks behind: every ray meets it 2 blocks back, off the axis by its
        // corner's 0.1 either way, and the camera stands as far as the nearest hit is
        // from the eyes (a hair past the wall's face, which the near plane hides).
        let zoom = max_zoom(eyes, ahead, 4.0, wall_at(-1.5));
        let expect = (2.0_f64.powi(2) + 0.1_f64.powi(2) * 2.0).sqrt() as f32;
        assert!((zoom - expect).abs() < 1e-5, "{zoom} against {expect}");
        // A wall farther than the distance changes nothing.
        assert_eq!(max_zoom(eyes, ahead, 4.0, wall_at(-4.0)), 4.0);
        // A wall at the eyes: right up against them.
        let close = max_zoom(eyes, ahead, 4.0, wall_at(0.45));
        assert!(close < 0.2, "{close}");
    }

    /// The blocks as 26.3 has them, when the tests are told where the prepared game is.
    fn blocks() -> Option<crate::blocks::Blocks> {
        let game = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
        let exports = game.join("versions/26.3/exports");
        Some(crate::blocks::Blocks::load(&exports).expect("the prepared game's block exports"))
    }

    /// How far back a camera looking `x_rot` (south at 0) from eyes at (0.5, 65.62, 0.5)
    /// gets, with `state` in every block for which `placed` says so and air elsewhere.
    fn zoom_with(
        blocks: &crate::blocks::Blocks,
        x_rot: f32,
        state: ruthenium_data::v26_3::blocks::BlockState,
        placed: impl Fn([i32; 3]) -> bool,
    ) -> f32 {
        let eyes = [0.5, 65.62, 0.5];
        let block_at = |p: [i32; 3]| if placed(p) { state.id() } else { 0 };
        max_zoom(eyes, forwards(0.0, x_rot), 4.0, |from, to| {
            let hit = crate::pick::clip_visual(block_at, blocks, from, to);
            (!hit.miss).then_some(hit.location)
        })
    }

    #[test]
    fn the_camera_stops_at_what_blocks_the_view_not_at_glass_bars_or_grass() {
        use ruthenium_data::v26_3::registries::Block;
        let Some(blocks) = blocks() else {
            return;
        };
        // A wall north of the player, its face a block and a half behind the eyes.
        let wall =
            |p: [i32; 3]| p[2] == -2 && (-1..=1).contains(&p[0]) && (64..=66).contains(&p[1]);
        let behind = |block: Block| zoom_with(&blocks, 0.0, block.default_state(), wall);
        let face = (1.5_f64.powi(2) + 0.02).sqrt() as f32;
        assert!(
            (behind(Block::Stone) - face).abs() < 1e-5,
            "{}",
            behind(Block::Stone)
        );
        // Seen through, or not there at all for the view: the whole way.
        for clear in [
            Block::Glass,
            Block::TintedGlass,
            Block::WhiteStainedGlass,
            Block::GlassPane,
            Block::IronBars,
            Block::CopperGrate,
            Block::PowderSnow,
            Block::ShortGrass,
            Block::Water,
        ] {
            assert_eq!(behind(clear), 4.0, "{clear:?}");
        }
        // A fence's post, in the middle of its block.
        let post = (1.875_f64.powi(2) + 0.02).sqrt() as f32;
        assert!((behind(Block::OakFence) - post).abs() < 1e-5);
        // Looking straight up, the camera goes down to the floor: a whole block of soul
        // sand or mud (whose collision is lower), a layer of snow (which has none).
        let floor = |p: [i32; 3]| p[1] == 64;
        let down = |state| zoom_with(&blocks, -90.0, state, floor);
        let to = |top: f64| ((65.62 - top).powi(2) + 0.02).sqrt() as f32;
        for whole in [Block::SoulSand, Block::Mud, Block::Stone] {
            assert!(
                (down(whole.default_state()) - to(65.0)).abs() < 1e-5,
                "{whole:?}"
            );
        }
        // A fence's outline, not its collision (half a block taller).
        let fence = down(Block::OakFence.default_state());
        assert!((fence - to(65.0)).abs() < 1e-5, "{fence}");
        let snow = Block::Snow.default_state().with("layers", "1").unwrap();
        assert!((down(snow) - to(64.125)).abs() < 1e-5, "{}", down(snow));
    }

    #[test]
    fn the_camera_stands_back_or_turns_round_to_face_the_eyes() {
        let eyes = [0.5, 65.62, 0.5];
        let none = |_: [f64; 3], _: [f64; 3]| None;
        assert_eq!(
            place(CameraType::FirstPerson, eyes, 30.0, 20.0, 4.0, none),
            (eyes, 30.0, 20.0)
        );
        let (behind, y, x) = place(CameraType::ThirdPersonBack, eyes, 0.0, 0.0, 4.0, none);
        assert_eq!((y, x), (0.0, 0.0));
        assert!((behind[2] - (eyes[2] - 4.0)).abs() < 1e-6 && behind[1] == eyes[1]);
        // The front view looks back at the eyes from before them, its pitch turned over.
        let (front, y, x) = place(CameraType::ThirdPersonFront, eyes, 0.0, 30.0, 4.0, none);
        assert_eq!((y, x), (180.0, -30.0));
        let back = forwards(y, x);
        assert!(back[2] < 0.0 && back[1] > 0.0);
        let to_eyes: Vec<f64> = (0..3).map(|k| eyes[k] - front[k]).collect();
        let along: f64 = (0..3).map(|k| to_eyes[k] * f64::from(back[k])).sum();
        assert!((along - 4.0).abs() < 1e-5, "{along}");
        // Before the eyes and below them: looking down 30 degrees, the camera that looks
        // back up at them stands south of them and lower.
        assert!(front[2] > eyes[2] && front[1] < eyes[1]);
    }
}
