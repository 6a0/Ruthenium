//! Llama spit and shulker bullets as vanilla's client moves them between the server's
//! updates. Neither follows the server's positions smoothly (no interpolation), and the
//! server sends spit no motion once it is added (`dontTrackDeltas`), so between position
//! updates what is seen is the client's own flight.
//!
//! Llama spit (`LlamaSpit.tick`, LlamaSpit.java:43): the fluids where it is first
//! (`baseTick`), then it turns a fifth of the way to where it goes (`updateRotation`).
//! What it hits does nothing on the client: `hitTargetOrDeflectSelf` only hurts on the server,
//! and only the server takes it out on a block (`onHitBlock`), so the move goes on through
//! blocks and entities alike. The client takes it out itself when no block its box is in is
//! air, or in water; else the drag (0.99), gravity (0.06) and the move.
//!
//! Shulker bullets (`ShulkerBullet.tick`, ShulkerBullet.java:190): the steering towards
//! the target, gravity and the hits are the server's. The client moves one by its motion
//! through everything (`noPhysics`) and turns it halfway to where it goes
//! (`ProjectileUtil.rotateTowardsMovement`). Its end rod trail is the particles' (from
//! where this tick began, [`Entity::bullet_trail`]).
//!
//! Not run: the blocks' own effects on them (`applyEffectsFromBlocks`), portals, and the
//! splash as one goes into water (`doWaterSplashEffect`).

use ruthenium_javamath::mth;

use super::super::{Entities, Entity, TickContext, add, length_sqr};
use super::{DEGREES, TickStart, lerp_rotation, scale};
use crate::shape::Aabb;

/// `LlamaSpit.getDefaultGravity` and `getAirDrag`.
const SPIT_GRAVITY: f64 = 0.06;
const SPIT_DRAG: f32 = 0.99;
/// How far a shulker bullet turns towards where it goes in a tick (ShulkerBullet.java:225).
const BULLET_TURN: f32 = 0.5;

impl Entities {
    /// One client tick of llama spit `id` (`LlamaSpit.tick`, after `commonTick`).
    pub(super) fn spit_tick(&mut self, id: i32, cx: &TickContext<'_, '_>) {
        // `super.tick()`: `baseTick`'s fluids where it is.
        let Some(in_water) = self.spit_bullet_fluids(id, cx) else {
            return;
        };
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let movement = e.delta;
        let to = add(e.position, movement);
        // `updateRotation`: from where it pointed as the tick began.
        let horizontal = (movement[0] * movement[0] + movement[2] * movement[2]).sqrt();
        let x_target = (mth::atan2(movement[1], horizontal) * DEGREES) as f32;
        let y_target = (mth::atan2(movement[0], movement[2]) * DEGREES) as f32;
        e.set_x_rot(lerp_rotation(e.old_rot.1, x_target));
        e.set_y_rot(lerp_rotation(e.old_rot.0, y_target));
        if spit_buried(cx, &e.bounding_box) || in_water {
            // `discard`: the client's own, ahead of the server's.
            e.removed = true;
            return;
        }
        let mut delta = scale(movement, f64::from(SPIT_DRAG));
        if !e.no_gravity {
            delta[1] -= SPIT_GRAVITY;
        }
        e.delta = delta;
        e.set_pos(to);
        self.moved(id);
    }

    /// One client tick of shulker bullet `id` (`ShulkerBullet.tick` on the client, after
    /// `commonTick`).
    pub(super) fn bullet_tick(&mut self, id: i32, cx: &TickContext<'_, '_>) {
        let Some(in_water) = self.spit_bullet_fluids(id, cx) else {
            return;
        };
        let Some(e) = self.entities.get_mut(&id) else {
            return;
        };
        let movement = e.delta;
        let from = e.position;
        // (The trail starts where it was, by the move it makes: the motion the fluids left.)
        if let Some(st) = e.projectile.as_deref_mut() {
            st.start = TickStart {
                position: from,
                delta: movement,
                in_water,
                in_ground: false,
            };
        }
        e.set_pos(add(from, movement));
        bullet_turn(e, BULLET_TURN);
        self.moved(id);
    }

