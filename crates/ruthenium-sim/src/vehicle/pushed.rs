//! A piston or a shulker box's lid moving an entity the client doesn't control
//! (`Entity.move` with `MoverType.PISTON` or `SHULKER_BOX` on the client). Vanilla's
//! client pushes every entity in the way, not only the ones it simulates; the server's
//! next update for the rest puts them where they are, and their interpolation takes the
//! push in (`recordMovement`) so that it doesn't pull them back meanwhile.
//!
//! What the move leaves out for an entity with no [`Body`] (mobs, other players,
//! projectiles, minecarts): its stuck speed and the effects of the blocks it was pushed
//! through (velocity, stuck speed and fire, which the server's updates set), the
//! supporting block kept between moves (found again when a honey block asks), a
//! remote player sneaking down scaffolding, the server's step height when it differs
//! from the type's, and an arrow starting to fall once a push frees it
//! (`AbstractArrow.move`).

use super::*;

impl Entity {
    /// `canSimulateMovement` of an entity the local player doesn't control: what both
    /// sides move (`MoveSimulationType.SERVER_AND_CLIENT`): dropped items, orbs, TNT,
    /// falling blocks and projectiles.
    pub(crate) fn simulated_on_client(&self) -> bool {
        self.info.loose.is_some() || self.info.projectile
    }

