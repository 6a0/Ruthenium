//! Auto-Jump (`Options.autoJump`): walking into a block a step too high, the player jumps
//! by itself (`LocalPlayer.updateAutoJump`, `canAutoJump`).
//!
//! After each move of the player (its own, a piston's, a shulker lid's), while it walks
//! on the ground with movement keys held, not sneaking or riding and not on honey or
//! another block that weakens jumps, the game looks ahead along the way it went (or,
//! when it hardly moved, the way the keys push it at its speed): two lines at the
//! sides of its box, 0.51 above its feet, as far as seven ticks at its speed (at least
//! the move). The first collision box (entities' first, then blocks' in
//! `BlockCollisions` order) either line crosses is the obstacle; the blocks above it,
//! up to the jump's height (1.2, more with Jump Boost), raise it, and with a block above
//! the head (or, for a higher jump, above that) there is no jump. An obstacle more than
//! half a block and at most the jump's height above the feet sets `autoJumpTime` to 1:
//! the next tick's `aiStep` holds jump for that tick (`ClientInput.makeJump`), which
//! the input packet carries and creative flight's double tap ignores. Walking away from
//! where the player faces (more than about 99 degrees off) never jumps.
//!
//! The option reaches the player in `sendPosition` (`autoJumpEnabled`), after its tick:
//! a new player (login, respawn) has it on for its first tick whatever the option says.

#![allow(clippy::neg_cmp_op_on_partial_ord)]

use ruthenium_data::v26_3::registries::MobEffect;
use ruthenium_javamath::mth;

use super::{DEG_TO_RAD_F, Env, LocalPlayer};
use crate::shape::{Aabb, Axis, Placed};

/// The jump `updateAutoJump` reckons with, before Jump Boost.
const JUMP_HEIGHT: f32 = 1.2;
/// How far above the feet the look-ahead lines run.
const LINE_LIFT: f64 = 0.5099999904632568;
/// `obstacleHeight`'s start: none found (`1.0E-45F`, the smallest float).
const NO_OBSTACLE: f32 = f32::from_bits(1);

impl LocalPlayer {
    /// `canAutoJump`.
    fn can_auto_jump(&self, env: &Env<'_>) -> bool {
        let (mx, my) = self.move_vector;
        self.auto_jump_enabled
            && self.auto_jump_time <= 0
            && self.on_ground
            && !self.keys.shift
            && self.riding.is_none()
            && mx * mx + my * my > 0.0
            && f64::from(self.block_jump_factor(env)) >= 1.0
    }

    /// A player that has sent its position since the option was set: it acts on the
    /// option (`auto_jump`) from its next tick on, not on a new player's own `true`.
    pub fn auto_jump_settled(&mut self) {
        self.auto_jump_enabled = self.auto_jump;
    }

    /// `aiStep`'s use of a jump Auto-Jump made last tick: true (and jump held this tick)
    /// if there is one.
    pub(super) fn auto_jump_take(&mut self) -> bool {
        if self.auto_jump_time <= 0 {
            return false;
        }
        self.auto_jump_time -= 1;
        self.keys.jump = true;
        true
    }