    /// `baseTick`'s fluids where projectile `id` is (`updateFluidInteraction`), whose
    /// current pushes it (`isPushedByFluid`): whether it is in water (`wasTouchingWater`).
    fn spit_bullet_fluids(&mut self, id: i32, cx: &TickContext<'_, '_>) -> Option<bool> {
        let e = self.entities.get_mut(&id)?;
        let eye = (
            mth::floor(e.position[0]),
            e.position[1] + f64::from(e.info.eye_height),
            mth::floor(e.position[2]),
        );
        let b = e.bounding_box;
        let fast_lava = cx.env.level.fast_lava();
        let st = e.projectile.as_deref_mut()?;
        st.fluids.update(cx.env, &b, eye, false);
        st.in_water = st.fluids.is_in(true);
        if st.in_water {
            st.fluids
                .apply_current_to_entity(true, &mut e.delta, 0.014);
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
        Some(st.in_water)
    }
}

impl Entity {
    /// Where a shulker bullet's end rod trail goes from, and by how much
    /// (ShulkerBullet.java:227): from where its tick began, by the move it made (the
    /// particles tick after the entities).
    pub(crate) fn bullet_trail(&self) -> ([f64; 3], [f64; 3]) {
        self.projectile
            .as_deref()
            .map_or((self.position, self.delta), |p| {
                (p.start.position, p.start.delta)
            })
    }
}

/// No block that box `b` is in is air (LlamaSpit.java:52: `findBlocksIn` over the blocks
/// that hold its corners, `noneMatched(isAir)`). Outside the level and in chunks the client
/// doesn't have, there is air.
fn spit_buried(cx: &TickContext<'_, '_>, b: &Aabb) -> bool {
    let lo = b.min.map(mth::floor);
    let hi = b.max.map(mth::floor);
    for x in lo[0]..=hi[0] {
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                if cx.env.blocks.is_air(cx.env.state([x, y, z])) {
                    return false;
                }
            }
        }
    }
    true
}

