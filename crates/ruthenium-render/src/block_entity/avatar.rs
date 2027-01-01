//! How a player or mannequin stands: its place and turn, and those of its limbs, at a
//! moment between two ticks.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6, PI, TAU};

use ruthenium_javamath::mth;
use ruthenium_sim::avatar::{ArmPose, AvatarRecord, Chest, Swing};
use ruthenium_sim::entity::pose;
use ruthenium_sim::scene::EntityRecord;

use super::affine::Affine;
use super::model::Moved;

const DEGREE: f32 = 0.017_453_292;

/// The second layers' bits.
pub(super) mod part {
    pub const JACKET: u8 = 1 << 1;
    pub const LEFT_SLEEVE: u8 = 1 << 2;
    pub const RIGHT_SLEEVE: u8 = 1 << 3;
    pub const LEFT_PANTS: u8 = 1 << 4;
    pub const RIGHT_PANTS: u8 = 1 << 5;
    pub const HAT: u8 = 1 << 6;
    pub const CAPE: u8 = 1;
}

/// What a figure's limbs are posed by (`AvatarRenderState`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Anim {
    /// The head's angles from the body, in degrees.
    pub x_rot: f32,
    pub y_rot: f32,
    pub walk_position: f32,
    pub walk_speed: f32,
    pub speed_value: f32,
    pub swim: f32,
    pub age: f32,
    pub fall_flying: bool,
    pub passenger: bool,
    pub crouching: bool,
    pub left_handed: bool,
    pub left_arm: ArmPose,
    pub right_arm: ArmPose,
    /// Ticks an item has been used for, and whether by the off hand.
    pub using: Option<(f32, bool)>,
    pub charge_ticks: f32,
    pub swing: Option<(Swing, f32)>,
    /// Ticks it has been dying for; 0 if it is not.
    pub dying: f32,
    /// How far gliding has tilted it, 0 to 1.
    pub glide: f32,
}

/// A limb: how far it is from its place (or for some, where it is), and its turn.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Limb {
    pub add: [f32; 3],
    /// Where it is instead, sideways and forwards.
    pub at: Option<(f32, f32)>,
    pub turn: [f32; 3],
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Limbs {
    pub head: Limb,
    pub body: Limb,
    pub right_arm: Limb,
    pub left_arm: Limb,
    pub right_leg: Limb,
    pub left_leg: Limb,
}

fn cos(v: f32) -> f32 {
    mth::cos(f64::from(v))
}

fn sin(v: f32) -> f32 {
    mth::sin(f64::from(v))
}

/// `Mth.rotLerpRad`.
#[inline]
pub(super) fn arm_bob(age: f32) -> (f32, f32) {
    (sin(age * 0.067) * 0.05, cos(age * 0.09) * 0.05 + 0.05)
}

fn lerp_turn(by: f32, from: f32, to: f32) -> f32 {
    let mut d = to - from;
    while d < -PI {
        d += TAU;
    }
    while d >= PI {
        d -= TAU;
    }
    from + by * d
}

impl Limbs {
    /// `HumanoidModel.setupAnim` without idle arm bobbing or swimming (for caching
    /// static/standing player limbs across frames while applying only `arm_bob` per frame).
    pub(super) fn new_unbobbed(a: &Anim) -> Limbs {
        let mut l = Limbs::default();
        l.head.turn = [a.x_rot * DEGREE, a.y_rot * DEGREE, 0.0];
        if a.fall_flying {
            l.head.turn[0] = -FRAC_PI_4;
        }
        let (at, speed) = (a.walk_position, a.walk_speed);
        let stride = at * 0.6662;
        l.right_arm.turn[0] = cos(stride + PI) * 2.0 * speed * 0.5 / a.speed_value;
        l.left_arm.turn[0] = cos(stride) * 2.0 * speed * 0.5 / a.speed_value;
        l.right_leg.turn = [cos(stride) * 1.4 * speed / a.speed_value, 0.005, 0.005];
        l.left_leg.turn = [
            cos(stride + PI) * 1.4 * speed / a.speed_value,
            -0.005,
            -0.005,
        ];
        if a.passenger {
            l.right_arm.turn[0] += -0.628_318_55;
            l.left_arm.turn[0] += -0.628_318_55;
            l.right_leg.turn = [-1.413_716_7, 0.314_159_27, 0.078_539_82];
            l.left_leg.turn = [-1.413_716_7, -0.314_159_27, -0.078_539_82];
        }
        // The arm in use is posed first; else the off hand's, unless it needs both.
        let arm_of = |off_hand: bool| off_hand != a.left_handed;
        let left_first = match a.using {
            Some((_, off_hand)) => arm_of(off_hand),
            None => {
                let off = arm_of(true);
                let pose = if off { a.left_arm } else { a.right_arm };
                if pose.two_handed() { !off } else { off }
            }
        };
        if left_first {
            l.pose_arm(a, true);
            if !a.left_arm.affects_other() {
                l.pose_arm(a, false);
            }
        } else {
            l.pose_arm(a, false);
            if !a.right_arm.affects_other() {
                l.pose_arm(a, true);
            }
        }
        l.strike(a);
        if a.crouching {
            l.body.turn[0] = 0.5;
            l.right_arm.turn[0] += 0.4;
            l.left_arm.turn[0] += 0.4;
            l.right_leg.add[2] += 4.0;
            l.left_leg.add[2] += 4.0;
            l.head.add[1] += 4.2;
            l.body.add[1] += 3.2;
            l.left_arm.add[1] += 3.2;
            l.right_arm.add[1] += 3.2;
        }
        l
    }

    /// `HumanoidModel.setupAnim`.
    pub fn new(a: &Anim) -> Limbs {
        let mut l = Limbs::new_unbobbed(a);
        // They are never quite still.
        let (bob_x, bob_z) = arm_bob(a.age);
        for (arm, pose, way) in [
            (&mut l.right_arm, a.right_arm, 1.0),
            (&mut l.left_arm, a.left_arm, -1.0),
        ] {
            if pose != ArmPose::Spyglass {
                arm.turn[2] += way * bob_z;
                arm.turn[0] += way * bob_x;
            }
        }
        if a.swim > 0.0 {
            l.swim(a);
        }
        l
    }

    /// Base `[right_arm, left_arm]` Euler turns before idle arm bobbing.
    #[inline]
    pub(super) fn arm_base_turns(&self) -> [[f32; 3]; 2] {
        [self.right_arm.turn, self.left_arm.turn]
    }

    /// Idle arm bobbing deltas `(bob_x, bob_z)` for a given `age = r.age as f32 + partial`.
    #[inline]
    pub fn arm_bob(age: f32) -> (f32, f32) {
        arm_bob(age)
    }