    /// `updateAutoJump` after a move of `(xa, za)` (the floats `LocalPlayer.move` takes).
    pub(super) fn update_auto_jump(&mut self, env: &Env<'_>, xa: f32, za: f32) {
        if !self.can_auto_jump(env) {
            return;
        }
        let begin = self.position;
        let move_end = [
            begin[0] + f64::from(xa),
            begin[1] + 0.0,
            begin[2] + f64::from(za),
        ];
        let mut diff = [f64::from(xa), 0.0, f64::from(za)];
        // `Player.getSpeed`: the attribute as it is now.
        let speed = self.attributes.movement_speed.value() as f32;
        let length_sq = |d: [f64; 3]| (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]) as f32;
        let mut dist_sq = length_sq(diff);
        if dist_sq <= 0.001 {
            // Hardly moved: the way the keys push.
            let (mx, my) = self.move_vector;
            let (ixa, iza) = (speed * mx, speed * my);
            let yaw = f64::from(self.y_rot * DEG_TO_RAD_F);
            let (sin, cos) = (mth::sin(yaw), mth::cos(yaw));
            diff = [
                f64::from(ixa * cos - iza * sin),
                diff[1],
                f64::from(iza * cos + ixa * sin),
            ];
            dist_sq = length_sq(diff);
            if dist_sq <= 0.001 {
                return;
            }
        }
        // `Mth.invSqrt` (JOML's `1 / (float) Math.sqrt`).
        let inverted = 1.0 / (f64::from(dist_sq).sqrt() as f32);
        let dir = diff.map(|v| v * f64::from(inverted));
        let facing = self.forward();
        let dot = (facing[0] * dir[0] + facing[2] * dir[2]) as f32;
        if dot < -0.15 {
            return;
        }
        let who = Some(self.who());
        let solid = |p: [i32; 3]| env.level.collision_shape_at(env.blocks, p, who);
        let mut ceiling = [
            mth::floor(self.position[0]),
            mth::floor(self.bounding_box().max[1]),
            mth::floor(self.position[2]),
        ];
        if solid(ceiling).is_some() {
            return;
        }
        ceiling[1] += 1;
        if solid(ceiling).is_some() {
            return;
        }
        let mut jump_height = JUMP_HEIGHT;
        if let Some(e) = self.effects.get(MobEffect::JumpBoost) {
            jump_height += (e.amplifier + 1) as f32 * 0.75;
        }
        let look_ahead = mth::java_max(speed * 7.0, 1.0 / inverted);
        let seg_end = [
            move_end[0] + dir[0] * f64::from(look_ahead),
            move_end[1] + dir[1] * f64::from(look_ahead),
            move_end[2] + dir[2] * f64::from(look_ahead),
        ];
        let width = self.dimensions.width;
        let height = self.dimensions.height;
        let test = Aabb::new(
            begin,
            [
                seg_end[0] + 0.0,
                seg_end[1] + f64::from(height),
                seg_end[2] + 0.0,
            ],
        )
        .inflate([f64::from(width), 0.0, f64::from(width)]);
        let lift = |p: [f64; 3]| [p[0] + 0.0, p[1] + LINE_LIFT, p[2] + 0.0];
        let (seg_begin, seg_end) = (lift(begin), lift(seg_end));
        // `moveDir.cross(0, 1, 0)`: to the right of the way.
        let right = [
            dir[1] * 0.0 - dir[2] * 1.0,
            dir[2] * 0.0 - dir[0] * 0.0,
            dir[0] * 1.0 - dir[1] * 0.0,
        ];
        let half = f64::from(width * 0.5);
        let offset = right.map(|v| v * half);
        let sub = |a: [f64; 3]| [a[0] - offset[0], a[1] - offset[1], a[2] - offset[2]];
        let add = |a: [f64; 3]| [a[0] + offset[0], a[1] + offset[1], a[2] + offset[2]];
        let lines = [
            (sub(seg_begin), sub(seg_end)),
            (add(seg_begin), add(seg_end)),
        ];
        // `level.getCollisions(this, testBox)`: the entities' boxes, then the blocks'.
        let mut boxes: Vec<Aabb> = env.entity_colliders(&test).copied().collect();
        for p in env.collisions(&test, who) {
            boxes.extend(placed_boxes(&p));
        }
        let mut obstacle = NO_OBSTACLE;
        for b in boxes {
            if !lines.iter().any(|&(from, to)| crosses(&b, from, to)) {
                continue;
            }
            obstacle = b.max[1] as f32;
            // `BlockPos.containing(box.getCenter())`.
            let center =
                std::array::from_fn::<f64, 3, _>(|i| b.min[i] + 0.5 * (b.max[i] - b.min[i]));
            let at = center.map(mth::floor);
            let mut steps = 1;
            while (steps as f32) < jump_height {
                let above = [at[0], at[1] + steps, at[2]];
                if let Some(shape) = solid(above) {
                    obstacle = max_y(&shape) as f32 + above[1] as f32;
                    if f64::from(obstacle) - self.position[1] > f64::from(jump_height) {
                        return;
                    }
                }
                if steps > 1 {
                    ceiling[1] += 1;
                    if solid(ceiling).is_some() {
                        return;
                    }
                }
                steps += 1;
            }
            break;
        }
        if obstacle != NO_OBSTACLE {
            let y_delta = (f64::from(obstacle) - self.position[1]) as f32;
            if !(y_delta <= 0.5) && !(y_delta > jump_height) {
                self.auto_jump_time = 1;
            }
        }
    }

    /// `Entity.getForward` (`Vec3.directionFromRotation` of the look).
    fn forward(&self) -> [f64; 3] {
        // `Mth.PI`, `(float) Math.PI`.
        let y = -self.y_rot * DEG_TO_RAD_F - std::f32::consts::PI;
        let x = -self.x_rot * DEG_TO_RAD_F;
        let (y_cos, y_sin) = (mth::cos(f64::from(y)), mth::sin(f64::from(y)));
        let (x_cos, x_sin) = (-mth::cos(f64::from(x)), mth::sin(f64::from(x)));
        [
            f64::from(y_sin * x_cos),
            f64::from(x_sin),
            f64::from(y_cos * x_cos),
        ]
    }
}

/// A placed shape's boxes (`toAabbs`, in `forAllBoxes`' order), in the world.
fn placed_boxes<'a>(p: &'a Placed<'a>) -> impl Iterator<Item = Aabb> + 'a {
    p.shape
        .boxes()
        .into_iter()
        .map(move |[x1, y1, z1, x2, y2, z2]| Aabb {
            min: [p.get(Axis::X, x1), p.get(Axis::Y, y1), p.get(Axis::Z, z1)],
            max: [p.get(Axis::X, x2), p.get(Axis::Y, y2), p.get(Axis::Z, z2)],
        })
}

/// `VoxelShape.max(Y)` of a block's own shape (before its position): its top.
fn max_y(p: &Placed<'_>) -> f64 {
    let top = p.shape.bounds().map_or(f64::NEG_INFINITY, |b| b.max[1]);
    top + p.offset.map_or(0.0, |o| o[1])
}

/// `AABB.intersects(Vec3, Vec3)`: the box overlaps the box the line's ends span.
fn crosses(b: &Aabb, from: [f64; 3], to: [f64; 3]) -> bool {
    (0..3).all(|i| b.min[i] < from[i].max(to[i]) && b.max[i] > from[i].min(to[i]))
}
