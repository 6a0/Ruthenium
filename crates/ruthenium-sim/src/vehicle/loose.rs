//! Things that lie or fall about and that the client moves between the server's updates
//! as the server does (`MoveSimulationType.SERVER_AND_CLIENT`): dropped items
//! (`ItemEntity.tick`), primed TNT (`PrimedTnt.tick`) and falling blocks
//! (`FallingBlockEntity.tick`). The server's updates set their place and motion; the
//! client goes on from there, so that they fall and slide between two of them.
//!
//! None of it reaches the player: these entities neither push nor carry it.
//!
//! Not run: the portal they may stand in, and merging and picking up (the server's).

use ruthenium_prepare::exporters::EntityTypeData;

use super::*;
use crate::entity::look::Look;

/// What kind of loose thing an entity type is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Loose {
    Item,
    Tnt,
    FallingBlock,
    Orb,
    FishingHook,
}

impl Loose {
    pub(crate) fn of(d: &EntityTypeData) -> Option<Loose> {
        if d.is("ItemEntity") {
            Some(Loose::Item)
        } else if d.is("PrimedTnt") {
            Some(Loose::Tnt)
        } else if d.is("FallingBlockEntity") {
            Some(Loose::FallingBlock)
        } else if d.is("ExperienceOrb") {
            Some(Loose::Orb)
        } else if d.is("FishingHook") {
            Some(Loose::FishingHook)
        } else {
            None
        }
    }
}

/// A player that an experience orb may drift toward (`ExperienceOrb.followNearbyPlayer`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrbTarget {
    pub id: i32,
    pub position: [f64; 3],
    pub eye_height: f32,
}

/// `getDefaultGravity` of items, TNT and falling blocks.
pub(super) const GRAVITY: f64 = 0.04;
/// `ExperienceOrb.getDefaultGravity`.
const ORB_GRAVITY: f64 = 0.03;
/// `ExperienceOrb.MAX_FOLLOW_DIST` squared (`8.0 * 8.0`).
const ORB_FOLLOW_DIST_SQR: f64 = 64.0;
/// `ExperienceOrb.LIFETIME`.
const ORB_LIFETIME: i32 = 6000;
/// `Entity.getAirDrag`, a float.
const AIR_DRAG: f32 = 0.98;

impl Entity {
    /// One client tick of a loose thing, after `commonTick`.
    pub(crate) fn loose_tick(&mut self, kind: Loose, env: &Env<'_>, orb_targets: &[OrbTarget]) {
        if self.body.is_none() {
            return;
        }
        match kind {
            Loose::Item => self.item_tick(env),
            Loose::Orb => self.orb_tick(env, orb_targets),
            // Its own tick (`entity::fishing_hook`).
            Loose::FishingHook => {}
            Loose::Tnt => {
                self.apply_gravity();
                self.loose_move(env, self.delta);
                self.apply_effects_from_blocks(env, true);
                let drag = f64::from(AIR_DRAG);
                self.delta = self.delta.map(|c| c * drag);
                if self.on_ground {
                    self.delta = [
                        self.delta[0] * 0.7,
                        self.delta[1] * -0.5,
                        self.delta[2] * 0.7,
                    ];
                }
                // (Its fuse has been counted down already, with its look.)
                if matches!(self.look, Some(Look::Tnt { fuse, .. }) if fuse <= 0) {
                    self.removed = true;
                } else {
                    self.update_loose_fluids(env);
                }
            }
            Loose::FallingBlock => {
                if matches!(self.look, Some(Look::FallingBlock { state, .. }) if env.blocks.is_air(state))
                {
                    self.removed = true;
                    return;
                }
                self.apply_gravity();
                self.loose_move(env, self.delta);
                self.apply_effects_from_blocks(env, true);
                let drag = f64::from(AIR_DRAG);
                self.delta = self.delta.map(|c| c * drag);
            }
        }
    }