    /// One arm by what it holds.
    fn pose_arm(&mut self, a: &Anim, left: bool) {
        let head = self.head.turn;
        let (pose, way) = if left {
            (a.left_arm, -1.0)
        } else {
            (a.right_arm, 1.0)
        };
        let (arm, other) = if left {
            (&mut self.left_arm.turn, &mut self.right_arm.turn)
        } else {
            (&mut self.right_arm.turn, &mut self.left_arm.turn)
        };
        match pose {
            ArmPose::Empty => arm[1] = 0.0,
            ArmPose::Item => {
                arm[0] = arm[0] * 0.5 - 0.314_159_27;
                arm[1] = 0.0;
            }
            ArmPose::Block => {
                arm[0] = arm[0] * 0.5 - 0.942_477_9 + head[0].clamp(-1.396_263_4, 0.436_332_32);
                arm[1] = -30.0 * way * DEGREE + head[1].clamp(-FRAC_PI_6, FRAC_PI_6);
            }
            ArmPose::Bow => {
                arm[1] = -0.1 * way + head[1];
                other[1] = 0.1 * way + head[1] + 0.4 * way;
                arm[0] = -FRAC_PI_2 + head[0];
                other[0] = -FRAC_PI_2 + head[0];
            }
            ArmPose::Trident => {
                arm[0] = arm[0] * 0.5 - PI;
                arm[1] = 0.0;
            }
            ArmPose::CrossbowCharge => {
                let ticks = a.using.map_or(0.0, |u| u.0);
                let by = ticks.clamp(0.0, a.charge_ticks) / a.charge_ticks;
                arm[1] = -0.8 * way;
                arm[0] = -0.970_796_35;
                other[1] = mth::lerp(by, 0.4, 0.85) * way;
                other[0] = mth::lerp(by, arm[0], -FRAC_PI_2);
            }
            ArmPose::CrossbowHold => {
                arm[1] = -0.3 * way + head[1];
                other[1] = 0.6 * way + head[1];
                arm[0] = -FRAC_PI_2 + head[0] + 0.1;
                other[0] = -1.5 + head[0];
            }
            ArmPose::Spyglass => {
                let lower = if a.crouching { 0.261_799_4 } else { 0.0 };
                arm[0] = (head[0] - 1.919_862_2 - lower).clamp(-2.4, 3.3);
                arm[1] = head[1] - 0.261_799_4 * way;
            }
            ArmPose::TootHorn => {
                arm[0] = head[0].clamp(-1.2, 1.2) - 1.483_529_8;
                arm[1] = head[1] - FRAC_PI_6 * way;
            }
            ArmPose::Brush => {
                arm[0] = arm[0] * 0.5 - 0.628_318_55;
                arm[1] = 0.0;
            }
            // `SpearAnimations.thirdPersonHandUse`, at rest: the sway of a spear in use
            // is not there.
            ArmPose::Spear => {
                arm[1] = -0.1 * way + head[1];
                arm[0] = -FRAC_PI_2 + head[0] + 0.8;
                if a.fall_flying || a.swim > 0.0 {
                    arm[0] -= 0.959_931_1;
                }
                arm[1] = DEGREE * (57.295_776 * arm[1]).clamp(-60.0, 60.0);
                arm[0] = DEGREE * (57.295_776 * arm[0]).clamp(-120.0, 30.0);
            }
        }
    }

    /// A swing of an arm. (A stab turns the body; the arm's thrust is not there.)
    fn strike(&mut self, a: &Anim) {
        let Some((swing, progress)) = a.swing.filter(|s| s.1 > 0.0) else {
            return;
        };
        let left = swing.off_hand != a.left_handed;
        let mut turn = sin(progress.sqrt() * TAU) * 0.2;
        if left {
            turn = -turn;
        }
        self.body.turn[1] = turn;
        self.right_arm.at = Some((-cos(turn) * 5.0, sin(turn) * 5.0));
        self.left_arm.at = Some((cos(turn) * 5.0, -sin(turn) * 5.0));
        self.right_arm.turn[1] += turn;
        self.left_arm.turn[1] += turn;
        self.left_arm.turn[0] += turn;
        if swing.kind == 1 {
            let left_over = (1.0 - progress) * (1.0 - progress);
            let raise = sin((1.0 - left_over * left_over) * PI);
            let reach = sin(progress * PI) * -(self.head.turn[0] - 0.7) * 0.75;
            let arm = if left {
                &mut self.left_arm.turn
            } else {
                &mut self.right_arm.turn
            };
            arm[0] -= raise * 1.2 + reach;
            arm[1] += turn * 2.0;
            arm[2] += sin(progress * PI) * -0.4;
        }
    }

    fn swim(&mut self, a: &Anim) {
        if !a.fall_flying {
            self.head.turn[0] = lerp_turn(a.swim, self.head.turn[0], -FRAC_PI_4);
        }
        let at = a.walk_position % 26.0;
        // The arm that swings does not swim.
        let swings = a.swing.map(|(s, _)| s.off_hand != a.left_handed);
        let left_by = if swings == Some(true) { 0.0 } else { a.swim };
        let right_by = if swings == Some(false) { 0.0 } else { a.swim };
        if a.using.is_none() {
            let reach = |x: f32| -65.0 * x + x * x;
            let (l, r) = if at < 14.0 {
                let out = 1.870_796_4 * reach(at) / reach(14.0);
                ([0.0, PI, PI + out], [0.0, PI, PI - out])
            } else if at < 22.0 {
                let on = (at - 14.0) / 8.0;
                (
                    [FRAC_PI_2 * on, PI, 5.012_389 - 1.870_796_4 * on],
                    [FRAC_PI_2 * on, PI, 1.270_796_3 + 1.870_796_4 * on],
                )
            } else {
                let on = (at - 22.0) / 4.0;
                let x = FRAC_PI_2 - FRAC_PI_2 * on;
                ([x, PI, PI], [x, PI, PI])
            };
            if at < 26.0 {
                for i in 0..3 {
                    self.left_arm.turn[i] = lerp_turn(left_by, self.left_arm.turn[i], l[i]);
                    self.right_arm.turn[i] = mth::lerp(right_by, self.right_arm.turn[i], r[i]);
                }
            }
        }
        let kick = a.walk_position * 0.333_333_34;
        self.left_leg.turn[0] = mth::lerp(a.swim, self.left_leg.turn[0], 0.3 * cos(kick + PI));
        self.right_leg.turn[0] = mth::lerp(a.swim, self.right_leg.turn[0], 0.3 * cos(kick));
    }

    /// Moves the part of the model called `name`.
    fn place(&self, name: &str, m: &mut Moved) {
        self.place_limb(limb_index(name), m);
    }

    /// Moves a humanoid part by its precomputed [`limb_index`] (zero string comparisons).
    #[inline]
    pub(super) fn place_limb(&self, limb_idx: u8, m: &mut Moved) {
        let limb = match limb_idx {
            1 => &self.head,
            2 => &self.body,
            3 => &self.right_arm,
            4 => &self.left_arm,
            5 => &self.right_leg,
            6 => &self.left_leg,
            _ => return,
        };
        if let Some((x, z)) = limb.at {
            m.position[0] = x;
            m.position[2] = z;
        }
        m.position[0] += limb.add[0];
        m.position[1] += limb.add[1];
        m.position[2] += limb.add[2];
        m.rotation = limb.turn;
    }
}

/// Precomputed limb id for fast humanoid traversal (`0` for non-limb parts).
pub(super) fn limb_index(name: &str) -> u8 {
    match name {
        "head" => 1,
        "body" => 2,
        "right_arm" => 3,
        "left_arm" => 4,
        "right_leg" => 5,
        "left_leg" => 6,
        _ => 0,
    }
}

/// Whether a part is one of a skin's second layers.
pub(super) fn is_layer(name: &str) -> bool {
    layer_bit(name).is_some()
}

pub(super) fn layer_bit(name: &str) -> Option<u8> {
    Some(match name {
        "hat" => part::HAT,
        "jacket" => part::JACKET,
        "left_sleeve" => part::LEFT_SLEEVE,
        "right_sleeve" => part::RIGHT_SLEEVE,
        "left_pants" => part::LEFT_PANTS,
        "right_pants" => part::RIGHT_PANTS,
        _ => return None,
    })
}

/// A cape's swing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct CapePose {
    pub flap: f32,
    pub lean: f32,
    pub lean_sideways: f32,
}

impl CapePose {
    pub fn pitch(self) -> f32 {
        (6.0 + self.lean / 2.0 + self.flap) * DEGREE
    }
}

/// A figure ready to be drawn.
#[derive(Debug, Clone, Copy)]
pub(super) struct Figure {
    /// From the model's space to blocks from the camera.
    pub transform: Affine,
    pub limbs: Limbs,
    pub(super) cape: CapePose,
    chest: Chest,
    parts: u8,
    spectator: bool,
}

/// What of a moment figures are posed by.
#[derive(Debug, Clone, Copy)]
pub(super) struct Moment {
    pub partial: f32,
    pub camera: [f64; 3],
    /// The same for where it is and how it is turned ([`super::renderer::PlayerView::motion`]).
    pub motion: f32,
}

