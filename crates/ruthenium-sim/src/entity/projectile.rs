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
//! go, stick in the block they strike and shake there. Every entity in the way of a
//! tick's move is hit in turn (`stepMoveAndHit`), and the client's part of a hit is
//! small: the arrow stops where it met the first, keeping its motion (the client's
//! `deflect` does nothing: turning it back, with the random part of its half turn, is
//! the server's); one that pierces goes on through as many as its level and one more
//! and is used up at the next; one that doesn't is used up by what the client hurts
//! (another player, a vehicle, what hangs on a block, an end crystal, a shulker
//! bullet); a breeze ends the move; a trident hits one entity at most.
//!
//! Fishing hooks (`fishing_hook`) and llama spit and shulker bullets (`spit_bullet`)
//! have ticks of their own.
//!
//! Not run: firework rockets (which keep the server's position between updates); a trident's loyalty bringing it back;
//! thrown things' rotations aren't kept up; the world border isn't a hit
//! (`clipIncludingBorder`); bubble columns on the first tick and the blocks' own
//! effects (`applyEffectsFromBlocks`) do nothing.

use ruthenium_javamath::mth;
use ruthenium_prepare::exporters::EntityTypeData;

use super::{Entities, TickContext, add, length_sqr};
use crate::fluid::FluidInteraction;
use crate::player::LocalPlayer;
use crate::shape::Aabb;

#[path = "spit_bullet.rs"]
mod spit_bullet;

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
    /// `LlamaSpit.tick` ([`spit_bullet`]).
    LlamaSpit,
    /// `ShulkerBullet.tick` on the client ([`spit_bullet`]).
    ShulkerBullet,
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
        } else if d.is("LlamaSpit") {
            Some(Flight::LlamaSpit)
        } else if d.is("ShulkerBullet") {
            Some(Flight::ShulkerBullet)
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
    /// An arrow's `PIERCE_LEVEL`: how many more entities it goes through.
    pub(crate) pierce_level: i8,
    /// `piercingIgnoreEntityIds`: those it has gone through, which it doesn't hit
    /// again.
    pub(crate) pierced: Vec<i32>,
    /// A trident's `dealtDamage`: it has hit an entity (as far as the client can tell)
    /// or stuck for more than 4 ticks, and meets no entity again.
    pub(crate) dealt_damage: bool,
    /// An arrow's `inGroundTime`: the ticks it has been stuck for.
    pub(crate) in_ground_time: i32,
}

/// An entity a projectile may hit: its id, box, where it stands, its scoreboard name
/// if it is a player, and what an arrow's hit on it does on the client.
struct Met<'a> {
    id: i32,
    bounding_box: Aabb,
    position: [f64; 3],
    player_name: Option<&'a str>,
    /// Its `hurtClient` takes an arrow's hit (a cushion's refuses one from a player
    /// who may not build).
    hurt: bool,
    cushion: bool,
    /// Its `deflection` isn't `NONE`.
    deflects: bool,
}

/// What an arrow's hit on an entity comes to on the client.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ArrowTarget {
    /// `hurtClient` took it: an arrow that doesn't pierce is used up.
    Hurt,
    /// Nothing on the client (the server's `deflect` turns the arrow back).
    NotHurt,
    /// `deflection` isn't `NONE`: the move ends there.
    Deflects,
}