    /// `ItemEntity.tick` on the client.
    fn item_tick(&mut self, env: &Env<'_>) {
        if matches!(&self.look, Some(Look::Item { stack, .. }) if stack.is_empty()) {
            self.removed = true;
            return;
        }
        self.base_tick(env);
        let body = self.body();
        if body.in_water && body.fluids.height(true) > 0.10000000149011612 {
            self.fluid_movement(0.9900000095367432);
        } else if body.fluids.is_in(false) && body.fluids.height(false) > 0.10000000149011612 {
            self.fluid_movement(0.949999988079071);
        } else {
            self.apply_gravity();
        }
        let horizontal = self.delta[0] * self.delta[0] + self.delta[2] * self.delta[2];
        // One that lies still moves only every fourth tick.
        let rests = self.on_ground
            && !(horizontal > 9.999999747378752E-6)
            && (self.tick_count.wrapping_add(self.id)) % 4 != 0;
        if rests {
            // `applyEffectsFromBlocksForLastMovements`: where it lies.
            self.apply_effects_between(env, self.position, self.position);
        } else {
            self.loose_move(env, self.delta);
            self.apply_effects_from_blocks(env, true);
            let mut ground = AIR_DRAG;
            if self.on_ground {
                // `getBlockPosBelowThatAffectsMyMovement`.
                ground *= env.blocks.friction(env.state(self.on_pos(env, 0.999_999)));
            }
            let (ground, air) = (f64::from(ground), f64::from(AIR_DRAG));
            self.delta = [
                self.delta[0] * ground,
                self.delta[1] * air,
                self.delta[2] * ground,
            ];
            if self.on_ground && self.delta[1] < 0.0 {
                self.delta[1] *= -0.5;
            }
        }
        self.update_loose_fluids(env);
    }

