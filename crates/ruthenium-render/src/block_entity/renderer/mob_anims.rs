//! Keyframe and special procedural mob animations for Minecraft 26.3:
//! Frog, Warden, Camel/CamelHusk, Bat, Armadillo, Breeze, CopperGolem, Creaking,
//! Nautilus/ZombieNautilus, Rabbit, Sniffer/Snifflet, Axolotl (adult & baby), Fox
//! (adult & baby), Allay, Dolphin, Guardian/ElderGuardian, EnderDragon, Parrot,
//! Turtle (adult & baby), and Wither.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, FRAC_PI_6, PI, TAU};

use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::Animations;
use ruthenium_sim::entity::mob::{DragonFlightHistory, MobExtra};

use super::entities::DEGREES;
use super::mobs::AnimState;
use crate::block_entity::animation::{apply_state, apply_static, apply_walk};
use crate::block_entity::model::Moved;

/// Precomputed bone deltas for `AdultAxolotlModel`, because `applyMirrorLegRotations`
/// reads `left_hind_leg` and `left_front_leg` after all five animation layers accumulate.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct AdultAxolotlPose {
    body_dy: f32,
    body_rot: [f32; 3],
    head_rot: [f32; 3],
    tail_rot: [f32; 3],
    top_gills_rot: [f32; 3],
    left_gills_rot: [f32; 3],
    right_gills_rot: [f32; 3],
    left_hind_leg_rot: [f32; 3],
    right_hind_leg_rot: [f32; 3],
    left_front_leg_rot: [f32; 3],
    right_front_leg_rot: [f32; 3],
}

impl AdultAxolotlPose {
    pub(super) fn compute(
        playing_dead: f32,
        in_water: f32,
        on_ground: f32,
        moving: f32,
        age: f32,
        head_yaw: f32,
        head_pitch: f32,
    ) -> AdultAxolotlPose {
        let mut p = AdultAxolotlPose::default();
        let not_moving = 1.0 - moving;
        let mirrored_legs = 1.0 - on_ground.min(moving);
        p.body_rot[1] += head_yaw;

        // `setupSwimmingAnimation`
        let f = moving.min(in_water);
        if f > 1.0e-5 {
            let speed = age * 0.33;
            let sin = mth::sin(f64::from(speed));
            let cos = mth::cos(f64::from(speed));
            let sway = 0.13 * sin;
            p.body_rot[0] += (head_pitch + sway) * f;
            p.head_rot[0] -= sway * 1.8 * f;
            p.body_dy -= 0.45 * cos * f;
            p.top_gills_rot[0] += (-0.5 * sin - 0.8) * f;
            let gill_y = (0.3 * sin + 0.9) * f;
            p.left_gills_rot[1] += gill_y;
            p.right_gills_rot[1] -= gill_y;
            p.tail_rot[1] += 0.3 * mth::cos(f64::from(speed * 0.9)) * f;
            p.left_hind_leg_rot[0] += 1.884_955_8 * f;
            p.left_hind_leg_rot[1] += -0.4 * sin * f;
            p.left_hind_leg_rot[2] += FRAC_PI_2 * f;
            p.left_front_leg_rot[0] += 1.884_955_8 * f;
            p.left_front_leg_rot[1] += (-0.2 * cos - 0.1) * f;
            p.left_front_leg_rot[2] += FRAC_PI_2 * f;
        }

        // `setupWaterHoveringAnimation`
        let f = not_moving.min(in_water);
        if f > 1.0e-5 {
            let speed = age * 0.075;
            let cos = mth::cos(f64::from(speed));
            let sin = mth::sin(f64::from(speed)) * 0.15;
            let body_x = (-0.15 + 0.075 * cos) * f;
            p.body_rot[0] += body_x;
            p.body_dy -= sin * f;
            p.head_rot[0] -= body_x;
            p.top_gills_rot[0] += 0.2 * cos * f;
            let gill_y = (-0.3 * cos - 0.19) * f;
            p.left_gills_rot[1] += gill_y;
            p.right_gills_rot[1] -= gill_y;
            p.left_hind_leg_rot[0] += (2.356_194_5 - cos * 0.11) * f;
            p.left_hind_leg_rot[1] += 0.471_238_94 * f;
            p.left_hind_leg_rot[2] += 1.727_876_1 * f;
            p.left_front_leg_rot[0] += (FRAC_PI_4 - cos * 0.2) * f;
            p.left_front_leg_rot[1] += 2.042_035 * f;
            p.tail_rot[1] += 0.5 * cos * f;
        }

        // `setupGroundCrawlingAnimation`
        let f = moving.min(on_ground);
        if f > 1.0e-5 {
            let speed = age * 0.11;
            let cos = mth::cos(f64::from(speed));
            let hind_y = (cos * cos - 2.0 * cos) / 5.0;
            let front_y = 0.7 * cos;
            let head_tail_y = 0.09 * cos * f;
            p.head_rot[1] += head_tail_y;
            p.tail_rot[1] += head_tail_y;
            let gill = (0.6 - 0.08 * (cos * cos + 2.0 * mth::sin(f64::from(speed)))) * f;
            p.top_gills_rot[0] += gill;
            p.left_gills_rot[1] -= gill;
            p.right_gills_rot[1] += gill;
            let hind_x = 0.942_477_9 * f;
            let front_x = 1.099_557_4 * f;
            p.left_hind_leg_rot[0] += hind_x;
            p.left_hind_leg_rot[1] += (1.5 - hind_y) * f;
            p.left_hind_leg_rot[2] += -0.1 * f;
            p.left_front_leg_rot[0] += front_x;
            p.left_front_leg_rot[1] += (FRAC_PI_2 - front_y) * f;
            p.right_hind_leg_rot[0] += hind_x;
            p.right_hind_leg_rot[1] += (-1.0 - hind_y) * f;
            p.right_front_leg_rot[0] += front_x;
            p.right_front_leg_rot[1] += (-FRAC_PI_2 - front_y) * f;
        }

        // `setupLayStillOnGroundAnimation`
        let f = not_moving.min(on_ground);
        if f > 1.0e-5 {
            let speed = age * 0.09;
            let sin = mth::sin(f64::from(speed));
            let cos = mth::cos(f64::from(speed));
            let m1 = sin * sin - 2.0 * sin;
            let m2 = cos * cos - 3.0 * sin;
            p.head_rot[0] += -0.09 * m1 * f;
            p.head_rot[2] += -0.2 * f;
            p.tail_rot[1] += (-0.1 + 0.1 * m1) * f;
            let gill = (0.6 + 0.05 * m2) * f;
            p.top_gills_rot[0] += gill;
            p.left_gills_rot[1] -= gill;
            p.right_gills_rot[1] += gill;
            p.left_hind_leg_rot[0] += 1.1 * f;
            p.left_hind_leg_rot[1] += 1.0 * f;
            p.left_front_leg_rot[0] += 0.8 * f;
            p.left_front_leg_rot[1] += 2.3 * f;
            p.left_front_leg_rot[2] -= 0.5 * f;
        }

        // `setupPlayDeadAnimation`
        if playing_dead > 1.0e-5 {
            p.left_hind_leg_rot[0] += 1.413_716_7 * playing_dead;
            p.left_hind_leg_rot[1] += 1.099_557_4 * playing_dead;
            p.left_hind_leg_rot[2] += FRAC_PI_4 * playing_dead;
            p.left_front_leg_rot[0] += FRAC_PI_4 * playing_dead;
            p.left_front_leg_rot[1] += 2.042_035 * playing_dead;
            p.body_rot[0] += -0.15 * playing_dead;
            p.body_rot[2] += 0.35 * playing_dead;
        }

        // `applyMirrorLegRotations`
        if mirrored_legs > 1.0e-5 {
            p.right_hind_leg_rot[0] += p.left_hind_leg_rot[0] * mirrored_legs;
            p.right_hind_leg_rot[1] += -p.left_hind_leg_rot[1] * mirrored_legs;
            p.right_hind_leg_rot[2] += -p.left_hind_leg_rot[2] * mirrored_legs;
            p.right_front_leg_rot[0] += p.left_front_leg_rot[0] * mirrored_legs;
            p.right_front_leg_rot[1] += -p.left_front_leg_rot[1] * mirrored_legs;
            p.right_front_leg_rot[2] += -p.left_front_leg_rot[2] * mirrored_legs;
        }
        p
    }
}

/// Precomputed bone positions and rotations for `EnderDragonModel`, since the 5 neck
/// segments, head, and 12 tail segments chain positions iteratively.
#[derive(Debug, Clone, Copy)]
pub(super) struct DragonPose {
    root_y: f32,
    root_z: f32,
    root_x_rot: f32,
    jaw_x_rot: f32,
    bounce: f32,
    body_z_rot: f32,
    wing_rot: [f32; 3],
    wing_tip_z_rot: f32,
    head_pos: [f32; 3],
    head_rot: [f32; 3],
    neck_pos: [[f32; 3]; 5],
    neck_rot: [[f32; 3]; 5],
    tail_pos: [[f32; 3]; 12],
    tail_rot: [[f32; 3]; 12],
}

impl DragonPose {
    pub(super) fn compute(
        history: &DragonFlightHistory,
        flap_time: f32,
        partial: f32,
        sitting: bool,
        neck0_rest: [f32; 3],
        tail0_rest: [f32; 3],
    ) -> DragonPose {
        let flap = flap_time * TAU;
        let jaw_x_rot = (mth::sin(f64::from(flap)) + 1.0) * 0.2;
        let mut bounce = mth::sin(f64::from(flap - 1.0)) + 1.0;
        bounce = (bounce * bounce + bounce * 2.0) * 0.05;
        let root_y = (bounce - 2.0) * 16.0;
        let root_z = -48.0;
        let root_x_rot = bounce * 2.0 * DEGREES;

        let head_part_y_offset = |part: i32, body_pos: (f64, f32), part_pos: (f64, f32)| -> f32 {
            if sitting {
                part as f32
            } else if part == 6 {
                0.0
            } else {
                (part_pos.0 - body_pos.0) as f32
            }
        };

        let start = history.get_lerped(6, partial);
        let s5 = history.get_lerped(5, partial);
        let s10 = history.get_lerped(10, partial);
        let rot2 = mth::wrap_degrees(s5.1 - s10.1);
        let rot = mth::wrap_degrees(s5.1 + rot2 / 2.0);

        let mut neck_pos = [[0.0; 3]; 5];
        let mut neck_rot = [[0.0; 3]; 5];
        let (mut xx, mut yy, mut zz) = (neck0_rest[0], neck0_rest[1], neck0_rest[2]);
        for i in 0..5 {
            let point = history.get_lerped(5 - i as i32, partial);
            let nx_base = mth::cos(f64::from(i as f32 * 0.45 + flap)) * 0.15;
            let y_rot = mth::wrap_degrees(point.1 - start.1) * DEGREES * 1.5;
            let x_rot = nx_base + head_part_y_offset(i as i32, start, point) * DEGREES * 1.5 * 5.0;
            let z_rot = -mth::wrap_degrees(point.1 - rot) * DEGREES * 1.5;
            neck_pos[i] = [xx, yy, zz];
            neck_rot[i] = [x_rot, y_rot, z_rot];
            xx -= mth::sin(f64::from(y_rot)) * mth::cos(f64::from(x_rot)) * 10.0;
            yy += mth::sin(f64::from(x_rot)) * 10.0;
            zz -= mth::cos(f64::from(y_rot)) * mth::cos(f64::from(x_rot)) * 10.0;
        }

        let current = history.get_lerped(0, partial);
        let head_pos = [xx, yy, zz];
        let head_rot = [
            mth::wrap_degrees(head_part_y_offset(6, start, current)) * DEGREES * 1.5 * 5.0,
            mth::wrap_degrees(current.1 - start.1) * DEGREES,
            -mth::wrap_degrees(current.1 - rot) * DEGREES,
        ];
        let body_z_rot = -rot2 * 1.5 * DEGREES;
        let wing_rot = [
            0.125 - mth::cos(f64::from(flap)) * 0.2,
            -0.25,
            -(mth::sin(f64::from(flap)) + 0.125) * 0.8,
        ];
        let wing_tip_z_rot = (mth::sin(f64::from(flap + 2.0)) + 0.5) * 0.75;

        let mut tail_pos = [[0.0; 3]; 12];
        let mut tail_rot = [[0.0; 3]; 12];
        let mut tail_x_rot = 0.0f32;
        let (mut xx, mut yy, mut zz) = (tail0_rest[0], tail0_rest[1], tail0_rest[2]);
        let start = history.get_lerped(11, partial);
        for i in 0..12 {
            let point = history.get_lerped(12 + i as i32, partial);
            tail_x_rot += mth::sin(f64::from(i as f32 * 0.45 + flap)) * 0.05;
            let y_rot = (mth::wrap_degrees(point.1 - start.1) * 1.5 + 180.0) * DEGREES;
            let x_rot = tail_x_rot + (point.0 - start.0) as f32 * DEGREES * 1.5 * 5.0;
            let z_rot = mth::wrap_degrees(point.1 - rot) * DEGREES * 1.5;
            tail_pos[i] = [xx, yy, zz];
            tail_rot[i] = [x_rot, y_rot, z_rot];
            yy += mth::sin(f64::from(x_rot)) * 10.0;
            zz -= mth::cos(f64::from(y_rot)) * mth::cos(f64::from(x_rot)) * 10.0;
            xx -= mth::sin(f64::from(y_rot)) * mth::cos(f64::from(x_rot)) * 10.0;
        }

        DragonPose {
            root_y,
            root_z,
            root_x_rot,
            jaw_x_rot,
            bounce,
            body_z_rot,
            wing_rot,
            wing_tip_z_rot,
            head_pos,
            head_rot,
            neck_pos,
            neck_rot,
            tail_pos,
            tail_rot,
        }
    }
}