/// Where an entity is between its last two ticks.
pub(super) fn position(e: &EntityRecord, partial: f32) -> [f64; 3] {
    ruthenium_sim::scene::place_at(e.old_position, e.position, e.on_ground, partial)
}

/// Parameters of `InventoryScreen.renderEntityInInventoryFollowsMouse`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct InventoryPreview {
    /// Preview box `[x0, y0, x1, y1]` in GUI units (also the scissor bounds).
    pub rect: [i32; 4],
    /// Entity scale in GUI units per block (30 in survival, 20 in creative).
    pub size: f32,
    /// Vertical offset in unscaled blocks (`0.0625` in vanilla).
    pub y_offset: f32,
    /// Pointer position in GUI units.
    pub mouse: (f32, f32),
}

/// Computes `(angle_x, angle_y, gui_transform)` for `InventoryScreen.renderEntityInInventoryFollowsMouse`:
/// maps entity-local space (feet at origin, `+Y` up) into GUI pixel space (`+X` right, `+Y` down,
/// `+Z` towards viewer) for [`crate::terrain::View::gui`].
pub(super) fn inventory_transform(
    preview: InventoryPreview,
    entity_scale: f32,
    bb_height: f32,
    gui_scale: f32,
) -> (f32, f32, Affine) {
    let cx = (preview.rect[0] + preview.rect[2]) as f32 / 2.0;
    let cy = (preview.rect[1] + preview.rect[3]) as f32 / 2.0;
    let angle_x = ((cx - preview.mouse.0) / 40.0).atan();
    let angle_y = ((cy - preview.mouse.1) / 40.0).atan();
    let safe_scale = if entity_scale > 0.0 {
        entity_scale
    } else {
        1.0
    };
    let scaled_size = preview.size / safe_scale;
    let s = scaled_size * gui_scale;
    let translation_y = bb_height / 2.0 + preview.y_offset * safe_scale;
    let tilt = angle_y * 20.0 * DEGREE;
    // Matches vanilla's `scale(s, s, -s) * rotateZ(PI) * rotateX(tilt)` algebraically
    // (`scale(s, -s, s) * rotateX(-tilt) * rotateY(PI)`), preserving front-face winding.
    let transform = Affine::IDENTITY
        .translate([cx * gui_scale, cy * gui_scale + translation_y * s, 0.0])
        .scale([s, -s, s])
        .rotate_x(-tilt)
        .rotate_y(PI);
    (angle_x, angle_y, transform)
}

impl Figure {
    #[cfg(test)]
    pub fn new(e: &EntityRecord, r: &AvatarRecord, at: Moment) -> Figure {
        Figure::new_with_cape(e, r, at, true, None)
    }

    /// Computes `(body, y_rot, x_rot, walk_position, walk_speed)` for a common standing/crouching
    /// player (`!fall_flying && !spin_attack && !shaking && !upside_down && !sleeping &&
    /// death_time == 0 && swim == (0,0) && using.is_none()`), returning
    /// `(local_stand, limbs_unbobbed)` when a cached pose misses.
    pub(super) fn standing_angles(
        e: &EntityRecord,
        r: &AvatarRecord,
        partial: f32,
        pitch: Option<f32>,
    ) -> (f32, f32, f32, f32, f32) {
        let body_rot = mth::rot_lerp(partial, r.body_rot.0, r.body_rot.1);
        let head_rot = mth::rot_lerp(partial, r.head_rot.0, r.head_rot.1);
        let body = match r.vehicle_body {
            Some((old, now)) => {
                let d = mth::wrap_degrees(head_rot - mth::rot_lerp(partial, old, now));
                let d = d.clamp(-85.0, 85.0);
                head_rot - d + if d.abs() > 50.0 { d * 0.2 } else { 0.0 }
            }
            None => body_rot,
        };
        let y_rot = mth::wrap_degrees(head_rot - body);
        let x_rot = pitch.unwrap_or_else(|| mth::lerp(partial, r.old_rot.1, e.x_rot));
        let walks = e.vehicle.is_none() && r.alive;
        let (walk_position, walk_speed) = if walks {
            let (old, now) = r.walk_speed;
            (
                r.walk_position - now * (1.0 - partial),
                mth::lerp(partial, old, now).clamp(0.0, 1.0),
            )
        } else {
            (0.0, 0.0)
        };
        (body, y_rot, x_rot, walk_position, walk_speed)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_standing_unbobbed(
        e: &EntityRecord,
        r: &AvatarRecord,
        body: f32,
        y_rot: f32,
        x_rot: f32,
        walk_position: f32,
        walk_speed: f32,
        swing: Option<(Swing, f32)>,
    ) -> (Affine, Limbs) {
        let crouching = e.pose == pose::CROUCHING;
        let anim = Anim {
            x_rot,
            y_rot,
            walk_position,
            walk_speed,
            speed_value: 1.0,
            swim: 0.0,
            age: 0.0,
            fall_flying: false,
            passenger: e.vehicle.is_some(),
            crouching,
            left_handed: r.left_handed,
            left_arm: r.left_arm,
            right_arm: r.right_arm,
            charge_ticks: 0.0,
            using: None,
            swing,
            dying: 0.0,
            glide: 0.0,
        };
        let local_stand = stand(e.pose, r, &anim, body, [0.0; 3], 0.0);
        let limbs = Limbs::new_unbobbed(&anim);
        (local_stand, limbs)
    }

    /// Only good for the cape of a player whose limbs are posed already: it stands at
    /// `transform` with its `body` so, and is `here` in the world.
    pub(super) fn of_cape(
        r: &AvatarRecord,
        transform: Affine,
        body: Limb,
        here: [f64; 3],
        motion: f32,
    ) -> Figure {
        let body_rot = mth::rot_lerp(motion, r.body_rot.0, r.body_rot.1);
        Figure {
            transform,
            limbs: Limbs {
                body,
                ..Limbs::default()
            },
            cape: cape_pose(r, here, body_rot, motion),
            chest: r.chest,
            parts: r.parts,
            spectator: r.spectator,
        }
    }

    /// Same as [`Self::new`], skipping [`cape_pose`] trigonometry when the player has no
    /// visible cape texture; `pitch` stands for the head's own (the local player's, which
    /// the mouse has turned since the frame was published).
    pub fn new_with_cape(
        e: &EntityRecord,
        r: &AvatarRecord,
        at: Moment,
        need_cape: bool,
        pitch: Option<f32>,
    ) -> Figure {
        let p = at.motion;
        let body_rot = mth::rot_lerp(p, r.body_rot.0, r.body_rot.1);
        let head_rot = mth::rot_lerp(p, r.head_rot.0, r.head_rot.1);
        let body = match r.vehicle_body {
            // It turns with what it rides, as far as its head allows.
            Some((old, now)) => {
                let d = mth::wrap_degrees(head_rot - mth::rot_lerp(p, old, now));
                let d = d.clamp(-85.0, 85.0);
                head_rot - d + if d.abs() > 50.0 { d * 0.2 } else { 0.0 }
            }
            None => body_rot,
        };
        let y_rot = mth::wrap_degrees(head_rot - body);
        let x_rot = pitch.unwrap_or_else(|| mth::lerp(p, r.old_rot.1, e.x_rot));
        let here = position(e, p);
        let from: [f32; 3] = std::array::from_fn(|i| (here[i] - at.camera[i]) as f32);
        Figure::build(
            e.pose,
            e.vehicle.is_some(),
            here,
            from,
            body,
            body_rot,
            y_rot,
            x_rot,
            r,
            at.partial,
            p,
            need_cape,
        )
    }

    /// A figure posed for the inventory preview
    /// (`extractEntityInInventoryFollowsMouse`), in entity-local space (feet at the
    /// origin): the body and the head turned after the pointer, the head pitched after
    /// it (level for the fall flying pose). The cape still hangs from the body's real
    /// turn, which its state was taken with.
    #[allow(clippy::too_many_arguments)]
    pub fn inventory(
        r: &AvatarRecord,
        pose_id: i32,
        passenger: bool,
        position: [f64; 3],
        old_position: [f64; 3],
        partial: f32,
        angle_x: f32,
        angle_y: f32,
    ) -> Figure {
        let body = 180.0 + angle_x * 20.0;
        let head = 180.0 + angle_x * 40.0;
        let y_rot = mth::wrap_degrees(head - body);
        let x_rot = if pose_id == pose::FALL_FLYING {
            0.0
        } else {
            -angle_y * 20.0
        };
        let here: [f64; 3] = std::array::from_fn(|i| {
            mth::lerp_f64(f64::from(partial), old_position[i], position[i])
        });
        let body_rot = mth::rot_lerp(partial, r.body_rot.0, r.body_rot.1);
        Figure::build(
            pose_id, passenger, here, [0.0; 3], body, body_rot, y_rot, x_rot, r, partial, partial,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        pose_id: i32,
        passenger: bool,
        here: [f64; 3],
        from: [f32; 3],
        body: f32,
        body_rot: f32,
        mut y_rot: f32,
        mut x_rot: f32,
        r: &AvatarRecord,
        p: f32,
        motion: f32,
        need_cape: bool,
    ) -> Figure {
        if r.upside_down {
            x_rot = -x_rot;
            y_rot = -y_rot;
        }
        let walks = !passenger && r.alive;
        let (walk_position, walk_speed) = if walks {
            let (old, now) = r.walk_speed;
            (
                r.walk_position - now * (1.0 - motion),
                mth::lerp(motion, old, now).clamp(0.0, 1.0),
            )
        } else {
            (0.0, 0.0)
        };
        let speed_value = if r.fall_flying {
            let m = r.movement.1;
            let v = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]) as f32 / 0.2;
            (v * (v * v)).max(1.0)
        } else {
            1.0
        };
        let age = r.age as f32 + p;
        let anim = Anim {
            x_rot,
            y_rot,
            walk_position,
            walk_speed,
            speed_value,
            swim: mth::lerp(p, r.swim.0, r.swim.1),
            age,
            fall_flying: r.fall_flying,
            passenger,
            crouching: pose_id == pose::CROUCHING,
            left_handed: r.left_handed,
            left_arm: r.left_arm,
            right_arm: r.right_arm,
            charge_ticks: r.using.map_or(0.0, |(_, off)| {
                r.held[usize::from(off)].c.crossbow_charge_ticks as f32
            }),
            using: r.using.map(|(ticks, off)| (ticks as f32 + p, off)),
            swing: swing_at(r, p),
            dying: if r.death_time > 0 {
                r.death_time as f32 + p
            } else {
                0.0
            },
            glide: glide(r, p),
        };
        Figure {
            transform: stand(pose_id, r, &anim, body, from, p),
            limbs: Limbs::new(&anim),
            cape: if need_cape {
                cape_pose(r, here, body_rot, motion)
            } else {
                CapePose::default()
            },
            chest: r.chest,
            parts: r.parts,
            spectator: r.spectator,
        }
    }

