//! Fishing hooks as vanilla's client ticks them between the server's updates
//! (`FishingHook.tick` where `level.isClientSide()`, FishingHook.java:151-250): a hook
//! flies under 0.03 gravity and 0.92 drag (`FLYING`), is stopped by the block in its
//! way (`checkCollision` → `onHitBlock`), settles into water and bobs there
//! (`BOBBING`), or rides at four fifths of the height of what it hooked
//! (`HOOKED_IN_ENTITY`) until that is gone. The server's data says what it hooked and
//! when a fish bites (`onSyncedDataUpdated`: a bite pulls the bobber under, and while
//! one bites the bobber dips from tick to tick by the synchronised random, which both
//! sides seed alike); entity event 31 (the rod reeled in) pulls what it hooked toward
//! its owner where the client moves that (`handleEntityEvent` → `pullEntity`: the
//! local player, items, projectiles, a vehicle the player steers).
//!
//! The client discards a hook whose owner is no player it has, when it is added
//! (`recreateFromPacket`) and on each tick, and one that has lain on the ground for a
//! minute (`life`).
//!
//! The server's position updates are interpolated (`LinearInterpolationHandler`, three
//! steps, with the client's own moves added: the entity's `Follow::Linear(3)`).
//!
//! Not run: catching fish, the open-water test and leaving the owner when it stops
//! fishing (the server's); the splash it makes falling into water is the particle
//! engine's (`doWaterSplashEffect`), and what a hit entity or block does is nothing on
//! the client. The bobbing's jitter takes the entity's own random (`this.random`),
//! which vanilla's client never seeds: here a generator seeded with the hook's UUID.
//! The world border isn't a hit (`clipIncludingBorder`).

use ruthenium_javamath::mth;
use ruthenium_javamath::random::LegacyRandom;
use ruthenium_protocol::packets::play::DataValue;

use super::look::{Kind, Look};
use super::{Entities, Entity, TickContext};
use crate::player::{Env, LocalPlayer};
use crate::shape::Aabb;

/// `FishingHook.getDefaultGravity` (`GRAVITY`, 0.03 as a float).
const HOOK_GRAVITY: f64 = 0.029999999329447746;
/// `FishingHook.tick`'s inertia.
const HOOK_INERTIA: f64 = 0.92;
/// The ticks a hook may lie on the ground before the client discards it.
const HOOK_GROUND_LIFE: i32 = 1200;
/// Radians to degrees as `Projectile.updateRotation` turns them.
const DEGREES: f64 = 57.2957763671875;
/// `EntityEvent.FISHING_ROD_REEL_IN`: the rod was reeled in with something hooked.
pub(crate) const HOOK_EVENT_REEL_IN: u8 = 31;

/// `FishingHook.FishHookState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HookState {
    #[default]
    Flying,
    HookedInEntity,
    Bobbing,
}

/// What the client keeps of a fishing hook.
#[derive(Debug, Clone)]
pub(crate) struct Hook {
    /// `getPlayerOwner`: the player the add packet named (the local player's id or
    /// another player's), if the client had it.
    pub(crate) owner: Option<i32>,
    pub(crate) state: HookState,
    /// `hookedIn`: the entity `DATA_HOOKED_ENTITY` named, if the level had it then
    /// (`level.getEntity(id - 1)`).
    pub(crate) hooked_in: Option<i32>,
    /// `biting` (`DATA_BITING`).
    pub(crate) biting: bool,
    /// The ticks it has lain on the ground.
    life: i32,
    /// `Projectile.leftOwner`: it has been clear of its owner once.
    left_owner: bool,
    /// `syncronizedRandom`: seeded each tick with the UUID's low half and the game time.
    synced: LegacyRandom,
    /// The entity's own `random`.
    random: LegacyRandom,
}

impl Hook {
    pub(crate) fn new(uuid: u128) -> Hook {
        Hook {
            owner: None,
            state: HookState::Flying,
            hooked_in: None,
            biting: false,
            life: 0,
            left_owner: false,
            // (Vanilla's `RandomSource.create()`, until the first tick seeds it.)
            synced: LegacyRandom::new(uuid as i64),
            random: LegacyRandom::new((uuid >> 64) as i64),
        }
    }
}

/// Where a hook's tick goes after its state's part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The tick is over.
    Done,
    /// It moves; `collide`: it flies, so the block in its way is tested first.
    /// `water`: the fluid where it stands is water.
    Move { collide: bool, water: bool },
}

/// What a hooked entity is as the hook's tick asks.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hooked {
    /// It is there (`canInteractWithLevel`): the hook goes where it says.
    At([f64; 3]),
    /// Removed, dead or a spectator.
    Gone,
}

/// `Projectile.lerpRotation`: a fifth of the way to where it should point, the short
/// way round.
fn lerp_rotation(mut old: f32, to: f32) -> f32 {
    while to - old < -180.0 {
        old -= 360.0;
    }
    while to - old >= 180.0 {
        old += 360.0;
    }
    mth::lerp(0.2, old, to)
}

/// `Math.signum`.
fn signum(v: f64) -> f64 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        v
    }
}

/// `Vec3.normalize`.
fn normalize(v: [f64; 3]) -> [f64; 3] {
    let d = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if d < 9.999999747378752E-6 {
        [0.0; 3]
    } else {
        [v[0] / d, v[1] / d, v[2] / d]
    }
}