/// `FrogModel.setupAnim`.
pub(super) fn pose_frog(anims: &Animations, s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let MobExtra::Frog {
        jump,
        croak,
        tongue,
        swim_idle,
        in_water,
    } = s.extra
    else {
        return true;
    };
    apply_state(
        anims,
        "FrogAnimation.FROG_JUMP",
        jump.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "FrogAnimation.FROG_CROAK",
        croak.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "FrogAnimation.FROG_TONGUE",
        tongue.start_tick,
        s.age,
        name,
        m,
    );
    if *in_water {
        apply_walk(
            anims,
            "FrogAnimation.FROG_SWIM",
            s.walk_pos,
            s.walk_speed,
            1.0,
            2.5,
            name,
            m,
        );
    } else {
        apply_walk(
            anims,
            "FrogAnimation.FROG_WALK",
            s.walk_pos,
            s.walk_speed,
            1.5,
            2.5,
            name,
            m,
        );
    }
    apply_state(
        anims,
        "FrogAnimation.FROG_IDLE_WATER",
        swim_idle.start_tick,
        s.age,
        name,
        m,
    );
    if name == "croaking_body" {
        return croak.is_started();
    }
    true
}

/// `WardenModel.setupAnim`.
pub(super) fn pose_warden(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    let speed_mod = (3.0 * s.walk_speed).min(0.5);
    let adj_pos = s.walk_pos * 0.8662;
    let adj_cos = mth::cos(f64::from(adj_pos));
    let adj_sin = mth::sin(f64::from(adj_pos));
    let speed_min = speed_mod.min(0.35);
    let scaled_age = s.age * 0.1;
    let wob_cos = mth::cos(f64::from(scaled_age));
    let wob_sin = mth::sin(f64::from(scaled_age));
    let tendril_anim = match s.extra {
        MobExtra::Warden {
            tendril,
            tendril_old,
            ..
        } => mth::lerp(s.partial, *tendril_old as f32, *tendril as f32) / 10.0,
        _ => 0.0,
    };
    let tendril_x_rot = tendril_anim
        * ((f64::from(s.age) * 2.25).cos() * std::f64::consts::PI * f64::from(0.1f32)) as f32;

    match name {
        "head" => {
            m.rotation[0] = s.head_pitch
                + 1.2 * mth::cos(f64::from(adj_pos + FRAC_PI_2)) * speed_min
                + 0.06 * wob_sin;
            m.rotation[1] = s.head_yaw;
            m.rotation[2] += 0.3 * adj_sin * speed_mod + 0.06 * wob_cos;
        }
        "body" => {
            m.rotation[0] = adj_cos * speed_min + 0.025 * wob_cos;
            m.rotation[2] = 0.1 * adj_sin * speed_mod + 0.025 * wob_sin;
        }
        "left_leg" => m.rotation[0] = adj_cos * speed_mod,
        "right_leg" => m.rotation[0] = mth::cos(f64::from(adj_pos + PI)) * speed_mod,
        "left_arm" => {
            m.rotation = [-(0.8 * adj_cos * speed_mod), 0.0, 0.0];
            m.position = [13.0, -13.0, 1.0];
        }
        "right_arm" => {
            m.rotation = [-(0.8 * adj_sin * speed_mod), 0.0, 0.0];
            m.position = [-13.0, -13.0, 1.0];
        }
        "left_tendril" => m.rotation[0] = tendril_x_rot,
        "right_tendril" => m.rotation[0] = -tendril_x_rot,
        _ => {}
    }

    if let MobExtra::Warden {
        attack,
        sonic_boom,
        digging,
        emerge,
        roar,
        sniff,
        ..
    } = s.extra
    {
        apply_state(
            anims,
            "WardenAnimation.WARDEN_ATTACK",
            attack.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "WardenAnimation.WARDEN_SONIC_BOOM",
            sonic_boom.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "WardenAnimation.WARDEN_DIG",
            digging.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "WardenAnimation.WARDEN_EMERGE",
            emerge.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "WardenAnimation.WARDEN_ROAR",
            roar.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "WardenAnimation.WARDEN_SNIFF",
            sniff.start_tick,
            s.age,
            name,
            m,
        );
    }
    true
}

/// `CamelModel.setupAnim` (adult `AdultCamelModel` and baby `BabyCamelModel`).
pub(super) fn pose_camel(anims: &Animations, s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let (sit, sit_pose, sit_up, idle, dash, jump_cooldown) = match s.extra {
        MobExtra::Camel {
            sit,
            sit_pose,
            sit_up,
            idle,
            dash,
            dash_cooldown,
            ..
        } => (
            sit.start_tick,
            sit_pose.start_tick,
            sit_up.start_tick,
            idle.start_tick,
            dash.start_tick,
            (*dash_cooldown as f32 - s.partial).max(0.0),
        ),
        _ => (i32::MIN, i32::MIN, i32::MIN, i32::MIN, i32::MIN, 0.0),
    };
    if name == "head" {
        let y_deg = (s.head_yaw / DEGREES).clamp(-30.0, 30.0);
        let mut x_deg = (s.head_pitch / DEGREES).clamp(-25.0, 45.0);
        if jump_cooldown > 0.0 {
            x_deg = (x_deg + 45.0 * jump_cooldown / 55.0).clamp(-25.0, 70.0);
        }
        m.rotation[1] = y_deg * DEGREES;
        m.rotation[0] = x_deg * DEGREES;
    }
    let (walk_k, sit_k, sit_pose_k, standup_k, idle_k, dash_k) = if s.baby {
        (
            "CamelBabyAnimation.CAMEL_BABY_WALK",
            "CamelBabyAnimation.CAMEL_BABY_SIT",
            "CamelBabyAnimation.CAMEL_BABY_SIT_POSE",
            "CamelBabyAnimation.CAMEL_BABY_STANDUP",
            "CamelBabyAnimation.CAMEL_BABY_IDLE",
            "CamelBabyAnimation.CAMEL_BABY_DASH",
        )
    } else {
        (
            "CamelAnimation.CAMEL_WALK",
            "CamelAnimation.CAMEL_SIT",
            "CamelAnimation.CAMEL_SIT_POSE",
            "CamelAnimation.CAMEL_STANDUP",
            "CamelAnimation.CAMEL_IDLE",
            "CamelAnimation.CAMEL_DASH",
        )
    };
    apply_walk(anims, walk_k, s.walk_pos, s.walk_speed, 2.0, 2.5, name, m);
    apply_state(anims, sit_k, sit, s.age, name, m);
    apply_state(anims, sit_pose_k, sit_pose, s.age, name, m);
    apply_state(anims, standup_k, sit_up, s.age, name, m);
    apply_state(anims, idle_k, idle, s.age, name, m);
    apply_state(anims, dash_k, dash, s.age, name, m);
    true
}

/// `BatModel.setupAnim`.
pub(super) fn pose_bat(anims: &Animations, s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let MobExtra::Bat { fly, rest, resting } = s.extra else {
        return true;
    };
    if *resting && name == "head" {
        m.rotation[1] = s.head_yaw;
    }
    apply_state(
        anims,
        "BatAnimation.BAT_FLYING",
        fly.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "BatAnimation.BAT_RESTING",
        rest.start_tick,
        s.age,
        name,
        m,
    );
    true
}

/// `ArmadilloModel.setupAnim` (adult and baby).
pub(super) fn pose_armadillo(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    let (roll_out, roll_up, peek, hiding) = match s.extra {
        MobExtra::Armadillo {
            roll_out,
            roll_up,
            peek,
            hiding_in_shell,
            ..
        } => (
            roll_out.start_tick,
            roll_up.start_tick,
            peek.start_tick,
            *hiding_in_shell,
        ),
        _ => (i32::MIN, i32::MIN, i32::MIN, false),
    };
    if hiding {
        match name {
            "body" => m.skip_draw = true,
            "left_hind_leg" | "right_hind_leg" | "tail" => return false,
            _ => {}
        }
    } else {
        match name {
            "cube" => return false,
            "head" => {
                m.rotation[0] = (s.head_pitch / DEGREES).clamp(-22.5, 25.0) * DEGREES;
                m.rotation[1] = (s.head_yaw / DEGREES).clamp(-32.5, 32.5) * DEGREES;
            }
            _ => {}
        }
    }
    let (walk_k, roll_out_k, roll_up_k, peek_k) = if s.baby {
        (
            "BabyArmadilloAnimation.ARMADILLO_BABY_WALK",
            "BabyArmadilloAnimation.ARMADILLO_BABY_ROLL_OUT",
            "BabyArmadilloAnimation.ARMADILLO_BABY_ROLL_UP",
            "BabyArmadilloAnimation.ARMADILLO_BABY_PEEK",
        )
    } else {
        (
            "ArmadilloAnimation.ARMADILLO_WALK",
            "ArmadilloAnimation.ARMADILLO_ROLL_OUT",
            "ArmadilloAnimation.ARMADILLO_ROLL_UP",
            "ArmadilloAnimation.ARMADILLO_PEEK",
        )
    };
    if !hiding {
        apply_walk(anims, walk_k, s.walk_pos, s.walk_speed, 16.5, 2.5, name, m);
    }
    apply_state(anims, roll_out_k, roll_out, s.age, name, m);
    apply_state(anims, roll_up_k, roll_up, s.age, name, m);
    apply_state(anims, peek_k, peek, s.age, name, m);
    true
}

/// `BreezeModel.setupAnim` (body, eyes, and wind layers).
pub(super) fn pose_breeze(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    let MobExtra::Breeze {
        idle,
        shoot,
        slide,
        slide_back,
        inhale,
        long_jump,
    } = s.extra
    else {
        return true;
    };
    apply_state(
        anims,
        "BreezeAnimation.IDLE",
        idle.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "BreezeAnimation.SHOOT",
        shoot.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "BreezeAnimation.SLIDE",
        slide.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "BreezeAnimation.SLIDE_BACK",
        slide_back.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "BreezeAnimation.INHALE",
        inhale.start_tick,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "BreezeAnimation.JUMP",
        long_jump.start_tick,
        s.age,
        name,
        m,
    );
    true
}

