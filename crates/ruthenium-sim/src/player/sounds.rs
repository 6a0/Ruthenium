//! The local player's own sounds that its state starts: a fall's, eating and
//! drinking, and the elytra's loop. They are kept as [`PlayerSound`]s for the session
//! to play ([`crate::sound::living`] has vanilla's rules).

use super::{Env, LocalPlayer};
use crate::item::{Class, Consumable, Stack, animation};
use crate::pick;
use crate::sound::living::{FallBlock, FallSound, Faller, block_below, fall_on, should_emit};
use crate::sound::{PlayerSound, UseSound};

impl LocalPlayer {
    /// `LocalPlayer.onSyncedDataUpdated(DATA_SHARED_FLAGS_ID)` (LocalPlayer.java:608):
    /// a glide that began since the last `aiStep` starts the elytra's sound. Run on
    /// every assignment of the flags from the server, and as the client changes one.
    pub(super) fn on_shared_flags(&mut self) {
        if self.fall_flying() && !self.was_fall_flying {
            self.sound(PlayerSound::ElytraStart);
        }
    }

    /// `ItemStack.onUseTick`'s consumable (ItemStack.java:1116), with the ticks left
    /// before this tick's count goes down.
    pub(super) fn use_tick_sounds(&mut self) {
        if let Some(c) = &self.use_item.c.consumable
            && should_emit(c.ticks(), self.use_remaining)
        {
            let c = c.clone();
            self.consume_sound(&c);
        }
    }

    /// `SpyglassItem.stopUsing`, for a spyglass let go of or held to its end.
    pub(super) fn spyglass_put_down(&mut self) {
        if self.use_item.c.class == Class::Spyglass {
            let event = "minecraft:item.spyglass.stop_using";
            self.sound(PlayerSound::Use(UseSound::player(self.position, event)));
        }
    }

    /// `BrushItem.onUseTick` (its dust isn't drawn): every tenth tick, a stroke is heard
    /// on the block looked at; looking away from any block, or at an entity before it,
    /// ends the use.
    pub(super) fn brush_use_tick(&mut self, env: &Env<'_>) {
        if !self.use_item.c.is("BrushItem") {
            return;
        }
        let looked_at = (self.use_remaining >= 0)
            .then(|| self.brushed_block(env))
            .flatten();
        let Some(pos) = looked_at else {
            self.release_using_item(env);
            return;
        };
        if (self.use_item.c.use_duration - self.use_remaining + 1) % 10 == 5 {
            let event = match env.blocks.name(env.state(pos)) {
                "minecraft:suspicious_sand" => "minecraft:item.brush.brushing.sand",
                "minecraft:suspicious_gravel" => "minecraft:item.brush.brushing.gravel",
                _ => "minecraft:item.brush.brushing.generic",
            };
            self.sound(PlayerSound::Use(UseSound::block(pos, event)));
        }
    }

    /// `BrushItem.calculateHitResult` (`ProjectileUtil.getHitResultOnViewVector`): the
    /// block whose collision shape the player looks at within its reach, unless an
    /// entity is before it.
    fn brushed_block(&self, env: &Env<'_>) -> Option<[i32; 3]> {
        let from = self.eye_position();
        let reach = self.attributes.block_interaction_range.value();
        let delta = pick::view_vector(self.x_rot, self.y_rot).map(|v| v * reach);
        let hit = pick::clip_collider(env, from, [0, 1, 2].map(|i| from[i] + delta[i]));
        if hit.miss {
            return None;
        }
        let search = (self.bounding_box())
            .expand_towards(delta)
            .inflate([1.0, 1.0, 1.0]);
        let entity = env.others.as_ref().and_then(|o| {
            pick::entity_hit(
                o.entities,
                o.players,
                self.entity_id,
                from,
                hit.location,
                &search,
                f64::MAX,
            )
        });
        entity.is_none().then_some(hit.pos)
    }

    /// `Consumable.onConsume` (Consumable.java:69): the last bite's sound.
    pub(crate) fn consumed(&mut self, c: &Consumable, _stack: &Stack) {
        self.consume_sound(c);
    }

    /// `emitParticlesAndSounds`' sound (`LocalPlayer.playSound`): at the feet.
    fn consume_sound(&mut self, c: &Consumable) {
        self.sound(PlayerSound::Consume {
            sound: c.sound.clone(),
            drink: c.animation == animation::DRINK,
            at: self.position,
        });
    }