/// An entity an arrow meets on its way: which, and where.
struct ArrowHit {
    id: i32,
    at: [f64; 3],
    target: ArrowTarget,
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
            Flight::LlamaSpit => {
                self.spit_tick(id, cx);
                return;
            }
            Flight::ShulkerBullet => {
                self.bullet_tick(id, cx);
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
            st.fluids.apply_current_to_entity(true, &mut e.delta, 0.014);
        }
        if st.fluids.is_in(false) {
            let scale = if fast_lava {
                0.007
            } else {
                0.0023333333333333335
            };
            st.fluids
                .apply_current_to_entity(false, &mut e.delta, scale);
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
        // `ThrownTrident.tick`: one that has stuck for more than 4 ticks has done its
        // damage (ThrownTrident.java:64).
        let in_ground_time = st.in_ground_time;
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
                if let Some(st) = e.projectile.as_deref_mut() {
                    st.dealt_damage |= trident && in_ground_time > 4;
                    st.in_ground_time += 1;
                }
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
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        e.delta = delta;
        e.set_x_rot(x_rot);
        e.set_y_rot(y_rot);
        if let Some(st) = e.projectile.as_deref_mut() {
            st.dealt_damage |= trident && in_ground_time > 4;
            st.in_ground_time = 0;
        }
        // `checkLeftOwner`, before the move (AbstractArrow.java:251); `Projectile.tick`
        // doesn't check again in the same tick.
        let left = self.outside_owner_range(id, player, cx);
        if let Some(st) = self
            .entities
            .get_mut(&id)
            .and_then(|e| e.projectile.as_deref_mut())
            && !st.left_owner
        {
            st.left_owner = left;
        }
        let mut struck = false;
        let mut gone = false;
        if physics {
            let block = crate::pick::clip_collider(cx.env, from, add(from, movement));
            // `stepMoveAndHit`: to the first entity in its way, or to the block; every
            // entity met is hit in turn, and one that pierces goes on from where it is.
            loop {
                let Some(e) = self.entities.get(&id) else {
                    return;
                };
                let at = e.position;
                let hits = self.arrow_hits(id, at, block.location, trident, cx, player);
                let next = hits.first().map_or(block.location, |h| h.at);
                let Some(e) = self.entities.get_mut(&id) else {
                    return;
                };
                e.set_pos(next);
                if hits.is_empty() {
                    if !block.miss {
                        // `onHitBlock`: a little back out of the block, stuck, and no
                        // longer piercing.
                        let back = 0.05000000074505806;
                        e.set_pos([
                            next[0] - signum(delta[0]) * back,
                            next[1] - signum(delta[1]) * back,
                            next[2] - signum(delta[2]) * back,
                        ]);
                        delta = [0.0; 3];
                        in_ground = true;
                        struck = true;
                        if let Some(st) = e.projectile.as_deref_mut() {
                            st.pierce_level = 0;
                            st.pierced.clear();
                        }
                    }
                    break;
                }
                let Some(st) = e.projectile.as_deref_mut() else {
                    return;
                };
                // `hitTargetsOrDeflectSelf`.
                let pierce = i32::from(st.pierce_level);
                let mut deflected = false;
                for h in &hits {
                    if h.target == ArrowTarget::Deflects {
                        // `deflection` (a breeze): the client's `deflect` does
                        // nothing (Projectile.java:316), but it is the end of the move.
                        deflected = true;
                        break;
                    }
                    if trident {
                        // `ThrownTrident.onHitEntity`: done; turning it back is the
                        // server's.
                        st.dealt_damage = true;
                        continue;
                    }
                    // `AbstractArrow.onHitEntity` (AbstractArrow.java:423).
                    if pierce > 0 {
                        // `size() >= getPierceLevel() + 1`.
                        if st.pierced.len() as i32 > pierce {
                            gone = true;
                            break;
                        }
                        st.pierced.push(h.id);
                    }
                    // An entity the client hurts (`hurtClient`) uses up one that
                    // doesn't pierce; from anything else the client's `deflect` does
                    // nothing, and the server turns it back.
                    if h.target == ArrowTarget::Hurt && pierce <= 0 {
                        gone = true;
                        break;
                    }
                }
                if gone || deflected || pierce <= 0 {
                    break;
                }
            }
        } else if let Some(e) = self.entities.get_mut(&id) {
            e.set_pos(add(from, movement));
        }
        if !in_water {
            delta = scale(delta, f64::from(ARROW_DRAG));
        }
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        if physics && !in_ground && !e.no_gravity {
            delta[1] -= ARROW_GRAVITY;
        }
        e.delta = delta;
        e.in_ground = in_ground;
        if gone {
            e.removed = true;
        }
        if struck && let Some(super::look::Look::Arrow { shake, .. }) = &mut e.look {
            *shake = SHAKE_TICKS;
        }
        // `Projectile.tick`, then `baseTick`'s fluids, whose current pushes one that
        // flies (`isPushedByFluid`).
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
        st.fluids.update(cx.env, &b, eye, in_ground);
        st.in_water = st.fluids.is_in(true);
        if !in_ground {
            if st.in_water {
                st.fluids.apply_current_to_entity(true, &mut e.delta, 0.014);
            }
            if st.fluids.is_in(false) {
                let scale = if fast_lava {
                    0.007
                } else {
                    0.0023333333333333335
                };
                st.fluids
                    .apply_current_to_entity(false, &mut e.delta, scale);
            }
        }
        self.moved(id);
    }