/// `CopperGolemModel.setupAnim`.
pub(super) fn pose_copper_golem(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    if name == "head" {
        m.rotation[0] = s.head_pitch;
        m.rotation[1] = s.head_yaw;
    }
    if !s.holding_either {
        apply_walk(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_WALK",
            s.walk_pos,
            s.walk_speed,
            2.0,
            2.5,
            name,
            m,
        );
    } else {
        apply_walk(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_WALK_ITEM",
            s.walk_pos,
            s.walk_speed,
            2.0,
            2.5,
            name,
            m,
        );
        // `poseHeldItemArmsIfStill`
        match name {
            "right_arm" => {
                m.rotation[0] = m.rotation[0].min(-0.872_664_63);
                m.rotation[1] = m.rotation[1].min(-0.113_446_4);
                m.rotation[2] = m.rotation[2].min(-0.064_577_185);
            }
            "left_arm" => {
                m.rotation[0] = m.rotation[0].min(-0.872_664_63);
                m.rotation[1] = m.rotation[1].max(0.113_446_4);
                m.rotation[2] = m.rotation[2].max(0.064_577_185);
            }
            _ => {}
        }
    }
    if let MobExtra::CopperGolem {
        idle,
        get_item,
        get_no_item,
        drop_item,
        drop_no_item,
        ..
    } = s.extra
    {
        apply_state(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_IDLE",
            idle.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_CHEST_INTERACTION_NOITEM_GET",
            get_item.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_CHEST_INTERACTION_NOITEM_NOGET",
            get_no_item.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_CHEST_INTERACTION_ITEM_DROP",
            drop_item.start_tick,
            s.age,
            name,
            m,
        );
        apply_state(
            anims,
            "CopperGolemAnimation.COPPER_GOLEM_CHEST_INTERACTION_ITEM_NODROP",
            drop_no_item.start_tick,
            s.age,
            name,
            m,
        );
    }
    true
}

/// `CreakingModel.setupAnim`.
pub(super) fn pose_creaking(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    if name == "head" {
        m.rotation[0] = s.head_pitch;
        m.rotation[1] = s.head_yaw;
    }
    let (can_move, attack, invuln, death) = match s.extra {
        MobExtra::Creaking {
            can_move,
            attack,
            invulnerable,
            death,
            ..
        } => (
            *can_move,
            attack.start_tick,
            invulnerable.start_tick,
            death.start_tick,
        ),
        _ => (true, i32::MIN, i32::MIN, i32::MIN),
    };
    if can_move {
        apply_walk(
            anims,
            "CreakingAnimation.CREAKING_WALK",
            s.walk_pos,
            s.walk_speed,
            1.0,
            1.0,
            name,
            m,
        );
    }
    apply_state(
        anims,
        "CreakingAnimation.CREAKING_ATTACK",
        attack,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "CreakingAnimation.CREAKING_INVULNERABLE",
        invuln,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "CreakingAnimation.CREAKING_DEATH",
        death,
        s.age,
        name,
        m,
    );
    true
}

/// `NautilusModel.setupAnim` (nautilus and zombie nautilus).
pub(super) fn pose_nautilus(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    if name == "body" {
        m.rotation[1] = (s.head_yaw / DEGREES).clamp(-10.0, 10.0) * DEGREES;
        m.rotation[0] = (s.head_pitch / DEGREES).clamp(-10.0, 10.0) * DEGREES;
    }
    apply_walk(
        anims,
        "NautilusAnimation.SWIMMING",
        s.walk_pos + s.age / 5.0,
        s.walk_speed + 0.2,
        2.0,
        3.0,
        name,
        m,
    );
    true
}

/// `RabbitModel.setupAnim` (adult and baby).
pub(super) fn pose_rabbit(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    let (hop, idle_tilt) = match s.extra {
        MobExtra::Rabbit {
            hop,
            idle_head_tilt,
            ..
        } => (hop.start_tick, idle_head_tilt.start_tick),
        _ => (i32::MIN, i32::MIN),
    };
    if idle_tilt == i32::MIN && name == "head" {
        m.rotation[1] = s.head_yaw;
        m.rotation[0] = s.head_pitch;
    }
    let (hop_k, tilt_k) = if s.baby {
        (
            "BabyRabbitAnimation.HOP",
            "BabyRabbitAnimation.IDLE_HEAD_TILT",
        )
    } else {
        ("RabbitAnimation.HOP", "RabbitAnimation.IDLE_HEAD_TILT")
    };
    apply_state(anims, hop_k, hop, s.age, name, m);
    apply_state(anims, tilt_k, idle_tilt, s.age, name, m);
    true
}

/// `SnifferModel.setupAnim` + `SniffletModel.setupAnim`.
pub(super) fn pose_sniffer(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    if name == "head" {
        m.rotation[0] = s.head_pitch;
        m.rotation[1] = s.head_yaw;
    }
    let (searching, dig, sniff, rise, happy, scent) = match s.extra {
        MobExtra::Sniffer {
            digging,
            sniffing,
            rising,
            feeling_happy,
            scenting,
            state,
        } => (
            *state == 4,
            digging.start_tick,
            sniffing.start_tick,
            rising.start_tick,
            feeling_happy.start_tick,
            scenting.start_tick,
        ),
        _ => (false, i32::MIN, i32::MIN, i32::MIN, i32::MIN, i32::MIN),
    };
    let walk_k = if searching {
        "SnifferAnimation.SNIFFER_SNIFF_SEARCH"
    } else {
        "SnifferAnimation.SNIFFER_WALK"
    };
    apply_walk(anims, walk_k, s.walk_pos, s.walk_speed, 9.0, 100.0, name, m);
    apply_state(anims, "SnifferAnimation.SNIFFER_DIG", dig, s.age, name, m);
    apply_state(
        anims,
        "SnifferAnimation.SNIFFER_LONGSNIFF",
        sniff,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "SnifferAnimation.SNIFFER_STAND_UP",
        rise,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "SnifferAnimation.SNIFFER_HAPPY",
        happy,
        s.age,
        name,
        m,
    );
    apply_state(
        anims,
        "SnifferAnimation.SNIFFER_SNIFFSNIFF",
        scent,
        s.age,
        name,
        m,
    );
    if s.baby {
        apply_static(anims, "SnifferAnimation.BABY_TRANSFORM", name, m);
    }
    true
}

/// `AdultAxolotlModel.setupAnim` and `BabyAxolotlModel.setupAnim`.
pub(super) fn pose_axolotl(
    anims: &Animations,
    s: &AnimState<'_>,
    name: &str,
    m: &mut Moved,
) -> bool {
    if s.baby {
        if let MobExtra::Axolotl {
            baby_swim,
            baby_walk,
            baby_idle_ground,
            baby_idle_water_ground,
            baby_idle_water,
            baby_play_dead,
            ..
        } = s.extra
        {
            if baby_walk.is_started() {
                apply_walk(
                    anims,
                    "BabyAxolotlAnimation.AXOLOTL_WALK_FLOOR",
                    s.walk_pos,
                    s.walk_speed,
                    15.0,
                    30.0,
                    name,
                    m,
                );
            }
            apply_state(
                anims,
                "BabyAxolotlAnimation.BABY_AXOLOTL_SWIM",
                baby_swim.start_tick,
                s.age,
                name,
                m,
            );
            // Exact vanilla `BabyAxolotlModel.java:108`: passes `walkAnimationState`.
            apply_state(
                anims,
                "BabyAxolotlAnimation.WALK_FLOOR_UNDERWATER",
                baby_walk.start_tick,
                s.age,
                name,
                m,
            );
            apply_state(
                anims,
                "BabyAxolotlAnimation.BABY_AXOLOTL_IDLE_FLOOR",
                baby_idle_ground.start_tick,
                s.age,
                name,
                m,
            );
            apply_state(
                anims,
                "BabyAxolotlAnimation.IDLE_UNDERWATER",
                baby_idle_water.start_tick,
                s.age,
                name,
                m,
            );
            apply_state(
                anims,
                "BabyAxolotlAnimation.IDLE_FLOOR_UNDERWATER",
                baby_idle_water_ground.start_tick,
                s.age,
                name,
                m,
            );
            apply_state(
                anims,
                "BabyAxolotlAnimation.BABY_AXOLOTL_PLAY_DEAD",
                baby_play_dead.start_tick,
                s.age,
                name,
                m,
            );
        }
        return true;
    }

    let Some(p) = s.axolotl_pose else {
        return true;
    };
    let add_rot = |m: &mut Moved, r: [f32; 3]| {
        m.rotation[0] += r[0];
        m.rotation[1] += r[1];
        m.rotation[2] += r[2];
    };
    match name {
        "body" => {
            m.position[1] += p.body_dy;
            add_rot(m, p.body_rot);
        }
        "head" => add_rot(m, p.head_rot),
        "tail" => add_rot(m, p.tail_rot),
        "top_gills" => add_rot(m, p.top_gills_rot),
        "left_gills" => add_rot(m, p.left_gills_rot),
        "right_gills" => add_rot(m, p.right_gills_rot),
        "left_hind_leg" => add_rot(m, p.left_hind_leg_rot),
        "right_hind_leg" => add_rot(m, p.right_hind_leg_rot),
        "left_front_leg" => add_rot(m, p.left_front_leg_rot),
        "right_front_leg" => add_rot(m, p.right_front_leg_rot),
        _ => {}
    }
    true
}