impl Entity {
    /// `FishingHook.tick` up to its state's part: the synchronised random seeded, the
    /// owner checked (`checkLeftOwner`, `baseTick`'s fluids), the time on the ground,
    /// then the state's own part.
    fn hook_begin(
        &mut self,
        env: &Env<'_>,
        game_time: i64,
        owner_here: bool,
        left: bool,
        hooked: Option<Hooked>,
    ) -> Next {
        let least = self.uuid as i64;
        let Some(h) = self.hook.as_deref_mut() else {
            return Next::Done;
        };
        h.synced.set_seed(least ^ game_time);
        // `Projectile.tick`: `checkLeftOwner`; then `Entity.tick` → `baseTick`.
        if !h.left_owner {
            h.left_owner = left;
        }
        self.base_tick(env);
        if !owner_here {
            self.removed = true;
            return Next::Done;
        }
        let on_ground = self.on_ground;
        let Some(h) = self.hook.as_deref_mut() else {
            return Next::Done;
        };
        if on_ground {
            h.life += 1;
            if h.life >= HOOK_GROUND_LIFE {
                self.removed = true;
                return Next::Done;
            }
        } else {
            h.life = 0;
        }
        let pos = self.position.map(mth::floor);
        let fluid = env.fluid(pos);
        let water = fluid.fluid.is_water();
        let liquid_height = if water {
            env.fluid_height(pos, fluid)
        } else {
            0.0
        };
        let in_water = liquid_height > 0.0;
        match h.state {
            HookState::Flying => {
                if h.hooked_in.is_some() {
                    self.delta = [0.0; 3];
                    h.state = HookState::HookedInEntity;
                    return Next::Done;
                }
                if in_water {
                    self.delta = [
                        self.delta[0] * 0.3,
                        self.delta[1] * 0.2,
                        self.delta[2] * 0.3,
                    ];
                    h.state = HookState::Bobbing;
                    return Next::Done;
                }
                Next::Move {
                    collide: true,
                    water,
                }
            }
            HookState::HookedInEntity => {
                if h.hooked_in.is_some() {
                    match hooked {
                        Some(Hooked::At(p)) => self.set_pos(p),
                        _ => {
                            // `setHookedEntity(null)`: its own data says so too.
                            h.hooked_in = None;
                            h.state = HookState::Flying;
                            if let Some(Look::FishingHook { hooked, .. }) = &mut self.look {
                                *hooked = None;
                            }
                        }
                    }
                }
                Next::Done
            }
            HookState::Bobbing => {
                let d = self.delta;
                let mut force =
                    self.position[1] + d[1] - f64::from(pos[1]) - f64::from(liquid_height);
                if force.abs() < 0.01 {
                    force += signum(force) * 0.1;
                }
                let jitter = f64::from(h.random.next_float());
                self.delta = [d[0] * 0.9, d[1] - force * jitter * 0.2, d[2] * 0.9];
                // (The open-water test and `outOfWaterTime` only matter to the catch.)
                if in_water && h.biting {
                    let a = f64::from(h.synced.next_float());
                    let b = f64::from(h.synced.next_float());
                    self.delta[1] += -0.1 * a * b;
                }
                Next::Move {
                    collide: false,
                    water,
                }
            }
        }
    }

    /// The rest of `FishingHook.tick`: gravity out of water, the move, the turn
    /// (`updateRotation`), a flying hook stopped by the ground or a wall, the drag.
    fn hook_end(&mut self, env: &Env<'_>, water: bool) {
        let Some(h) = self.hook.as_deref() else {
            return;
        };
        let (state, hooked) = (h.state, h.hooked_in.is_some());
        if !water && !self.on_ground && !hooked {
            self.delta[1] -= HOOK_GRAVITY;
        }
        self.loose_move(env, self.delta);
        self.apply_effects_from_blocks(env, true);
        let d = self.delta;
        let horizontal = (d[0] * d[0] + d[2] * d[2]).sqrt();
        let (y_old, x_old) = self.old_rot;
        let x_rot = lerp_rotation(x_old, (mth::atan2(d[1], horizontal) * DEGREES) as f32);
        let y_rot = lerp_rotation(y_old, (mth::atan2(d[0], d[2]) * DEGREES) as f32);
        self.set_x_rot(x_rot);
        self.set_y_rot(y_rot);
        if state == HookState::Flying
            && (self.on_ground || self.body.as_deref().is_some_and(|b| b.horizontal_collision))
        {
            self.delta = [0.0; 3];
        }
        self.delta = self.delta.map(|c| c * HOOK_INERTIA);
    }
}

impl Entities {
    /// `FishingHook.recreateFromPacket`: the owner the add packet's data names must be
    /// a player the level has (the local player too), or the hook is discarded.
    pub(super) fn hook_added(&mut self, id: i32, owner: i32) {
        let player = Some(owner) == self.local_id
            || self
                .entities
                .get(&owner)
                .is_some_and(|o| !o.removed && o.info.player);
        if let Some(e) = self.entities.get_mut(&id)
            && let Some(h) = e.hook.as_deref_mut()
        {
            if player {
                h.owner = Some(owner);
            } else {
                e.removed = true;
            }
        }
    }