    /// `Entity.move` for a push (`kind` is a piston's or a lid's) of an entity the
    /// client doesn't control: blocks and `env`'s colliders stop it, a living one steps
    /// up, the ground is found only when it moved up or down, and only what the client
    /// also moves bounces.
    pub(crate) fn pushed_move(
        &mut self,
        env: &Env<'_>,
        kind: MoverType,
        delta: [f64; 3],
        game_time: i64,
    ) {
        let free = |b: &Aabb| env.no_collision(b);
        if self.goes_through_everything() {
            self.set_pos(add(self.position, delta));
            self.apply_predicted_movement(delta, &free);
            if let Some(body) = self.body.as_deref_mut() {
                body.horizontal_collision = false;
                body.vertical_collision = false;
                body.vertical_collision_below = false;
            }
            return;
        }
        let mut delta = delta;
        if kind == MoverType::Piston {
            delta = self.limit_piston_movement(delta, game_time);
            if delta.iter().all(|v| v.to_bits() == 0) {
                return;
            }
        }
        if let Some(body) = self.body.as_deref_mut() {
            let stuck = body.stuck_speed_multiplier;
            if length_sqr(stuck) > 1.0E-7 {
                if kind != MoverType::Piston {
                    delta = [
                        delta[0] * stuck[0],
                        delta[1] * stuck[1],
                        delta[2] * stuck[2],
                    ];
                }
                body.stuck_speed_multiplier = [0.0; 3];
                self.delta = [0.0; 3];
            }
        }
        let who = self.pushed_who();
        let movement = collide(
            env,
            &self.bounding_box,
            delta,
            self.pushed_step(),
            self.on_ground,
            who,
        );
        let len = length_sqr(movement);
        // (A push is too short for the fall-distance check of a move of a block or
        // more.)
        if len > 1.0E-7 || length_sqr(delta) - len < 1.0E-7 {
            let from = self.position;
            self.set_pos(add(from, movement));
            // `recordMovement`: both sides make a piston's or a lid's moves.
            self.apply_predicted_movement(movement, &free);
            let to = self.position;
            if let Some(body) = self.body.as_deref_mut() {
                let moves = &mut body.movement_this_tick;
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
        }
        let equal = |a: f64, b: f64| (b - a).abs() < 9.999999747378752E-6;
        let x_collision = !equal(delta[0], movement[0]);
        let z_collision = !equal(delta[2], movement[2]);
        let moved_vertically = delta[1].abs() > 0.0;
        let vertical_collision = delta[1] != movement[1];
        if moved_vertically {
            // `setOnGroundWithMovement`; otherwise the server's word stands.
            self.on_ground = vertical_collision && delta[1] < 0.0;
        }
        if self.body.is_some() {
            let body = self.body_mut();
            body.horizontal_collision = x_collision || z_collision;
            if moved_vertically {
                body.vertical_collision = vertical_collision;
                body.vertical_collision_below = vertical_collision && delta[1] < 0.0;
                self.check_supporting_block(env, movement);
            }
            if self.simulated_on_client()
                && (moved_vertically && self.body().vertical_collision
                    || self.body().horizontal_collision)
            {
                let effect_state = env.state(self.on_pos(env, 0.2));
                self.restitute(env, effect_state, x_collision, z_collision, movement);
            }
        }
        let f = f64::from(if self.body.is_some() {
            self.block_speed_factor(env)
        } else {
            self.plain_block_speed_factor(env)
        });
        self.delta = [self.delta[0] * f, self.delta[1], self.delta[2] * f];
    }

    /// `getBlockSpeedFactor` of one with no body: the block it is in, else the one under
    /// it (a living one's movement efficiency at its default, 0).
    fn plain_block_speed_factor(&self, env: &Env<'_>) -> f32 {
        let here_state = env.state(self.block_position());
        let here = env.blocks.speed_factor(here_state);
        let name = env.blocks.name(here_state);
        if name == "minecraft:water" || name == "minecraft:bubble_column" || f64::from(here) != 1.0
        {
            return here;
        }
        let p = self.position;
        env.blocks.speed_factor(env.state([
            mth::floor(p[0]),
            mth::floor(p[1] - f64::from(0.500001_f32)),
            mth::floor(p[2]),
        ]))
    }

    /// `maxUpStep`: a living one's step height (the server's for one with a body, else
    /// its type's), nothing for the rest.
    fn pushed_step(&self) -> f32 {
        if !self.living() {
            return 0.0;
        }
        match self.body.as_deref() {
            Some(b) => b.attributes.step_height.value() as f32,
            None => self
                .default_attribute("minecraft:step_height")
                .unwrap_or(0.6) as f32,
        }
    }

    /// The entity as a collision query's entity.
    fn pushed_who(&self) -> Who {
        if self.body.is_some() {
            return self.who();
        }
        Who {
            bottom: self.position[1],
            descending: false,
            fall_distance: 0.0,
            walks_on_powder_snow: false,
            stands_on_lava: false,
            xz: [self.position[0], self.position[2]],
        }
    }

    /// `mainSupportingBlockPos`: kept by one with a body; for the rest found as
    /// `checkSupportingBlock` finds it when the server says it is on the ground.
    pub(crate) fn pushed_supporting_block(&self, env: &Env<'_>) -> Option<[i32; 3]> {
        if self.body.is_some() {
            return self.supporting_block();
        }
        if !self.on_ground {
            return None;
        }
        let b = self.bounding_box;
        let area = Aabb {
            min: [b.min[0], b.min[1] - 1.0E-6, b.min[2]],
            max: [b.max[0], b.min[1], b.max[2]],
        };
        find_supporting_block(env, &area, self.position, self.pushed_who())
    }

    /// `applyEffectsFromBlocks(from, to)` after a piston's push, for one with a body (as
    /// the client simulates it or not); the rest are left to the server.
    pub(crate) fn pushed_effects_between(&mut self, env: &Env<'_>, from: [f64; 3], to: [f64; 3]) {
        if self.body.is_none() {
            return;
        }
        let simulated = self.simulated_on_client();
        self.apply_effects_of(
            env,
            &[Movement {
                from,
                to,
                asked: None,
            }],
            simulated,
        );
    }

    /// `removeLatestMovementRecording`.
    pub(crate) fn pushed_remove_latest_movement_recording(&mut self) {
        if let Some(b) = self.body.as_deref_mut() {
            b.movement_this_tick.pop();
        }
    }
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn length_sqr(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}