    /// Moves a humanoid player part using its precomputed `(limb_index, layer_bit)`,
    /// masking outer skin layers with `visible_layers` (non-empty overlay mask of the skin).
    #[inline]
    pub fn place_fast(&self, limb: u8, layer_bit: u8, visible_layers: u8, m: &mut Moved) -> bool {
        self.limbs.place_limb(limb, m);
        if limb >= 2 {
            !self.spectator
        } else if layer_bit != 0 {
            (self.parts & visible_layers) & layer_bit != 0
        } else {
            true
        }
    }

    /// Moves a part of the player's model; whether it is shown.
    #[cfg(test)]
    pub fn place(&self, name: &str, m: &mut Moved) -> bool {
        self.limbs.place(name, m);
        match name {
            "body" | "right_arm" | "left_arm" | "right_leg" | "left_leg" => !self.spectator,
            _ => layer_bit(name).is_none_or(|bit| self.parts & bit != 0),
        }
    }

    /// Moves a part of what is worn over the player's model: as the part it is worn on.
    pub fn place_worn(&self, name: &str, m: &mut Moved) -> bool {
        self.limbs.place(name, m);
        true
    }

    /// Whether a cape is shown, if there is one.
    pub fn wears_cape(&self) -> bool {
        cape_shown(self.parts, self.spectator, self.chest)
    }

    /// Where the cape's model is.
    pub fn cape_transform(&self) -> Affine {
        if self.chest == Chest::Armour {
            self.transform.translate([0.0, -0.053125, 0.06875])
        } else {
            self.transform
        }
    }

    /// Moves a part of the cape's model.
    pub fn place_cape(&self, name: &str, m: &mut Moved) -> bool {
        self.limbs.place(name, m);
        if name == "cape" {
            let c = self.cape;
            m.then = Affine::IDENTITY
                .rotate_y(-PI)
                .rotate_x(c.pitch())
                .rotate_z(c.lean_sideways / 2.0 * DEGREE)
                .rotate_y((180.0 - c.lean_sideways / 2.0) * DEGREE);
        }
        true
    }
}

fn cape_shown(parts: u8, spectator: bool, chest: Chest) -> bool {
    parts & part::CAPE != 0 && !spectator && chest != Chest::Wings
}

/// [`Figure::wears_cape`] before there is a figure.
pub(super) fn wears_cape(r: &AvatarRecord) -> bool {
    cape_shown(r.parts, r.spectator, r.chest)
}

/// The swing of an arm and how far it is.
pub(super) fn swing_at(r: &AvatarRecord, partial: f32) -> Option<(Swing, f32)> {
    r.swing.map(|s| {
        let (old, now) = r.swing_progress;
        let to = if now >= old { now } else { now + 1.0 };
        (s, mth::lerp(partial, old, to))
    })
}

/// How far gliding has tilted a figure, 0 to 1.
fn glide(r: &AvatarRecord, partial: f32) -> f32 {
    let t = r.fall_fly_ticks as f32 + partial;
    (t * t / 100.0).clamp(0.0, 1.0)
}