    /// `FishingHook.onSyncedDataUpdated` for one packet's values: what it hooked
    /// (`level.getEntity(id - 1)` as the data comes), and a bite, which pulls the
    /// bobber down by the synchronised random (`-0.4 * nextFloat(0.6, 1)`).
    pub(super) fn hook_data(&mut self, id: i32, values: &[(u8, DataValue)]) {
        let Some(e) = self.entities.get(&id) else {
            return;
        };
        let Some(Kind::FishingHook {
            hooked: hooked_field,
            biting: biting_field,
        }) = e.info.look
        else {
            return;
        };
        if e.hook.is_none() {
            return;
        }
        for (field, v) in values {
            match v {
                DataValue::Int(n) if Some(*field) == hooked_field => {
                    let target = (*n > 0).then(|| n - 1).filter(|t| {
                        Some(*t) == self.local_id
                            || self.entities.get(t).is_some_and(|t| !t.removed)
                    });
                    if let Some(h) = self
                        .entities
                        .get_mut(&id)
                        .and_then(|e| e.hook.as_deref_mut())
                    {
                        h.hooked_in = target;
                    }
                }
                DataValue::Boolean(b) if Some(*field) == biting_field => {
                    let Some(e) = self.entities.get_mut(&id) else {
                        return;
                    };
                    let Some(h) = e.hook.as_deref_mut() else {
                        return;
                    };
                    h.biting = *b;
                    if *b {
                        // `Mth.nextFloat(random, 0.6F, 1.0F)`, in floats.
                        let f = h.synced.next_float() * (1.0f32 - 0.6f32) + 0.6f32;
                        e.delta[1] = f64::from(-0.4f32 * f);
                    }
                }
                _ => {}
            }
        }
    }

    /// One client tick of fishing hook `id` (`FishingHook.tick`, after `commonTick`).
    /// `env` has the entities' collision boxes; `cx.env` hasn't (the block in the way).
    pub(super) fn hook_tick(
        &mut self,
        id: i32,
        env: &Env<'_>,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) {
        let Some(e) = self.entities.get(&id) else {
            return;
        };
        let Some(h) = e.hook.as_deref() else {
            return;
        };
        // `getPlayerOwner`: still in the level.
        let owner_here = h.owner.is_some_and(|o| {
            if Some(o) == self.local_id {
                !player.removed
            } else {
                self.entities
                    .get(&o)
                    .is_some_and(|o| !o.removed && o.info.player)
            }
        });
        let hooked = h.hooked_in.map(|t| self.hook_target(t, cx, player));
        let left = self.hook_outside_owner_range(id, cx, player);
        let game_time = cx.game_time;
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let Next::Move { collide, water } = e.hook_begin(env, game_time, owner_here, left, hooked)
        else {
            return;
        };
        if collide
            && let Some(delta) = self.hook_block_hit(id, cx, player)
            && let Some(e) = self.entities.get_mut(&id)
        {
            e.delta = delta;
        }
        if let Some(e) = self.entities.get_mut(&id) {
            e.hook_end(env, water);
        }
    }

    /// Where a hooked entity puts its hook (`setPos(getX(), getY(0.8), getZ())`), if it
    /// can still be hooked (`!isRemoved() && canInteractWithLevel()`: alive, not a
    /// spectator).
    fn hook_target(&self, target: i32, cx: &TickContext<'_, '_>, player: &LocalPlayer) -> Hooked {
        if Some(target) == self.local_id {
            if player.removed || player.health <= 0.0 || player.spectator {
                return Hooked::Gone;
            }
            let p = player.position;
            return Hooked::At([
                p[0],
                p[1] + f64::from(player.dimensions().height) * 0.8,
                p[2],
            ]);
        }
        match self.entities.get(&target) {
            Some(t) if t.alive() && !t.is_spectator(cx.players) => Hooked::At([
                t.position[0],
                t.position[1] + f64::from(t.size.height) * 0.8,
                t.position[2],
            ]),
            _ => Hooked::Gone,
        }
    }

