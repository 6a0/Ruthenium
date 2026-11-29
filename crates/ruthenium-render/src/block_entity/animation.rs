//! Vanilla keyframe animation evaluator (`KeyframeAnimation` / `AnimationChannel`).
//!
//! Evaluates exported [`AnimationDef`]s from `animations.bin` directly onto a [`Moved`]
//! part pose in the exact order and floating-point arithmetic of Minecraft 26.3.

use ruthenium_prepare::exporters::{
    AnimChannelData, AnimInterp, AnimTarget, AnimationDef, Animations,
};

use super::model::Moved;

/// `Mth.catmullrom`: cubic Catmull-Rom spline interpolation across four control points.
#[inline]
fn catmullrom(alpha: f32, p0: f32, p1: f32, p2: f32, p3: f32) -> f32 {
    0.5 * (2.0 * p1
        + (p2 - p0) * alpha
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * alpha * alpha
        + (3.0 * p1 - p0 - 3.0 * p2 + p3) * alpha * alpha * alpha)
}

/// `Mth.binarySearch(0, len, i -> predicate(i))`: smallest index in `0..=len` where
/// `predicate` is true.
#[inline]
fn binary_search(len: usize, mut pred: impl FnMut(usize) -> bool) -> usize {
    let mut from = 0usize;
    let mut rem = len;
    while rem > 0 {
        let half = rem / 2;
        let mid = from + half;
        if pred(mid) {
            rem = half;
        } else {
            from = mid + 1;
            rem -= half + 1;
        }
    }
    from
}

/// Evaluates one `AnimationChannel` at `seconds_since_start` scaled by `target_scale`,
/// and adds the result to `m` (`ModelPart::offsetPos/offsetRotation/offsetScale`).
fn apply_channel(ch: &AnimChannelData, seconds_since_start: f32, target_scale: f32, m: &mut Moved) {
    let kfs = &ch.keyframes;
    if kfs.is_empty() {
        return;
    }
    let idx = binary_search(kfs.len(), |i| seconds_since_start <= kfs[i].timestamp);
    let prev = idx.saturating_sub(1);
    let next = (prev + 1).min(kfs.len() - 1);
    let prev_kf = kfs[prev];
    let next_kf = kfs[next];
    let alpha = if next != prev {
        ((seconds_since_start - prev_kf.timestamp) / (next_kf.timestamp - prev_kf.timestamp))
            .clamp(0.0, 1.0)
    } else {
        0.0
    };

    let v = match next_kf.interp {
        AnimInterp::Linear => {
            let p0 = prev_kf.post_target;
            let p1 = next_kf.pre_target;
            [
                (p0[0] + (p1[0] - p0[0]) * alpha) * target_scale,
                (p0[1] + (p1[1] - p0[1]) * alpha) * target_scale,
                (p0[2] + (p1[2] - p0[2]) * alpha) * target_scale,
            ]
        }
        AnimInterp::CatmullRom => {
            let p0 = kfs[prev.saturating_sub(1)].post_target;
            let p1 = prev_kf.post_target;
            let p2 = next_kf.post_target;
            let p3 = kfs[(next + 1).min(kfs.len() - 1)].post_target;
            [
                catmullrom(alpha, p0[0], p1[0], p2[0], p3[0]) * target_scale,
                catmullrom(alpha, p0[1], p1[1], p2[1], p3[1]) * target_scale,
                catmullrom(alpha, p0[2], p1[2], p2[2], p3[2]) * target_scale,
            ]
        }
    };

    match ch.target {
        AnimTarget::Position => {
            m.position[0] += v[0];
            m.position[1] += v[1];
            m.position[2] += v[2];
        }
        AnimTarget::Rotation => {
            m.rotation[0] += v[0];
            m.rotation[1] += v[1];
            m.rotation[2] += v[2];
        }
        AnimTarget::Scale => {
            m.scale[0] += v[0];
            m.scale[1] += v[1];
            m.scale[2] += v[2];
        }
    }
}

/// Applies `def` to a single model part (`part_name`, where `""` is the model's top-level
/// root mapped to `"root"` by `ModelPart.createPartLookup`).
pub(crate) fn apply_def(
    def: &AnimationDef,
    millis_since_start: i64,
    target_scale: f32,
    part_name: &str,
    m: &mut Moved,
) {
    // `ModelPart.createPartLookup` binds `"root"` to the baked root (`""`) before visiting
    // children with `putIfAbsent`, so a child also named `"root"` never receives `"root"`
    // tracks when baked from the top-level root.
    let bone = if part_name.is_empty() {
        "root"
    } else if part_name == "root" {
        return;
    } else {
        part_name
    };
    let Some(channels) = def.bone(bone) else {
        return;
    };
    let mut seconds = millis_since_start as f32 / 1000.0;
    if def.looping && def.length_in_seconds > 0.0 {
        seconds %= def.length_in_seconds;
    }
    for ch in channels {
        apply_channel(ch, seconds, target_scale, m);
    }
}

/// `KeyframeAnimation.applyStatic`: applies `name` at `t = 0`, `scale = 1.0`.
#[inline]
pub(crate) fn apply_static(anims: &Animations, name: &str, part_name: &str, m: &mut Moved) {
    if let Some(def) = anims.get(name) {
        apply_def(def, 0, 1.0, part_name, m);
    }
}