/// From a figure's model to blocks from the camera (`setupRotations` and what is around
/// it).
fn stand(
    pose_id: i32,
    r: &AvatarRecord,
    a: &Anim,
    body: f32,
    mut from: [f32; 3],
    partial: f32,
) -> Affine {
    let degrees = |d: f32| d * (PI / 180.0);
    if a.crouching {
        from[1] += r.scale * -2.0 / 16.0;
    }
    let sleeping = pose_id == pose::SLEEPING;
    // Closed-form fast path for the common standing/crouching case: avoids 6 full 3x4
    // matrix multiplies when none of the special-pose modifiers apply.
    if !sleeping
        && !r.shaking
        && a.dying == 0.0
        && !r.spin_attack
        && !r.upside_down
        && !r.fall_flying
        && a.swim == 0.0
    {
        let k = r.scale * 0.9375;
        let (s, c) = degrees(180.0 - body).sin_cos();
        return Affine([
            [-k * c, 0.0, k * s, from[0]],
            [0.0, -k, 0.0, from[1] + k * 1.501],
            [k * s, 0.0, k * c, from[2]],
        ]);
    }
    let mut t = Affine::IDENTITY.translate(from);
    if sleeping && let Some(bed) = r.bed {
        let n = bed.normal();
        let by = 1.62 * r.scale - 0.1;
        t = t.translate([-n[0] as f32 * by, 0.0, -n[2] as f32 * by]);
    }
    t = t.scale([r.scale; 3]);
    let mut body = body;
    if r.shaking {
        let shake = (f64::from(a.age.floor()) * 3.25).cos() * std::f64::consts::PI;
        body += (shake * f64::from(0.4f32)) as f32;
    }
    if !sleeping {
        t = t.rotate_y(degrees(180.0 - body));
    }
    if a.dying > 0.0 {
        let fall = (a.dying - 1.0) / 20.0 * 1.6;
        t = t.rotate_z(degrees(fall.max(0.0).sqrt().min(1.0) * 90.0));
    } else if r.spin_attack {
        t = t
            .rotate_x(degrees(-90.0 - a.x_rot))
            .rotate_y(degrees(a.age * -75.0));
    } else if sleeping {
        use ruthenium_sim::direction::Direction;
        let angle = match r.bed {
            Some(Direction::South) => 90.0,
            Some(Direction::North) => 270.0,
            Some(Direction::East) => 180.0,
            Some(_) => 0.0,
            None => body,
        };
        t = t
            .rotate_y(degrees(angle))
            .rotate_z(degrees(90.0))
            .rotate_y(degrees(270.0));
    } else if r.upside_down {
        t = t
            .translate([0.0, (r.size[1] + 0.1) / r.scale, 0.0])
            .rotate_z(PI);
    }
    if r.fall_flying {
        if !r.spin_attack {
            t = t.rotate_x(degrees(a.glide * (-90.0 - a.x_rot)));
        }
        if let Some(turn) = glide_turn(r, a, partial) {
            t = t.rotate_y(turn);
        }
    } else if a.swim > 0.0 {
        let to = if r.in_water { -90.0 - a.x_rot } else { -90.0 };
        t = t.rotate_x(degrees(mth::lerp(a.swim, 0.0, to)));
        if visually_swimming(pose_id, r) {
            t = t.translate([0.0, -1.0, 0.3]);
        }
    }
    t.scale([-1.0, -1.0, 1.0])
        .scale([0.9375; 3])
        .translate([0.0, -1.501, 0.0])
}

fn visually_swimming(pose_id: i32, r: &AvatarRecord) -> bool {
    pose_id == pose::SWIMMING || pose_id == pose::FALL_FLYING && !r.fall_flying
}

/// The turn between the way a gliding figure looks and the way it goes.
fn glide_turn(r: &AvatarRecord, a: &Anim, partial: f32) -> Option<f32> {
    let (old, now) = r.movement;
    let m = [0, 2].map(|i| mth::lerp_f64(f64::from(partial), old[i], now[i]));
    // The way it looks, along the ground. A living entity looks where its head does.
    let yaw = mth::rot_lerp(partial, r.head_rot.0, r.head_rot.1);
    let x = -yaw * DEGREE;
    let flat = cos(a.x_rot * DEGREE);
    let look = [f64::from(sin(x) * flat), f64::from(cos(x) * flat)];
    let length = |v: [f64; 2]| v[0] * v[0] + v[1] * v[1];
    if length(m) <= 9.999_999_747_378_752e-6 || length(look) <= 9.999_999_747_378_752e-6 {
        return None;
    }
    let unit = |v: [f64; 2]| v.map(|c| c / length(v).sqrt());
    let (um, ul) = (unit(m), unit(look));
    let dot = um[0] * ul[0] + um[1] * ul[1];
    let side = m[0] * look[1] - m[1] * look[0];
    let sign = if side == 0.0 { 0.0 } else { side.signum() };
    Some((sign * dot.abs().min(1.0).acos()) as f32)
}