/// `FoxModel`, `AdultFoxModel`, and `BabyFoxModel`.
pub(super) fn pose_fox(anims: &Animations, s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let (flags, head_roll, crouch_amount) = match s.extra {
        MobExtra::Fox {
            flags,
            interested_angle,
            interested_angle_old,
            crouch_amount,
            crouch_amount_old,
        } => (
            *flags,
            mth::lerp(s.partial, *interested_angle_old, *interested_angle) * 0.11 * PI,
            mth::lerp(s.partial, *crouch_amount_old, *crouch_amount),
        ),
        _ => (0, 0.0, 0.0),
    };
    let sitting = flags & 1 != 0;
    let crouching = flags & 4 != 0;
    let pouncing = flags & 16 != 0;
    let sleeping = flags & 32 != 0;
    let faceplanted = flags & 64 != 0;

    // 1. `setWalkingPose`
    if name == "head" {
        m.rotation[2] = head_roll;
    }
    if s.baby {
        apply_walk(
            anims,
            "FoxBabyAnimation.FOX_BABY_WALK",
            s.walk_pos,
            s.walk_speed,
            1.0,
            2.5,
            name,
            m,
        );
    } else {
        match name {
            "right_hind_leg" | "left_front_leg" => {
                m.rotation[0] = mth::cos(f64::from(s.walk_pos * 0.6662)) * 1.4 * s.walk_speed;
            }
            "left_hind_leg" | "right_front_leg" => {
                m.rotation[0] = mth::cos(f64::from(s.walk_pos * 0.6662 + PI)) * 1.4 * s.walk_speed;
            }
            _ => {}
        }
    }

    // 2. `crouching` / `sleeping` / `sitting`
    if crouching {
        let wiggle = mth::cos(f64::from(s.age)) * 0.05;
        match name {
            "body" => {
                m.rotation[0] += 0.104_719_76;
                m.rotation[1] = wiggle;
                m.position[1] += if s.baby {
                    crouch_amount / 6.0
                } else {
                    crouch_amount
                };
            }
            "head" => m.position[1] += crouch_amount * s.age_scale,
            "right_hind_leg" | "left_hind_leg" => m.rotation[2] = wiggle,
            "right_front_leg" | "left_front_leg" => m.rotation[2] = wiggle / 2.0,
            _ => {}
        }
    } else if sleeping {
        if matches!(
            name,
            "right_hind_leg" | "left_hind_leg" | "right_front_leg" | "left_front_leg"
        ) {
            return false;
        }
        if s.baby {
            match name {
                "body" => {
                    m.rotation[2] = -FRAC_PI_2;
                    m.rotation[0] = -0.174_532_92;
                    m.position[0] -= 1.5;
                    m.position[1] += 1.5;
                    m.position[2] -= 1.5;
                }
                "tail" => {
                    m.rotation[0] = -2.181_661_6;
                    m.position[0] -= 0.7;
                    m.position[1] += 0.9;
                    m.position[2] += 0.6;
                }
                "head" => {
                    m.position[0] -= 2.0;
                    m.position[1] += 2.8;
                    m.position[2] -= 4.0;
                    m.rotation[1] = -2.094_395_2;
                    m.rotation[2] = 0.0;
                }
                _ => {}
            }
        } else {
            match name {
                "body" => {
                    m.rotation[2] = -FRAC_PI_2;
                    m.position[1] += 5.0;
                }
                "tail" => m.rotation[0] = -2.617_993_8,
                "head" => {
                    m.position[0] += 2.0;
                    m.position[1] += 2.99;
                    m.rotation[1] = -2.094_395_2;
                    m.rotation[2] = 0.0;
                }
                _ => {}
            }
        }
    } else if sitting {
        if s.baby {
            match name {
                "body" => {
                    m.rotation[0] = -0.959_931;
                    m.position[2] -= 4.5 * s.age_scale;
                    m.position[1] += 3.0 * s.age_scale;
                }
                "tail" => {
                    m.position[1] -= 0.6;
                    m.position[2] -= 2.0 * s.age_scale;
                    m.rotation[0] = 0.959_931_14;
                }
                "head" => {
                    m.rotation[0] = 0.0;
                    m.rotation[1] = 0.0;
                    m.position[1] -= 0.75;
                }
                "right_front_leg" => {
                    m.rotation[0] = -0.261_799_4;
                    m.position[2] -= 1.5;
                    m.position[0] += 0.01;
                }
                "left_front_leg" => {
                    m.rotation[0] = -0.261_799_4;
                    m.position[2] -= 1.5;
                    m.position[0] -= 0.01;
                }
                "right_hind_leg" => {
                    m.position[2] -= 3.75;
                    m.position[0] += 0.01;
                }
                "left_hind_leg" => {
                    m.position[2] -= 3.75;
                    m.position[0] -= 0.01;
                }
                _ => {}
            }
        } else {
            match name {
                "body" => {
                    m.rotation[0] = FRAC_PI_6;
                    m.position[1] -= 7.0;
                    m.position[2] += 3.0;
                }
                "tail" => {
                    m.rotation[0] = FRAC_PI_4;
                    m.position[2] -= 1.0;
                }
                "head" => {
                    m.rotation[0] = 0.0;
                    m.rotation[1] = 0.0;
                    m.position[1] -= 6.5;
                    m.position[2] += 2.75;
                }
                "right_front_leg" | "left_front_leg" => m.rotation[0] = -0.261_799_4,
                "right_hind_leg" | "left_hind_leg" => {
                    m.rotation[0] = -1.308_996_9;
                    m.position[1] += 4.0;
                    m.position[2] -= 0.25;
                }
                _ => {}
            }
        }
    }

    // 3. `setPouncingPose` (adult only)
    if pouncing && !s.baby {
        let crouch = crouch_amount / 2.0;
        if matches!(name, "body" | "head") {
            m.position[1] -= crouch;
        }
    }

    // 4. Head look & sleeping wobble
    if !sleeping && !faceplanted && !crouching && name == "head" {
        m.rotation[0] = s.head_pitch;
        m.rotation[1] = s.head_yaw;
    }
    if sleeping && name == "head" {
        m.rotation[0] = 0.0;
        m.rotation[1] = -2.094_395_2;
        m.rotation[2] = mth::cos(f64::from(s.age * 0.027)) / 22.0;
    }

    // 5. Faceplanted leg wiggle
    if faceplanted {
        let leg_pos = s.age * 0.67;
        match name {
            "right_hind_leg" | "left_front_leg" => {
                m.rotation[0] = mth::cos(f64::from(leg_pos * 0.4662)) * 0.1;
            }
            "left_hind_leg" | "right_front_leg" => {
                m.rotation[0] = mth::cos(f64::from(leg_pos * 0.4662 + PI)) * 0.1;
            }
            _ => {}
        }
    }
    true
}

/// `AllayModel.setupAnim`.
pub(super) fn pose_allay(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let (dancing, is_spinning, spin_prog, hold_prog) = match s.extra {
        MobExtra::Allay {
            dancing,
            dancing_ticks,
            holding_ticks,
            holding_ticks_old,
            spinning_ticks,
            spinning_ticks_old,
        } => (
            *dancing,
            (*dancing_ticks % 55.0) < 15.0,
            mth::lerp(s.partial, *spinning_ticks_old, *spinning_ticks) / 15.0,
            mth::lerp(s.partial, *holding_ticks_old, *holding_ticks) / 5.0,
        ),
        _ => (false, false, 0.0, 0.0),
    };
    let flap_speed = s.age * 20.0 * DEGREES + s.walk_pos;
    let flap_amount = mth::cos(f64::from(flap_speed)) * PI * 0.15 + s.walk_speed;
    let idle_bob_speed = s.age * 9.0 * DEGREES;
    let flying_factor = (s.walk_speed / 0.3).min(1.0);
    let idle_bob_factor = 1.0 - flying_factor;

    match name {
        "root" => {
            if dancing {
                let dance_speed = s.age * 8.0 * DEGREES + s.walk_speed;
                let dance_freq = mth::cos(f64::from(dance_speed)) * 16.0 * DEGREES;
                if is_spinning {
                    m.rotation[1] = 12.566_371 * spin_prog;
                }
                m.rotation[2] = dance_freq * (1.0 - spin_prog);
            }
            m.position[1] += f64::from(idle_bob_speed).cos() as f32 * 0.25 * idle_bob_factor;
        }
        "head" => {
            if dancing {
                let dance_speed = s.age * 8.0 * DEGREES + s.walk_speed;
                m.rotation[1] =
                    mth::cos(f64::from(dance_speed)) * 30.0 * DEGREES * (1.0 - spin_prog);
                m.rotation[2] =
                    mth::cos(f64::from(dance_speed)) * 14.0 * DEGREES * (1.0 - spin_prog);
            } else {
                m.rotation[0] = s.head_pitch;
                m.rotation[1] = s.head_yaw;
            }
        }
        "body" => m.rotation[0] = flying_factor * FRAC_PI_4,
        "right_wing" => {
            m.rotation[0] = 0.436_332_32 * (1.0 - flying_factor);
            m.rotation[1] = -FRAC_PI_4 + flap_amount;
        }
        "left_wing" => {
            m.rotation[0] = 0.436_332_32 * (1.0 - flying_factor);
            m.rotation[1] = FRAC_PI_4 - flap_amount;
        }
        "right_arm" | "left_arm" => {
            let arm_x = hold_prog * mth::lerp(flying_factor, -FRAC_PI_3, -1.134_464);
            let arm_idle_factor = idle_bob_factor * (1.0 - hold_prog);
            let arm_idle_z = 0.436_332_32
                - mth::cos(f64::from(idle_bob_speed + 4.712_389)) * PI * 0.075 * arm_idle_factor;
            m.rotation[0] = arm_x;
            if name == "right_arm" {
                m.rotation[1] = 0.279_252_68 * hold_prog;
                m.rotation[2] = arm_idle_z;
            } else {
                m.rotation[1] = -0.279_252_68 * hold_prog;
                m.rotation[2] = -arm_idle_z;
            }
        }
        _ => {}
    }
    true
}

/// `DolphinModel.setupAnim` (adult and baby).
pub(super) fn pose_dolphin(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let moving = matches!(s.extra, MobExtra::Dolphin { moving: true });
    let wave = mth::cos(f64::from(s.age * 0.3));
    match name {
        "body" => {
            m.rotation[0] = s.head_pitch;
            m.rotation[1] = s.head_yaw;
            if moving {
                m.rotation[0] += -0.05 - 0.05 * wave;
            }
        }
        "tail" if moving => m.rotation[0] = -0.1 * wave,
        "tail_fin" if moving => m.rotation[0] = -0.2 * wave,
        _ => {}
    }
    true
}

/// `GuardianModel.setupAnim` (guardian and elder guardian).
pub(super) fn pose_guardian(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    const SPIKE_X: [f32; 12] = [
        0.0, 0.0, 8.0, -8.0, -8.0, 8.0, 8.0, -8.0, 0.0, 0.0, 8.0, -8.0,
    ];
    const SPIKE_Y: [f32; 12] = [
        -8.0, -8.0, -8.0, -8.0, 0.0, 0.0, 0.0, 0.0, 8.0, 8.0, 8.0, 8.0,
    ];
    const SPIKE_Z: [f32; 12] = [
        8.0, -8.0, 0.0, 0.0, -8.0, -8.0, 8.0, 8.0, 8.0, -8.0, 0.0, 0.0,
    ];

    let (tail_anim, spikes_anim, eye_pos, look_dir, look_at) = match s.extra {
        MobExtra::Guardian {
            tail,
            tail_old,
            spikes,
            spikes_old,
            eye_pos,
            look_dir,
            look_at,
            ..
        } => (
            mth::lerp(s.partial, *tail_old, *tail),
            mth::lerp(s.partial, *spikes_old, *spikes),
            *eye_pos,
            *look_dir,
            *look_at,
        ),
        _ => (0.0, 0.0, [0.0; 3], [0.0, 0.0, 1.0], None),
    };
    let withdrawal = (1.0 - spikes_anim) * 0.55;

    if let Some(rest) = name.strip_prefix("spike")
        && let Ok(i) = rest.parse::<usize>()
        && i < 12
    {
        let off = 1.0 + mth::cos(f64::from(s.age * 1.5 + i as f32)) * 0.01 - withdrawal;
        m.position = [SPIKE_X[i] * off, 16.0 + SPIKE_Y[i] * off, SPIKE_Z[i] * off];
        return true;
    }

    match name {
        "head" => {
            m.rotation[1] = s.head_yaw;
            m.rotation[0] = s.head_pitch;
        }
        "eye" => {
            if let Some(target) = look_at {
                m.position[1] = if target[1] - eye_pos[1] > 0.0 {
                    0.0
                } else {
                    1.0
                };
                let dx = eye_pos[0] - target[0];
                let dz = eye_pos[2] - target[2];
                let len = (dx * dx + dz * dz).sqrt();
                if len > 1.0e-4 {
                    let nx = dx / len;
                    let nz = dz / len;
                    // `Vec3.yRot(FRAC_PI_2)`: `(x*cos + z*sin, y, z*cos - x*sin)`
                    let c = f64::from(mth::cos(f64::from(FRAC_PI_2)));
                    let sn = f64::from(mth::sin(f64::from(FRAC_PI_2)));
                    let rx = nx * c + nz * sn;
                    let rz = nz * c - nx * sn;
                    let dot = look_dir[0] * rx + look_dir[2] * rz;
                    let sign = if dot > 0.0 {
                        1.0
                    } else if dot < 0.0 {
                        -1.0
                    } else {
                        0.0
                    };
                    m.position[0] = (dot.abs() as f32).sqrt() * 2.0 * sign;
                }
            }
        }
        "tail0" => m.rotation[1] = mth::sin(f64::from(tail_anim)) * PI * 0.05,
        "tail1" => m.rotation[1] = mth::sin(f64::from(tail_anim)) * PI * 0.1,
        "tail2" => m.rotation[1] = mth::sin(f64::from(tail_anim)) * PI * 0.15,
        _ => {}
    }
    true
}