    /// `ExperienceOrb.tick` on the client (`ExperienceOrb.java:101-177`): gravity or water
    /// buoyancy, lava hop, drifting toward the nearest non-spectator living player within
    /// 8 blocks, collision movement, drag/friction and bounce.
    fn orb_tick(&mut self, env: &Env<'_>, targets: &[OrbTarget]) {
        // First client tick is skipped (`ExperienceOrb.java:102-104`).
        if self.body().first_tick {
            self.body_mut().first_tick = false;
            return;
        }
        self.base_tick(env);
        let colliding = !env.no_collision(&self.bounding_box);
        if self.body().fluids.eye_in(true) {
            // `ExperienceOrb.setUnderwaterMovement` (`ExperienceOrb.java:234-237`).
            self.delta = [
                self.delta[0] * 0.9900000095367432,
                (self.delta[1] + 5.000000237487257E-4).min(0.05999999865889549),
                self.delta[2] * 0.9900000095367432,
            ];
        } else if !colliding && !self.no_gravity {
            self.delta[1] -= ORB_GRAVITY;
        }
        // Lava hop (`ExperienceOrb.java:113-117`).
        let bp = [
            mth::floor(self.position[0]),
            mth::floor(self.position[1]),
            mth::floor(self.position[2]),
        ];
        if env.blocks.fluid(env.state(bp)).fluid.is_lava() {
            let h = self
                .uuid
                .wrapping_add(u128::from(self.tick_count as u32) * 0x9E37_79B9);
            let f = |shift: u32| ((h >> shift) as u32 & 0xFF) as f64 / 256.0;
            self.delta = [
                (f(0) - f(8)) * 0.2,
                0.20000000298023224,
                (f(16) - f(24)) * 0.2,
            ];
        }
        // `followNearbyPlayer` (`ExperienceOrb.java:157-177`).
        let dist_sqr = |p: [f64; 3], q: [f64; 3]| {
            let (dx, dy, dz) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
            dx * dx + dy * dy + dz * dz
        };
        let current = self.body().orb_following.and_then(|fid| {
            targets
                .iter()
                .copied()
                .find(|t| t.id == fid && dist_sqr(t.position, self.position) <= ORB_FOLLOW_DIST_SQR)
        });
        let target = current.or_else(|| {
            let mut best: Option<(f64, OrbTarget)> = None;
            for &t in targets {
                let d = dist_sqr(t.position, self.position);
                if d < ORB_FOLLOW_DIST_SQR && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, t));
                }
            }
            best.map(|(_, t)| t)
        });
        self.body_mut().orb_following = target.map(|t| t.id);
        if let Some(t) = target {
            let d = [
                t.position[0] - self.position[0],
                t.position[1] + f64::from(t.eye_height) / 2.0 - self.position[1],
                t.position[2] - self.position[2],
            ];
            let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            let len = d2.sqrt();
            let power = 1.0 - len / 8.0;
            if len > 1.0e-7 {
                let accel = power * power * 0.1 / len;
                self.delta = [
                    self.delta[0] + d[0] * accel,
                    self.delta[1] + d[1] * accel,
                    self.delta[2] + d[2] * accel,
                ];
            }
        }
        let fall_speed = self.delta[1];
        self.loose_move(env, self.delta);
        self.apply_effects_from_blocks(env, true);
        let mut friction = AIR_DRAG;
        if self.on_ground {
            friction *= env.blocks.friction(env.state(self.on_pos(env, 0.999_999)));
        }
        let f = f64::from(friction);
        self.delta = [self.delta[0] * f, self.delta[1] * f, self.delta[2] * f];
        if self.body().vertical_collision_below && fall_speed < -ORB_GRAVITY {
            self.delta[1] = -fall_speed * 0.4;
        }
        self.body_mut().orb_age += 1;
        if self.body().orb_age >= ORB_LIFETIME {
            self.removed = true;
        }
        self.update_loose_fluids(env);
    }

    /// `ItemEntity.setFluidMovement`: slowed, and lifted while it does not rise fast.
    fn fluid_movement(&mut self, multiplier: f64) {
        let lift = if self.delta[1] < 0.05999999865889549 {
            f64::from(5.0E-4f32)
        } else {
            0.0
        };
        self.delta = [
            self.delta[0] * multiplier,
            self.delta[1] + lift,
            self.delta[2] * multiplier,
        ];
    }

    /// `applyGravity`.
    fn apply_gravity(&mut self) {
        if !self.no_gravity {
            self.delta[1] -= GRAVITY;
        }
    }

    /// `updateFluidInteraction`.
    fn update_loose_fluids(&mut self, env: &Env<'_>) {
        let b = self.bounding_box;
        let eye = (
            mth::floor(self.position[0]),
            self.eye_y(),
            mth::floor(self.position[2]),
        );
        if let Some(body) = self.body.as_deref_mut() {
            update_fluids(body, env, &b, eye, &mut self.delta);
        }
    }

    /// `Entity.move(SELF, delta)` of an entity both sides move and neither controls:
    /// what it stands on is found only when it moved up or down, and a fall hurts
    /// nothing here.
    pub(crate) fn loose_move(&mut self, env: &Env<'_>, delta: [f64; 3]) {
        let mut delta = delta;
        let stuck = self.body().stuck_speed_multiplier;
        if stuck[0] * stuck[0] + stuck[1] * stuck[1] + stuck[2] * stuck[2] > 1.0E-7 {
            delta = [
                delta[0] * stuck[0],
                delta[1] * stuck[1],
                delta[2] * stuck[2],
            ];
            self.body_mut().stuck_speed_multiplier = [0.0; 3];
            self.delta = [0.0; 3];
        }
        let movement = collide(
            env,
            &self.bounding_box,
            delta,
            0.0,
            self.on_ground,
            self.who(),
        );
        let len = movement[0] * movement[0] + movement[1] * movement[1] + movement[2] * movement[2];
        let dlen = delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2];
        if len > 1.0E-7 || dlen - len < 1.0E-7 {
            let from = self.position;
            self.set_pos([
                self.position[0] + movement[0],
                self.position[1] + movement[1],
                self.position[2] + movement[2],
            ]);
            // `Entity.recordMovement` -> `interpolationHandler.applyPredictedMovement`.
            self.apply_predicted_movement(movement, &|b| env.no_collision(b));
            let to = self.position;
            let moves = &mut self.body_mut().movement_this_tick;
            if moves.len() >= 100 {
                let second = moves.remove(1);
                let first = &mut moves[0];
                *first = Movement {
                    from: first.from,
                    to: second.to,
                    asked: None,
                };
            }
            moves.push(Movement {
                from,
                to,
                asked: Some(delta),
            });
        }
        let equal = |a: f64, b: f64| (b - a).abs() < 9.999999747378752E-6;
        let x_collision = !equal(delta[0], movement[0]);
        let z_collision = !equal(delta[2], movement[2]);
        self.body_mut().horizontal_collision = x_collision || z_collision;
        let moved_vertically = delta[1].abs() > 0.0;
        if moved_vertically {
            let body = self.body_mut();
            body.vertical_collision = delta[1] != movement[1];
            body.vertical_collision_below = body.vertical_collision && delta[1] < 0.0;
            self.on_ground = self.body().vertical_collision_below;
            self.check_supporting_block(env, movement);
        }
        let effect_state = env.state(self.on_pos(env, 0.2));
        if moved_vertically && self.body().vertical_collision || self.body().horizontal_collision {
            self.restitute(env, effect_state, x_collision, z_collision, movement);
        }
        let f = f64::from(self.block_speed_factor(env));
        self.delta = [self.delta[0] * f, self.delta[1], self.delta[2] * f];
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};
    use ruthenium_protocol::packets::play;

    use super::*;
    use crate::blocks::{BlockTags, Blocks};
    use crate::entity::{Entities, EntityTypes, Local, PlayerInfos, Teams, TickContext};
    use crate::item::Stack;
    use crate::player::LocalPlayer;
    use crate::world::Level;

    const PLAYER: i32 = 1;
    const ITEM: i32 = 0;
    const TNT: i32 = 1;
    const FALLING: i32 = 2;
    const STONE: u32 = 1;
    const SLIME: u32 = 2;
    /// `getAirDrag` as the doubles it multiplies.
    const DRAG: f64 = 0.9800000190734863;

    fn data(id: u32, key: &str, class: &str, size: (f32, f32)) -> EntityTypeData {
        EntityTypeData {
            id,
            key: key.into(),
            width: size.0,
            height: size.1,
            eye_height: size.1 * 0.85,
            fixed: false,
            update_interval: 20,
            classes: vec![class.to_owned(), "Entity".to_owned()],
            fields: Vec::new(),
            baby: None,
            passenger_points: vec![[0.0, f64::from(size.1), 0.0]],
            vehicle_points: vec![[0.0; 3]],
            attributes: Vec::new(),
        }
    }

    fn types() -> EntityTypes {
        EntityTypes::new(&[
            data(0, "minecraft:item", "ItemEntity", (0.25, 0.25)),
            data(1, "minecraft:tnt", "PrimedTnt", (0.98, 0.98)),
            data(
                2,
                "minecraft:falling_block",
                "FallingBlockEntity",
                (0.98, 0.98),
            ),
            data(3, "minecraft:experience_orb", "ExperienceOrb", (0.5, 0.5)),
            data(4, "minecraft:fishing_bobber", "FishingHook", (0.25, 0.25)),
            data(5, "minecraft:player", "Player", (0.6, 1.8)),
        ])
    }

    /// Air, stone (as slippery as stone is) and a block that bounces, one chunk at the
    /// origin.
    fn world() -> (Level, Blocks) {
        let state = |shape: u32, bounce: f32| StatePhysics {
            shape,
            flags: 0,
            friction: 0.6,
            speed_factor: 1.0,
            jump_factor: 1.0,
            bounce,
            fluid: 0,
            sturdy: 0,
            offset: None,
            outline: shape,
            interaction_shape: 0,
            interaction: 0,
            destroy_time: 0.0,
            light_dampening: 0,
            light_emission: 0,
            light_shape: false,
            occlusion: [0; 6],
        };
        let blocks = Blocks::new(&BlockPhysics {
            shapes: vec![
                ShapeData {
                    coords: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
                    full: vec![false],
                },
                ShapeData {
                    coords: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
                    full: vec![true],
                },
            ],
            states: vec![state(0, 0.0), state(1, 0.0), state(1, 1.0)],
        });
        let mut level = Level::new(-64, 384);
        level.add_empty_chunk(0, 0);
        (level, blocks)
    }

    fn add(e: &mut Entities, id: i32, entity_type: i32, position: [f64; 3], movement: [f64; 3]) {
        let p = play::AddEntity {
            entity_id: id,
            uuid: 1000 + id as u128,
            entity_type,
            position,
            movement,
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            // (A falling block's state: stone.)
            data: STONE as i32,
        };
        e.add(&p, &types(), &PlayerInfos::default());
        // An item's stack comes with its data: one of something.
        if let Some(Look::Item { stack, .. }) = &mut e.get_mut(id).unwrap().look {
            *stack = Stack {
                identity: 1,
                item: 1,
                count: 1,
                ..Stack::empty()
            };
        }
    }

    fn tick(e: &mut Entities, level: &Level, blocks: &Blocks) {
        tick_among(e, level, blocks, &PlayerInfos::default());
    }

    fn tick_among(e: &mut Entities, level: &Level, blocks: &Blocks, players: &PlayerInfos) {
        let tags = BlockTags::new();
        let env = Env {
            level,
            blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let cx = TickContext {
            env: &env,
            teams: &Teams::default(),
            players,
            local: Local {
                name: "Developer",
                spectator: false,
                alive: true,
            },
            tick_rate: 20.0,
            runs_normally: true,
            game_time: 0,
        };
        let mut player = LocalPlayer::new();
        player.entity_id = PLAYER;
        player.position = [8.5, -60.0, 8.5];
        e.tick(&cx, &mut player, |_, _, _| {});
    }

    fn entities() -> Entities {
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        e
    }

    /// `ItemEntity.tick` in the air: gravity, the move, then the drag.
    #[test]
    fn a_dropped_item_falls_and_slows() {
        let (level, blocks) = world();
        let mut e = entities();
        add(&mut e, 5, ITEM, [8.5, -50.0, 8.5], [0.1, 0.0, 0.0]);
        tick(&mut e, &level, &blocks);
        let i = e.get(5).unwrap();
        assert_eq!(i.position, [8.5 + 0.1, -50.0 - 0.04, 8.5]);
        assert_eq!(i.delta, [0.1 * DRAG, -0.04 * DRAG, 0.0]);
        assert!(!i.on_ground);
        tick(&mut e, &level, &blocks);
        let i = e.get(5).unwrap();
        assert_eq!(i.delta[1], (-0.04 * DRAG - 0.04) * DRAG);
    }

    /// On the ground it slides by the block's friction, and what is left of its fall
    /// turns into half a bounce.
    #[test]
    fn an_item_lands_slides_and_bounces_a_little() {
        let (mut level, blocks) = world();
        for x in 0..16 {
            for z in 0..16 {
                level.set_block(x, -52, z, STONE);
            }
        }
        let mut e = entities();
        add(&mut e, 5, ITEM, [8.5, -50.99, 8.5], [0.2, 0.0, 0.0]);
        tick(&mut e, &level, &blocks);
        let i = e.get(5).unwrap();
        assert!(i.on_ground);
        assert_eq!(i.position[1], -51.0);
        // The ground's friction with the drag, as the floats they are.
        let ground = f64::from(0.98f32 * 0.6f32);
        assert_eq!(i.delta[0], 0.2 * ground);
        // It hit the ground, which took its fall: nothing is left to bounce.
        assert_eq!(i.delta[1], 0.0);
    }

    /// One that lies still moves only when its ticks and its id come to a fourth.
    #[test]
    fn an_item_at_rest_moves_every_fourth_tick() {
        let (mut level, blocks) = world();
        for x in 0..16 {
            for z in 0..16 {
                level.set_block(x, -52, z, STONE);
            }
        }
        let mut e = entities();
        add(&mut e, 5, ITEM, [8.5, -51.0, 8.5], [0.0; 3]);
        // The first tick lands it (its gravity meets the ground).
        tick(&mut e, &level, &blocks);
        assert!(e.get(5).unwrap().on_ground);
        let mut moved = Vec::new();
        for _ in 0..8 {
            let before = e.get(5).unwrap().delta[1];
            tick(&mut e, &level, &blocks);
            let i = e.get(5).unwrap();
            // A tick that moves ends with no fall left; one that rests keeps gravity's.
            moved.push((i.tick_count, i.delta[1] != before - 0.04));
        }
        for (ticks, did) in moved {
            assert_eq!(did, (ticks + 5) % 4 == 0, "tick {ticks}");
        }
    }

    /// `PrimedTnt.tick`: gravity, the move, the drag on every axis; on the ground it
    /// slows and bounces; when its fuse is out the client takes it out itself.
    #[test]
    fn primed_tnt_falls_lands_and_goes() {
        let (mut level, blocks) = world();
        for x in 0..16 {
            for z in 0..16 {
                level.set_block(x, -52, z, STONE);
            }
        }
        let mut e = entities();
        add(&mut e, 5, TNT, [8.5, -50.0, 8.5], [0.1, 0.2, 0.0]);
        tick(&mut e, &level, &blocks);
        let t = e.get(5).unwrap();
        assert_eq!(t.position, [8.5 + 0.1, -50.0 + (0.2 - 0.04), 8.5]);
        assert_eq!(t.delta, [0.1 * DRAG, (0.2 - 0.04) * DRAG, 0.0]);
        assert!(matches!(t.look, Some(Look::Tnt { fuse: 79, .. })));
        // Down onto the ground: seven tenths of its way along, half its fall back.
        let mut e = entities();
        add(&mut e, 6, TNT, [8.5, -50.99, 8.5], [0.1, 0.0, 0.0]);
        tick(&mut e, &level, &blocks);
        let t = e.get(6).unwrap();
        assert!(t.on_ground);
        assert_eq!(t.delta[0], 0.1 * DRAG * 0.7);
        // (What was left of its fall, half of it back up: none, the ground took it.)
        assert_eq!(t.delta[1], 0.0);
        assert_eq!(t.delta[2], 0.0);
        assert!(!t.removed);
        if let Some(Look::Tnt { fuse, .. }) = &mut e.get_mut(6).unwrap().look {
            *fuse = 1;
        }
        tick(&mut e, &level, &blocks);
        assert!(e.get(6).unwrap().removed);
    }

    /// On a block that bounces what falls, TNT gets four fifths of the bounce (it is not
    /// alive), measured against its own gravity; and then, being on the ground, half of
    /// that turned over: primed TNT does not bounce.
    #[test]
    fn primed_tnt_does_not_bounce_where_others_would() {
        let (mut level, blocks) = world();
        for x in 0..16 {
            for z in 0..16 {
                level.set_block(x, -52, z, SLIME);
            }
        }
        let mut e = entities();
        add(&mut e, 5, TNT, [8.5, -50.75, 8.5], [0.0, -0.5, 0.0]);
        tick(&mut e, &level, &blocks);
        let t = e.get(5).unwrap();
        assert!(t.on_ground);
        assert_eq!(t.position[1], -51.0);
        let fall = -0.5 - 0.04;
        let portion = (t.position[1] - -50.75) / fall;
        let bounced = (portion * 0.04 - fall) * f64::from(0.8f32);
        assert_eq!(t.delta[1], bounced * DRAG * -0.5);
        assert!(t.delta[1] < 0.0);
    }

    /// `FallingBlockEntity.tick`: gravity, the move, the drag; it lies where it lands
    /// until the server takes it away.
    #[test]
    fn a_falling_block_falls_and_stays_where_it_lands() {
        let (mut level, blocks) = world();
        for x in 0..16 {
            for z in 0..16 {
                level.set_block(x, -52, z, STONE);
            }
        }
        let mut e = entities();
        add(&mut e, 5, FALLING, [8.5, -50.0, 8.5], [0.0; 3]);
        tick(&mut e, &level, &blocks);
        let f = e.get(5).unwrap();
        assert_eq!(f.position, [8.5, -50.04, 8.5]);
        assert_eq!(f.delta, [0.0, -0.04 * DRAG, 0.0]);
        for _ in 0..30 {
            tick(&mut e, &level, &blocks);
        }
        let f = e.get(5).unwrap();
        assert_eq!(f.position[1], -51.0);
        assert!(f.on_ground && !f.removed);
    }

    /// `ExperienceOrb.tick`: skips tick 1, applies 0.03 gravity, and drifts toward a
    /// nearby living non-spectator player within 8 blocks.
    #[test]
    fn experience_orb_drifts_toward_nearby_player() {
        const ORB: i32 = 3;
        let (level, blocks) = world();
        let mut e = entities();
        // Local player is at [8.5, -60.0, 8.5] in `tick()`; place orb 4 blocks away along +X.
        add(&mut e, 7, ORB, [12.5, -59.0, 8.5], [0.0; 3]);
        // First tick skips movement (vanilla tickCount == 1 early return).
        tick(&mut e, &level, &blocks);
        let orb = e.get(7).unwrap();
        assert_eq!(orb.position, [12.5, -59.0, 8.5]);
        // Subsequent ticks accelerate toward the player (-X) and fall.
        for _ in 0..5 {
            tick(&mut e, &level, &blocks);
        }
        let orb = e.get(7).unwrap();
        assert!(
            orb.position[0] < 12.5,
            "orb should drift toward player at x=8.5, got {}",
            orb.position[0]
        );
        assert!(
            orb.delta[0] < 0.0,
            "orb velocity should point toward player"
        );

        // An orb beyond 8 blocks does not drift horizontally.
        let mut level = level;
        level.add_empty_chunk(1, 0);
        e.chunk_loaded(1, 0);
        add(&mut e, 8, ORB, [19.5, -59.0, 8.5], [0.0; 3]);
        for _ in 0..5 {
            tick(&mut e, &level, &blocks);
        }
        let far = e.get(8).unwrap();
        assert_eq!(far.position[0], 19.5, "far orb must not drift horizontally");
        assert!(far.position[1] < -59.0, "far orb still falls under gravity");
    }

    /// The other players as they are in each tick: one that came, moved, died, left or
    /// became a spectator counts from the next tick on, for every orb.
    #[test]
    fn orbs_follow_the_players_there_are_now() {
        const ORB: i32 = 3;
        const REMOTE_PLAYER: i32 = 5;
        let (level, blocks) = world();
        let mut e = entities();
        let mut players = PlayerInfos::default();
        let mut set_mode = |id: i32, game_mode: i32| {
            players.update(
                play::PLAYER_INFO_ADD,
                &[play::PlayerInfoEntry {
                    uuid: 1000 + id as u128,
                    name: Some(format!("player{id}")),
                    game_mode: Some(game_mode),
                    ..Default::default()
                }],
            );
            players.clone()
        };
        let come = |e: &mut Entities, players: &PlayerInfos, id: i32, position: [f64; 3]| {
            let p = play::AddEntity {
                entity_id: id,
                uuid: 1000 + id as u128,
                entity_type: REMOTE_PLAYER,
                position,
                movement: [0.0; 3],
                x_rot: 0,
                y_rot: 0,
                y_head_rot: 0,
                data: 0,
            };
            e.add(&p, &types(), players);
        };
        // Out of the local player's reach; two orbs beside each other.
        for id in [10, 11] {
            add(&mut e, id, ORB, [8.5, -20.0, 8.5], [0.0; 3]);
            e.get_mut(id).unwrap().no_gravity = true;
        }
        let follow = |e: &mut Entities, players: &PlayerInfos| {
            // They stay where they are: only whom they follow is looked at.
            for id in [10, 11] {
                e.get_mut(id).unwrap().set_pos([8.5, -20.0, 8.5]);
                e.get_mut(id).unwrap().delta = [0.0; 3];
            }
            tick_among(e, &level, &blocks, players);
            let [a, b] = [10, 11].map(|id| e.get(id).unwrap().body().orb_following);
            assert_eq!(a, b);
            a
        };
        // The first tick does nothing, and there is no one.
        let now = PlayerInfos::default();
        assert_eq!(follow(&mut e, &now), None);
        assert_eq!(follow(&mut e, &now), None);
        let [_, _, now] = [20, 21, 22].map(|id| set_mode(id, 0));
        come(&mut e, &now, 20, [4.5, -20.0, 8.5]);
        come(&mut e, &now, 21, [10.5, -20.0, 8.5]);
        assert_eq!(follow(&mut e, &now), Some(21));
        // Another comes nearer: the one followed is kept while it is in reach.
        come(&mut e, &now, 22, [8.5, -20.0, 9.5]);
        assert_eq!(follow(&mut e, &now), Some(21));
        e.get_mut(21).unwrap().health = 0.0;
        assert_eq!(follow(&mut e, &now), Some(22));
        let now = set_mode(22, play::SPECTATOR);
        assert_eq!(follow(&mut e, &now), Some(20));
        e.remove(20);
        assert_eq!(follow(&mut e, &now), None);
        // The same id again, in reach and out of it.
        come(&mut e, &now, 20, [8.5, -20.0, 4.5]);
        assert_eq!(follow(&mut e, &now), Some(20));
        e.get_mut(20).unwrap().set_pos([8.5, -40.0, 4.5]);
        assert_eq!(follow(&mut e, &now), None);
    }
}
