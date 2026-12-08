//! Projectiles as vanilla's client moves them between the server's updates: thrown
//! items (`ThrowableProjectile`: ender pearls, snowballs, eggs, potions, experience
//! bottles) and `AbstractHurtingProjectile`s (wind charges, fireballs, wither skulls).
//! The client ticks them itself, as it ticks every entity: their motion, what they hit
//! on the way (they stop where they hit; what a hit does is the server's), and the fluid
//! they are in. Wind charges and fireballs can be picked by the crosshair, so where the
//! client has them decides what a click is on.
//!
//! The server's updates set the position (projectiles have no interpolation) and the
//! motion (`lerpMotion`); the client goes on from there.
//!
//! Arrows and tridents (`AbstractArrow.tick`) fly the same way: they turn the way they
//! go, stick in the block they strike and shake there; what they do to an entity they
//! meet is the server's, but for the little the client shows of it (one that strikes
//! another player is gone; from anything else it falls back).
//!
//! Not run: an arrow's flight through several entities it pierces, the random part of
//! the turn it takes as it falls back from one, fishing hooks, llama spit, shulker
//! bullets and firework rockets (which keep the server's position between updates);
//! thrown things' rotations aren't kept up; the world border isn't a hit
//! (`clipIncludingBorder`); bubble columns on the first tick and the blocks' own
//! effects (`applyEffectsFromBlocks`) do nothing.

use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;

use super::{Entities, TickContext, add, length_sqr};
use crate::fluid::FluidInteraction;
use crate::player::LocalPlayer;
use crate::shape::Aabb;

/// How a projectile type flies on the client.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Flight {
    /// `ThrowableProjectile.tick`: gravity, then the drag (0.99; 0.8 in water).
    Throwable { gravity: f64 },
    /// `AbstractHurtingProjectile.tick`: the acceleration along the motion, then the
    /// inertia (in water, the liquid's). A wither skull's inertia is 0.73 while it is
    /// dangerous.
    Hurting {
        inertia: f32,
        liquid_inertia: f32,
        acceleration: f64,
        wither_skull: bool,
    },
    /// `AbstractArrow.tick`: how much of its motion water leaves it (`getWaterInertia`),
    /// and whether it is a trident, which is not used up by what it strikes.
    Arrow { water_inertia: f32, trident: bool },
}

impl Flight {
    /// A type's flight, by its class chain (`getDefaultGravity`, `getInertia`,
    /// `getLiquidInertia` and the client's `accelerationPower`, which the server
    /// doesn't send: 0.1, 0 for wind charges).
    pub(crate) fn of(d: &EntityTypeData) -> Option<Flight> {
        if d.is("AbstractArrow") {
            let trident = d.is("ThrownTrident");
            Some(Flight::Arrow {
                water_inertia: if trident { 0.99 } else { 0.6 },
                trident,
            })
        } else if d.is("ThrowableProjectile") {
            let gravity = if d.is("ThrownExperienceBottle") {
                0.07
            } else if d.is("AbstractThrownPotion") {
                0.05
            } else {
                0.03
            };
            Some(Flight::Throwable { gravity })
        } else if d.is("AbstractWindCharge") {
            Some(Flight::Hurting {
                inertia: 1.0,
                liquid_inertia: 1.0,
                acceleration: 0.0,
                wither_skull: false,
            })
        } else if d.is("AbstractHurtingProjectile") {
            Some(Flight::Hurting {
                inertia: 0.95,
                liquid_inertia: 0.8,
                acceleration: 0.1,
                wither_skull: d.is("WitherSkull"),
            })
        } else {
            None
        }
    }
}

/// What the client keeps of a flying projectile.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectileState {
    /// `getOwner`: the entity the add packet named, if the client had it.
    pub(crate) owner: Option<i32>,
    /// `leftOwner`: it has been clear of its owner once (the client starts without).
    left_owner: bool,
    /// `wasTouchingWater`, from the last tick's fluids.
    in_water: bool,
    fluids: FluidInteraction,
    /// A wither skull's `DATA_DANGEROUS`.
    pub(crate) dangerous: bool,
    /// An arrow's `isNoPhysics` (a trident coming back to its thrower): it goes
    /// through everything.
    pub(crate) no_physics: bool,
    /// How its last tick began, for what that tick threw off (bubbles, an arrow's
    /// crits).
    pub(crate) start: TickStart,
}

/// Where a projectile's tick began: its place, its motion, whether it was in water
/// (`isInWater` before the tick's fluids) and stuck in the ground.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct TickStart {
    pub(crate) position: [f64; 3],
    pub(crate) delta: [f64; 3],
    pub(crate) in_water: bool,
    pub(crate) in_ground: bool,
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