    /// `checkCollision` as the client feels it: `ProjectileUtil.getHitResultOnMoveVector`
    /// finds the block collision shape in the way, then any entity it may hook before
    /// that; only a block changes anything here (`onHitBlock`: the motion turned into
    /// the unit vector times `HitResult.distanceTo`, which is the squared distance).
    fn hook_block_hit(
        &self,
        id: i32,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) -> Option<[f64; 3]> {
        let e = self.entities.get(&id)?;
        let from = e.position;
        let delta = e.delta;
        let to = [from[0] + delta[0], from[1] + delta[1], from[2] + delta[2]];
        let block = crate::pick::clip_collider(cx.env, from, to);
        if block.miss || block.world_border {
            return None;
        }
        let search = e.bounding_box.expand_towards(delta).inflate([1.0; 3]);
        // `computeMargin`.
        let margin = f64::from(((e.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
        let met = self.hook_targets(id, &search, cx, player).iter().any(|b| {
            crate::pick::clip_box(&b.inflate([margin; 3]), from, block.location).is_some()
        });
        if met {
            return None;
        }
        let at = block.location;
        let distance = (at[0] - from[0]) * (at[0] - from[0])
            + (at[1] - from[1]) * (at[1] - from[1])
            + (at[2] - from[2]) * (at[2] - from[2]);
        Some(normalize(delta).map(|c| c * distance))
    }

    /// The boxes of what hook `id` may hit in `search` (`FishingHook.canHitEntity`):
    /// what a projectile may (alive and pickable, not riding with its owner until it
    /// has left it) and items.
    fn hook_targets(
        &self,
        id: i32,
        search: &Aabb,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) -> Vec<Aabb> {
        let Some(h) = self.entities.get(&id).and_then(|e| e.hook.as_deref()) else {
            return Vec::new();
        };
        let owner_root = h.owner.map(|o| self.root_vehicle(o));
        let left = h.left_owner;
        let allowed = |root: i32| owner_root.is_none() || left || owner_root != Some(root);
        let mut out = Vec::new();
        for t in self.in_box(search) {
            if t.id == id {
                continue;
            }
            let projectile = t.alive()
                && t.is_pickable(cx.players)
                && t.info.key != "minecraft:interaction"
                && allowed(self.root_vehicle(t.id));
            let item = t.alive() && t.info.loose == Some(crate::vehicle::Loose::Item);
            if projectile || item {
                out.push(t.bounding_box);
            }
        }
        if let Some(local) = self.local_id {
            let b = player.bounding_box();
            if b.intersects(search)
                && !player.removed
                && player.health > 0.0
                && !player.spectator
                && allowed(self.root_vehicle(local))
            {
                out.push(b);
            }
        }
        for part in self.dragon_parts() {
            if part.dragon != id && part.bounding_box.intersects(search) && allowed(part.id) {
                out.push(part.bounding_box);
            }
        }
        out
    }

    /// `isOutsideOwnerCollisionRange` for a hook: no pickable entity of its owner's
    /// vehicle stack meets its box grown along its motion and by 1.
    fn hook_outside_owner_range(
        &self,
        id: i32,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) -> bool {
        let Some(e) = self.entities.get(&id) else {
            return true;
        };
        let Some(owner) = e.hook.as_deref().and_then(|h| h.owner) else {
            return true;
        };
        let reach = e.bounding_box.expand_towards(e.delta).inflate([1.0; 3]);
        let mut stack = vec![self.root_vehicle(owner)];
        let mut i = 0;
        while i < stack.len() {
            let next = if Some(stack[i]) == self.local_id {
                self.local_passengers.clone()
            } else {
                self.entities
                    .get(&stack[i])
                    .map(|v| v.passengers.clone())
                    .unwrap_or_default()
            };
            stack.extend(next);
            i += 1;
        }
        !stack.into_iter().any(|m| {
            if Some(m) == self.local_id {
                !player.spectator && player.bounding_box().intersects(&reach)
            } else {
                self.entities.get(&m).is_some_and(|v| {
                    !v.removed
                        && v.is_pickable(cx.players)
                        && !v.is_spectator(cx.players)
                        && v.bounding_box.intersects(&reach)
                })
            }
        })
    }

    /// `FishingHook.handleEntityEvent`: when the rod is reeled in (31), what the hook
    /// holds is pulled a tenth of the way to its owner (`pullEntity`), if the client
    /// moves it (`canSimulateMovement`: the local player, what both sides move, a
    /// vehicle the local player steers).
    pub fn hook_entity_event(&mut self, id: i32, event: u8, player: &mut LocalPlayer) {
        if event != HOOK_EVENT_REEL_IN {
            return;
        }
        let Some(e) = self.entities.get(&id) else {
            return;
        };
        let Some(h) = e.hook.as_deref() else {
            return;
        };
        let (Some(target), Some(owner)) = (h.hooked_in, h.owner) else {
            return;
        };
        // `getOwner`: still in the level.
        let owner_at = if Some(owner) == self.local_id {
            (!player.removed).then_some(player.position)
        } else {
            self.entities
                .get(&owner)
                .filter(|o| !o.removed)
                .map(|o| o.position)
        };
        let Some(o) = owner_at else {
            return;
        };
        let p = e.position;
        let pull = [
            (o[0] - p[0]) * 0.1,
            (o[1] - p[1]) * 0.1,
            (o[2] - p[2]) * 0.1,
        ];
        if Some(target) == self.local_id {
            player.delta = [
                player.delta[0] + pull[0],
                player.delta[1] + pull[1],
                player.delta[2] + pull[2],
            ];
            return;
        }
        let steered = self.controlled_by_local(target);
        if let Some(t) = self.entities.get_mut(&target)
            && !t.removed
            && (t.info.loose.is_some() || t.info.projectile || steered)
        {
            t.delta = [
                t.delta[0] + pull[0],
                t.delta[1] + pull[1],
                t.delta[2] + pull[2],
            ];
        }
    }
}

#[cfg(test)]
#[path = "fishing_hook_golden.rs"]
mod golden;

#[cfg(test)]
mod tests {
    use ruthenium_prepare::exporters::{BlockPhysics, EntityTypeData, ShapeData, StatePhysics};
    use ruthenium_protocol::packets::play;

    use super::super::{EntityTypes, Local, PlayerInfos, Teams};
    use super::golden::{HOOK_CASES, HOOK_HASHES, HOOK_LAST, HOOK_TICKS};
    use super::*;
    use crate::blocks::{BlockTags, Blocks};
    use crate::item::Stack;
    use crate::world::Level;

    const PLAYER: i32 = 1;
    const HOOK: i32 = 40;
    const TARGET: i32 = 50;
    const ITEM_TYPE: i32 = 0;
    const HOOK_TYPE: i32 = 4;
    const ZOMBIE_TYPE: i32 = 5;
    const AIR: u32 = 0;
    const STONE: u32 = 1;
    const WATER: u32 = 2;
    const FLOWING: u32 = 3;
    /// The hook's data fields.
    const HOOKED_FIELD: u8 = 8;
    const BITING_FIELD: u8 = 9;

    fn data(id: u32, key: &str, classes: &[&str], size: (f32, f32)) -> EntityTypeData {
        EntityTypeData {
            id,
            key: key.into(),
            width: size.0,
            height: size.1,
            eye_height: size.1 * 0.85,
            fixed: false,
            update_interval: 5,
            classes: classes.iter().map(|c| (*c).to_owned()).collect(),
            fields: vec![
                ("FishingHook.DATA_HOOKED_ENTITY".to_owned(), HOOKED_FIELD, 1),
                ("FishingHook.DATA_BITING".to_owned(), BITING_FIELD, 8),
                ("LivingEntity.DATA_HEALTH_ID".to_owned(), 9, 3),
            ],
            baby: None,
            passenger_points: vec![[0.0, f64::from(size.1), 0.0]],
            vehicle_points: vec![[0.0; 3]],
            attributes: Vec::new(),
        }
    }

    fn types() -> EntityTypes {
        EntityTypes::new(&[
            data(0, "minecraft:item", &["ItemEntity", "Entity"], (0.25, 0.25)),
            data(
                4,
                "minecraft:fishing_bobber",
                &["FishingHook", "Projectile", "Entity"],
                (0.25, 0.25),
            ),
            data(
                5,
                "minecraft:zombie",
                &["Zombie", "Mob", "LivingEntity", "Entity"],
                (0.6, 1.95),
            ),
        ])
    }

    /// The golden's world: a pool of still water with a patch of flowing water on it,
    /// stone ground beside it with a step and a wall, all in the chunk at the origin.
    fn golden_block(x: i32, y: i32, z: i32) -> u32 {
        if !(0..16).contains(&x) || !(0..16).contains(&z) {
            AIR
        } else if (44..50).contains(&y) {
            STONE
        } else if (50..=62).contains(&y) {
            if x < 8 { WATER } else { STONE }
        } else if y == 63 && (2..5).contains(&x) && (2..5).contains(&z) {
            FLOWING
        } else if z == 13 && (63..67).contains(&y) && x >= 8 || y == 63 && x >= 12 && z < 4 {
            STONE
        } else {
            AIR
        }
    }

    fn world() -> (Level, Blocks) {
        let state = |shape: u32, fluid: u8| StatePhysics {
            shape,
            flags: 0,
            friction: 0.6,
            speed_factor: 1.0,
            jump_factor: 1.0,
            bounce: 0.0,
            fluid,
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
            states: vec![
                state(0, 0),
                state(1, 0),
                state(0, StatePhysics::FLUID_WATER | 8 << 4),
                state(0, StatePhysics::FLUID_FLOWING_WATER | 4 << 4),
            ],
        });
        let mut level = Level::new(-64, 384);
        for cx in -1..=1 {
            for cz in -1..=1 {
                level.add_empty_chunk(cx, cz);
            }
        }
        for x in 0..16 {
            for z in 0..16 {
                for y in 44..67 {
                    let b = golden_block(x, y, z);
                    if b != AIR {
                        level.set_block(x, y, z, b);
                    }
                }
            }
        }
        (level, blocks)
    }

    fn entities() -> Entities {
        let mut e = Entities::new(PLAYER, false);
        for cx in -1..=1 {
            for cz in -1..=1 {
                e.chunk_loaded(cx, cz);
            }
        }
        e
    }

    fn add(
        e: &mut Entities,
        id: i32,
        entity_type: i32,
        uuid: u128,
        at: [f64; 3],
        movement: [f64; 3],
        data: i32,
    ) {
        let p = play::AddEntity {
            entity_id: id,
            uuid,
            entity_type,
            position: at,
            movement,
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data,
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

    /// The local player: the hooks' owner, far from the world unless moved.
    fn owner() -> LocalPlayer {
        let mut player = LocalPlayer::new();
        player.entity_id = PLAYER;
        player.position = [1000.5, 100.0, 1000.5];
        player.health = 20.0;
        player
    }

    fn tick(
        e: &mut Entities,
        level: &Level,
        blocks: &Blocks,
        player: &mut LocalPlayer,
        game_time: i64,
    ) {
        let tags = BlockTags::new();
        let env = Env {
            level,
            blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let players = PlayerInfos::default();
        let cx = TickContext {
            env: &env,
            teams: &Teams::default(),
            players: &players,
            local: Local {
                name: "Developer",
                spectator: false,
                alive: true,
            },
            tick_rate: 20.0,
            runs_normally: true,
            game_time,
        };
        e.tick(&cx, player, |_, _, _| {});
    }

    fn hook(e: &Entities) -> &Hook {
        e.get(HOOK).unwrap().hook.as_deref().unwrap()
    }

    /// The golden's generator (`FishingHookGolden`).
    struct Gen(i64);

    impl Gen {
        fn next(&mut self) -> i32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 as u64) >> 33) as i32
        }

        fn below(&mut self, n: i32) -> i32 {
            self.next() % n
        }

        fn long(&mut self) -> i64 {
            let high = i64::from(self.next()) << 32;
            high ^ (i64::from(self.next()) & 0xffff_ffff)
        }
    }

    /// FNV-1a over a word's bytes, as the golden mixes them.
    fn mix(hash: &mut u64, word: u64) {
        for k in 0..8 {
            *hash ^= (word >> (k * 8)) & 0xFF;
            *hash = hash.wrapping_mul(0x100000001b3);
        }
    }

    /// One case of the golden: its last position, motion and state, and its hash;
    /// `print`: every tick on stderr (`HOOK_CASE=<case>`, as the tool prints a case).
    fn golden_case(
        g: &mut Gen,
        level: &Level,
        blocks: &Blocks,
        print: bool,
    ) -> ([f64; 6], u8, u64) {
        let kind = g.below(4);
        let mut x0 = 0.5 + f64::from(g.below(1500)) / 100.0;
        let z0 = 0.5 + f64::from(g.below(1200)) / 100.0;
        let y_fly = 63.2 + f64::from(g.below(400)) / 100.0;
        let y_water = 62.3 + f64::from(g.below(80)) / 100.0;
        let mut dx = f64::from(g.below(1201) - 600) / 1000.0;
        let mut dy = f64::from(g.below(901) - 400) / 1000.0;
        let mut dz = f64::from(g.below(1201) - 600) / 1000.0;
        let time0 = i64::from(g.below(1000000));
        let lsb = g.long();
        let msb = g.long();
        let hook_at = 1 + g.below(30);
        let removes = g.below(2) == 0;
        let remove_at = hook_at + 5 + g.below(30);
        let bite_on = 5 + g.below(40);
        let bite_off = bite_on + 3 + g.below(25);
        let y0 = if kind == 3 { y_water } else { y_fly };
        if kind == 3 {
            x0 = 0.5 + (x0 - 0.5) / 2.0;
            dx *= 0.1;
            dy *= 0.1;
            dz *= 0.1;
        }
        let uuid = u128::from(msb as u64) << 64 | u128::from(lsb as u64);
        let mut e = entities();
        let mut player = owner();
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            uuid,
            [x0, y0, z0],
            [dx, dy, dz],
            PLAYER,
        );
        let types = types();
        let mut hash = 0xcbf29ce484222325u64;
        let mut target = false;
        for t in 0..HOOK_TICKS as i32 {
            if kind == 1 && t == hook_at {
                add(&mut e, TARGET, ITEM_TYPE, 7, [0.0; 3], [0.0; 3], 0);
                e.set_data(
                    HOOK,
                    &[(HOOKED_FIELD, play::DataValue::Int(TARGET + 1))],
                    &types,
                );
                target = true;
            }
            if target {
                let p = [
                    x0 + 0.3 + 0.02 * f64::from(t),
                    64.0 + 0.01 * f64::from(t),
                    z0 - 0.2,
                ];
                e.get_mut(TARGET).unwrap().set_pos(p);
            }
            if kind == 1 && removes && t == remove_at && target {
                e.remove(TARGET);
                target = false;
            }
            if (kind == 2 || kind == 3) && t == bite_on {
                e.set_data(
                    HOOK,
                    &[(BITING_FIELD, play::DataValue::Boolean(true))],
                    &types,
                );
            }
            if (kind == 2 || kind == 3) && t == bite_off {
                e.set_data(
                    HOOK,
                    &[(BITING_FIELD, play::DataValue::Boolean(false))],
                    &types,
                );
            }
            tick(&mut e, level, blocks, &mut player, time0 + i64::from(t));
            let h = e.get(HOOK).unwrap();
            if print {
                eprintln!(
                    "tick {t} state {} pos {:?} delta {:?} rot {} {} ground {}",
                    hook(&e).state as u8,
                    h.position,
                    h.delta,
                    h.y_rot,
                    h.x_rot,
                    h.on_ground
                );
            }
            let state = if h.removed { 3 } else { hook(&e).state as u64 };
            for v in h.position.into_iter().chain(h.delta) {
                mix(&mut hash, v.to_bits());
            }
            mix(&mut hash, i64::from(h.y_rot.to_bits() as i32) as u64);
            mix(&mut hash, i64::from(h.x_rot.to_bits() as i32) as u64);
            mix(&mut hash, state);
        }
        let h = e.get(HOOK).unwrap();
        let state = if h.removed { 3 } else { hook(&e).state as u8 };
        let p = h.position;
        let d = h.delta;
        ([p[0], p[1], p[2], d[0], d[1], d[2]], state, hash)
    }

    /// `FishingHook.tick` on the client against the game's own, run headless over
    /// made-up casts (`FishingHookGolden`): flights into water, onto the ground and
    /// into a wall, bobbing in still and flowing water, an item hooked and lost, bites.
    #[test]
    fn hooks_move_as_the_games_own_client_moves_them() {
        let (level, blocks) = world();
        let mut g = Gen(0x46697368486f6f6b);
        let mut wrong = Vec::new();
        let print = std::env::var("HOOK_CASE")
            .ok()
            .and_then(|c| c.parse::<usize>().ok());
        assert_eq!(HOOK_HASHES.len(), HOOK_CASES);
        for (case, want_hash) in HOOK_HASHES.iter().enumerate() {
            let (last, state, hash) = golden_case(&mut g, &level, &blocks, print == Some(case));
            if let Some((want, want_state)) = HOOK_LAST.get(case)
                && (last != *want || state != *want_state)
            {
                panic!(
                    "case {case}: {last:?} in state {state}, want {want:?} in state {want_state}"
                );
            }
            if hash != *want_hash {
                wrong.push(case);
            }
        }
        assert!(wrong.is_empty(), "cases whose ticks differ: {wrong:?}");
    }

    fn fresh() -> (Level, Blocks, Entities, LocalPlayer) {
        let (level, blocks) = world();
        (level, blocks, entities(), owner())
    }

    /// `recreateFromPacket`: a hook whose owner is no player the level has goes at
    /// once; one the local player cast stays.
    #[test]
    fn a_hook_needs_a_player_for_an_owner() {
        let (_, _, mut e, _) = fresh();
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            1,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            PLAYER,
        );
        assert_eq!(hook(&e).owner, Some(PLAYER));
        assert!(!e.get(HOOK).unwrap().removed);
        add(
            &mut e,
            TARGET,
            ZOMBIE_TYPE,
            2,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            0,
        );
        add(
            &mut e,
            HOOK + 1,
            HOOK_TYPE,
            3,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            TARGET,
        );
        assert!(e.get(HOOK + 1).unwrap().removed, "a zombie owns no hook");
        add(
            &mut e,
            HOOK + 2,
            HOOK_TYPE,
            4,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            77,
        );
        assert!(
            e.get(HOOK + 2).unwrap().removed,
            "nor does an unknown entity"
        );
    }