    /// `Entity.checkFallDamage`'s `fallOn` (Entity.java:1595): the block the fall
    /// ends on, at the distance fallen.
    pub(super) fn fall_on(&mut self, env: &Env<'_>, state: u32) {
        let who = Faller {
            may_fly: self.abilities.may_fly,
            suppress_bounce: self.keys.shift,
            safe_fall_distance: self.attributes.safe_fall_distance.value(),
            fall_damage_multiplier: self.attributes.fall_damage_multiplier.value(),
        };
        let at = self.position;
        for s in fall_on(FallBlock::of(env.blocks, state), self.fall_distance, &who) {
            match s {
                FallSound::Event(event) => self.sound(PlayerSound::Plain { event, at }),
                FallSound::BlockBelow => {
                    let below = env.state(block_below(at));
                    if !self.data.silent && !env.blocks.is_air(below) {
                        self.sound(PlayerSound::BlockFall { state: below, at });
                    }
                }
                FallSound::FallenOn => self.sound(PlayerSound::BlockFall { state, at }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_data::v26_3::registries::DataComponentType as K;
    use ruthenium_protocol::item::{Component, ComponentPatch, ItemStack};
    use ruthenium_protocol::packets::play::{self, DataValue, SoundEventRef};

    use super::super::tests::{JUMP, NONE, elytra, player_types, standing, world};
    use super::super::{Env, flag};
    use super::*;
    use crate::inventory::Hand;
    use crate::sound::living::{BIG_FALL, SMALL_FALL};

    fn falls(p: &LocalPlayer) -> Vec<PlayerSound> {
        p.sounds
            .iter()
            .filter(|s| matches!(s, PlayerSound::Plain { .. } | PlayerSound::BlockFall { .. }))
            .cloned()
            .collect()
    }

    /// A drop lands with the fall's sound and the sound of the block under the feet;
    /// a short drop is silent, and one who may fly lands silently.
    #[test]
    fn a_landing_after_a_fall_sounds_by_its_height() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        for (game_type, height, want) in [
            (play::SURVIVAL, 10.0, Some(BIG_FALL)),
            (play::SURVIVAL, 6.0, Some(SMALL_FALL)),
            (play::SURVIVAL, 3.5, None),
            (play::CREATIVE, 10.0, None),
        ] {
            let mut p = standing(&env, game_type);
            p.position[1] += height;
            p.sounds.clear();
            for _ in 0..60 {
                p.tick(&env, NONE);
            }
            assert!(p.on_ground);
            let got = falls(&p);
            match want {
                None => assert!(got.is_empty(), "{height} {got:?}"),
                Some(event) => {
                    let at = p.position;
                    assert_eq!(
                        got,
                        [
                            PlayerSound::Plain { event, at },
                            PlayerSound::BlockFall { state: 1, at }
                        ],
                        "{height}"
                    );
                }
            }
        }
    }

    /// The loop starts once as the glide begins, not again as the server confirms
    /// it, and again for a new glide.
    #[test]
    fn a_glide_starts_the_elytras_loop_once() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let starts = |p: &LocalPlayer| {
            p.sounds
                .iter()
                .filter(|s| **s == PlayerSound::ElytraStart)
                .count()
        };
        let mut p = standing(&env, play::SURVIVAL);
        p.entity_id = 7;
        p.inventory.set(38, elytra());
        for keys in [JUMP, NONE, JUMP] {
            p.tick(&env, keys);
        }
        assert!(p.fall_flying());
        assert_eq!(starts(&p), 1);
        let types = player_types();
        let flags = types.player_fields().shared_flags.unwrap();
        // The server's copy of the flags, gliding: already started.
        p.set_data(&[(flags, DataValue::Byte(flag::FALL_FLYING as i8))], &types);
        p.tick(&env, NONE);
        assert_eq!(starts(&p), 1);
        // The server ends it, then starts it again after a tick.
        p.set_data(&[(flags, DataValue::Byte(0))], &types);
        p.tick(&env, NONE);
        assert_eq!(starts(&p), 1);
        p.set_data(&[(flags, DataValue::Byte(flag::FALL_FLYING as i8))], &types);
        assert_eq!(starts(&p), 2);
    }

    fn drink() -> Stack {
        crate::item::Items::default().stack(&ItemStack {
            item: ruthenium_data::v26_3::registries::Item::Potion.id() as i32,
            count: 1,
            patch: ComponentPatch {
                added: vec![(
                    K::Consumable.id() as i32,
                    Component::Consumable {
                        consume_seconds: 1.6,
                        animation: crate::item::animation::DRINK,
                        sound: SoundEventRef::Direct {
                            id: "minecraft:entity.generic.drink".into(),
                            range: None,
                        },
                        has_consume_particles: false,
                    },
                )],
                removed: Vec::new(),
                ..Default::default()
            },
        })
    }

    /// A 32-tick drink is heard after its first 7 ticks, each fourth tick, by the
    /// ticks left before the tick counts down (24, 20 ... 4), and on past 0 until the
    /// server ends the use (the client never completes it itself); the server's
    /// `USE_ITEM_COMPLETE` makes the last sip.
    #[test]
    fn drinking_sips_every_fourth_tick_after_the_wait() {
        let (level, blocks, tags) = world();
        let env = Env {
            level: &level,
            blocks: &blocks,
            tags: &tags,
            colliders: &[],
            others: None,
        };
        let mut p = standing(&env, play::SURVIVAL);
        p.inventory.set_hand(Hand::Main, drink());
        p.start_using_item(Hand::Main);
        assert_eq!(p.use_remaining, 32);
        let mut heard = Vec::new();
        for _ in 0..40 {
            let before = p.use_remaining;
            p.sounds.clear();
            p.tick(&env, NONE);
            for s in &p.sounds {
                if let PlayerSound::Consume { drink, sound, .. } = s {
                    assert!(drink);
                    assert_eq!(
                        sound.event().as_deref(),
                        Some("minecraft:entity.generic.drink")
                    );
                    heard.push(before);
                }
            }
        }
        assert_eq!(heard, [24, 20, 16, 12, 8, 4, 0, -4]);
        p.sounds.clear();
        p.complete_using_item(&env);
        assert!(matches!(
            p.sounds.as_slice(),
            [PlayerSound::Consume { drink: true, .. }]
        ));
    }
}