    /// The entities arrow `id` meets on its way from `from` to `to`, in the order it
    /// hits them: an arrow's `findHitEntities` (`ProjectileUtil.getManyEntityHitResult`
    /// with the margin `computeMargin` gives, sorted by how far each stands from
    /// `from`), a trident's `findHitEntity` (the nearest, none once it has done its
    /// damage). `canHitEntity`: an arrow from a player doesn't hit a player its team
    /// keeps it from harming, nor what it has pierced.
    fn arrow_hits(
        &self,
        id: i32,
        from: [f64; 3],
        to: [f64; 3],
        trident: bool,
        cx: &TickContext<'_, '_>,
        player: &LocalPlayer,
    ) -> Vec<ArrowHit> {
        let e = &self.entities[&id];
        let Some(st) = e.projectile.as_deref() else {
            return Vec::new();
        };
        if trident && st.dealt_damage {
            return Vec::new();
        }
        let search = e.bounding_box.expand_towards(e.delta).inflate([1.0; 3]);
        let margin = f64::from(((e.tick_count - 2) as f32 / 20.0).clamp(0.0, 0.3));
        // The owner, if it is a player, by its scoreboard name.
        let owner_name = match st.owner {
            Some(o) if Some(o) == self.local_id => Some(cx.local.name),
            Some(o) => self
                .entities
                .get(&o)
                .filter(|o| o.info.key == "minecraft:player" && !o.removed)
                .map(|o| o.scoreboard_name.as_str()),
            None => None,
        };
        let harmless = |target: Option<&str>| {
            let (Some(owner), Some(target)) = (owner_name, target) else {
                return false;
            };
            // `Entity.doTeamsAllowDamage`.
            match cx.teams.team_of(owner) {
                Some(team) => {
                    cx.teams.team_of(target).map(|t| &t.name) == Some(&team.name)
                        && !team.friendly_fire
                }
                None => false,
            }
        };
        let mut out: Vec<(ArrowHit, f64)> = Vec::new();
        let mut nearest = f64::MAX;
        for t in self.projectile_targets_met(id, &search, cx, player) {
            if st.pierced.contains(&t.id) || harmless(t.player_name) {
                continue;
            }
            let target = if t.deflects {
                ArrowTarget::Deflects
            } else if t.hurt
                && !(t.cushion && owner_name == Some(cx.local.name) && !player.abilities.may_build)
            {
                ArrowTarget::Hurt
            } else {
                ArrowTarget::NotHurt
            };
            let stands = distance_sqr(from, t.position);
            let b = t.bounding_box;
            if trident {
                // `ProjectileUtil.getEntityHitResult`: the box grown by the margin.
                if let Some(at) = crate::pick::clip_box(&b.inflate([margin; 3]), from, to) {
                    let d = distance_sqr(from, at);
                    if d < nearest {
                        nearest = d;
                        out = vec![(
                            ArrowHit {
                                id: t.id,
                                at,
                                target,
                            },
                            stands,
                        )];
                    }
                }
            } else if let Some(at) = crate::pick::clip_box(&b, from, to) {
                out.push((
                    ArrowHit {
                        id: t.id,
                        at,
                        target,
                    },
                    stands,
                ));
            } else if margin > 0.0
                && let Some(outside) = crate::pick::clip_box(&b.inflate([margin; 3]), from, to)
            {
                // Only near it by the margin: if it would be met on the way from there
                // to its middle, short of a block, it is hit where the margin is.
                let mut towards = [0.0f64; 3];
                for a in 0..3 {
                    towards[a] = b.min[a] + 0.5 * (b.max[a] - b.min[a]);
                }
                let block = crate::pick::clip_collider(cx.env, outside, towards);
                if !block.miss {
                    towards = block.location;
                }
                if crate::pick::clip_box(&b, outside, towards).is_some() {
                    out.push((
                        ArrowHit {
                            id: t.id,
                            at: outside,
                            target,
                        },
                        stands,
                    ));
                }
            }
        }
        // A stable sort, as `List.sort`.
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out.into_iter().map(|h| h.0).collect()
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
            .map(|t| t.bounding_box)
            .collect()
    }