/// `AvatarRenderer.extractCapeState`.
fn cape_pose(r: &AvatarRecord, here: [f64; 3], body_rot: f32, partial: f32) -> CapePose {
    let (old, now) = r.cloak;
    let d: [f64; 3] =
        std::array::from_fn(|i| mth::lerp_f64(f64::from(partial), old[i], now[i]) - here[i]);
    let forward = [
        f64::from(sin(body_rot * DEGREE)),
        f64::from(-cos(body_rot * DEGREE)),
    ];
    let lean = (d[0] * forward[0] + d[2] * forward[1]) as f32 * 100.0;
    let lean = lean * (1.0 - glide(r, partial));
    let sideways = (d[0] * forward[1] - d[2] * forward[0]) as f32 * 100.0;
    CapePose {
        flap: (d[1] as f32 * 10.0).clamp(-6.0, 32.0),
        lean: lean.clamp(0.0, 150.0),
        lean_sideways: sideways.clamp(-20.0, 20.0),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::model::{Model, ModelSet};
    use super::super::player_golden::{BATCH, CASES, LIMBS, SKINS, STANDS};
    use super::*;
    use ruthenium_prepare::exporters::{ModelFace, ModelPart};
    use ruthenium_sim::avatar::{SkinSource, default_skin};
    use ruthenium_sim::direction::Direction;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    const POSES: [ArmPose; 10] = [
        ArmPose::Empty,
        ArmPose::Item,
        ArmPose::Block,
        ArmPose::Bow,
        ArmPose::Trident,
        ArmPose::CrossbowCharge,
        ArmPose::CrossbowHold,
        ArmPose::Spyglass,
        ArmPose::TootHorn,
        ArmPose::Brush,
    ];

    struct Numbers(u64);

    impl Numbers {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % n
        }
        fn f(&mut self, n: u64) -> f32 {
            self.next(n) as f32
        }
        fn yes(&mut self) -> bool {
            self.next(2) == 1
        }
    }

    fn still() -> Anim {
        Anim {
            x_rot: 0.0,
            y_rot: 0.0,
            walk_position: 0.0,
            walk_speed: 0.0,
            speed_value: 1.0,
            swim: 0.0,
            age: 0.0,
            fall_flying: false,
            passenger: false,
            crouching: false,
            left_handed: false,
            left_arm: ArmPose::Empty,
            right_arm: ArmPose::Empty,
            using: None,
            charge_ticks: 25.0,
            swing: None,
            dying: 0.0,
            glide: 0.0,
        }
    }

    /// As `PlayerGolden` makes them.
    fn made_up(n: &mut Numbers) -> Anim {
        let mut a = still();
        a.x_rot = (n.f(1801) - 900.0) / 10.0;
        a.y_rot = (n.f(1701) - 850.0) / 10.0;
        a.walk_position = n.f(100_000) / 1000.0;
        a.walk_speed = n.f(1001) / 1000.0;
        a.fall_flying = n.next(4) == 0;
        if a.fall_flying {
            a.speed_value = 1.0 + n.f(300) / 100.0;
        }
        if n.next(3) == 0 {
            a.swim = n.f(1001) / 1000.0;
        }
        a.age = n.f(200_000) / 100.0;
        a.passenger = n.next(5) == 0;
        a.crouching = n.next(3) == 0;
        a.left_handed = n.yes();
        a.left_arm = POSES[n.next(10) as usize];
        a.right_arm = POSES[n.next(10) as usize];
        let uses = n.yes();
        let ticks = n.f(400) / 10.0;
        let off_hand = n.yes();
        a.using = uses.then_some((ticks, off_hand));
        let swings = n.yes();
        let swing = Swing {
            off_hand: n.yes(),
            kind: n.next(2) as i32,
            duration: 6,
        };
        let progress = n.f(1001) / 1000.0;
        a.swing = swings.then_some((swing, progress));
        a
    }

    /// A player's parts, without their boxes.
    const REST: [(&str, [f32; 3]); 6] = [
        ("head", [0.0, 0.0, 0.0]),
        ("body", [0.0, 0.0, 0.0]),
        ("right_arm", [-5.0, 2.0, 0.0]),
        ("left_arm", [5.0, 2.0, 0.0]),
        ("right_leg", [-1.9, 12.0, 0.0]),
        ("left_leg", [1.9, 12.0, 0.0]),
    ];

    #[test]
    fn limbs_are_the_games() {
        let mut n = Numbers(7);
        let mut wrong = Vec::new();
        for (batch, want) in LIMBS.iter().enumerate() {
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            for _ in 0..BATCH {
                let a = made_up(&mut n);
                let limbs = Limbs::new(&a);
                for (name, position) in REST {
                    let mut m = Moved {
                        position,
                        rotation: [0.0; 3],
                        scale: [1.0; 3],
                        skip_draw: false,
                        then: Affine::IDENTITY,
                    };
                    limbs.place(name, &mut m);
                    for v in m.position.into_iter().chain(m.rotation) {
                        for b in (v + 0.0).to_bits().to_le_bytes() {
                            hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
                        }
                    }
                }
            }
            if hash != *want {
                wrong.push(batch);
            }
        }
        assert_eq!(LIMBS.len() * BATCH, CASES);
        assert!(wrong.is_empty(), "{} batches: {wrong:?}", wrong.len());
    }

    pub(in crate::block_entity) fn record() -> AvatarRecord {
        AvatarRecord {
            skin: Arc::new(SkinSource::Player {
                id: 0,
                textures: None,
            }),
            parts: 0x7F,
            left_handed: false,
            on_fire: false,
            invisible: false,
            fall_flying: false,
            spin_attack: false,
            shaking: false,
            spectator: false,
            in_water: false,
            bed: None,
            upside_down: false,
            hidden: false,
            alive: true,
            old_rot: (0.0, 0.0),
            body_rot: (0.0, 0.0),
            head_rot: (0.0, 0.0),
            walk_speed: (0.0, 0.0),
            walk_position: 0.0,
            swing: None,
            swing_progress: (0.0, 0.0),
            swim: (0.0, 0.0),
            hurt: false,
            death_time: 0,
            fall_fly_ticks: 0,
            movement: ([0.0; 3], [0.0; 3]),
            cloak: ([0.0; 3], [0.0; 3]),
            chest: Chest::Bare,
            left_arm: ArmPose::Empty,
            right_arm: ArmPose::Empty,
            using: None,
            age: 0,
            scale: 1.0,
            size: [0.6, 1.8],
            eye_height: 1.62,
            vehicle_body: None,
            use_remaining: 0,
            held: Default::default(),
            worn: Default::default(),
            elytra: Default::default(),
        }
    }

    pub(in crate::block_entity) fn entity() -> EntityRecord {
        EntityRecord {
            id: 1,
            uuid: 0,
            entity_type: 0,
            position: [0.0; 3],
            old_position: [0.0; 3],
            y_rot: 0.0,
            x_rot: 0.0,
            old_rot: (0.0, 0.0),
            on_ground: true,
            pose: pose::STANDING,
            baby: false,
            age: 0,
            size: [0.6, 1.8],
            eye_height: 1.62,
            flags: 0,
            vehicle: None,
            look: None,
            mob: None,
            avatar: None,
            name: None,
            outline: None,
            leash: None,
        }
    }

    fn close(got: Affine, want: [f32; 12], within: f32, what: &str) {
        for (g, w) in got.0.as_flattened().iter().zip(want) {
            assert!((g - w).abs() < within, "{what}: {got:?}, not {want:?}");
        }
    }

    #[test]
    fn they_stand_as_the_games_do() {
        for (i, (n, stands, cape)) in STANDS.iter().copied().enumerate() {
            let mut e = entity();
            let mut r = record();
            let mut a = still();
            e.pose = n[0] as i32;
            let beds = [
                None,
                Some(Direction::North),
                Some(Direction::South),
                Some(Direction::West),
                Some(Direction::East),
            ];
            r.bed = beds[n[1] as usize];
            let kind = n[2] as i32;
            r.spin_attack = kind == 1;
            r.fall_flying = kind == 2;
            r.upside_down = kind == 3;
            r.shaking = kind == 4;
            (r.scale, a.x_rot, a.age, a.dying) = (n[4], n[5], n[6], n[7]);
            (a.swim, r.in_water) = (n[8], n[9] == 1.0);
            a.glide = (n[10] * n[10] / 100.0).clamp(0.0, 1.0);
            r.size[1] = 1.8 * r.scale;
            a.crouching = e.pose == pose::CROUCHING;
            a.fall_flying = r.fall_flying;
            let got = stand(e.pose, &r, &a, n[3], [0.0; 3], 0.0);
            close(got, stands, 2e-5, &format!("stand {i}"));
            // The cape hangs from a body that may stoop.
            let f = Figure {
                transform: Affine::IDENTITY,
                limbs: Limbs::new(&a),
                cape: CapePose {
                    flap: n[11],
                    lean: n[12],
                    lean_sideways: n[13],
                },
                chest: Chest::Bare,
                parts: 0x7F,
                spectator: false,
            };
            let mut parts = Vec::new();
            cape_model().draw_by(Model::Cape, &mut parts, |name, m| f.place_cape(name, m));
            // (The game goes by way of angles, which costs it some digits.)
            close(parts[0].transform, cape, 6e-4, &format!("cape {i}"));
        }
    }

    /// Every model as one part without boxes, but the cape's on its body.
    pub(in crate::block_entity) fn cape_model() -> ModelSet {
        let part = |position: [f32; 3], rotation: [f32; 3], faces, children| ModelPart {
            position,
            rotation,
            scale: [1.0; 3],
            faces,
            children,
        };
        let face = ModelFace {
            corners: [[0.0; 5]; 4],
            normal: [0.0, 1.0, 0.0],
        };
        let cape = part([0.0, 0.0, 2.0], [0.0, PI, 0.0], vec![face], Vec::new());
        let body = part([0.0; 3], [0.0; 3], Vec::new(), vec![("cape".into(), cape)]);
        let root = part([0.0; 3], [0.0; 3], Vec::new(), vec![("body".into(), body)]);
        let mut layers = BTreeMap::new();
        for m in Model::ALL {
            layers.insert(m.layer().to_owned(), root.clone());
        }
        ModelSet::new(&layers.into_iter().collect()).unwrap()
    }

    /// Every model as a player's limbs with their second layers, each a box, but the
    /// cape's on its body.
    pub(in crate::block_entity) fn player_model() -> ModelSet {
        let part = |position: [f32; 3], rotation: [f32; 3], quads: usize, children| ModelPart {
            position,
            rotation,
            scale: [1.0; 3],
            faces: vec![
                ModelFace {
                    corners: [[0.0; 5]; 4],
                    normal: [0.0, 1.0, 0.0],
                };
                quads
            ],
            children,
        };
        let limb = |name: &str, position: [f32; 3], layer: &str| {
            let layer = (layer.to_owned(), part([0.0; 3], [0.0; 3], 6, Vec::new()));
            (name.to_owned(), part(position, [0.0; 3], 6, vec![layer]))
        };
        let limbs = vec![
            limb("head", [0.0; 3], "hat"),
            limb("body", [0.0; 3], "jacket"),
            limb("right_arm", [-5.0, 2.0, 0.0], "right_sleeve"),
            limb("left_arm", [5.0, 2.0, 0.0], "left_sleeve"),
            limb("right_leg", [-1.9, 12.0, 0.0], "right_pants"),
            limb("left_leg", [1.9, 12.0, 0.0], "left_pants"),
        ];
        let player = part([0.0; 3], [0.0; 3], 0, limbs);
        let cape = part([0.0, 0.0, 2.0], [0.0, PI, 0.0], 6, Vec::new());
        let body = part([0.0; 3], [0.0; 3], 0, vec![("cape".into(), cape)]);
        let caped = part([0.0; 3], [0.0; 3], 0, vec![("body".into(), body)]);
        let layers: BTreeMap<_, _> = (Model::ALL.iter())
            .map(|&m| {
                let root = if m == Model::Cape { &caped } else { &player };
                (m.layer().to_owned(), root.clone())
            })
            .collect();
        ModelSet::new(&layers.into_iter().collect()).unwrap()
    }

    #[test]
    fn default_skins_are_the_games() {
        for (id, path, slim) in SKINS.iter().copied() {
            let got = super::super::skins::default_path(default_skin(id));
            assert_eq!(format!("entity/{got}"), path, "{id:x}");
            assert_eq!(default_skin(id) < 9, slim, "{id:x}");
        }
    }

    #[test]
    fn second_layers_go_by_their_bits() {
        let mut r = record();
        let shown = |r: &AvatarRecord, name: &str| {
            let f = Figure::new(
                &entity(),
                r,
                Moment {
                    partial: 1.0,
                    motion: 1.0,
                    camera: [0.0; 3],
                },
            );
            let mut m = Moved {
                position: [0.0; 3],
                rotation: [0.0; 3],
                scale: [1.0; 3],
                skip_draw: false,
                then: Affine::IDENTITY,
            };
            f.place(name, &mut m)
        };
        for (i, name) in [
            "jacket",
            "left_sleeve",
            "right_sleeve",
            "left_pants",
            "right_pants",
            "hat",
        ]
        .into_iter()
        .enumerate()
        {
            r.parts = 1 << (i + 1);
            assert!(shown(&r, name), "{name}");
            r.parts = !r.parts;
            assert!(!shown(&r, name), "{name}");
            assert!(is_layer(name));
        }
        r.parts = 0;
        assert!(shown(&r, "head") && shown(&r, "left_leg") && !is_layer("head"));
        // Of a spectator only the head is seen.
        r.spectator = true;
        r.parts = 0x7F;
        assert!(shown(&r, "head") && shown(&r, "hat") && !shown(&r, "body"));
    }

    #[test]
    fn figures_are_between_their_ticks() {
        let mut e = entity();
        e.old_position = [10.0, 60.0, 5.0];
        e.position = [11.0, 60.0, 5.0];
        let mut r = record();
        r.body_rot = (170.0, 190.0);
        r.head_rot = (170.0, 200.0);
        let at = |r: &AvatarRecord, e: &EntityRecord| {
            Figure::new(
                e,
                r,
                Moment {
                    partial: 0.5,
                    motion: 0.5,
                    camera: [10.0, 60.0, 5.0],
                },
            )
        };
        let f = at(&r, &e);
        // Half way: at 10.5, its body turned by 180, its head by 5 more.
        assert!((f.transform.0[0][3] - 0.5).abs() < 1e-6);
        assert!((f.limbs.head.turn[1] - 5.0 * DEGREE).abs() < 1e-6);
        // A swing that began again runs on to its end.
        r.swing = Some(Swing {
            off_hand: false,
            kind: 1,
            duration: 6,
        });
        r.swing_progress = (0.8, 0.2);
        let swung = at(&r, &e).limbs.body.turn[1];
        assert!(
            (swung - sin(1.0f32.sqrt() * TAU) * 0.2).abs() < 1e-4,
            "{swung}"
        );
        // Upside down, its head's angles are the other way round.
        let mut down = record();
        down.upside_down = true;
        down.old_rot = (0.0, 30.0);
        down.head_rot = (20.0, 20.0);
        e.x_rot = 30.0;
        let head = at(&down, &e).limbs.head.turn;
        assert!((head[0] + 30.0 * DEGREE).abs() < 1e-6 && (head[1] + 20.0 * DEGREE).abs() < 1e-6);
        e.x_rot = 0.0;
        // Riding, it does not walk and it turns with what it rides.
        let mut r = record();
        r.walk_speed = (1.0, 1.0);
        r.walk_position = 3.0;
        let walks = at(&r, &e).limbs.right_leg.turn[0];
        assert!((walks - cos(2.5 * 0.6662) * 1.4).abs() < 1e-6);
        r.alive = false;
        assert!((at(&r, &e).limbs.right_leg.turn[0]).abs() < 1e-6);
        r.alive = true;
        e.vehicle = Some(4);
        assert_eq!(at(&r, &e).limbs.right_leg.turn[0], -1.413_716_7);
        r.vehicle_body = Some((0.0, 0.0));
        r.head_rot = (60.0, 60.0);
        // 60 from the vehicle: the body comes 12 along.
        let head = at(&r, &e).limbs.head.turn[1];
        assert!((head - 48.0 * DEGREE).abs() < 1e-5, "{head}");
    }

    #[test]
    fn gliding_turns_towards_the_way_it_goes() {
        let mut r = record();
        let still = still();
        // Looking south, going east: a quarter turn to its left.
        r.movement = ([1.0, -0.5, 0.0], [1.0, -0.5, 0.0]);
        let turn = glide_turn(&r, &still, 1.0).unwrap();
        assert!((turn - FRAC_PI_2).abs() < 1e-3, "{turn}");
        r.movement = ([-1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]);
        let turn = glide_turn(&r, &still, 1.0).unwrap();
        assert!((turn + FRAC_PI_2).abs() < 1e-3, "{turn}");
        // Half way between two movements.
        r.movement = ([2.0, 0.0, 0.0], [0.0, 0.0, 2.0]);
        let turn = glide_turn(&r, &still, 0.5).unwrap();
        assert!((turn - FRAC_PI_4).abs() < 1e-3, "{turn}");
        // Straight down, or looking straight down, there is no way to go.
        r.movement = ([0.0, -1.0, 0.0], [0.0, -1.0, 0.0]);
        assert!(glide_turn(&r, &still, 1.0).is_none());
        r.movement = ([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let down = Anim {
            x_rot: 90.0,
            ..still
        };
        assert!(glide_turn(&r, &down, 1.0).is_none());
    }

    #[test]
    fn what_is_hidden_hides_what_it_carries() {
        let set = cape_model();
        let mut parts = Vec::new();
        set.draw_by(Model::Cape, &mut parts, |name, _| name != "body");
        assert!(parts.is_empty());
        set.draw_by(Model::Cape, &mut parts, |_, _| true);
        assert_eq!(parts.len(), 1);
    }

    #[test]
    fn capes_trail_behind() {
        let mut r = record();
        // Facing south, its cloak half a block north of it and a little above.
        r.cloak = ([0.0, 0.2, -0.5], [0.0, 0.2, -0.5]);
        let c = cape_pose(&r, [0.0; 3], 0.0, 1.0);
        assert!((c.lean - 49.5).abs() < 1e-3 && (c.flap - 2.0).abs() < 1e-5);
        assert!(c.lean_sideways.abs() < 1e-3);
        // In front of it there is nothing to lean on.
        r.cloak = ([0.0, 9.0, 0.5], [0.0, 9.0, 0.5]);
        let c = cape_pose(&r, [0.0; 3], 0.0, 1.0);
        assert_eq!((c.lean, c.flap), (0.0, 32.0));
        // To its left.
        r.cloak = ([0.1, 0.0, 0.0], [0.1, 0.0, 0.0]);
        let c = cape_pose(&r, [0.0; 3], 0.0, 1.0);
        assert!((c.lean_sideways + 10.0).abs() < 1e-3, "{c:?}");
        // Gliding lifts it.
        r.cloak = ([0.0, 0.0, -0.5], [0.0, 0.0, -0.5]);
        r.fall_fly_ticks = 9;
        assert!(cape_pose(&r, [0.0; 3], 0.0, 1.0).lean.abs() < 1e-3);
        // Wings take its place, and chest armour moves it.
        let mut f = Figure::new(
            &entity(),
            &r,
            Moment {
                partial: 1.0,
                motion: 1.0,
                camera: [0.0; 3],
            },
        );
        assert!(wears_cape(&r) && f.wears_cape() && f.cape_transform() == f.transform);
        f.chest = Chest::Armour;
        assert!(f.wears_cape() && f.cape_transform() != f.transform);
        f.chest = Chest::Wings;
        assert!(!f.wears_cape());
        f.chest = Chest::Bare;
        f.parts = 0x7E;
        assert!(!f.wears_cape());
        r.chest = Chest::Wings;
        assert!(!wears_cape(&r));
    }

    #[test]
    fn inventory_transform_matches_vanillas_pose_stack_and_centers_entity() {
        let preview = InventoryPreview {
            rect: [26, 8, 75, 78],
            size: 30.0,
            y_offset: 0.0625,
            mouse: (50.5, 43.0), // exact center
        };
        let (ax, ay, t) = inventory_transform(preview, 1.0, 1.8, 2.0);
        assert!(ax.abs() < 1e-6 && ay.abs() < 1e-6);
        // Feet at origin land at center + (bbHeight/2 + yOffset) * scale * gui_scale.
        let feet = t.point([0.0, 0.0, 0.0]);
        assert!((feet[0] - 50.5 * 2.0).abs() < 1e-4);
        assert!((feet[1] - (43.0 + (0.9 + 0.0625) * 30.0) * 2.0).abs() < 1e-4);
        assert!(feet[2].abs() < 1e-4);
        // Top of standing player (y = 1.8) is inside the box above the center.
        let head = t.point([0.0, 1.8, 0.0]);
        assert!(head[1] > 8.0 * 2.0 && head[1] < 43.0 * 2.0, "{head:?}");
        // In entity-local space at body=180, face points along -Z -> +Z (nearer) in GUI space.
        let face = t.point([0.0, 1.5, -0.25]);
        let back = t.point([0.0, 1.5, 0.25]);
        assert!(
            face[2] > back[2],
            "face should be nearer than back: {face:?} vs {back:?}"
        );
        // Verify algebraic equivalence with vanilla's `scale(s, s, -s) * rotateZ(PI) * rotateX(tilt)`
        // for arbitrary non-centered mouse position.
        let tilted = InventoryPreview {
            mouse: (120.0, 10.0),
            ..preview
        };
        let (_, ay_t, t_ours) = inventory_transform(tilted, 1.0, 1.8, 2.0);
        let s = 30.0 * 2.0;
        let tilt = ay_t * 20.0 * DEGREE;
        let t_vanilla = Affine::IDENTITY
            .translate([50.5 * 2.0, (43.0 + (0.9 + 0.0625) * 30.0) * 2.0, 0.0])
            .scale([s, s, -s])
            .rotate_z(PI)
            .rotate_x(tilt);
        for p in [[0.0, 1.8, 0.0], [0.5, 1.2, -0.3], [-0.4, 0.3, 0.7]] {
            let a = t_ours.point(p);
            let b = t_vanilla.point(p);
            for i in 0..3 {
                assert!((a[i] - b[i]).abs() < 1e-3, "p={p:?}: {a:?} vs {b:?}");
            }
        }
        // Custom scale attribute (2x) keeps the player the exact same visual size in the box.
        let (_, _, t_big) = inventory_transform(preview, 2.0, 3.6, 2.0);
        let feet_big = t_big.point([0.0, 0.0, 0.0]);
        let head_big = t_big.point([0.0, 3.6, 0.0]);
        assert!((feet_big[1] - feet[1]).abs() < 1e-3);
        assert!((head_big[1] - head[1]).abs() < 1e-3);
    }

    #[test]
    fn inventory_figure_ignores_the_pointers_height_when_fall_flying() {
        let mut r = record();
        r.fall_flying = true;
        r.fall_fly_ticks = 40;
        let at = |ay| {
            Figure::inventory(
                &r,
                pose::FALL_FLYING,
                false,
                [0.0; 3],
                [0.0; 3],
                1.0,
                0.3,
                ay,
            )
            .transform
        };
        let (low, high) = (at(-0.5), at(0.5));
        for p in [[0.0, 1.0, 0.0], [0.3, 0.2, -0.4]] {
            let (a, b) = (low.point(p), high.point(p));
            for i in 0..3 {
                assert!((a[i] - b[i]).abs() < 1e-5, "{a:?} vs {b:?}");
            }
        }
        // Standing, the pointer's height pitches the head.
        r.fall_flying = false;
        let standing =
            |ay| Figure::inventory(&r, pose::STANDING, false, [0.0; 3], [0.0; 3], 1.0, 0.3, ay);
        assert_ne!(
            standing(-0.5).limbs.head.turn,
            standing(0.5).limbs.head.turn
        );
    }

    #[test]
    fn inventory_figure_tracks_mouse_direction() {
        let r = record();
        let preview_right = InventoryPreview {
            rect: [26, 8, 75, 78],
            size: 30.0,
            y_offset: 0.0625,
            mouse: (150.0, 43.0), // mouse to the right of box
        };
        let (ax_r, ay_r, t_r) = inventory_transform(preview_right, r.scale, r.size[1], 1.0);
        assert!(ax_r < 0.0 && ay_r.abs() < 1e-6);
        let fig_r = Figure::inventory(
            &r,
            pose::STANDING,
            false,
            [0.0; 3],
            [0.0; 3],
            0.0,
            ax_r,
            ay_r,
        );
        // The nose in model space is at (0, 0, -4/16), neck at (0, 0, 0).
        // When mouse is to the right, nose turns towards +X on screen.
        let combined = t_r.then_inner(fig_r.transform);
        let neck = combined.point([0.0, 0.0, 0.0]);
        let nose = combined.point([0.0, 0.0, -0.25]);
        assert!(
            nose[0] > neck[0],
            "body should turn right: nose={nose:?} neck={neck:?}"
        );
        assert!(nose[2] > neck[2], "face should still point towards viewer");
        // Head yaw turns further right (negative model-space Y rotation).
        assert!(fig_r.limbs.head.turn[1] < 0.0);

        // Mouse above center: head pitches upward (negative X rotation).
        let preview_up = InventoryPreview {
            mouse: (50.5, 0.0),
            ..preview_right
        };
        let (ax_u, ay_u, _) = inventory_transform(preview_up, r.scale, r.size[1], 1.0);
        assert!(ay_u > 0.0);
        let fig_u = Figure::inventory(
            &r,
            pose::STANDING,
            false,
            [0.0; 3],
            [0.0; 3],
            0.0,
            ax_u,
            ay_u,
        );
        assert!(fig_u.limbs.head.turn[0] < 0.0);

        // Dinnerbone / Grumm negates head pitch and yaw.
        let mut flipped = r.clone();
        flipped.upside_down = true;
        let fig_flip = Figure::inventory(
            &flipped,
            pose::STANDING,
            false,
            [0.0; 3],
            [0.0; 3],
            0.0,
            ax_r,
            ay_u,
        );
        assert!((fig_flip.limbs.head.turn[0] + fig_u.limbs.head.turn[0]).abs() < 1e-6);
        assert!((fig_flip.limbs.head.turn[1] + fig_r.limbs.head.turn[1]).abs() < 1e-6);
    }

    #[test]
    fn remote_cape_flutters_even_when_strafing_without_forward_lean() {
        use super::super::cape::{CapePhysics, Cloth};
        let mut cloth = Cloth::default();
        let config = CapePhysics {
            stiffness: 0.5,
            flutter: 0.4,
        };
        let mut r = record();
        let mut e = entity();
        let mut curve = Vec::new();
        for frame in 0..=90 {
            r.age = frame / 3;
            if frame > 30 {
                e.old_position[0] = -0.25;
                r.cloak = (e.old_position, e.position);
            }
            let at = Moment {
                partial: (frame % 3) as f32 / 3.0,
                camera: [0.0; 3],
                motion: (frame % 3) as f32 / 3.0,
            };
            let figure = Figure::new_with_cape(&e, &r, at, true, None);
            let seconds = (f64::from(r.age) + f64::from(at.motion)) / 20.0;
            curve.push(
                cloth
                    .advance_player(&e, seconds, figure.cape, config, 1.0)
                    .curve_degrees(),
            );
        }
        assert!(curve[..30].iter().all(|&angle| angle < 5));
        let moving = &curve[50..];
        assert!(moving.iter().max().unwrap() - moving.iter().min().unwrap() > 10);
    }
}