/// `EnderDragonModel.setupAnim`.
pub(super) fn pose_dragon(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let Some(p) = s.dragon_pose else {
        return true;
    };
    if name.is_empty() {
        m.position[1] = p.root_y;
        m.position[2] = p.root_z;
        m.rotation[0] = p.root_x_rot;
        return true;
    }
    if let Some(rest) = name.strip_prefix("neck")
        && let Ok(i) = rest.parse::<usize>()
        && i < 5
    {
        m.position = p.neck_pos[i];
        m.rotation = p.neck_rot[i];
        return true;
    }
    if let Some(rest) = name.strip_prefix("tail")
        && let Ok(i) = rest.parse::<usize>()
        && i < 12
    {
        m.position = p.tail_pos[i];
        m.rotation = p.tail_rot[i];
        return true;
    }
    match name {
        "head" => {
            m.position = p.head_pos;
            m.rotation = p.head_rot;
        }
        "jaw" => m.rotation[0] = p.jaw_x_rot,
        "body" => m.rotation[2] = p.body_z_rot,
        "left_wing" => m.rotation = p.wing_rot,
        "left_wing_tip" => m.rotation[2] = p.wing_tip_z_rot,
        "right_wing" => m.rotation = [p.wing_rot[0], -p.wing_rot[1], -p.wing_rot[2]],
        "right_wing_tip" => m.rotation[2] = -p.wing_tip_z_rot,
        "left_hind_leg" | "right_hind_leg" => m.rotation[0] = 1.0 + p.bounce * 0.1,
        "left_hind_leg_tip" | "right_hind_leg_tip" => m.rotation[0] = 0.5 + p.bounce * 0.1,
        "left_hind_foot" | "right_hind_foot" => m.rotation[0] = 0.75 + p.bounce * 0.1,
        "left_front_leg" | "right_front_leg" => m.rotation[0] = 1.3 + p.bounce * 0.1,
        "left_front_leg_tip" | "right_front_leg_tip" => m.rotation[0] = -0.5 - p.bounce * 0.1,
        "left_front_foot" | "right_front_foot" => m.rotation[0] = 0.75 + p.bounce * 0.1,
        _ => {}
    }
    true
}

/// `ParrotModel.setupAnim`.
pub(super) fn pose_parrot(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let (flap_angle, pose) = match s.extra {
        MobExtra::Parrot {
            flap,
            flap_old,
            flap_speed,
            flap_speed_old,
            sitting,
            flying,
            party,
            ..
        } => {
            let f = mth::lerp(s.partial, *flap_old, *flap);
            let fs = mth::lerp(s.partial, *flap_speed_old, *flap_speed);
            let angle = (mth::sin(f64::from(f)) + 1.0) * fs;
            // 0 STANDING, 1 FLYING, 2 SITTING, 3 PARTY
            let p = if *party {
                3u8
            } else if *sitting {
                2
            } else if *flying {
                1
            } else {
                0
            };
            (angle, p)
        }
        _ => (0.0, 0),
    };

    // `prepare(pose)`
    match pose {
        1 => {
            if matches!(name, "left_leg" | "right_leg") {
                m.rotation[0] += 0.698_131_7;
            }
        }
        2 => match name {
            "head" | "body" => m.position[1] += 1.9,
            "tail" => {
                m.rotation[0] += FRAC_PI_6;
                m.position[1] += 1.9;
            }
            "left_wing" => {
                m.rotation[2] = -0.0873;
                m.position[1] += 1.9;
            }
            "right_wing" => {
                m.rotation[2] = 0.0873;
                m.position[1] += 1.9;
            }
            "left_leg" | "right_leg" => {
                m.position[1] += 1.9;
                m.rotation[0] += FRAC_PI_2;
            }
            _ => {}
        },
        3 => match name {
            "left_leg" => m.rotation[2] = -0.349_065_84,
            "right_leg" => m.rotation[2] = 0.349_065_84,
            _ => {}
        },
        _ => {}
    }

    if name == "head" {
        m.rotation[0] = s.head_pitch;
        m.rotation[1] = s.head_yaw;
    }

    match pose {
        0 | 1 => {
            if pose == 0 {
                match name {
                    "left_leg" => {
                        m.rotation[0] +=
                            mth::cos(f64::from(s.walk_pos * 0.6662)) * 1.4 * s.walk_speed;
                    }
                    "right_leg" => {
                        m.rotation[0] +=
                            mth::cos(f64::from(s.walk_pos * 0.6662 + PI)) * 1.4 * s.walk_speed;
                    }
                    _ => {}
                }
            }
            let bob = flap_angle * 0.3;
            match name {
                "head" | "body" | "left_leg" | "right_leg" => m.position[1] += bob,
                "tail" => {
                    m.rotation[0] += mth::cos(f64::from(s.walk_pos * 0.6662)) * 0.3 * s.walk_speed;
                    m.position[1] += bob;
                }
                "left_wing" => {
                    m.rotation[2] = -0.0873 - flap_angle;
                    m.position[1] += bob;
                }
                "right_wing" => {
                    m.rotation[2] = 0.0873 + flap_angle;
                    m.position[1] += bob;
                }
                _ => {}
            }
        }
        2 => {}
        3 => {
            let x_pos = mth::cos(f64::from(s.age));
            let y_pos = mth::sin(f64::from(s.age));
            match name {
                "head" => {
                    m.position[0] += x_pos;
                    m.position[1] += y_pos;
                    m.rotation[0] = 0.0;
                    m.rotation[1] = 0.0;
                    m.rotation[2] = mth::sin(f64::from(s.age)) * 0.4;
                }
                "body" | "tail" => {
                    m.position[0] += x_pos;
                    m.position[1] += y_pos;
                }
                "left_wing" => {
                    m.rotation[2] = -0.0873 - flap_angle;
                    m.position[0] += x_pos;
                    m.position[1] += y_pos;
                }
                "right_wing" => {
                    m.rotation[2] = 0.0873 + flap_angle;
                    m.position[0] += x_pos;
                    m.position[1] += y_pos;
                }
                _ => {}
            }
        }
        _ => {}
    }
    true
}

/// `TurtleModel.setupAnim` + `AdultTurtleModel.setupAnim`.
pub(super) fn pose_turtle(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let (has_egg, laying_egg, on_land) = match s.extra {
        MobExtra::Turtle {
            has_egg,
            laying_egg,
            on_land,
        } => (!s.baby && *has_egg, *laying_egg, *on_land),
        _ => (false, false, false),
    };
    if name == "egg_belly" {
        return has_egg;
    }
    if name.is_empty() && has_egg {
        m.position[1] -= 1.0;
        return true;
    }
    // `QuadrupedModel.setupAnim` base:
    let qa = mth::cos(f64::from(s.walk_pos * 0.6662)) * 1.4 * s.walk_speed;
    let qb = mth::cos(f64::from(s.walk_pos * 0.6662 + PI)) * 1.4 * s.walk_speed;
    match name {
        "head" => {
            m.rotation[0] = s.head_pitch;
            m.rotation[1] = s.head_yaw;
        }
        "right_hind_leg" | "left_front_leg" => m.rotation[0] = qa,
        "left_hind_leg" | "right_front_leg" => m.rotation[0] = qb,
        _ => {}
    }
    // `TurtleModel.setupAnim` override:
    if on_land {
        let lay = if laying_egg { 4.0 } else { 1.0 };
        let amp = if laying_egg { 2.0 } else { 1.0 };
        let swing_pos = s.walk_pos * 5.0;
        let front = mth::cos(f64::from(lay * swing_pos));
        let hind = mth::cos(f64::from(swing_pos));
        match name {
            "right_front_leg" => m.rotation[1] = -front * 8.0 * s.walk_speed * amp,
            "left_front_leg" => m.rotation[1] = front * 8.0 * s.walk_speed * amp,
            "right_hind_leg" => m.rotation[1] = -hind * 3.0 * s.walk_speed,
            "left_hind_leg" => m.rotation[1] = hind * 3.0 * s.walk_speed,
            _ => {}
        }
    } else {
        let swing = mth::cos(f64::from(s.walk_pos * 0.6662 * 0.6)) * (0.5 * s.walk_speed);
        match name {
            "right_hind_leg" => m.rotation[0] = swing,
            "left_hind_leg" => m.rotation[0] = -swing,
            "right_front_leg" => m.rotation[2] = -swing,
            "left_front_leg" => m.rotation[2] = swing,
            _ => {}
        }
    }
    true
}