/// `ProjectileUtil.rotateTowardsMovement`: turned so far (`speed`) from where it pointed
/// as the tick began towards where it goes, the short way round (the old rotation is moved
/// by whole turns to be near).
fn bullet_turn(e: &mut Entity, speed: f32) {
    let m = e.delta;
    if length_sqr(m) == 0.0 {
        return;
    }
    let horizontal = (m[0] * m[0] + m[2] * m[2]).sqrt();
    e.set_y_rot((mth::atan2(m[2], m[0]) * DEGREES) as f32 + 90.0);
    e.set_x_rot((mth::atan2(horizontal, m[1]) * DEGREES) as f32 - 90.0);
    let (mut y_old, mut x_old) = e.old_rot;
    while e.x_rot - x_old < -180.0 {
        x_old -= 360.0;
    }
    while e.x_rot - x_old >= 180.0 {
        x_old += 360.0;
    }
    while e.y_rot - y_old < -180.0 {
        y_old -= 360.0;
    }
    while e.y_rot - y_old >= 180.0 {
        y_old += 360.0;
    }
    e.old_rot = (y_old, x_old);
    e.set_x_rot(mth::lerp(speed, x_old, e.x_rot));
    e.set_y_rot(mth::lerp(speed, y_old, e.y_rot));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::{BlockTags, Blocks};
    use crate::entity::{Local, PlayerInfos, Teams};
    use crate::player::{Env, LocalPlayer};
    use crate::world::Level;
    use ruthenium_prepare::exporters::{BlockPhysics, EntityTypeData, ShapeData, StatePhysics};
    use ruthenium_protocol::packets::play;

    const PLAYER: i32 = 1;
    const SPIT: i32 = 0;
    const BULLET: i32 = 1;
    const ID: i32 = 5;
    /// The hand-made level's stone and still water (state 2: its physics say water).
    const STONE: u32 = 1;
    const WATER: u32 = 2;

    fn data(id: u32, key: &str, classes: &[&str], size: f32) -> EntityTypeData {
        EntityTypeData {
            id,
            key: key.into(),
            width: size,
            height: size,
            eye_height: size * 0.85,
            fixed: false,
            update_interval: 10,
            classes: classes.iter().map(|c| (*c).to_owned()).collect(),
            fields: Vec::new(),
            baby: None,
            passenger_points: vec![[0.0, f64::from(size), 0.0]],
            vehicle_points: vec![[0.0; 3]],
            attributes: Vec::new(),
        }
    }

    fn types() -> crate::entity::EntityTypes {
        crate::entity::EntityTypes::new(&[
            data(
                0,
                "minecraft:llama_spit",
                &["LlamaSpit", "Projectile", "Entity"],
                0.25,
            ),
            data(
                1,
                "minecraft:shulker_bullet",
                &["ShulkerBullet", "Projectile", "Entity"],
                0.3125,
            ),
        ])
    }

    /// Air, stone and still water, one chunk at the origin.
    fn hand_made() -> (Level, Blocks) {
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
            ],
        });
        let mut level = Level::new(-64, 384);
        level.add_empty_chunk(0, 0);
        (level, blocks)
    }

    /// Adds one as the add packet does, turned by these bytes (yaw, pitch).
    fn add(e: &mut Entities, kind: i32, position: [f64; 3], movement: [f64; 3], rot: (i8, i8)) {
        let p = play::AddEntity {
            entity_id: ID,
            uuid: 1000,
            entity_type: kind,
            position,
            movement,
            x_rot: rot.1,
            y_rot: rot.0,
            y_head_rot: 0,
            data: 0,
        };
        e.add(&p, &types(), &PlayerInfos::default());
    }

    fn tick(e: &mut Entities, level: &Level, blocks: &Blocks) {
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
        let mut player = LocalPlayer::new();
        player.entity_id = PLAYER;
        player.position = [0.5, 250.0, 0.5];
        e.tick(&cx, &mut player, |_, _, _| {});
    }

    fn entities() -> Entities {
        let mut e = Entities::new(PLAYER, false);
        e.chunk_loaded(0, 0);
        e
    }

    /// In the air: the move by its motion, then the drag and gravity; a fifth of the way
    /// to where it goes, from where it pointed.
    #[test]
    fn spit_slows_falls_and_turns_a_fifth_of_the_way() {
        let (level, blocks) = hand_made();
        let mut e = entities();
        add(&mut e, SPIT, [2.5, -40.0, 2.5], [0.3, 0.1, -0.2], (0, 0));
        tick(&mut e, &level, &blocks);
        let s = e.get(ID).unwrap();
        assert_eq!(s.position, [2.5 + 0.3, -40.0 + 0.1, 2.5 - 0.2]);
        let drag = f64::from(0.99f32);
        assert_eq!(s.delta, [0.3 * drag, 0.1 * drag - 0.06, -0.2 * drag]);
        let horizontal = (0.3f64 * 0.3 + 0.2 * 0.2).sqrt();
        let x = (mth::atan2(0.1, horizontal) * DEGREES) as f32;
        let y = (mth::atan2(0.3, -0.2) * DEGREES) as f32;
        assert_eq!((s.y_rot, s.x_rot), (y * 0.2, x * 0.2));
        assert!(!s.removed);
        // Without gravity it only slows.
        let mut e = entities();
        add(&mut e, SPIT, [2.5, -40.0, 2.5], [0.3, 0.1, -0.2], (0, 0));
        e.entities.get_mut(&ID).unwrap().no_gravity = true;
        tick(&mut e, &level, &blocks);
        assert_eq!(e.get(ID).unwrap().delta[1], 0.1 * drag);
    }

    /// The client takes it out when no block its box is in is air; one that still has
    /// air about it flies on into the block (the hit is the server's).
    #[test]
    fn spit_is_gone_only_inside_blocks_all_round() {
        let (mut level, blocks) = hand_made();
        level.set_block(4, -50, 4, STONE);
        // Inside one block of stone.
        let mut e = entities();
        add(&mut e, SPIT, [4.5, -49.75, 4.5], [0.0, -0.1, 0.0], (0, 0));
        tick(&mut e, &level, &blocks);
        assert!(e.get(ID).unwrap().removed);
        // Partly in the stone, partly in the air above: on it goes, into the stone, and
        // is gone at the first tick that begins with all of it in there.
        let mut e = entities();
        add(&mut e, SPIT, [4.5, -49.1, 4.5], [0.0, -0.2, 0.0], (0, 0));
        e.entities.get_mut(&ID).unwrap().no_gravity = true;
        tick(&mut e, &level, &blocks);
        let s = e.get(ID).unwrap();
        assert!(!s.removed);
        assert_eq!(s.position[1], -49.1 - 0.2);
        let mut top = s.bounding_box.max[1];
        for _ in 0..10 {
            tick(&mut e, &level, &blocks);
            let s = e.get(ID).unwrap();
            if s.removed {
                break;
            }
            top = s.bounding_box.max[1];
        }
        let s = e.get(ID).unwrap();
        assert!(s.removed);
        assert!(top < -49.0 && s.bounding_box.max[1] == top, "{top}");
    }

    /// In water it is gone, though there is air about it.
    #[test]
    fn spit_in_water_is_gone() {
        let (mut level, blocks) = hand_made();
        level.set_block(8, -50, 8, WATER);
        let mut e = entities();
        // (The water's top is at 8/9 of its block.)
        add(&mut e, SPIT, [8.5, -49.2, 8.5], [0.0, 0.0, 0.0], (0, 0));
        tick(&mut e, &level, &blocks);
        assert!(e.get(ID).unwrap().removed);
        // Over it, it stays.
        let mut e = entities();
        add(&mut e, SPIT, [8.5, -48.9, 8.5], [0.0, 0.0, 0.0], (0, 0));
        e.entities.get_mut(&ID).unwrap().no_gravity = true;
        tick(&mut e, &level, &blocks);
        assert!(!e.get(ID).unwrap().removed);
    }

    /// No gravity and nothing in its way on the client: it goes by its motion, through
    /// stone, turning halfway towards where it goes from where it pointed, the short way
    /// round; its trail begins where it was.
    #[test]
    fn a_bullet_flies_on_through_blocks_and_turns_halfway() {
        let (mut level, blocks) = hand_made();
        level.set_block(3, -50, 3, STONE);
        let mut e = entities();
        // Turned to -140.625 degrees (the byte -100).
        add(
            &mut e,
            BULLET,
            [2.9, -49.9, 3.5],
            [0.3, 0.0, 0.0],
            (-100, 0),
        );
        let y_from = mth::unpack_degrees(-100);
        tick(&mut e, &level, &blocks);
        let b = e.get(ID).unwrap();
        assert_eq!(b.position, [2.9 + 0.3, -49.9, 3.5]);
        assert_eq!(b.delta, [0.3, 0.0, 0.0]);
        assert!(!b.removed);
        // Towards +x: `atan2(z, x)` and a quarter turn, 90; the old yaw is taken a whole
        // turn on to be near it.
        let target = (mth::atan2(0.0, 0.3) * DEGREES) as f32 + 90.0;
        let old = y_from + 360.0;
        assert_eq!(b.old_rot.0, old);
        assert_eq!(b.y_rot, mth::lerp(0.5, old, target));
        let x_target = (mth::atan2(0.3, 0.0) * DEGREES) as f32 - 90.0;
        assert_eq!(b.x_rot, mth::lerp(0.5, 0.0, x_target));
        // Its trail is from where the tick began.
        assert_eq!(b.bullet_trail(), ([2.9, -49.9, 3.5], [0.3, 0.0, 0.0]));
        // At rest it keeps its turn.
        let mut e = entities();
        add(&mut e, BULLET, [2.9, -40.0, 3.5], [0.0; 3], (32, 16));
        tick(&mut e, &level, &blocks);
        let b = e.get(ID).unwrap();
        assert_eq!(
            (b.y_rot, b.x_rot),
            (mth::unpack_degrees(32), mth::unpack_degrees(16))
        );
    }

    include!("spit_bullet_golden.rs");

    /// `SpitBulletGolden`'s flights through the client's tick, every tick hashed as the
    /// game's own `LlamaSpit.tick` and `ShulkerBullet.tick` left them, with the prepared
    /// game's blocks (`RUTHENIUM_GAME_DIR`): a stone floor, a pool and short grass, water
    /// running off the pool and running lava.
    #[test]
    fn spit_and_bullets_fly_as_the_games_own() {
        let Some(dir) = std::env::var_os("RUTHENIUM_GAME_DIR") else {
            eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
            return;
        };
        let exports = std::path::PathBuf::from(dir).join("versions/26.3/exports");
        let blocks = Blocks::load(&exports).expect("block exports");
        let parse = |s: &str| crate::block::state::parse(s).unwrap_or_else(|| panic!("{s}"));
        let (stone, water, grass) = (
            parse("minecraft:stone"),
            parse("minecraft:water[level=0]"),
            parse("minecraft:short_grass"),
        );
        let mut level = Level::new(-64, 384);
        let chunks = -4..=3;
        for cx in chunks.clone() {
            for cz in chunks.clone() {
                level.add_empty_chunk(cx, cz);
            }
        }
        let span = chunks.start() * 16..(chunks.end() + 1) * 16;
        for x in span.clone() {
            for z in span.clone() {
                for y in 50..=60 {
                    level.set_block(x, y, z, stone);
                }
            }
        }
        for x in -8..8 {
            for z in 0..8 {
                if x >= 0 {
                    level.set_block(x, 61, z, water);
                    level.set_block(x, 62, z, water);
                } else {
                    level.set_block(x, 61, z, grass);
                }
            }
        }
        // Water running off the pool towards -z, and lava running towards +z beside it.
        for z in -4..0 {
            let running = parse(&format!("minecraft:water[level={}]", -z));
            for x in 0..8 {
                level.set_block(x, 61, z, running);
            }
        }
        for z in -3..0 {
            let running = parse(&format!("minecraft:lava[level={}]", 8 + 2 * z));
            for x in -6..0 {
                level.set_block(x, 61, z, running);
            }
        }
        let mut rng: u64 = 0x5370697442756c6c;
        let mut below = |n: i32| -> i32 {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 33) as i32 % n
        };
        let print: Option<(String, usize)> = std::env::var("SPIT_BULLET_CASE").ok().and_then(|v| {
            let (kind, case) = v.split_once(':')?;
            Some((kind.to_owned(), case.parse().ok()?))
        });
        let mut failed = Vec::new();
        for (kind, name, hashes, last) in [
            (SPIT, "spit", &SPIT_HASHES, SPIT_LAST),
            (BULLET, "bullet", &BULLET_HASHES, BULLET_LAST),
        ] {
            let spit = kind == SPIT;
            for (c, want_hash) in hashes.iter().enumerate() {
                let mut e = Entities::new(PLAYER, false);
                for cx in chunks.clone() {
                    for cz in chunks.clone() {
                        e.chunk_loaded(cx, cz);
                    }
                }
                let x = f64::from(below(1200) - 600) / 100.0;
                let y = 61.0 + f64::from(below(600)) / 100.0;
                let z = f64::from(below(1200) - 600) / 100.0;
                let across = f64::from(if spit { 1500 } else { 600 });
                let up = if spit { 1.0 } else { 0.6 };
                let mx = f64::from(below(2001) - 1000) / 1000.0 * across / 1000.0;
                let my = f64::from(below(2001) - 1000) / 1000.0 * up;
                let mz = f64::from(below(2001) - 1000) / 1000.0 * across / 1000.0;
                let y_rot = below(256) as i8;
                let x_rot = below(256) as i8;
                let no_gravity = below(6) == 0;
                add(&mut e, kind, [x, y, z], [mx, my, mz], (y_rot, x_rot));
                e.entities.get_mut(&ID).unwrap().no_gravity = no_gravity;
                let show = print
                    .as_ref()
                    .is_some_and(|(k, n)| k.as_str() == name && *n == c);
                let mut hash: u64 = 0xcbf29ce484222325;
                let mut mix = |v: u64| {
                    for b in v.to_le_bytes() {
                        hash ^= u64::from(b);
                        hash = hash.wrapping_mul(0x100000001b3);
                    }
                };
                for t in 0..SPIT_BULLET_TICKS {
                    if e.get(ID).unwrap().removed {
                        break;
                    }
                    if !spit && below(8) == 0 {
                        // A server update: a place and a motion.
                        let s = e.entities.get_mut(&ID).unwrap();
                        let p = s.position;
                        let at = [
                            p[0] + f64::from(below(201) - 100) / 1000.0,
                            p[1] + f64::from(below(201) - 100) / 1000.0,
                            p[2] + f64::from(below(201) - 100) / 1000.0,
                        ];
                        let d = [
                            f64::from(below(2001) - 1000) / 1000.0 * 0.6,
                            f64::from(below(2001) - 1000) / 1000.0 * 0.6,
                            f64::from(below(2001) - 1000) / 1000.0 * 0.6,
                        ];
                        s.set_pos(at);
                        s.delta = d;
                        e.moved(ID);
                    }
                    tick(&mut e, &level, &blocks);
                    let s = e.get(ID).unwrap();
                    for v in s.position.into_iter().chain(s.delta) {
                        mix(v.to_bits());
                    }
                    // (Java's floats' bits as ints, widened.)
                    for r in [s.y_rot, s.x_rot, s.old_rot.0, s.old_rot.1] {
                        mix(r.to_bits() as i32 as i64 as u64);
                    }
                    mix(u64::from(s.removed));
                    if show {
                        eprintln!(
                            "tick {t} {:?} {:?} [{}, {}, {}, {}] {}",
                            s.position,
                            s.delta,
                            s.y_rot,
                            s.x_rot,
                            s.old_rot.0,
                            s.old_rot.1,
                            s.removed
                        );
                    }
                }
                let s = e.get(ID).unwrap();
                if let Some(want) = last.get(c) {
                    let got = (
                        s.position,
                        s.delta,
                        [s.y_rot, s.x_rot, s.old_rot.0, s.old_rot.1],
                        s.removed,
                    );
                    if got != *want {
                        failed.push(format!("{name} {c}: got {got:?}\n  want {want:?}"));
                    }
                }
                if hash != *want_hash {
                    failed.push(format!("{name} {c}: the ticks differ"));
                }
            }
        }
        assert!(
            failed.is_empty(),
            "{} of {} cases differ (SPIT_BULLET_CASE=spit:<n> prints one):\n{}",
            failed.len(),
            2 * SPIT_BULLET_CASES,
            failed[..failed.len().min(8)].join("\n")
        );
    }
}