/// Radians to degrees as the game's projectiles turn them.
const DEGREES: f64 = 57.2957763671875;
/// `AbstractArrow.getDefaultGravity` and its `getAirDrag`.
const ARROW_GRAVITY: f64 = 0.05;
const ARROW_DRAG: f32 = 0.99;
/// The ticks an arrow shakes for once it has struck (`shakeTime`).
pub(crate) const SHAKE_TICKS: i32 = 7;

/// `Vec3.normalize`.
fn normalize(v: [f64; 3]) -> [f64; 3] {
    let d = length_sqr(v).sqrt();
    if d < 9.999999747378752E-6 {
        [0.0; 3]
    } else {
        [v[0] / d, v[1] / d, v[2] / d]
    }
}

fn scale(v: [f64; 3], s: f64) -> [f64; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn distance_sqr(a: [f64; 3], b: [f64; 3]) -> f64 {
    length_sqr([a[0] - b[0], a[1] - b[1], a[2] - b[2]])
}

impl Entities {
    /// One client tick of projectile `id` (after `commonTick`).
    pub(super) fn projectile_tick(
        &mut self,
        id: i32,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) {
        let Some(e) = self.entities.get(&id) else {
            return;
        };
        let (Some(flight), Some(st)) = (e.info.flight, e.projectile.as_deref()) else {
            return;
        };
        let start = TickStart {
            position: e.position,
            delta: e.delta,
            in_water: st.in_water,
            in_ground: e.in_ground,
        };
        let mut delta = e.delta;
        if let Some(st) = self
            .entities
            .get_mut(&id)
            .and_then(|e| e.projectile.as_deref_mut())
        {
            st.start = start;
        }
        let Some(e) = self.entities.get(&id) else {
            return;
        };
        let Some(st) = e.projectile.as_deref() else {
            return;
        };
        match flight {
            Flight::Arrow {
                water_inertia,
                trident,
            } => {
                self.arrow_tick(id, water_inertia, trident, cx, player);
                return;
            }
            Flight::Throwable { gravity } => {
                // `applyGravity`, then `applyInertia`.
                if !e.no_gravity {
                    delta = add(delta, [0.0, -gravity, 0.0]);
                }
                let inertia: f32 = if st.in_water { 0.8 } else { 0.99 };
                delta = scale(delta, f64::from(inertia));
            }
            Flight::Hurting {
                inertia,
                liquid_inertia,
                acceleration,
                wither_skull,
            } => {
                let inertia = if st.in_water {
                    liquid_inertia
                } else if wither_skull && st.dangerous {
                    0.73
                } else {
                    inertia
                };
                let pushed = add(delta, scale(normalize(delta), acceleration));
                delta = scale(pushed, f64::from(inertia));
            }
        }
        // `ProjectileUtil.getHitResultOnMoveVector`: the blocks' collision shapes along
        // the move, then the entities it would meet before that.
        let from = e.position;
        let block = crate::pick::clip_collider(cx.env, from, add(from, delta));
        let to = if block.miss {
            add(from, delta)
        } else {
            block.location
        };
        let search = e.bounding_box.expand_towards(delta).inflate([1.0; 3]);
        // `computeMargin`.
        let margin = f64::from(((e.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
        let mut nearest = f64::MAX;
        let mut hit = None;
        for target in self.projectile_targets(id, &search, cx, player) {
            let b = target.inflate([margin; 3]);
            if let Some(at) = crate::pick::clip_box(&b, from, to) {
                let d = distance_sqr(from, at);
                if d < nearest {
                    nearest = d;
                    hit = Some(at);
                }
            }
        }
        let new_position = match hit {
            Some(at) => at,
            None if !block.miss => block.location,
            None => add(from, delta),
        };
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        e.delta = delta;
        e.set_pos(new_position);
        // `Projectile.tick`: `checkLeftOwner` where it now is; then `baseTick`'s fluids,
        // whose current pushes it (`isPushedByFluid`).
        let left = self.outside_owner_range(id, player, cx);
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let eye = (
            mth::floor(e.position[0]),
            e.position[1] + f64::from(e.info.eye_height),
            mth::floor(e.position[2]),
        );
        let b = e.bounding_box;
        let fast_lava = cx.env.level.fast_lava();
        let Some(st) = e.projectile.as_deref_mut() else {
            return;
        };
        if !st.left_owner {
            st.left_owner = left;
        }
        st.fluids.update(cx.env, &b, eye, false);
        st.in_water = st.fluids.is_in(true);
        if st.in_water {
            st.fluids.apply_current(true, &mut e.delta, 0.014);
        }
        if st.fluids.is_in(false) {
            let scale = if fast_lava {
                0.007
            } else {
                0.0023333333333333335
            };
            st.fluids.apply_current(false, &mut e.delta, scale);
        }
        self.moved(id);
    }

    /// One client tick of an arrow or a trident (`AbstractArrow.tick`, after
    /// `commonTick`).
    fn arrow_tick(
        &mut self,
        id: i32,
        water_inertia: f32,
        trident: bool,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) {
        let Some(e) = self.entities.get(&id) else {
            return;
        };
        let Some(st) = e.projectile.as_deref() else {
            return;
        };
        let physics = !st.no_physics;
        let in_water = st.in_water;
        let movement = e.delta;
        let from = e.position;
        let mut delta = movement;
        let mut in_ground = e.in_ground;
        // One that is inside a block's collision shape sticks there.
        if physics {
            let pos = from.map(mth::floor);
            let state = cx.env.state(pos);
            if !cx.env.blocks.is_air(state)
                && let Some(placed) = cx.env.blocks.collision(state, pos)
            {
                let offset = placed.offset.unwrap_or([0.0; 3]);
                let inside = placed.shape.aabbs().iter().any(|b| {
                    (0..3).all(|a| {
                        let at = f64::from(pos[a]);
                        from[a] >= b.min[a] + offset[a] + at && from[a] < b.max[a] + offset[a] + at
                    })
                });
                if inside {
                    delta = [0.0; 3];
                    in_ground = true;
                }
            }
        }
        if in_ground && physics {
            if let Some(e) = self.entities.get_mut(&id) {
                e.delta = delta;
                e.in_ground = true;
            }
            return;
        }
        if in_water {
            delta = scale(delta, f64::from(water_inertia));
        }
        // It turns towards the way it goes (one that goes through everything, the way
        // it came).
        let y_target = if physics {
            mth::atan2(movement[0], movement[2])
        } else {
            mth::atan2(-movement[0], -movement[2])
        };
        let horizontal = (movement[0] * movement[0] + movement[2] * movement[2]).sqrt();
        let x_target = mth::atan2(movement[1], horizontal);
        let x_rot = lerp_rotation(e.x_rot, (x_target * DEGREES) as f32);
        let y_rot = lerp_rotation(e.y_rot, (y_target * DEGREES) as f32);
        let mut new_position = add(from, movement);
        let mut struck = false;
        let mut gone = false;
        let mut turned = 0.0;
        if physics {
            let block = crate::pick::clip_collider(cx.env, from, add(from, movement));
            let to = block.location;
            let search = e.bounding_box.expand_towards(delta).inflate([1.0; 3]);
            let margin = f64::from(((e.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
            // The one that stands nearest of those in its way.
            let mut nearest = f64::MAX;
            let mut hit = None;
            for (target, stands, other_player) in
                self.projectile_targets_met(id, &search, cx, player)
            {
                let b = target.inflate([margin; 3]);
                if let Some(at) = crate::pick::clip_box(&b, from, to) {
                    let d = distance_sqr(from, stands);
                    if d < nearest {
                        nearest = d;
                        hit = Some((at, other_player));
                    }
                }
            }
            match hit {
                Some((at, other_player)) => {
                    new_position = at;
                    if other_player && !trident {
                        // It hurt (as far as the client can tell), and is used up.
                        gone = true;
                    } else {
                        // `ProjectileDeflection.REVERSE`, then what is left of it.
                        let back = scale(delta, -0.5);
                        delta = if trident {
                            [back[0] * 0.02, back[1] * 0.2, back[2] * 0.02]
                        } else {
                            scale(back, 0.2)
                        };
                        turned = 180.0;
                    }
                }
                None if !block.miss => {
                    // `onHitBlock`: a little back out of the block, and stuck.
                    let back = 0.05000000074505806;
                    new_position = [
                        to[0] - signum(delta[0]) * back,
                        to[1] - signum(delta[1]) * back,
                        to[2] - signum(delta[2]) * back,
                    ];
                    delta = [0.0; 3];
                    in_ground = true;
                    struck = true;
                }
                None => new_position = to,
            }
        }
        if !in_water {
            delta = scale(delta, f64::from(ARROW_DRAG));
        }
        let no_gravity = e.no_gravity;
        if physics && !in_ground && !no_gravity {
            delta[1] -= ARROW_GRAVITY;
        }
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        e.delta = delta;
        e.in_ground = in_ground;
        e.set_x_rot(x_rot);
        e.set_y_rot(y_rot + turned);
        if turned != 0.0 {
            e.old_rot.0 += turned;
        }
        e.set_pos(new_position);
        if gone {
            e.removed = true;
        }
        if struck && let Some(super::look::Look::Arrow { shake, .. }) = &mut e.look {
            *shake = SHAKE_TICKS;
        }
        // `Projectile.tick`: `checkLeftOwner`; then `baseTick`'s fluids, whose current
        // pushes one that flies (`isPushedByFluid`).
        let left = self.outside_owner_range(id, player, cx);
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let eye = (
            mth::floor(e.position[0]),
            e.position[1] + f64::from(e.info.eye_height),
            mth::floor(e.position[2]),
        );
        let b = e.bounding_box;
        let fast_lava = cx.env.level.fast_lava();
        let Some(st) = e.projectile.as_deref_mut() else {
            return;
        };
        if !st.left_owner {
            st.left_owner = left;
        }
        st.fluids.update(cx.env, &b, eye, in_ground);
        st.in_water = st.fluids.is_in(true);
        if !in_ground {
            if st.in_water {
                st.fluids.apply_current(true, &mut e.delta, 0.014);
            }
            if st.fluids.is_in(false) {
                let scale = if fast_lava {
                    0.007
                } else {
                    0.0023333333333333335
                };
                st.fluids.apply_current(false, &mut e.delta, scale);
            }
        }
        self.moved(id);
    }

    /// The boxes of the entities projectile `id` may hit in `search` (`canHitEntity`): alive and
    /// pickable (`canBeHitByProjectile`), not riding with its owner until it has left
    /// it; a fireball's or wind charge's not going through everything; a wind charge's
    /// not another wind charge or an end crystal. The local player is among them.
    fn projectile_targets(
        &self,
        id: i32,
        search: &Aabb,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) -> Vec<Aabb> {
        self.projectile_targets_met(id, search, cx, player)
            .into_iter()
            .map(|t| t.0)
            .collect()
    }

    /// The same, each with where its entity stands and whether it is another player
    /// (whom a hit hurts as far as the client can tell: `RemotePlayer.hurtClient`).
    fn projectile_targets_met(
        &self,
        id: i32,
        search: &Aabb,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) -> Vec<(Aabb, [f64; 3], bool)> {
        let e = &self.entities[&id];
        let st = e.projectile.as_deref();
        let owner = st.and_then(|s| s.owner);
        let left = st.is_some_and(|s| s.left_owner);
        let hurting = matches!(e.info.flight, Some(Flight::Hurting { .. }));
        let wind = e.info.wind_charge;
        let local = self.local_id;
        let root_of = |i: i32| self.root_vehicle(i);
        let owner_root = owner.map(root_of);
        let allowed = |root: i32| owner_root.is_none() || left || owner_root != Some(root);
        let mut out = Vec::new();
        for t in self.in_box(search) {
            if t.id == id || !allowed(root_of(t.id)) {
                continue;
            }
            let alive = !t.removed && (!t.info.living || t.health > 0.0);
            let can = alive
                && t.is_pickable(cx.players)
                && t.info.key != "minecraft:interaction"
                && !(hurting && t.no_physics)
                && !(wind && (t.info.wind_charge || t.info.key == "minecraft:end_crystal"));
            if can {
                out.push((t.bounding_box, t.position, t.info.key == "minecraft:player"));
            }
        }
        // The local player (`LivingEntity.isAlive`; a spectator is neither pickable nor
        // solid to fireballs).
        if let Some(local) = local {
            let b = player.bounding_box();
            let root = root_of(local);
            if b.intersects(search)
                && player.is_alive()
                && player.health > 0.0
                && !player.spectator
                && allowed(root)
            {
                out.push((b, player.position, false));
            }
        }
        // Then the dragons' parts (`Level.getEntities`): alive and pickable, riding
        // nothing, and hurt by nothing on the client, so a hit turns the projectile back.
        for part in self.dragon_parts() {
            if part.id != id
                && part.dragon != id
                && part.bounding_box.intersects(search)
                && allowed(part.id)
            {
                out.push((part.bounding_box, part.position, false));
            }
        }
        out
    }

    /// `isOutsideOwnerCollisionRange`: no pickable entity of the owner's vehicle stack
    /// meets the projectile's box grown along its motion and by 1.
    fn outside_owner_range(&self, id: i32, player: &LocalPlayer, cx: &TickContext<'_, '_>) -> bool {
        let e = &self.entities[&id];
        let Some(owner) = e.projectile.as_deref().and_then(|s| s.owner) else {
            return true;
        };
        let reach = e.bounding_box.expand_towards(e.delta).inflate([1.0; 3]);
        let root = self.root_vehicle(owner);
        let mut stack = vec![root];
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
        let area = |b: &Aabb| b.intersects(&reach);
        !stack.into_iter().any(|m| {
            if Some(m) == self.local_id {
                !player.spectator && area(&player.bounding_box())
            } else {
                self.entities.get(&m).is_some_and(|v| {
                    !v.removed
                        && v.is_pickable(cx.players)
                        && !v.is_spectator(cx.players)
                        && area(&v.bounding_box)
                })
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Local, PlayerInfos, Teams};
    use super::*;
    use crate::blocks::{BlockTags, Blocks};
    use crate::player::Env;
    use crate::world::Level;
    use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};
    use ruthenium_protocol::packets::play;

    const PLAYER: i32 = 1;
    const SNOWBALL: i32 = 0;
    const ZOMBIE: i32 = 1;
    const WIND_CHARGE: i32 = 2;
    const ARROW: i32 = 3;
    const TRIDENT: i32 = 4;
    const DRAGON: i32 = 5;
    const STONE: u32 = 1;
    const WATER: u32 = 2;

    fn data(id: u32, key: &str, classes: &[&str], size: (f32, f32)) -> EntityTypeData {
        EntityTypeData {
            id,
            key: key.into(),
            width: size.0,
            height: size.1,
            eye_height: size.1 * 0.85,
            fixed: false,
            update_interval: 10,
            classes: classes.iter().map(|c| (*c).to_owned()).collect(),
            fields: vec![("LivingEntity.DATA_HEALTH_ID".to_owned(), 9, 0)],
            baby: None,
            passenger_points: vec![[0.0, f64::from(size.1), 0.0]],
            vehicle_points: vec![[0.0; 3]],
            attributes: Vec::new(),
        }
    }

    fn types() -> super::super::EntityTypes {
        super::super::EntityTypes::new(&[
            data(
                0,
                "minecraft:snowball",
                &[
                    "Snowball",
                    "ThrowableItemProjectile",
                    "ThrowableProjectile",
                    "Projectile",
                    "Entity",
                ],
                (0.25, 0.25),
            ),
            data(
                1,
                "minecraft:zombie",
                &["Zombie", "Mob", "LivingEntity", "Entity"],
                (0.6, 1.95),
            ),
            data(
                4,
                "minecraft:trident",
                &["ThrownTrident", "AbstractArrow", "Projectile", "Entity"],
                (0.5, 0.5),
            ),
            data(
                3,
                "minecraft:arrow",
                &["Arrow", "AbstractArrow", "Projectile", "Entity"],
                (0.5, 0.5),
            ),
            data(
                5,
                "minecraft:ender_dragon",
                &["EnderDragon", "Mob", "LivingEntity", "Entity"],
                (16.0, 8.0),
            ),
            data(
                2,
                "minecraft:wind_charge",
                &[
                    "WindCharge",
                    "AbstractWindCharge",
                    "AbstractHurtingProjectile",
                    "Projectile",
                    "Entity",
                ],
                (0.3125, 0.3125),
            ),
        ])
    }

    /// Air, stone and still water, one chunk at the origin.
    fn world() -> (Level, Blocks, BlockTags) {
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
                state(
                    0,
                    ruthenium_prepare::exporters::StatePhysics::FLUID_WATER | 8 << 4,
                ),
            ],
        });
        let mut level = Level::new(-64, 384);
        level.add_empty_chunk(0, 0);
        (level, blocks, BlockTags::new())
    }

    fn add(
        e: &mut Entities,
        id: i32,
        entity_type: i32,
        position: [f64; 3],
        movement: [f64; 3],
        owner: i32,
    ) {
        let p = play::AddEntity {
            entity_id: id,
            uuid: 1000 + id as u128,
            entity_type,
            position,
            movement,
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: owner,
        };
        e.add(&p, &types(), &PlayerInfos::default());
    }

    fn tick(e: &mut Entities, level: &Level, blocks: &Blocks, player: &mut LocalPlayer) {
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
            game_time: 0,
        };
        e.tick(&cx, player, |_, _, _| {});
    }

    fn player_at(p: [f64; 3]) -> LocalPlayer {
        let mut player = LocalPlayer::new();
        player.entity_id = PLAYER;
        player.position = p;
        player
    }

    /// `ThrowableProjectile.tick` in the air: gravity, then the drag, then the move.
    #[test]
    fn a_snowball_falls_and_slows() {
        let (level, blocks, _) = world();
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 5, SNOWBALL, [0.5, -50.0, 0.5], [0.5, 0.2, 0.0], 0);
        let mut p = player_at([8.5, -60.0, 8.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let s = e.get(5).unwrap();
        let d = [
            0.5 * f64::from(0.99f32),
            (0.2 - 0.03) * f64::from(0.99f32),
            0.0,
        ];
        assert_eq!(s.delta, d);
        assert_eq!(s.position, [0.5 + d[0], -50.0 + d[1], 0.5 + d[2]]);
    }

    /// A projectile stops where it meets a block's collision shape and stays there (the
    /// server removes it).
    #[test]
    fn a_projectile_stops_at_the_block_it_hits() {
        let (mut level, blocks, _) = world();
        level.set_block(3, -50, 0, STONE);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(
            &mut e,
            5,
            WIND_CHARGE,
            [0.5, -49.5, 0.5],
            [1.0, 0.0, 0.0],
            0,
        );
        let mut p = player_at([8.5, -60.0, 8.5]);
        for _ in 0..3 {
            tick(&mut e, &level, &blocks, &mut p);
        }
        let s = e.get(5).unwrap();
        assert_eq!(s.position, [3.0, -49.5, 0.5]);
        // A wind charge's box hangs 0.15 below it.
        assert_eq!(s.bounding_box.min[1], -49.5 - 0.15000000596046448);
        // From the face, `VoxelShape.clip` finds its first step (a thousandth of the
        // move) inside the block: it creeps in by that much each tick.
        tick(&mut e, &level, &blocks, &mut p);
        assert_eq!(e.get(5).unwrap().position, [3.001, -49.5, 0.5]);
    }

    /// In water the drag is 0.8 from the tick after it went in (`wasTouchingWater`).
    #[test]
    fn water_slows_a_thrown_snowball_from_the_next_tick() {
        let (mut level, blocks, _) = world();
        for y in -60..-50 {
            level.set_block(8, y, 8, WATER);
        }
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        // (Away from the chunk's edge: fluids count only where the chunks around are.)
        add(&mut e, 5, SNOWBALL, [8.5, -51.0, 8.5], [0.0, -0.1, 0.0], 0);
        let mut p = player_at([2.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let first = e.get(5).unwrap().delta;
        assert_eq!(first[1], (-0.1 - 0.03) * f64::from(0.99f32));
        tick(&mut e, &level, &blocks, &mut p);
        let second = e.get(5).unwrap().delta;
        assert_eq!(second[1], (first[1] - 0.03) * f64::from(0.8f32));
    }

    /// What a projectile hits: the nearest box on the way, grown by the margin; not
    /// its owner (nor what rides with it) until it has been clear of it once.
    #[test]
    fn a_projectile_hits_the_nearest_entity_but_not_its_owner_at_first() {
        let (level, blocks, _) = world();
        let mut p = player_at([8.5, -60.0, 8.5]);
        // Not owned: the zombie in the way stops it at its box.
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 7, ZOMBIE, [1.6, -50.0, 0.5], [0.0; 3], 0);
        add(&mut e, 5, SNOWBALL, [0.5, -49.0, 0.5], [1.0, 0.03, 0.0], 0);
        e.entities.get_mut(&7).unwrap().health = 20.0;
        tick(&mut e, &level, &blocks, &mut p);
        // (`EntityDimensions.makeBoundingBox`: half the width as a float.)
        assert_eq!(e.get(5).unwrap().position[0], 1.6 - f64::from(0.3f32));
        // Owned by the zombie, next to it: it flies through.
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 7, ZOMBIE, [1.6, -50.0, 0.5], [0.0; 3], 0);
        e.entities.get_mut(&7).unwrap().health = 20.0;
        add(&mut e, 5, SNOWBALL, [0.5, -49.0, 0.5], [1.0, 0.03, 0.0], 7);
        tick(&mut e, &level, &blocks, &mut p);
        assert!(e.get(5).unwrap().position[0] > 1.4);
        // A dead zombie isn't hit either.
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 7, ZOMBIE, [1.6, -50.0, 0.5], [0.0; 3], 0);
        e.entities.get_mut(&7).unwrap().health = 0.0;
        add(&mut e, 5, SNOWBALL, [0.5, -49.0, 0.5], [1.0, 0.03, 0.0], 0);
        tick(&mut e, &level, &blocks, &mut p);
        assert!(e.get(5).unwrap().position[0] > 1.4);
    }

    /// One thrown by the local player doesn't hit it before leaving it; a wind charge
    /// never hits another.
    #[test]
    fn the_local_player_and_wind_charges() {
        let (level, blocks, _) = world();
        let mut p = player_at([1.5, -50.0, 0.5]);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(
            &mut e,
            5,
            SNOWBALL,
            [0.5, -49.0, 0.5],
            [1.0, 0.03, 0.0],
            PLAYER,
        );
        tick(&mut e, &level, &blocks, &mut p);
        assert!(e.get(5).unwrap().position[0] > 1.4);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 5, SNOWBALL, [0.5, -49.0, 0.5], [1.0, 0.03, 0.0], 0);
        tick(&mut e, &level, &blocks, &mut p);
        assert_eq!(e.get(5).unwrap().position[0], 1.5 - f64::from(0.3f32));
        let mut p = player_at([8.5, -60.0, 8.5]);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 6, WIND_CHARGE, [1.6, -49.0, 0.5], [0.0; 3], 0);
        add(
            &mut e,
            5,
            WIND_CHARGE,
            [0.5, -49.0, 0.5],
            [1.0, 0.0, 0.0],
            0,
        );
        tick(&mut e, &level, &blocks, &mut p);
        assert_eq!(e.get(5).unwrap().position[0], 1.5);
    }

    /// The margin grows a hit's boxes by a twentieth a tick from the third, to 0.3; a
    /// projectile with no gravity doesn't fall.
    #[test]
    fn the_margin_grows_and_no_gravity_holds() {
        let (level, blocks, _) = world();
        let mut p = player_at([8.5, -60.0, 8.5]);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 7, ZOMBIE, [5.6, -50.0, 0.5], [0.0; 3], 0);
        e.entities.get_mut(&7).unwrap().health = 20.0;
        add(
            &mut e,
            5,
            WIND_CHARGE,
            [0.5, -49.0, 0.5],
            [1.0, 0.0, 0.0],
            0,
        );
        for _ in 0..5 {
            tick(&mut e, &level, &blocks, &mut p);
        }
        // The fifth tick: (5 - 2) / 20 = 0.15 more each side.
        let margin = f64::from((5 - 2) as f32 / 20.0);
        assert_eq!(
            e.get(5).unwrap().position[0],
            5.6 - f64::from(0.3f32) - margin
        );
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 5, SNOWBALL, [0.5, -49.0, 0.5], [0.0; 3], 0);
        e.entities.get_mut(&5).unwrap().no_gravity = true;
        tick(&mut e, &level, &blocks, &mut p);
        assert_eq!(e.get(5).unwrap().position, [0.5, -49.0, 0.5]);
    }

    /// Once clear of its owner, a projectile can hit it.
    #[test]
    fn a_projectile_that_left_its_owner_can_hit_it() {
        let (level, blocks, _) = world();
        let mut p = player_at([8.5, -60.0, 8.5]);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 7, ZOMBIE, [0.5, -50.0, 0.5], [0.0; 3], 0);
        e.entities.get_mut(&7).unwrap().health = 20.0;
        add(
            &mut e,
            5,
            WIND_CHARGE,
            [1.5, -49.0, 0.5],
            [1.0, 0.0, 0.0],
            7,
        );
        for _ in 0..3 {
            tick(&mut e, &level, &blocks, &mut p);
        }
        assert_eq!(e.get(5).unwrap().position[0], 4.5);
        // Back the way it came: the owner's box stops it now.
        e.set_motion(5, [-4.0, 0.0, 0.0]);
        tick(&mut e, &level, &blocks, &mut p);
        let margin = f64::from((4 - 2) as f32 / 20.0);
        assert_eq!(
            e.get(5).unwrap().position[0],
            0.5 + f64::from(0.3f32) + margin
        );
    }

    /// `AbstractArrow.tick` in the air: it turns a fifth of the way towards where it
    /// goes, moves, then the drag and gravity.
    #[test]
    fn an_arrow_flies_and_turns_the_way_it_goes() {
        let (level, blocks, _) = world();
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 5, ARROW, [2.5, -50.0, 8.5], [1.0, 0.5, 0.0], 0);
        let mut p = player_at([8.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert_eq!(a.position, [3.5, -49.5, 8.5]);
        let drag = f64::from(0.99f32);
        assert_eq!(a.delta, [drag, 0.5 * drag - 0.05, 0.0]);
        let y = (mth::atan2(1.0, 0.0) * DEGREES) as f32;
        let x = (mth::atan2(0.5, 1.0) * DEGREES) as f32;
        assert_eq!((a.y_rot, a.x_rot), (0.2 * y, 0.2 * x));
        // Where it pointed as the tick began is kept for drawing.
        assert_eq!(a.old_rot, (0.0, 0.0));
        assert!(!a.in_ground);
        let before = (a.y_rot, a.x_rot);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert_eq!(a.old_rot, before);
        assert_ne!((a.y_rot, a.x_rot), before);
    }

    /// It sticks in the block it strikes, a little way back out of it, and shakes; it
    /// stays there until the server says otherwise.
    #[test]
    fn an_arrow_sticks_in_the_block_it_strikes_and_shakes() {
        let (mut level, blocks, _) = world();
        level.set_block(6, -50, 8, STONE);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 5, ARROW, [2.5, -49.5, 8.5], [5.0, 0.0, 0.0], 0);
        let mut p = player_at([8.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert_eq!(a.position, [6.0 - 0.05000000074505806, -49.5, 8.5]);
        assert_eq!(a.delta, [0.0; 3]);
        assert!(a.in_ground);
        let shake = |e: &Entities| match e.get(5).unwrap().look {
            Some(super::super::look::Look::Arrow { shake, .. }) => shake,
            _ => -1,
        };
        assert_eq!(shake(&e), 7);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert_eq!(a.position, [6.0 - 0.05000000074505806, -49.5, 8.5]);
        assert_eq!(shake(&e), 6);
        // Shot off again (the server's motion): it flies.
        e.set_motion(5, [-1.0, 0.0, 0.0]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert!(!a.in_ground);
        assert_eq!(a.position[0], 6.0 - 0.05000000074505806 - 1.0);
    }

    /// From an entity it does not hurt (as far as the client can tell) it falls back:
    /// half its motion the other way, and a fifth of that.
    #[test]
    fn an_arrow_falls_back_from_what_it_meets() {
        let (level, blocks, _) = world();
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 7, ZOMBIE, [6.0, -50.0, 8.5], [0.0; 3], 0);
        add(&mut e, 5, ARROW, [2.5, -49.0, 8.5], [5.0, 0.0, 0.0], 0);
        let mut p = player_at([8.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        // At the zombie's box (0.6 wide), not past it.
        assert_eq!(a.position, [6.0 - f64::from(0.6f32) / 2.0, -49.0, 8.5]);
        assert!(!a.in_ground && !a.removed);
        let back = 5.0 * -0.5 * 0.2 * f64::from(0.99f32);
        assert_eq!(a.delta, [back, -0.05, 0.0]);
    }

    /// An ender dragon's part turns an arrow back as an entity it does not hurt does,
    /// though the dragon itself is far off.
    #[test]
    fn an_arrow_falls_back_from_an_ender_dragon_part() {
        let (level, blocks, _) = world();
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        // The arrow first, so that it ticks before the dragon's own tick moves its parts
        // round the dragon.
        add(&mut e, 5, ARROW, [2.5, -49.0, 8.5], [5.0, 0.0, 0.0], 0);
        add(&mut e, 20, DRAGON, [8.5, 40.0, 8.5], [0.0; 3], 0);
        // A tail part (2 wide) from x 6 to 8.
        let mut parts = [[8.5, 30.0, 8.5]; 8];
        parts[3] = [7.0, -50.0, 8.5];
        e.place_dragon_parts(20, parts);
        let mut p = player_at([8.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert_eq!(a.position, [6.0, -49.0, 8.5]);
        assert!(!a.in_ground && !a.removed);
        let back = 5.0 * -0.5 * 0.2 * f64::from(0.99f32);
        assert_eq!(a.delta, [back, -0.05, 0.0]);
    }

    /// Water takes most of an arrow's motion and hardly any of a trident's, from the
    /// tick after it went in; the air's drag is left out there.
    #[test]
    fn water_slows_an_arrow_more_than_a_trident() {
        let (mut level, blocks, _) = world();
        for y in -60..-50 {
            level.set_block(8, y, 8, WATER);
        }
        for (kind, inertia) in [(ARROW, 0.6f32), (TRIDENT, 0.99f32)] {
            let mut e = Entities::new(PLAYER, false);
            e.chunk_loaded(0, 0);
            add(&mut e, 5, kind, [8.5, -51.0, 8.5], [0.0, -0.1, 0.0], 0);
            let mut p = player_at([2.5, -60.0, 2.5]);
            tick(&mut e, &level, &blocks, &mut p);
            let first = e.get(5).unwrap().delta[1];
            assert_eq!(first, -0.1 * f64::from(0.99f32) - 0.05);
            tick(&mut e, &level, &blocks, &mut p);
            let second = e.get(5).unwrap().delta[1];
            assert_eq!(second, first * f64::from(inertia) - 0.05, "{kind}");
        }
    }

    #[test]
    fn rotations_go_the_short_way_round() {
        assert_eq!(lerp_rotation(0.0, 90.0), 18.0);
        assert_eq!(lerp_rotation(170.0, -170.0), -186.0);
        assert_eq!(signum(0.0), 0.0);
        assert_eq!((signum(-2.5), signum(0.1)), (-1.0, 1.0));
    }
}