    /// Each tick: a hook whose owner left the level is discarded, and one that has lain
    /// on the ground for 1200 ticks.
    #[test]
    fn a_hook_goes_with_its_owner_and_after_a_minute_on_the_ground() {
        let (level, blocks, mut e, mut player) = fresh();
        // It lands on its first tick, and counts from its second.
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            1,
            [10.5, 63.0, 6.5],
            [0.0; 3],
            PLAYER,
        );
        for t in 0..1200 {
            tick(&mut e, &level, &blocks, &mut player, t);
        }
        assert!(e.get(HOOK).unwrap().on_ground);
        assert!(
            !e.get(HOOK).unwrap().removed,
            "on the ground for 1199 ticks"
        );
        tick(&mut e, &level, &blocks, &mut player, 1200);
        assert!(e.get(HOOK).unwrap().removed, "on the ground for 1200 ticks");

        let (level, blocks, mut e, mut player) = fresh();
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            1,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            PLAYER,
        );
        tick(&mut e, &level, &blocks, &mut player, 0);
        assert!(!e.get(HOOK).unwrap().removed);
        player.removed = true;
        tick(&mut e, &level, &blocks, &mut player, 1);
        assert!(e.get(HOOK).unwrap().removed, "its owner is gone");
    }

    /// `onSyncedDataUpdated`: what the data names is hooked if the level has it; a
    /// bite pulls the bobber down by the random seeded on its last tick.
    #[test]
    fn the_data_hooks_and_bites() {
        let (level, blocks, mut e, mut player) = fresh();
        let types = types();
        let uuid = 0x0123_4567_89ab_cdef_fedc_ba98_7654_3210u128;
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            uuid,
            [4.5, 62.8, 6.5],
            [0.0; 3],
            PLAYER,
        );
        tick(&mut e, &level, &blocks, &mut player, 5000);
        assert_eq!(hook(&e).state, HookState::Bobbing);
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(TARGET + 1))],
            &types,
        );
        assert_eq!(hook(&e).hooked_in, None, "nothing with that id yet");
        e.set_data(
            HOOK,
            &[(BITING_FIELD, play::DataValue::Boolean(true))],
            &types,
        );
        let mut r = LegacyRandom::new(uuid as i64 ^ 5000);
        let want = f64::from(-0.4f32 * (r.next_float() * 0.4 + 0.6));
        assert!(hook(&e).biting);
        assert_eq!(e.get(HOOK).unwrap().delta[1], want);
        e.set_data(
            HOOK,
            &[(BITING_FIELD, play::DataValue::Boolean(false))],
            &types,
        );
        assert!(!hook(&e).biting);
        assert_eq!(e.get(HOOK).unwrap().delta[1], want, "no lift when it stops");
        add(
            &mut e,
            TARGET,
            ZOMBIE_TYPE,
            2,
            [5.5, 63.0, 6.5],
            [0.0; 3],
            0,
        );
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(TARGET + 1))],
            &types,
        );
        assert_eq!(hook(&e).hooked_in, Some(TARGET));
        e.set_data(HOOK, &[(HOOKED_FIELD, play::DataValue::Int(0))], &types);
        assert_eq!(hook(&e).hooked_in, None);
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(PLAYER + 1))],
            &types,
        );
        assert_eq!(
            hook(&e).hooked_in,
            Some(PLAYER),
            "the local player can be hooked"
        );
    }

    /// A flying hook that hooks something stops, then rides at 0.8 of its height; when
    /// that goes, it flies again (and its data says it hooked nothing).
    #[test]
    fn a_hooked_entity_carries_the_hook_until_it_goes() {
        let (level, blocks, mut e, mut player) = fresh();
        let types = types();
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            1,
            [10.5, 70.0, 6.5],
            [0.2, 0.0, 0.0],
            PLAYER,
        );
        add(
            &mut e,
            TARGET,
            ZOMBIE_TYPE,
            2,
            [11.5, 64.0, 6.5],
            [0.0; 3],
            0,
        );
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(TARGET + 1))],
            &types,
        );
        tick(&mut e, &level, &blocks, &mut player, 0);
        let h = e.get(HOOK).unwrap();
        assert_eq!(hook(&e).state, HookState::HookedInEntity);
        assert_eq!(
            (h.position, h.delta),
            ([10.5, 70.0, 6.5], [0.0; 3]),
            "it stops first"
        );
        tick(&mut e, &level, &blocks, &mut player, 1);
        let want = 64.0 + f64::from(1.95f32) * 0.8;
        assert_eq!(e.get(HOOK).unwrap().position, [11.5, want, 6.5]);
        e.remove(TARGET);
        tick(&mut e, &level, &blocks, &mut player, 2);
        assert_eq!(hook(&e).state, HookState::Flying);
        assert_eq!(hook(&e).hooked_in, None);
        assert!(matches!(
            e.get(HOOK).unwrap().look,
            Some(Look::FishingHook { hooked: None, .. })
        ));
        // The local player as the hooked one.
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(PLAYER + 1))],
            &types,
        );
        player.position = [3.5, 64.0, 3.5];
        tick(&mut e, &level, &blocks, &mut player, 3);
        tick(&mut e, &level, &blocks, &mut player, 4);
        let height = f64::from(player.dimensions().height);
        assert_eq!(
            e.get(HOOK).unwrap().position,
            [3.5, 64.0 + height * 0.8, 3.5]
        );
    }

    /// `checkCollision`: a block in the way turns the motion into its direction times
    /// the squared distance to it, unless an entity the hook may hit comes first (an
    /// item here); its owner isn't one until the hook has left it.
    #[test]
    fn the_block_in_the_way_unless_something_comes_first() {
        // From above the owner's head towards the wall at z = 13, over the owner.
        let from = [10.5, 64.9, 12.4];
        let motion = [0.0, -0.2, 0.7];
        let to_wall = [0.0, (13.0 - 12.4) / 0.7 * -0.2, 0.6];
        let squared = to_wall[1] * to_wall[1] + to_wall[2] * to_wall[2];
        let (level, blocks, mut e, mut player) = fresh();
        player.position = [10.5, 63.0, 12.6];
        add(&mut e, HOOK, HOOK_TYPE, 1, from, motion, PLAYER);
        tick(&mut e, &level, &blocks, &mut player, 0);
        let h = e.get(HOOK).unwrap();
        let length = (0.2f64 * 0.2 + 0.7 * 0.7).sqrt();
        let want = [0.0, -0.2 / length * squared, 0.7 / length * squared];
        assert!(!hook(&e).left_owner, "still about its owner");
        let at = [from[0], from[1] + want[1] - HOOK_GRAVITY, from[2] + want[2]];
        assert!(
            (0..3).all(|i| (h.position[i] - at[i]).abs() < 1e-12),
            "{:?}, want {at:?}",
            h.position
        );

        // An item between it and the wall: the hook flies on into the wall.
        let (level, blocks, mut e, mut player) = fresh();
        add(&mut e, HOOK, HOOK_TYPE, 1, from, motion, PLAYER);
        add(
            &mut e,
            TARGET,
            ITEM_TYPE,
            2,
            [10.5, 64.6, 12.75],
            [0.0; 3],
            0,
        );
        tick(&mut e, &level, &blocks, &mut player, 0);
        let h = e.get(HOOK).unwrap();
        assert!(hook(&e).left_owner);
        assert_eq!(h.delta, [0.0; 3], "stopped by the wall");
        assert_eq!(h.position[2], 13.0 - 0.125);
    }

    /// Entity event 31 pulls what the hook holds a tenth of the way to its owner, if
    /// the client moves it: an item, the local player; not a zombie.
    #[test]
    fn reeling_in_pulls_what_the_client_moves() {
        let (_, _, mut e, mut player) = fresh();
        let types = types();
        player.position = [2.5, 64.0, 2.5];
        add(
            &mut e,
            HOOK,
            HOOK_TYPE,
            1,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            PLAYER,
        );
        add(&mut e, TARGET, ITEM_TYPE, 2, [10.5, 70.0, 6.5], [0.0; 3], 0);
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(TARGET + 1))],
            &types,
        );
        e.hook_entity_event(HOOK, HOOK_EVENT_REEL_IN, &mut player);
        assert_eq!(
            e.get(TARGET).unwrap().delta,
            [-0.8, -0.6000000000000001, -0.4]
        );
        e.hook_entity_event(HOOK, 30, &mut player);
        assert_eq!(
            e.get(TARGET).unwrap().delta,
            [-0.8, -0.6000000000000001, -0.4]
        );

        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(PLAYER + 1))],
            &types,
        );
        e.hook_entity_event(HOOK, HOOK_EVENT_REEL_IN, &mut player);
        assert_eq!(player.delta, [-0.8, -0.6000000000000001, -0.4]);

        add(
            &mut e,
            TARGET + 1,
            ZOMBIE_TYPE,
            3,
            [10.5, 70.0, 6.5],
            [0.0; 3],
            0,
        );
        e.set_data(
            HOOK,
            &[(HOOKED_FIELD, play::DataValue::Int(TARGET + 2))],
            &types,
        );
        e.hook_entity_event(HOOK, HOOK_EVENT_REEL_IN, &mut player);
        assert_eq!(
            e.get(TARGET + 1).unwrap().delta,
            [0.0; 3],
            "the server moves a zombie"
        );
    }
}