/// `WitherBossModel.setupAnim`.
pub(super) fn pose_wither(s: &AnimState<'_>, name: &str, m: &mut Moved) -> bool {
    let (head_x, head_y) = match s.extra {
        MobExtra::Wither {
            head_x_rot,
            head_y_rot,
            ..
        } => (*head_x_rot, *head_y_rot),
        _ => ([0.0; 2], [0.0; 2]),
    };
    let anim = mth::cos(f64::from(s.age * 0.1));
    let rib_x = (0.065 + 0.05 * anim) * PI;
    match name {
        "ribcage" => m.rotation[0] = rib_x,
        "tail" => {
            m.position = [
                -2.0,
                6.9 + mth::cos(f64::from(rib_x)) * 10.0,
                -0.5 + mth::sin(f64::from(rib_x)) * 10.0,
            ];
            m.rotation[0] = (0.265 + 0.1 * anim) * PI;
        }
        "center_head" => {
            m.rotation[1] = s.head_yaw;
            m.rotation[0] = s.head_pitch;
        }
        "right_head" => {
            m.rotation[1] = (head_y[0] - s.body_rot) * DEGREES;
            m.rotation[0] = head_x[0] * DEGREES;
        }
        "left_head" => {
            m.rotation[1] = (head_y[1] - s.body_rot) * DEGREES;
            m.rotation[0] = head_x[1] * DEGREES;
        }
        _ => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ruthenium_sim::entity::mob::{AnimationState, BinaryAnimator, DragonFlightHistory};

    use super::super::mob_anim_golden as golden;
    use super::super::mobs::{AnimFamily, AnimState, MOB_SPECS, exported, pose_part};
    use super::*;
    use crate::block_entity::affine::Affine;
    use crate::block_entity::model::ModelSet;

    fn started(tick: i32) -> AnimationState {
        AnimationState { start_tick: tick }
    }

    #[allow(clippy::too_many_arguments)]
    fn base_state<'a>(
        age: f32,
        walk_pos: f32,
        walk_speed: f32,
        y_rot_deg: f32,
        x_rot_deg: f32,
        baby: bool,
        age_scale: f32,
        extra: &'a MobExtra,
    ) -> AnimState<'a> {
        AnimState {
            head_yaw: y_rot_deg * DEGREES,
            head_pitch: x_rot_deg * DEGREES,
            body_rot: 0.0,
            walk_pos,
            walk_speed,
            walk_cos0: if walk_speed != 0.0 {
                mth::cos(f64::from(walk_pos * 0.6662))
            } else {
                0.0
            },
            walk_cos1: if walk_speed != 0.0 {
                mth::cos(f64::from(walk_pos * 0.6662 + PI))
            } else {
                0.0
            },
            age,
            swing: 0.0,
            swing_off_hand: false,
            left_handed: false,
            aggressive: false,
            holding_bow: false,
            holding_crossbow: false,
            holding_item: false,
            holding_off: false,
            holding_either: false,
            baby,
            age_scale,
            id: 0,
            riding: false,
            ridden: false,
            in_water: false,
            health_ratio: 1.0,
            partial: 0.0,
            extra,
            axolotl_pose: None,
            dragon_pose: None,
            humanoid_pose: None,
        }
    }

    fn rows_of(a: Affine) -> [f32; 12] {
        [
            a.0[0][0], a.0[0][1], a.0[0][2], a.0[0][3], a.0[1][0], a.0[1][1], a.0[1][2], a.0[1][3],
            a.0[2][0], a.0[2][1], a.0[2][2], a.0[2][3],
        ]
    }

    /// Reconstructs the exact inputs `MobAnimGolden.java` fed to each vanilla 26.3 model
    /// and verifies every single drawn part's path, visibility, `skipDraw`, and 3x4 affine
    /// transform against vanilla 26.3.
    #[test]
    fn all_20_special_and_keyframe_mobs_match_vanilla_26_3_golden() {
        let (Some(layers), Some(anims)) =
            (exported("model_layers.bin"), exported("animations.bin"))
        else {
            return;
        };
        let layers = ruthenium_prepare::exporters::read_model_layers(&layers).unwrap();
        let anims = ruthenium_prepare::exporters::read_animations(&anims).unwrap();
        let set = ModelSet::with_animations(&layers, anims).unwrap();

        let mut worst = 0.0f32;
        let mut worst_info = String::new();
        let mut checked_cases = 0usize;

        for &(case_name, layer, expected) in golden::CASES {
            let (family, extra, mut state) = match case_name {
                "frog_walk" => {
                    let e = MobExtra::Frog {
                        jump: AnimationState::STOPPED,
                        croak: AnimationState::STOPPED,
                        tongue: AnimationState::STOPPED,
                        swim_idle: AnimationState::STOPPED,
                        in_water: false,
                    };
                    (
                        AnimFamily::Frog,
                        e,
                        (50.5, 3.2, 0.7, 20.0, -10.0, false, 1.0),
                    )
                }
                "frog_swim_idle" => {
                    let e = MobExtra::Frog {
                        jump: AnimationState::STOPPED,
                        croak: AnimationState::STOPPED,
                        tongue: AnimationState::STOPPED,
                        swim_idle: started(40),
                        in_water: true,
                    };
                    (AnimFamily::Frog, e, (80.25, 4.1, 0.6, 0.0, 0.0, false, 1.0))
                }
                "frog_jump_croak_tongue" => {
                    let e = MobExtra::Frog {
                        jump: started(60),
                        croak: started(50),
                        tongue: started(62),
                        swim_idle: AnimationState::STOPPED,
                        in_water: false,
                    };
                    (AnimFamily::Frog, e, (65.5, 0.0, 0.0, 0.0, 0.0, false, 1.0))
                }
                "warden_walk_tendril" => {
                    let e = MobExtra::Warden {
                        attack: AnimationState::STOPPED,
                        sonic_boom: AnimationState::STOPPED,
                        digging: AnimationState::STOPPED,
                        emerge: AnimationState::STOPPED,
                        roar: AnimationState::STOPPED,
                        sniff: AnimationState::STOPPED,
                        tendril: 7,
                        tendril_old: 7,
                        heart: 0,
                        heart_old: 0,
                        anger: 0,
                    };
                    (
                        AnimFamily::Warden,
                        e,
                        (120.5, 6.3, 0.45, 18.0, -12.0, false, 1.0),
                    )
                }
                "warden_attack_sonic" => {
                    let e = MobExtra::Warden {
                        attack: started(122),
                        sonic_boom: started(100),
                        digging: AnimationState::STOPPED,
                        emerge: AnimationState::STOPPED,
                        roar: AnimationState::STOPPED,
                        sniff: AnimationState::STOPPED,
                        tendril: 0,
                        tendril_old: 0,
                        heart: 0,
                        heart_old: 0,
                        anger: 0,
                    };
                    (
                        AnimFamily::Warden,
                        e,
                        (125.0, 0.0, 0.0, -15.0, 5.0, false, 1.0),
                    )
                }
                "warden_emerge_roar" => {
                    let e = MobExtra::Warden {
                        attack: AnimationState::STOPPED,
                        sonic_boom: AnimationState::STOPPED,
                        digging: AnimationState::STOPPED,
                        emerge: started(140),
                        roar: started(170),
                        sniff: AnimationState::STOPPED,
                        tendril: 0,
                        tendril_old: 0,
                        heart: 0,
                        heart_old: 0,
                        anger: 0,
                    };
                    (
                        AnimFamily::Warden,
                        e,
                        (200.5, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "warden_dig_sniff" => {
                    let e = MobExtra::Warden {
                        attack: AnimationState::STOPPED,
                        sonic_boom: AnimationState::STOPPED,
                        digging: started(210),
                        emerge: AnimationState::STOPPED,
                        roar: AnimationState::STOPPED,
                        sniff: started(220),
                        tendril: 0,
                        tendril_old: 0,
                        heart: 0,
                        heart_old: 0,
                        anger: 0,
                    };
                    (
                        AnimFamily::Warden,
                        e,
                        (250.0, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "camel_walk_jumpcd" => {
                    let e = MobExtra::Camel {
                        sit: AnimationState::STOPPED,
                        sit_pose: AnimationState::STOPPED,
                        sit_up: AnimationState::STOPPED,
                        idle: AnimationState::STOPPED,
                        dash: AnimationState::STOPPED,
                        dashing: false,
                        dash_cooldown: 28, // 28 - 0.5 partial = 27.5
                        last_pose_change_tick: 0,
                        idle_timeout: 0,
                    };
                    (
                        AnimFamily::Camel,
                        e,
                        (100.5, 5.4, 0.8, 45.0, 10.0, false, 1.0),
                    )
                }
                "camel_sit_idle" => {
                    let e = MobExtra::Camel {
                        sit: started(125),
                        sit_pose: AnimationState::STOPPED,
                        sit_up: AnimationState::STOPPED,
                        idle: started(110),
                        dash: AnimationState::STOPPED,
                        dashing: false,
                        dash_cooldown: 0,
                        last_pose_change_tick: 0,
                        idle_timeout: 0,
                    };
                    (
                        AnimFamily::Camel,
                        e,
                        (140.5, 0.0, 0.0, -20.0, -10.0, false, 1.0),
                    )
                }
                "camel_sit_pose" => {
                    let e = MobExtra::Camel {
                        sit: AnimationState::STOPPED,
                        sit_pose: started(150),
                        sit_up: AnimationState::STOPPED,
                        idle: AnimationState::STOPPED,
                        dash: AnimationState::STOPPED,
                        dashing: false,
                        dash_cooldown: 0,
                        last_pose_change_tick: 0,
                        idle_timeout: 0,
                    };
                    (
                        AnimFamily::Camel,
                        e,
                        (180.0, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "camel_standup_dash" => {
                    let e = MobExtra::Camel {
                        sit: AnimationState::STOPPED,
                        sit_pose: AnimationState::STOPPED,
                        sit_up: started(190),
                        idle: AnimationState::STOPPED,
                        dash: started(205),
                        dashing: true,
                        dash_cooldown: 0,
                        last_pose_change_tick: 0,
                        idle_timeout: 0,
                    };
                    (
                        AnimFamily::Camel,
                        e,
                        (210.5, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "camel_baby_walk_sit" => {
                    let e = MobExtra::Camel {
                        sit: started(85),
                        sit_pose: AnimationState::STOPPED,
                        sit_up: AnimationState::STOPPED,
                        idle: AnimationState::STOPPED,
                        dash: AnimationState::STOPPED,
                        dashing: false,
                        dash_cooldown: 0,
                        last_pose_change_tick: 0,
                        idle_timeout: 0,
                    };
                    (
                        AnimFamily::Camel,
                        e,
                        (95.5, 7.2, 0.9, -15.0, 12.0, true, 0.6),
                    )
                }
                "bat_flying" => {
                    let e = MobExtra::Bat {
                        fly: started(10),
                        rest: AnimationState::STOPPED,
                        resting: false,
                    };
                    (AnimFamily::Bat, e, (33.5, 0.0, 0.0, 25.0, 10.0, false, 1.0))
                }
                "bat_resting" => {
                    let e = MobExtra::Bat {
                        fly: AnimationState::STOPPED,
                        rest: started(40),
                        resting: true,
                    };
                    (
                        AnimFamily::Bat,
                        e,
                        (45.25, 0.0, 0.0, -30.0, 10.0, false, 1.0),
                    )
                }
                "armadillo_walk" => {
                    let e = MobExtra::Armadillo {
                        roll_out: AnimationState::STOPPED,
                        roll_up: AnimationState::STOPPED,
                        peek: AnimationState::STOPPED,
                        state: 0,
                        in_state_ticks: 0,
                        peek_received: false,
                        hiding_in_shell: false,
                    };
                    (
                        AnimFamily::Armadillo,
                        e,
                        (60.5, 4.5, 0.75, 40.0, -30.0, false, 1.0),
                    )
                }
                "armadillo_hiding_peek" => {
                    let e = MobExtra::Armadillo {
                        roll_out: AnimationState::STOPPED,
                        roll_up: AnimationState::STOPPED,
                        peek: started(70),
                        state: 2,
                        in_state_ticks: 20,
                        peek_received: false,
                        hiding_in_shell: true,
                    };
                    (
                        AnimFamily::Armadillo,
                        e,
                        (90.5, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "armadillo_rollout" => {
                    let e = MobExtra::Armadillo {
                        roll_out: started(95),
                        roll_up: AnimationState::STOPPED,
                        peek: AnimationState::STOPPED,
                        state: 3,
                        in_state_ticks: 28,
                        peek_received: false,
                        hiding_in_shell: false,
                    };
                    (
                        AnimFamily::Armadillo,
                        e,
                        (110.5, 0.0, 0.0, 10.0, 5.0, false, 1.0),
                    )
                }
                "armadillo_baby_walk_rollup" => {
                    let e = MobExtra::Armadillo {
                        roll_out: AnimationState::STOPPED,
                        roll_up: started(72),
                        peek: AnimationState::STOPPED,
                        state: 1,
                        in_state_ticks: 3,
                        peek_received: false,
                        hiding_in_shell: false,
                    };
                    (
                        AnimFamily::Armadillo,
                        e,
                        (75.5, 3.0, 0.6, -20.0, 15.0, true, 0.6),
                    )
                }
                "breeze_idle_shoot" => {
                    let e = MobExtra::Breeze {
                        idle: started(10),
                        shoot: started(72),
                        slide: AnimationState::STOPPED,
                        slide_back: AnimationState::STOPPED,
                        inhale: AnimationState::STOPPED,
                        long_jump: AnimationState::STOPPED,
                    };
                    (
                        AnimFamily::Breeze,
                        e,
                        (80.5, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "breeze_wind_multi" => {
                    let e = MobExtra::Breeze {
                        idle: started(10),
                        shoot: AnimationState::STOPPED,
                        slide: started(92),
                        slide_back: AnimationState::STOPPED,
                        inhale: started(80),
                        long_jump: started(90),
                    };
                    (
                        AnimFamily::Breeze,
                        e,
                        (95.25, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "copper_golem_walk_idle" => {
                    let e = MobExtra::CopperGolem {
                        idle: started(40),
                        get_item: AnimationState::STOPPED,
                        get_no_item: AnimationState::STOPPED,
                        drop_item: AnimationState::STOPPED,
                        drop_no_item: AnimationState::STOPPED,
                        state: 0,
                        weather: 0,
                        idle_start_tick: 0,
                    };
                    (
                        AnimFamily::CopperGolem,
                        e,
                        (55.5, 4.2, 0.8, 15.0, -8.0, false, 1.0),
                    )
                }
                "copper_golem_item_get" => {
                    let e = MobExtra::CopperGolem {
                        idle: AnimationState::STOPPED,
                        get_item: started(60),
                        get_no_item: AnimationState::STOPPED,
                        drop_item: AnimationState::STOPPED,
                        drop_no_item: AnimationState::STOPPED,
                        state: 1,
                        weather: 0,
                        idle_start_tick: 0,
                    };
                    (
                        AnimFamily::CopperGolem,
                        e,
                        (70.5, 1.5, 0.4, -10.0, 5.0, false, 1.0),
                    )
                }
                "creaking_walk_attack" => {
                    let e = MobExtra::Creaking {
                        attack: started(84),
                        invulnerable: AnimationState::STOPPED,
                        death: AnimationState::STOPPED,
                        can_move: true,
                        active: true,
                        tearing_down: false,
                        heart_bound: false,
                        attack_ticks: 9,
                        invuln_ticks: 0,
                        eyes_glowing: true,
                        next_flicker_time: 0,
                    };
                    (
                        AnimFamily::Creaking,
                        e,
                        (90.5, 5.0, 1.2, 22.0, -15.0, false, 1.0),
                    )
                }
                "creaking_frozen_invuln_death" => {
                    let e = MobExtra::Creaking {
                        attack: AnimationState::STOPPED,
                        invulnerable: started(106),
                        death: started(90),
                        can_move: false,
                        active: false,
                        tearing_down: true,
                        heart_bound: true,
                        attack_ticks: 0,
                        invuln_ticks: 4,
                        eyes_glowing: false,
                        next_flicker_time: 0,
                    };
                    (
                        AnimFamily::Creaking,
                        e,
                        (110.5, 5.0, 1.2, 22.0, -15.0, false, 1.0),
                    )
                }
                "nautilus_swim" => (
                    AnimFamily::Nautilus,
                    MobExtra::None,
                    (64.5, 3.8, 0.5, 25.0, -18.0, false, 1.0),
                ),
                "nautilus_baby_swim" => (
                    AnimFamily::Nautilus,
                    MobExtra::None,
                    (41.25, 2.0, 0.4, -8.0, 6.0, true, 0.5),
                ),
                "rabbit_hop" => {
                    let e = MobExtra::Rabbit {
                        hop: started(38),
                        idle_head_tilt: AnimationState::STOPPED,
                        jump_ticks: 7,
                        jump_duration: 15,
                        idle_timeout: 100,
                    };
                    (
                        AnimFamily::Rabbit,
                        e,
                        (45.5, 0.0, 0.0, 28.0, -14.0, false, 1.0),
                    )
                }
                "rabbit_idle_tilt" => {
                    let e = MobExtra::Rabbit {
                        hop: AnimationState::STOPPED,
                        idle_head_tilt: started(70),
                        jump_ticks: 0,
                        jump_duration: 0,
                        idle_timeout: 180,
                    };
                    (
                        AnimFamily::Rabbit,
                        e,
                        (90.5, 0.0, 0.0, 28.0, -14.0, false, 1.0),
                    )
                }
                "rabbit_baby_hop" => {
                    let e = MobExtra::Rabbit {
                        hop: started(46),
                        idle_head_tilt: AnimationState::STOPPED,
                        jump_ticks: 6,
                        jump_duration: 15,
                        idle_timeout: 100,
                    };
                    (
                        AnimFamily::Rabbit,
                        e,
                        (52.5, 0.0, 0.0, -15.0, 8.0, true, 0.5),
                    )
                }
                "sniffer_search_sniff" => {
                    let e = MobExtra::Sniffer {
                        digging: AnimationState::STOPPED,
                        sniffing: started(100),
                        rising: AnimationState::STOPPED,
                        feeling_happy: AnimationState::STOPPED,
                        scenting: AnimationState::STOPPED,
                        state: 4,
                    };
                    (
                        AnimFamily::Sniffer,
                        e,
                        (110.5, 4.0, 0.6, 15.0, -5.0, false, 1.0),
                    )
                }
                "sniffer_dig_happy" => {
                    let e = MobExtra::Sniffer {
                        digging: started(120),
                        sniffing: AnimationState::STOPPED,
                        rising: AnimationState::STOPPED,
                        feeling_happy: started(150),
                        scenting: AnimationState::STOPPED,
                        state: 5,
                    };
                    (
                        AnimFamily::Sniffer,
                        e,
                        (160.5, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "sniffer_baby_scent" => {
                    let e = MobExtra::Sniffer {
                        digging: AnimationState::STOPPED,
                        sniffing: AnimationState::STOPPED,
                        rising: AnimationState::STOPPED,
                        feeling_happy: AnimationState::STOPPED,
                        scenting: started(60),
                        state: 2,
                    };
                    (
                        AnimFamily::Sniffer,
                        e,
                        (85.5, 3.2, 0.5, -12.0, 6.0, true, 0.5),
                    )
                }
                "axolotl_adult_swim_crawl" => (
                    AnimFamily::Axolotl,
                    MobExtra::None,
                    (55.5, 0.0, 0.0, 18.0, -12.0, false, 1.0),
                ),
                "axolotl_adult_ground_playdead" => (
                    AnimFamily::Axolotl,
                    MobExtra::None,
                    (92.25, 0.0, 0.0, -10.0, 5.0, false, 1.0),
                ),
                "axolotl_baby_walk" => {
                    let e = MobExtra::Axolotl {
                        playing_dead: false,
                        playing_dead_anim: BinaryAnimator::new(10),
                        in_water_anim: BinaryAnimator::new(10),
                        on_ground_anim: BinaryAnimator::new(10),
                        moving_anim: BinaryAnimator::new(10),
                        baby_swim: AnimationState::STOPPED,
                        baby_walk: started(20),
                        baby_walk_underwater: AnimationState::STOPPED,
                        baby_idle_ground: AnimationState::STOPPED,
                        baby_idle_water_ground: AnimationState::STOPPED,
                        baby_idle_water: AnimationState::STOPPED,
                        baby_play_dead: AnimationState::STOPPED,
                    };
                    (
                        AnimFamily::Axolotl,
                        e,
                        (44.5, 3.5, 0.7, 0.0, 0.0, true, 0.5),
                    )
                }
                "axolotl_baby_playdead" => {
                    let e = MobExtra::Axolotl {
                        playing_dead: true,
                        playing_dead_anim: BinaryAnimator::new(10),
                        in_water_anim: BinaryAnimator::new(10),
                        on_ground_anim: BinaryAnimator::new(10),
                        moving_anim: BinaryAnimator::new(10),
                        baby_swim: AnimationState::STOPPED,
                        baby_walk: AnimationState::STOPPED,
                        baby_walk_underwater: AnimationState::STOPPED,
                        baby_idle_ground: AnimationState::STOPPED,
                        baby_idle_water_ground: AnimationState::STOPPED,
                        baby_idle_water: AnimationState::STOPPED,
                        baby_play_dead: started(58),
                    };
                    (
                        AnimFamily::Axolotl,
                        e,
                        (60.5, 0.0, 0.0, 0.0, 0.0, true, 0.5),
                    )
                }
                "fox_adult_walk" => {
                    let ang = 0.22 / (0.11 * PI);
                    let e = MobExtra::Fox {
                        flags: 0,
                        interested_angle: ang,
                        interested_angle_old: ang,
                        crouch_amount: 0.0,
                        crouch_amount_old: 0.0,
                    };
                    (AnimFamily::Fox, e, (48.5, 4.2, 0.7, 20.0, -8.0, false, 1.0))
                }
                "fox_adult_sleep" => {
                    let e = MobExtra::Fox {
                        flags: 32,
                        interested_angle: 0.0,
                        interested_angle_old: 0.0,
                        crouch_amount: 0.0,
                        crouch_amount_old: 0.0,
                    };
                    (AnimFamily::Fox, e, (72.5, 0.0, 0.0, 15.0, 5.0, false, 1.0))
                }
                "fox_adult_sit" => {
                    let e = MobExtra::Fox {
                        flags: 1,
                        interested_angle: 0.0,
                        interested_angle_old: 0.0,
                        crouch_amount: 0.0,
                        crouch_amount_old: 0.0,
                    };
                    (
                        AnimFamily::Fox,
                        e,
                        (88.5, 0.0, 0.0, -10.0, 12.0, false, 1.0),
                    )
                }
                "fox_adult_crouch_pounce" => {
                    let e = MobExtra::Fox {
                        flags: 4 | 16,
                        interested_angle: 0.0,
                        interested_angle_old: 0.0,
                        crouch_amount: 3.2,
                        crouch_amount_old: 3.2,
                    };
                    (AnimFamily::Fox, e, (96.5, 0.0, 0.0, 0.0, 0.0, false, 1.0))
                }
                "fox_baby_walk" => {
                    let e = MobExtra::Fox {
                        flags: 0,
                        interested_angle: 0.0,
                        interested_angle_old: 0.0,
                        crouch_amount: 0.0,
                        crouch_amount_old: 0.0,
                    };
                    (AnimFamily::Fox, e, (64.5, 3.8, 0.8, 12.0, -6.0, true, 0.6))
                }
                "fox_baby_sit" => {
                    let e = MobExtra::Fox {
                        flags: 1,
                        interested_angle: 0.0,
                        interested_angle_old: 0.0,
                        crouch_amount: 0.0,
                        crouch_amount_old: 0.0,
                    };
                    (AnimFamily::Fox, e, (77.5, 0.0, 0.0, 0.0, 0.0, true, 0.6))
                }
                "allay_fly_hold" => {
                    let e = MobExtra::Allay {
                        dancing: false,
                        dancing_ticks: 0.0,
                        holding_ticks: 4.0,
                        holding_ticks_old: 4.0,
                        spinning_ticks: 0.0,
                        spinning_ticks_old: 0.0,
                    };
                    (
                        AnimFamily::Allay,
                        e,
                        (36.5, 2.4, 0.2, 18.0, -12.0, false, 1.0),
                    )
                }
                "allay_dance_spin" => {
                    let e = MobExtra::Allay {
                        dancing: true,
                        dancing_ticks: 5.0, // < 15 -> is_spinning = true
                        holding_ticks: 0.0,
                        holding_ticks_old: 0.0,
                        spinning_ticks: 6.0, // 6 / 15 = 0.4
                        spinning_ticks_old: 6.0,
                    };
                    (AnimFamily::Allay, e, (62.5, 0.0, 0.0, 0.0, 0.0, false, 1.0))
                }
                "dolphin_moving" => (
                    AnimFamily::Dolphin,
                    MobExtra::Dolphin { moving: true },
                    (42.5, 0.0, 0.0, 16.0, -20.0, false, 1.0),
                ),
                "dolphin_baby_moving" => (
                    AnimFamily::Dolphin,
                    MobExtra::Dolphin { moving: true },
                    (28.5, 0.0, 0.0, -12.0, 10.0, true, 0.65),
                ),
                "guardian_swim_eye" => {
                    let e = MobExtra::Guardian {
                        elder: false,
                        moving: true,
                        attack_target: 0,
                        tail: 4.3,
                        tail_old: 4.3,
                        tail_speed: 0.5,
                        spikes: 0.65,
                        spikes_old: 0.65,
                        attack_time: 0,
                        eye_pos: [10.0, 64.5, 20.0],
                        look_dir: [0.6, 0.0, 0.8],
                        look_at: Some([14.0, 66.0, 23.0]),
                    };
                    (
                        AnimFamily::Guardian,
                        e,
                        (58.5, 0.0, 0.0, 22.0, -15.0, false, 1.0),
                    )
                }
                "elder_guardian_swim_eye" => {
                    let e = MobExtra::Guardian {
                        elder: true,
                        moving: true,
                        attack_target: 0,
                        tail: 7.1,
                        tail_old: 7.1,
                        tail_speed: 0.5,
                        spikes: 0.2,
                        spikes_old: 0.2,
                        attack_time: 0,
                        eye_pos: [0.0, 70.0, 0.0],
                        look_dir: [0.0, 0.0, 1.0],
                        look_at: Some([-3.0, 68.0, 5.0]),
                    };
                    (
                        AnimFamily::Guardian,
                        e,
                        (91.5, 0.0, 0.0, -18.0, 10.0, false, 1.0),
                    )
                }
                "dragon_flying" => (
                    AnimFamily::EnderDragon,
                    MobExtra::None,
                    (0.0, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                ),
                "dragon_sitting" => (
                    AnimFamily::EnderDragon,
                    MobExtra::None,
                    (0.0, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                ),
                "parrot_standing" => {
                    let e = MobExtra::Parrot {
                        flap: 0.0, // sin(0)+1 = 1.0 * 0.25 = 0.25
                        flap_old: 0.0,
                        flap_speed: 0.25,
                        flap_speed_old: 0.25,
                        flapping: 1.0,
                        sitting: false,
                        flying: false,
                        party: false,
                    };
                    (
                        AnimFamily::Parrot,
                        e,
                        (30.5, 3.2, 0.6, 20.0, -10.0, false, 1.0),
                    )
                }
                "parrot_flying" => {
                    let e = MobExtra::Parrot {
                        flap: 0.0,
                        flap_old: 0.0,
                        flap_speed: 1.1,
                        flap_speed_old: 1.1,
                        flapping: 1.0,
                        sitting: false,
                        flying: true,
                        party: false,
                    };
                    (
                        AnimFamily::Parrot,
                        e,
                        (45.5, 0.0, 0.0, -12.0, 8.0, false, 1.0),
                    )
                }
                "parrot_sitting" => {
                    let e = MobExtra::Parrot {
                        flap: 0.0,
                        flap_old: 0.0,
                        flap_speed: 0.0,
                        flap_speed_old: 0.0,
                        flapping: 1.0,
                        sitting: true,
                        flying: false,
                        party: false,
                    };
                    (
                        AnimFamily::Parrot,
                        e,
                        (60.5, 0.0, 0.0, 15.0, 0.0, false, 1.0),
                    )
                }
                "parrot_party" => {
                    let e = MobExtra::Parrot {
                        flap: 0.0,
                        flap_old: 0.0,
                        flap_speed: 0.6,
                        flap_speed_old: 0.6,
                        flapping: 1.0,
                        sitting: false,
                        flying: false,
                        party: true,
                    };
                    (
                        AnimFamily::Parrot,
                        e,
                        (77.5, 0.0, 0.0, 0.0, 0.0, false, 1.0),
                    )
                }
                "turtle_land_egg" => {
                    let e = MobExtra::Turtle {
                        has_egg: true,
                        laying_egg: true,
                        on_land: true,
                    };
                    (
                        AnimFamily::Turtle,
                        e,
                        (40.5, 2.5, 0.4, 15.0, -5.0, false, 1.0),
                    )
                }
                "turtle_swim" => {
                    let e = MobExtra::Turtle {
                        has_egg: false,
                        laying_egg: false,
                        on_land: false,
                    };
                    (
                        AnimFamily::Turtle,
                        e,
                        (60.5, 5.2, 0.7, -18.0, 10.0, false, 1.0),
                    )
                }
                "turtle_baby_land" => {
                    let e = MobExtra::Turtle {
                        has_egg: false,
                        laying_egg: false,
                        on_land: true,
                    };
                    (
                        AnimFamily::Turtle,
                        e,
                        (22.5, 3.1, 0.5, 10.0, -4.0, true, 0.249),
                    )
                }
                "wither_heads_ribs" => {
                    let e = MobExtra::Wither {
                        invuln: 0,
                        target_b: 0,
                        target_c: 0,
                        head_x_rot: [-18.0, 22.0],
                        head_y_rot: [75.0, 10.0],
                    };
                    (
                        AnimFamily::Wither,
                        e,
                        (84.5, 0.0, 0.0, 14.0, -9.0, false, 1.0),
                    )
                }
                other => panic!("unhandled golden case {other}"),
            };

            let mut anim = base_state(
                state.0, state.1, state.2, state.3, state.4, state.5, state.6, &extra,
            );
            // Case-specific extra fields.
            match case_name {
                "camel_walk_jumpcd" => anim.partial = 0.5,
                "copper_golem_item_get" => anim.holding_either = true,
                "wither_heads_ribs" => anim.body_rot = 40.0,
                "axolotl_adult_swim_crawl" => {
                    anim.axolotl_pose = Some(AdultAxolotlPose::compute(
                        0.0,
                        0.8,
                        0.2,
                        0.7,
                        55.5,
                        18.0 * DEGREES,
                        -12.0 * DEGREES,
                    ));
                }
                "axolotl_adult_ground_playdead" => {
                    anim.axolotl_pose = Some(AdultAxolotlPose::compute(
                        0.9,
                        0.0,
                        0.6,
                        0.0,
                        92.25,
                        -10.0 * DEGREES,
                        5.0 * DEGREES,
                    ));
                }
                "dragon_flying" => {
                    let mut h = DragonFlightHistory::default();
                    for t in 0..40 {
                        h.record(
                            70.0 + (f64::from(t) * 0.15).sin() * 2.5,
                            (t as f32 * 6.0) % 360.0 - 180.0,
                        );
                    }
                    let neck0 = set.part_rest_position(layer, "neck0").unwrap();
                    let tail0 = set.part_rest_position(layer, "tail0").unwrap();
                    anim.dragon_pose =
                        Some(DragonPose::compute(&h, 0.37, 0.5, false, neck0, tail0));
                }
                "dragon_sitting" => {
                    let mut h = DragonFlightHistory::default();
                    for t in 0..40 {
                        h.record(65.0, 30.0 + t as f32 * 1.2);
                    }
                    let neck0 = set.part_rest_position(layer, "neck0").unwrap();
                    let tail0 = set.part_rest_position(layer, "tail0").unwrap();
                    anim.dragon_pose =
                        Some(DragonPose::compute(&h, 0.72, 0.25, true, neck0, tail0));
                }
                _ => {}
            }
            let _ = &mut state;

            let got: BTreeMap<String, [f32; 12]> = set
                .layer_drawn_parts(layer, |anims, part, m| {
                    pose_part(anims, family, &anim, part, m)
                })
                .into_iter()
                .map(|(p, a)| (p, rows_of(a)))
                .collect();

            let want_keys: Vec<&str> = expected.iter().map(|(p, _)| *p).collect();
            let got_keys: Vec<&str> = got.keys().map(String::as_str).collect();
            assert_eq!(
                got_keys, want_keys,
                "{case_name} ({layer}): drawn parts mismatch"
            );

            for &(path, want_rows) in expected {
                let got_rows = got[path];
                for i in 0..12 {
                    let err = (got_rows[i] - want_rows[i]).abs();
                    if err > worst {
                        worst = err;
                        worst_info = format!(
                            "{case_name} {path}[{i}]: got {} want {} (err {err})",
                            got_rows[i], want_rows[i]
                        );
                    }
                    assert!(
                        err < 2.0e-4,
                        "{case_name} {path}[{i}]: got {} want {} (err {err})",
                        got_rows[i],
                        want_rows[i]
                    );
                }
            }
            // Also verify every case moves at least one non-head part (or changes
            // visibility/skipDraw) compared to head-look-only fallback.
            let head_only: BTreeMap<String, [f32; 12]> = set
                .layer_drawn_parts(layer, |_, part, m| {
                    if part == "head" {
                        m.rotation[0] = anim.head_pitch;
                        m.rotation[1] = anim.head_yaw;
                    }
                    true
                })
                .into_iter()
                .map(|(p, a)| (p, rows_of(a)))
                .collect();
            let differs_from_head_only = got.len() != head_only.len()
                || got.iter().any(|(path, rows)| {
                    head_only
                        .get(path)
                        .is_none_or(|h| (0..12).any(|i| (rows[i] - h[i]).abs() > 1.0e-3))
                });
            assert!(
                differs_from_head_only,
                "{case_name} ({layer}) did not animate beyond head-look"
            );

            checked_cases += 1;
        }
        assert_eq!(checked_cases, golden::CASES.len());
        eprintln!(
            "mob_anim_golden: {checked_cases} cases verified, worst error = {worst:.2e} ({worst_info})"
        );
    }

    /// Every mob the other goldens leave out, posed as vanilla's own models pose it
    /// (`PlainMobGolden`): grown and young, standing and walking, and in the states we
    /// know of. All that differ are named at once.
    #[test]
    fn every_plain_mob_is_posed_as_vanilla_poses_it() {
        let Some(bytes) = exported("model_layers.bin") else {
            return;
        };
        let set = ModelSet::new(&ruthenium_prepare::exporters::read_model_layers(&bytes).unwrap())
            .unwrap();
        let mut wrong = Vec::new();
        let mut cases = 0;
        for case in include_str!("plain_mob_golden.txt")
            .split("\ncase ")
            .skip(1)
        {
            let mut lines = case.lines();
            let head: Vec<&str> = lines.next().unwrap().split(' ').collect();
            let [key, layer, baby, age, pos, speed, yaw, pitch, what] = head[..] else {
                panic!("{head:?}");
            };
            let n = |t: &str| t.parse::<f32>().unwrap();
            let key = format!("minecraft:{key}");
            let spec = MOB_SPECS.iter().find(|s| s.key == key).unwrap();
            let baby = baby == "true";
            // (These two change their models as they are drawn.)
            if !matches!(spec.key, "minecraft:pufferfish" | "minecraft:tropical_fish") {
                let ours = if baby {
                    spec.baby_layer
                } else {
                    Some(spec.adult_layer)
                };
                assert_eq!(ours, Some(layer), "{key}");
            }
            let mut extra = MobExtra::for_key(&key);
            match (&mut extra, what) {
                (MobExtra::Wolf { sitting, tame, .. }, "sitting") => {
                    (*sitting, *tame) = (true, true)
                }
                (MobExtra::Wolf { angry, .. } | MobExtra::Bee { angry, .. }, "angry") => {
                    *angry = true
                }
                (MobExtra::Bee { landed, .. }, "landed") => *landed = true,
                (MobExtra::Bee { has_stinger, .. }, "stung") => *has_stinger = false,
                (MobExtra::Cat { sitting, .. }, "sitting") => *sitting = true,
                (
                    MobExtra::Cat { crouching, .. } | MobExtra::Ocelot { crouching, .. },
                    "crouching",
                ) => *crouching = true,
                (
                    MobExtra::Cat { sprinting, .. } | MobExtra::Ocelot { sprinting, .. },
                    "sprinting",
                ) => *sprinting = true,
                (MobExtra::Enderman { creepy, .. }, "creepy") => *creepy = true,
                (MobExtra::Illager { spellcasting }, "casting") => *spellcasting = true,
                (MobExtra::Vex { charging }, "charging" | "charging_armed") => *charging = true,
                (MobExtra::Chested { has_chest, .. }, "chest") => *has_chest = true,
                (MobExtra::IronGolem { attack_ticks }, "attack") => *attack_ticks = 6,
                (MobExtra::Shulker { peek, peek_old, .. }, "open") => {
                    (*peek, *peek_old) = (1.0, 1.0)
                }
                (
                    MobExtra::Chicken {
                        flap, flap_speed, ..
                    },
                    "flapping",
                ) => {
                    (*flap, *flap_speed) = ((1.3, 1.3), (0.7, 0.7));
                }
                (MobExtra::Squid { tentacles, .. }, "swimming") => *tentacles = (0.6, 0.6),
                (
                    _,
                    "plain" | "aggressive" | "armed" | "armed_left" | "crossbow" | "holding"
                    | "riding" | "ridden" | "wet",
                ) => {}
                other => panic!("{key}: {other:?}"),
            }
            let armed = what.starts_with("armed");
            let scale = if baby { spec.baby_age_scale } else { 1.0 };
            let mut anim = base_state(
                n(age),
                n(pos),
                n(speed),
                n(yaw),
                n(pitch),
                baby,
                scale,
                &extra,
            );
            anim.id = 7;
            anim.riding = what == "riding";
            anim.ridden = what == "ridden";
            anim.in_water = what == "wet";
            anim.aggressive = what == "aggressive" || armed;
            anim.left_handed = what == "armed_left";
            anim.holding_crossbow = what == "crossbow";
            anim.holding_item = armed || what == "charging_armed" || what == "holding";
            anim.holding_either = anim.holding_item;
            // (Of those that hold something, these swing it.)
            if armed || what == "holding" && spec.key == "minecraft:zombie" {
                anim.swing = 0.3;
            }
            let got: BTreeMap<String, [f32; 12]> = set
                .layer_drawn_parts(layer, |anims, part, m| {
                    pose_part(anims, spec.family, &anim, part, m)
                })
                .into_iter()
                .map(|(p, a)| (p, rows_of(a)))
                .collect();
            let want: BTreeMap<String, [f32; 12]> = lines
                .map(|l| {
                    let mut f = l.split(' ');
                    let path = f.next().unwrap().to_owned();
                    (path, std::array::from_fn(|_| n(f.next().unwrap())))
                })
                .collect();
            let off: Vec<String> = got
                .keys()
                .chain(want.keys())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|p| match (got.get(p), want.get(p)) {
                    (Some(g), Some(w)) => {
                        let by = (0..12).map(|i| (g[i] - w[i]).abs()).fold(0.0, f32::max);
                        (by.is_nan() || by > 2.0e-4).then(|| format!("{p} by {by:.4}"))
                    }
                    (Some(_), None) => Some(format!("{p} should be hidden")),
                    _ => Some(format!("{p} is missing")),
                })
                .collect();
            if !off.is_empty() {
                let still = if n(speed) == 0.0 {
                    "standing"
                } else {
                    "walking"
                };
                wrong.push(format!("{layer} {what} {still}: {}", off.join(", ")));
            }
            cases += 1;
        }
        assert!(cases > 200, "{cases}");
        assert!(
            wrong.is_empty(),
            "{} of {cases}:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