/// `KeyframeAnimation.applyWalk`: drives a looping walk/swim animation from walk state.
#[inline]
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_walk(
    anims: &Animations,
    name: &str,
    walk_pos: f32,
    walk_speed: f32,
    speed_factor: f32,
    scale_factor: f32,
    part_name: &str,
    m: &mut Moved,
) {
    if let Some(def) = anims.get(name) {
        let time = (walk_pos * 50.0 * speed_factor) as i64;
        let scale = (walk_speed * scale_factor).min(1.0);
        apply_def(def, time, scale, part_name, m);
    }
}

/// `KeyframeAnimation.apply(AnimationState, ageInTicks)` (speed factor 1.0).
#[inline]
pub(crate) fn apply_state(
    anims: &Animations,
    name: &str,
    start_tick: i32,
    age_in_ticks: f32,
    part_name: &str,
    m: &mut Moved,
) {
    if start_tick == i32::MIN {
        return;
    }
    if let Some(def) = anims.get(name) {
        let millis = ((age_in_ticks - start_tick as f32) * 50.0) as i64;
        apply_def(def, millis, 1.0, part_name, m);
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_prepare::exporters::KeyframeData;

    use super::*;
    use crate::block_entity::affine::Affine;

    fn zero_moved() -> Moved {
        Moved {
            position: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            skip_draw: false,
            then: Affine::IDENTITY,
        }
    }

    #[test]
    fn linear_and_catmullrom_and_looping_match_vanilla() {
        let def = AnimationDef {
            length_in_seconds: 1.0,
            looping: true,
            bones: vec![(
                "head".to_owned(),
                vec![
                    AnimChannelData {
                        target: AnimTarget::Position,
                        keyframes: vec![
                            KeyframeData {
                                timestamp: 0.0,
                                pre_target: [0.0, 0.0, 0.0],
                                post_target: [0.0, 2.0, 0.0],
                                interp: AnimInterp::Linear,
                            },
                            KeyframeData {
                                timestamp: 1.0,
                                pre_target: [4.0, 6.0, 0.0],
                                post_target: [0.0, 0.0, 0.0],
                                interp: AnimInterp::Linear,
                            },
                        ],
                    },
                    AnimChannelData {
                        target: AnimTarget::Scale,
                        keyframes: vec![
                            KeyframeData {
                                timestamp: 0.0,
                                pre_target: [0.0, 0.0, 0.0],
                                post_target: [0.0, 0.0, 0.0],
                                interp: AnimInterp::CatmullRom,
                            },
                            KeyframeData {
                                timestamp: 0.5,
                                pre_target: [0.5, 0.0, 0.0],
                                post_target: [0.5, 0.0, 0.0],
                                interp: AnimInterp::CatmullRom,
                            },
                            KeyframeData {
                                timestamp: 1.0,
                                pre_target: [1.0, 0.0, 0.0],
                                post_target: [1.0, 0.0, 0.0],
                                interp: AnimInterp::CatmullRom,
                            },
                        ],
                    },
                ],
            )],
        };
        // At t = 1.5s -> looping wraps to 0.5s; linear uses post[0]=(0,2,0) to pre[1]=(4,6,0)
        // -> (2, 4, 0) * 0.5 = (1, 2, 0). Scale at 0.5s -> 0.5 * 0.5 = 0.25 -> scale.x = 1.25.
        let mut m = zero_moved();
        apply_def(&def, 1500, 0.5, "head", &mut m);
        assert!((m.position[0] - 1.0).abs() < 1e-6);
        assert!((m.position[1] - 2.0).abs() < 1e-6);
        assert!((m.scale[0] - 1.25).abs() < 1e-6);
    }

    #[test]
    fn root_bone_targets_top_level_part_only() {
        let def = AnimationDef {
            length_in_seconds: 1.0,
            looping: false,
            bones: vec![(
                "root".to_owned(),
                vec![AnimChannelData {
                    target: AnimTarget::Position,
                    keyframes: vec![KeyframeData {
                        timestamp: 0.0,
                        pre_target: [0.0, 5.0, 0.0],
                        post_target: [0.0, 5.0, 0.0],
                        interp: AnimInterp::Linear,
                    }],
                }],
            )],
        };
        let mut top = zero_moved();
        apply_def(&def, 0, 1.0, "", &mut top);
        assert!((top.position[1] - 5.0).abs() < 1e-6);

        let mut child_root = zero_moved();
        apply_def(&def, 0, 1.0, "root", &mut child_root);
        assert_eq!(child_root.position[1], 0.0);
    }
    #[test]
    fn a_time_on_a_keyframe_takes_its_pre_target() {
        // Mth.binarySearch finds the first keyframe at or after the time, so a time exactly
        // on a keyframe lerps to that keyframe's pre target with alpha 1.
        let def = AnimationDef {
            length_in_seconds: 2.0,
            looping: false,
            bones: vec![(
                "head".to_owned(),
                vec![AnimChannelData {
                    target: AnimTarget::Rotation,
                    keyframes: vec![
                        KeyframeData {
                            timestamp: 0.0,
                            pre_target: [0.0; 3],
                            post_target: [0.0; 3],
                            interp: AnimInterp::Linear,
                        },
                        KeyframeData {
                            timestamp: 1.0,
                            pre_target: [3.0, 0.0, 0.0],
                            post_target: [7.0, 0.0, 0.0],
                            interp: AnimInterp::Linear,
                        },
                        KeyframeData {
                            timestamp: 2.0,
                            pre_target: [7.0, 0.0, 0.0],
                            post_target: [7.0, 0.0, 0.0],
                            interp: AnimInterp::Linear,
                        },
                    ],
                }],
            )],
        };
        let mut m = zero_moved();
        apply_def(&def, 1000, 1.0, "head", &mut m);
        assert_eq!(m.rotation[0], 3.0);
    }
}