    /// The same, each with what an arrow's hit on it comes to ([`Met`]).
    fn projectile_targets_met<'s>(
        &'s self,
        id: i32,
        search: &Aabb,
        cx: &TickContext<'s, '_>,
        player: &'s LocalPlayer,
    ) -> Vec<Met<'s>> {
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
                let other_player = t.info.key == "minecraft:player";
                out.push(Met {
                    id: t.id,
                    bounding_box: t.bounding_box,
                    position: t.position,
                    player_name: other_player.then_some(t.scoreboard_name.as_str()),
                    // `hurtClient`: other players (`RemotePlayer`), vehicles, shulker
                    // bullets, end crystals and what hangs on blocks.
                    hurt: t.info.hurt_by_attack || t.info.block_attached,
                    cushion: t.info.key == "minecraft:cushion",
                    // `#minecraft:deflects_projectiles` as vanilla's data pack has it
                    // (`Breeze.deflection`).
                    deflects: t.info.key == "minecraft:breeze",
                });
            }
        }
        // The local player (`LivingEntity.isAlive`; a spectator is neither pickable nor
        // solid to fireballs). Its `hurtClient` is `Entity`'s.
        if let Some(local) = local {
            let b = player.bounding_box();
            let root = root_of(local);
            if b.intersects(search)
                && player.is_alive()
                && player.health > 0.0
                && !player.spectator
                && allowed(root)
            {
                out.push(Met {
                    id: local,
                    bounding_box: b,
                    position: player.position,
                    player_name: Some(cx.local.name),
                    hurt: false,
                    cushion: false,
                    deflects: false,
                });
            }
        }
        // Then the dragons' parts (`Level.getEntities`): alive and pickable, riding
        // nothing, and hurt by nothing on the client.
        for part in self.dragon_parts() {
            if part.id != id
                && part.dragon != id
                && part.bounding_box.intersects(search)
                && allowed(part.id)
            {
                out.push(Met {
                    id: part.id,
                    bounding_box: part.bounding_box,
                    position: part.position,
                    player_name: None,
                    hurt: false,
                    cushion: false,
                    deflects: false,
                });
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
    const SPECTRAL_ARROW: i32 = 6;
    const ARMOR_STAND: i32 = 7;
    const OTHER_PLAYER: i32 = 8;
    const BOAT: i32 = 9;
    const BREEZE: i32 = 10;
    const ROCKET: i32 = 11;
    const CUSHION: i32 = 12;
    const STONE: u32 = 1;
    const WATER: u32 = 2;
    const CARPET: u32 = 3;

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
                6,
                "minecraft:spectral_arrow",
                &["SpectralArrow", "AbstractArrow", "Projectile", "Entity"],
                (0.5, 0.5),
            ),
            data(
                7,
                "minecraft:armor_stand",
                &["ArmorStand", "LivingEntity", "Entity"],
                (0.5, 1.975),
            ),
            data(
                8,
                "minecraft:player",
                &["Player", "LivingEntity", "Entity"],
                (0.6, 1.8),
            ),
            data(
                9,
                "minecraft:oak_boat",
                &["Boat", "AbstractBoat", "VehicleEntity", "Entity"],
                (1.375, 0.5625),
            ),
            data(
                10,
                "minecraft:breeze",
                &["Breeze", "Monster", "Mob", "LivingEntity", "Entity"],
                (0.6, 1.77),
            ),
            data(
                11,
                "minecraft:firework_rocket",
                &["FireworkRocketEntity", "Projectile", "Entity"],
                (0.25, 0.25),
            ),
            data(
                12,
                "minecraft:cushion",
                &["Cushion", "BlockAttachedEntity", "Entity"],
                (0.75, 0.375),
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
                ShapeData {
                    coords: [vec![0.0, 1.0], vec![0.0, 0.0625], vec![0.0, 1.0]],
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
                state(2, 0),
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
        // Players are added only with their entries in the player list.
        let mut players = PlayerInfos::default();
        players.update(
            play::PLAYER_INFO_ADD,
            &[play::PlayerInfoEntry {
                uuid: p.uuid,
                name: Some(format!("P{id}")),
                ..Default::default()
            }],
        );
        e.add(&p, &types(), &players);
    }

    fn tick(e: &mut Entities, level: &Level, blocks: &Blocks, player: &mut LocalPlayer) {
        tick_as(e, level, blocks, player, &Teams::default(), true);
    }

    /// A tick with these teams, and the local player in the level or not.
    fn tick_as(
        e: &mut Entities,
        level: &Level,
        blocks: &Blocks,
        player: &mut LocalPlayer,
        teams: &Teams,
        alive: bool,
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
            teams,
            players: &players,
            local: Local {
                name: "Developer",
                spectator: false,
                alive,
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

    /// At an entity it does not hurt (as far as the client can tell) it stops, but keeps
    /// its motion: the client's `deflect` does nothing, turning it back (half its
    /// motion the other way, a fifth of that, and a random half turn) is the server's.
    #[test]
    fn an_arrow_stops_at_what_it_meets_and_keeps_its_motion() {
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
        assert_eq!(a.delta, [5.0 * f64::from(0.99f32), -0.05, 0.0]);
        assert_eq!(a.y_rot, 0.2 * (mth::atan2(5.0, 0.0) * DEGREES) as f32);
    }

    /// An ender dragon's part stops an arrow as an entity it does not hurt does, though
    /// the dragon itself is far off.
    #[test]
    fn an_arrow_stops_at_an_ender_dragon_part() {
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
        assert_eq!(a.delta, [5.0 * f64::from(0.99f32), -0.05, 0.0]);
        assert_eq!(a.y_rot, 0.2 * (mth::atan2(5.0, 0.0) * DEGREES) as f32);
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
    /// 26.3's own `AbstractArrow.tick` (arrows, spectral arrows, tridents) on a client
    /// level, through rows of zombies, armour stands, other players and boats with
    /// pierce levels 0 to 4, sometimes a stone wall behind them (`ArrowGolden.java`):
    /// every tick's place, motion and turn in full for the first cases, a hash of them
    /// for all.
    #[test]
    fn arrows_pierce_and_hit_as_the_games_own() {
        let golden = include_str!("arrow_golden.txt");
        let bits = |s: &str| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
        let float = |s: &str| f32::from_bits(u32::from_str_radix(s, 16).unwrap());
        let mut lines = golden.lines().filter(|l| !l.starts_with('#')).peekable();
        let mut cases = 0;
        while let Some(head) = lines.next() {
            let (scene, motion) = head.split_once(" | ").unwrap();
            let w: Vec<&str> = scene.split(' ').collect();
            let n: usize = w[1].parse().unwrap();
            let kind = [ARROW, SPECTRAL_ARROW, TRIDENT][w[2].parse::<usize>().unwrap()];
            let pierce: i8 = w[3].parse().unwrap();
            let tick0: i32 = w[4].parse().unwrap();
            let m: Vec<f64> = motion.split(' ').map(bits).collect();
            let (mut level, blocks, _) = world();
            let mut e = Entities::new(PLAYER, false);
            for x in -1..=5 {
                for z in -1..=0 {
                    if (x, z) != (0, 0) {
                        level.add_empty_chunk(x, z);
                    }
                    e.chunk_loaded(x, z);
                }
            }
            if let Ok(wall) = w[5].parse::<i32>() {
                for y in -62..=-54 {
                    for z in -3..=3 {
                        level.set_block(wall, y, z, STONE);
                    }
                }
            }
            add(&mut e, 5, kind, [m[0], m[1], m[2]], [0.0; 3], 0);
            {
                let a = e.entities.get_mut(&5).unwrap();
                a.delta = [m[3], m[4], m[5]];
                a.tick_count = tick0;
                a.projectile.as_deref_mut().unwrap().pierce_level = pierce;
            }
            while let Some(t) = lines.next_if(|l| l.starts_with("target")) {
                let w: Vec<&str> = t.split(' ').collect();
                let kind =
                    [ZOMBIE, ARMOR_STAND, OTHER_PLAYER, BOAT][w[2].parse::<usize>().unwrap()];
                add(
                    &mut e,
                    w[1].parse().unwrap(),
                    kind,
                    [bits(w[3]), bits(w[4]), bits(w[5])],
                    [0.0; 3],
                    0,
                );
            }
            let mut p = player_at([100.5, -60.0, 100.5]);
            let mut hash: u64 = 0xcbf29ce484222325;
            let mut mix = |word: u64| {
                for k in 0..8 {
                    hash ^= (word >> (k * 8)) & 0xFF;
                    hash = hash.wrapping_mul(0x100000001b3);
                }
            };
            for t in 0..14 {
                tick(&mut e, &level, &blocks, &mut p);
                let a = e.get(5).unwrap();
                let got = (
                    a.position,
                    a.delta,
                    a.y_rot,
                    a.x_rot,
                    a.removed,
                    a.in_ground,
                );
                for v in a.position.iter().chain(&a.delta) {
                    mix(v.to_bits());
                }
                mix(i64::from(a.y_rot.to_bits() as i32) as u64);
                mix(i64::from(a.x_rot.to_bits() as i32) as u64);
                mix(u64::from(a.removed));
                mix(u64::from(a.in_ground));
                if let Some(full) = lines.next_if(|l| l.starts_with("tick")) {
                    let w: Vec<&str> = full.split(' ').collect();
                    let want = (
                        [bits(w[1]), bits(w[2]), bits(w[3])],
                        [bits(w[4]), bits(w[5]), bits(w[6])],
                        float(w[7]),
                        float(w[8]),
                        w[10] == "1",
                        w[11] == "1",
                    );
                    assert_eq!(got, want, "case {n} tick {t}");
                    assert_eq!(a.old_rot.0, float(w[9]), "case {n} tick {t}: yRotO");
                }
            }
            let want = lines.next().unwrap().strip_prefix("hash ").unwrap();
            assert_eq!(format!("{hash:016x}"), want, "case {n}");
            cases += 1;
        }
        assert_eq!(cases, 300);
    }
    /// An arrow 5 a tick along x at y -49, z 8.5, its pierce level, and a world with a
    /// stone wall at x 12.
    fn shoot(e: &mut Entities, pierce: i8, owner: i32) {
        add(e, 5, ARROW, [2.5, -49.0, 8.5], [5.0, 0.0, 0.0], owner);
        e.entities
            .get_mut(&5)
            .unwrap()
            .projectile
            .as_deref_mut()
            .unwrap()
            .pierce_level = pierce;
    }

    fn arrow_world() -> (Level, Blocks, Entities) {
        let (mut level, blocks, _) = world();
        for y in -52..-46 {
            level.set_block(12, y, 8, STONE);
        }
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        (level, blocks, e)
    }

    /// One that pierces goes through as many as its level and one more
    /// (`piercingIgnoreEntityIds`), and is used up at the next; meeting a block it
    /// sticks and pierces no more.
    #[test]
    fn a_piercing_arrow_goes_through_its_level_and_one_more() {
        for (pierce, through) in [(0, 0), (1, 2), (2, 3)] {
            let (level, blocks, mut e) = arrow_world();
            shoot(&mut e, pierce, 0);
            for (i, x) in [4.0, 5.0, 6.0].into_iter().enumerate() {
                add(&mut e, 7 + i as i32, ZOMBIE, [x, -50.0, 8.5], [0.0; 3], 0);
            }
            let mut p = player_at([8.5, -60.0, 2.5]);
            tick(&mut e, &level, &blocks, &mut p);
            let a = e.get(5).unwrap();
            let st = a.projectile.as_deref().unwrap();
            if through == 3 {
                // Past all three, to the end of its move.
                assert_eq!((a.position[0], a.removed), (7.5, false));
                assert_eq!(st.pierced, [7, 8, 9]);
                tick(&mut e, &level, &blocks, &mut p);
                let a = e.get(5).unwrap();
                let st = a.projectile.as_deref().unwrap();
                assert!(a.in_ground);
                assert_eq!((st.pierce_level, st.pierced.len()), (0, 0));
            } else {
                // All met in one move are hit in turn; it stays where it met the first.
                assert_eq!(a.position[0], 4.0 - f64::from(0.6f32) / 2.0, "{pierce}");
                assert_eq!(a.removed, pierce > 0, "{pierce}");
                assert_eq!(st.pierced.len(), through, "{pierce}");
            }
        }
    }

    /// An arrow that only comes within the margin of an entity hits it there if it
    /// would meet it on the way to its middle: not past a block in between.
    #[test]
    fn an_arrow_near_an_entity_hits_it_unless_a_block_is_between() {
        for carpet in [false, true] {
            let (mut level, blocks, mut e) = arrow_world();
            if carpet {
                level.set_block(5, -48, 8, CARPET);
                level.set_block(6, -48, 8, CARPET);
            }
            add(&mut e, 5, ARROW, [2.5, -47.9, 8.5], [5.0, 0.0, 0.0], 0);
            e.entities.get_mut(&5).unwrap().tick_count = 8;
            add(&mut e, 7, ZOMBIE, [6.0, -50.0, 8.5], [0.0; 3], 0);
            let mut p = player_at([8.5, -60.0, 2.5]);
            tick(&mut e, &level, &blocks, &mut p);
            let x = e.get(5).unwrap().position[0];
            let margin = f64::from(0.3f32);
            let near = 6.0 - f64::from(0.6f32) / 2.0 - margin;
            assert_eq!(x, if carpet { 7.5 } else { near }, "{carpet}");
        }
    }

    /// A trident stuck for more than 4 ticks has done its damage.
    #[test]
    fn a_stuck_trident_is_done_after_more_than_4_ticks() {
        let (mut level, blocks, _) = world();
        level.set_block(6, -50, 8, STONE);
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        add(&mut e, 5, TRIDENT, [2.5, -49.5, 8.5], [5.0, 0.0, 0.0], 0);
        let mut p = player_at([8.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        for before in 0..8 {
            tick(&mut e, &level, &blocks, &mut p);
            let st = e.get(5).unwrap().projectile.as_deref().unwrap();
            assert_eq!(st.dealt_damage, before > 4, "{before}");
        }
    }

    /// A breeze turns arrows aside (`deflection`): the client's `deflect` does
    /// nothing, but the move ends there, even for one that pierces, which doesn't count
    /// it.
    #[test]
    fn a_breeze_stops_even_a_piercing_arrow() {
        let (level, blocks, mut e) = arrow_world();
        shoot(&mut e, 3, 0);
        add(&mut e, 7, BREEZE, [6.0, -50.0, 8.5], [0.0; 3], 0);
        add(&mut e, 8, ZOMBIE, [7.0, -50.0, 8.5], [0.0; 3], 0);
        let mut p = player_at([8.5, -60.0, 2.5]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert_eq!(a.position, [6.0 - f64::from(0.6f32) / 2.0, -49.0, 8.5]);
        assert!(!a.removed);
        assert!(a.projectile.as_deref().unwrap().pierced.is_empty());
        assert_eq!(a.delta, [5.0 * f64::from(0.99f32), -0.05, 0.0]);
    }

    fn team(teams: &mut Teams, name: &str, options: u8, members: &[&str]) {
        let p = play::TeamParameters {
            display_name: ruthenium_protocol::nbt::Tag::String(name.into()),
            prefix: ruthenium_protocol::nbt::Tag::String(String::new()),
            suffix: ruthenium_protocol::nbt::Tag::String(String::new()),
            name_tag_visibility: 0,
            collision_rule: 0,
            color: None,
            options,
        };
        let members: Vec<String> = members.iter().map(|m| (*m).to_owned()).collect();
        teams.apply(name, 0, Some(&p), &members);
    }

    /// An arrow from a player doesn't hit a player of its team when the team keeps
    /// friends from hurting each other (`Player.canHarmPlayer`); another player it
    /// hurts, and is used up.
    #[test]
    fn an_arrow_passes_teammates_without_friendly_fire() {
        for (options, other_team, hit) in [(0, false, false), (1, false, true), (0, true, true)] {
            let (level, blocks, mut e) = arrow_world();
            shoot(&mut e, 0, PLAYER);
            add(&mut e, 7, OTHER_PLAYER, [6.0, -50.0, 8.5], [0.0; 3], 0);
            let mut teams = Teams::default();
            if other_team {
                team(&mut teams, "blue", options, &["Developer"]);
                team(&mut teams, "red", options, &["P7"]);
            } else {
                team(&mut teams, "blue", options, &["Developer", "P7"]);
            }
            let mut p = player_at([2.5, -60.0, 2.5]);
            tick_as(&mut e, &level, &blocks, &mut p, &teams, true);
            let a = e.get(5).unwrap();
            let x = if hit {
                6.0 - f64::from(0.6f32) / 2.0
            } else {
                7.5
            };
            assert_eq!(
                (a.position[0], a.removed),
                (x, hit),
                "{options} {other_team}"
            );
        }
    }

    /// What hangs on blocks takes an arrow's hit on the client (`hurtClient`), but a
    /// cushion not from a player who may not build.
    #[test]
    fn a_cushion_takes_an_arrow_unless_its_shooter_may_not_build() {
        for may_build in [true, false] {
            let (level, blocks, mut e) = arrow_world();
            shoot(&mut e, 0, PLAYER);
            add(&mut e, 7, CUSHION, [6.0, -49.2, 8.5], [0.0; 3], 0);
            let mut p = player_at([2.5, -60.0, 2.5]);
            p.abilities.may_build = may_build;
            tick(&mut e, &level, &blocks, &mut p);
            let a = e.get(5).unwrap();
            assert!(a.position[0] < 6.0, "{may_build}");
            assert_eq!(a.removed, may_build);
        }
    }

    /// A trident hits one entity at most (`dealtDamage`), and none once it has stuck
    /// for more than 4 ticks (`inGroundTime`, read as its tick begins).
    #[test]
    fn a_trident_that_stuck_a_while_meets_no_entity() {
        for stuck in [4, 5] {
            let (mut level, blocks, _) = world();
            level.set_block(6, -50, 8, STONE);
            let mut e = Entities::new(PLAYER, false);
            e.chunk_loaded(0, 0);
            add(&mut e, 5, TRIDENT, [2.5, -49.5, 8.5], [5.0, 0.0, 0.0], 0);
            add(&mut e, 7, ZOMBIE, [4.0, -50.0, 8.5], [0.0; 3], 0);
            let mut p = player_at([8.5, -60.0, 2.5]);
            // It goes through the zombie the first tick (the move ends there), then on.
            tick(&mut e, &level, &blocks, &mut p);
            assert_eq!(e.get(5).unwrap().position[0], 4.0 - f64::from(0.6f32) / 2.0);
            tick(&mut e, &level, &blocks, &mut p);
            assert!(e.get(5).unwrap().in_ground);
            for _ in 0..stuck {
                tick(&mut e, &level, &blocks, &mut p);
            }
            let st = e.get(5).unwrap().projectile.as_deref().unwrap();
            assert!(st.dealt_damage);
            assert_eq!(st.in_ground_time, stuck);
            // Without the hit, only time stuck does it.
            e.entities
                .get_mut(&5)
                .unwrap()
                .projectile
                .as_deref_mut()
                .unwrap()
                .dealt_damage = false;
            e.set_motion(5, [-3.0, 0.0, 0.0]);
            tick(&mut e, &level, &blocks, &mut p);
            // Stopped at the zombie (its box grown by the margin), or past it.
            let x = e.get(5).unwrap().position[0];
            assert_eq!(x > 4.3, stuck == 4, "{stuck}: {x}");
        }
    }

    /// An arrow checks whether it is clear of its owner before it moves
    /// (AbstractArrow.java:251): one sent back at its owner before then goes through it.
    #[test]
    fn an_arrow_checks_its_owner_before_it_moves() {
        let (level, blocks, mut e) = arrow_world();
        add(
            &mut e,
            5,
            ARROW,
            [7.0, -49.0, 8.5],
            [-3.0, 0.0, 0.0],
            PLAYER,
        );
        let mut p = player_at([8.5, -50.0, 8.5]);
        tick(&mut e, &level, &blocks, &mut p);
        assert_eq!(e.get(5).unwrap().position[0], 4.0);
        e.set_motion(5, [6.0, 0.0, 0.0]);
        tick(&mut e, &level, &blocks, &mut p);
        let a = e.get(5).unwrap();
        assert!(!a.projectile.as_deref().unwrap().left_owner);
        assert_eq!(a.position[0], 10.0);
    }

    /// `FireworkRocketEntity.tick`: a rocket keeps the player it found
    /// (`attachedToEntity`); after a respawn the player is another, which an old
    /// rocket never boosts, but a rocket that first looks after the respawn does.
    #[test]
    fn an_old_rocket_does_not_boost_a_respawned_player() {
        let (level, blocks, _) = world();
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        let gliding = || {
            let mut p = player_at([8.5, -50.0, 8.5]);
            p.data.flags |= crate::player::flag::FALL_FLYING;
            p
        };
        let rocket = |e: &mut Entities, id: i32| {
            add(e, id, ROCKET, [8.5, -50.0, 8.5], [0.0; 3], 0);
            e.entities.get_mut(&id).unwrap().attached_to = Some(PLAYER);
        };
        rocket(&mut e, 5);
        let mut p = gliding();
        tick(&mut e, &level, &blocks, &mut p);
        assert!(length_sqr(p.delta) > 0.5, "boosted: {:?}", p.delta);
        // Dying: still in the level; then out of it, and back as a new player.
        rocket(&mut e, 6);
        tick_as(
            &mut e,
            &level,
            &blocks,
            &mut gliding(),
            &Teams::default(),
            false,
        );
        e.local_respawned();
        let mut p = gliding().respawned(0);
        p.position = [8.5, -50.0, 8.5];
        p.data.flags |= crate::player::flag::FALL_FLYING;
        e.entities.get_mut(&6).unwrap().removed = true;
        tick(&mut e, &level, &blocks, &mut p);
        assert_eq!(p.delta, [0.0; 3], "the old rocket holds the old player");
        // Rocket 6 first looked while no player was in the level: it finds the new one.
        e.entities.get_mut(&6).unwrap().removed = false;
        e.entities.get_mut(&5).unwrap().removed = true;
        tick(&mut e, &level, &blocks, &mut p);
        assert!(length_sqr(p.delta) > 0.5, "a new hold: {:?}", p.delta);
    }
}
