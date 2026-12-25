//! What the game thread reads of the level for the debug screen's entries, and what it
//! asks of the server for its charts ([`crate::debug_screen`]).

use std::sync::atomic::Ordering;

use ruthenium_data::v26_3::registries::{EntityType, Fluid as FluidId};
use ruthenium_protocol::packets::configuration::RegistryTags;
use ruthenium_protocol::packets::play;

use super::Game;
use crate::block::state;
use crate::debug_screen::{DebugReadings, LookedAt, TickSample};
use crate::fluid::{Fluid, FluidState};
use crate::inventory::Hand;
use crate::pick::{self, FluidMode};
use crate::player::Env;

/// How far the camera's look is followed (`DebugEntryLookingAt.RANGE`).
const RANGE: f64 = 20.0;
/// `DebugSubscriptions.DEDICATED_SERVER_TICK_TIME` in its registry.
const TICK_TIME: i32 = 0;
/// The registries whose tags the entries list.
const TAGS_OF: [&str; 3] = [
    "minecraft:block",
    "minecraft:fluid",
    "minecraft:entity_type",
];

/// What the game thread keeps for the debug screen.
#[derive(Debug, Default)]
pub(super) struct DebugScreenGame {
    pub(super) shared: std::sync::Arc<crate::debug_screen::DebugShared>,
    tags: Vec<RegistryTags>,
    /// The server was told that its tick times are wanted.
    subscribed: bool,
    ticks: u32,
    sent: f32,
    received: f32,
}

impl DebugScreenGame {
    /// The server's tags, of the registries listed.
    pub(super) fn set_tags(&mut self, tags: &[RegistryTags]) {
        for t in tags.iter().filter(|t| TAGS_OF.contains(&&*t.registry)) {
            self.tags.retain(|k| k.registry != t.registry);
            self.tags.push(t.clone());
        }
    }

    /// The tags entry `id` of `registry` is in, sorted.
    fn tags_of(&self, registry: &str, id: Option<u32>) -> Vec<String> {
        let Some(id) = id.map(|i| i as i32) else {
            return Vec::new();
        };
        let mut names: Vec<String> = self
            .tags
            .iter()
            .filter(|t| t.registry == registry)
            .flat_map(|t| &t.tags)
            .filter(|(_, ids)| ids.contains(&id))
            .map(|(name, _)| name.clone())
            .collect();
        names.sort_unstable();
        names
    }

    /// A new login: another server knows nothing of what was asked
    /// (`ClientDebugSubscriber.clear`).
    pub(super) fn login(&mut self) {
        self.subscribed = false;
    }

    /// The subscription to the server's tick times, asked for while the fps charts are up:
    /// the packet when that has changed (`ClientDebugSubscriber.tick`, in the tick of the
    /// connection, before anything the player does).
    pub(super) fn subscription(&mut self) -> Option<Vec<u8>> {
        let ticks = self.shared.wants().ticks;
        if std::mem::replace(&mut self.subscribed, ticks) == ticks {
            return None;
        }
        let ids: &[i32] = if ticks { &[TICK_TIME] } else { &[] };
        Some(play::debug_subscription_request(ids))
    }

    /// `handleDebugSample`.
    pub(super) fn sample(&self, sample: &[i64]) {
        if let Ok(s) = TickSample::try_from(sample) {
            self.shared.samples().ticks.push(s);
        }
    }

    /// A ping request came back after `ms` (`PingDebugMonitor.onPongReceived`).
    pub(super) fn pong(&self, ms: i64) {
        if self.shared.wants().ping {
            self.shared.samples().ping.push(ms.max(0));
        }
    }
}

/// The name of a fluid's state and its properties, in their names' order.
fn fluid(f: FluidState) -> (&'static str, Vec<(&'static str, String)>) {
    let (id, flowing) = match f.fluid {
        Fluid::Empty => return (FluidId::Empty.name(), Vec::new()),
        Fluid::Water => (FluidId::Water, false),
        Fluid::FlowingWater => (FluidId::FlowingWater, true),
        Fluid::Lava => (FluidId::Lava, false),
        Fluid::FlowingLava => (FluidId::FlowingLava, true),
    };
    let mut properties = vec![("falling", f.falling.to_string())];
    if flowing {
        properties.push(("level", f.amount.to_string()));
    }
    (id.name(), properties)
}

impl Game {
    /// The connection's tick for the debug screen: the packets a second
    /// (`Connection.tickSecond`) and the bytes this tick brought.
    pub(super) fn debug_connection_tick(&mut self) {
        let d = &mut self.debug_screen;
        let traffic = self.connection.traffic();
        let bytes = traffic.bytes.swap(0, Ordering::Relaxed);
        d.shared.samples().bandwidth.push(i64::from(bytes));
        d.ticks += 1;
        if d.ticks.is_multiple_of(20) {
            // (`Mth.lerp(0.75F, count, average)`.)
            let step = |average: &mut f32, count: u32| {
                *average = count as f32 + 0.75 * (*average - count as f32);
            };
            step(&mut d.sent, traffic.sent.swap(0, Ordering::Relaxed));
            step(&mut d.received, traffic.received.swap(0, Ordering::Relaxed));
        }
    }

    /// The entries' readings after a tick, while they are wanted.
    pub(super) fn debug_readings(&self) {
        let d = &self.debug_screen;
        if !d.shared.wants().readings {
            return;
        }
        let (Some(w), Some(physics)) = (&self.world, &self.physics) else {
            return;
        };
        let p = &w.player;
        let env = Env {
            level: &w.level,
            blocks: &physics.blocks,
            tags: &self.tags,
            colliders: &[],
            others: None,
        };
        // `Entity.pick(20.0, 0.0F, withLiquids)`.
        let from = p.pick_eye_position();
        let view = pick::view_vector(p.x_rot, p.y_rot);
        let to = [0, 1, 2].map(|i| from[i] + view[i] * RANGE);
        let look = |mode| {
            let item = p.hand(Hand::Main).c.name;
            let hit = pick::clip(&env, from, to, mode, item, &w.fluid_shapes);
            (!hit.miss).then_some(hit.pos)
        };
        let block = look(FluidMode::None).map(|pos| {
            let s = w.level.block(pos[0], pos[1], pos[2]);
            LookedAt {
                pos,
                id: state::name(s),
                properties: state::properties(s)
                    .into_iter()
                    .map(|(k, v)| (k, v.to_owned()))
                    .collect(),
                tags: d.tags_of("minecraft:block", Some(state::block_id(s))),
            }
        });
        let fluid = look(FluidMode::Any).map(|pos| {
            let f = physics.blocks.fluid(w.level.block(pos[0], pos[1], pos[2]));
            let (id, properties) = fluid(f);
            LookedAt {
                pos,
                id,
                properties,
                tags: d.tags_of("minecraft:fluid", FluidId::from_name(id).map(|f| f.id())),
            }
        });
        // `Minecraft.crosshairPickEntity`.
        let entity = match self.debug_hit(w) {
            Some(pick::HitResult::Entity { id, .. }) => {
                w.entities.entity_or_part(id).and_then(|e| match e {
                    crate::entity::Touched::Entity(e) => {
                        EntityType::from_id(u32::try_from(e.entity_type).ok()?)
                    }
                    crate::entity::Touched::DragonPart(_) => Some(EntityType::EnderDragon),
                })
            }
            _ => None,
        }
        .map(|t| (t.name(), d.tags_of("minecraft:entity_type", Some(t.id()))));
        let [x, y, z] = p.position.map(|v| v.floor() as i32);
        let surface = w.level.highest(x, z, |s| !physics.blocks.is_air(s));
        let blocking = |tag: &'static str| {
            move |s: u32| self.tags.is(s, tag) || physics.blocks.fluid(s).fluid != Fluid::Empty
        };
        let motion = "minecraft:blocks_motion_in_heightmap";
        let bare = "minecraft:blocks_motion_in_heightmap_no_leaves";
        let heights = surface.and_then(|s| {
            Some([
                s,
                w.level.highest(x, z, blocking(motion))?,
                w.level.highest(x, z, blocking(bare))?,
            ])
        });
        let way = [0, 1, 2].map(|i| p.position[i] - p.old_position[i]);
        d.shared.publish(DebugReadings {
            brand: self.server_brand.clone(),
            sent: d.sent,
            received: d.received,
            block,
            fluid,
            entity,
            light: (w.level.sky_light(x, y, z), w.level.block_light(x, y, z)),
            heights,
            speed: way.iter().map(|v| v * v).sum::<f64>().sqrt(),
            entities: w.entities.len(),
            entity_sections: w
                .entities
                .iter()
                .map(|e| e.position.map(|v| (v.floor() as i32) >> 4))
                .collect::<std::collections::HashSet<_>>()
                .len(),
            simulation_distance: w.entities.simulation_distance,
            chunks: w.level.chunk_count(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fluids_state_reads_as_the_games() {
        let f = |fluid, amount, falling| FluidState {
            fluid,
            amount,
            falling,
        };
        let falling = |v: &str| ("falling", v.to_owned());
        assert_eq!(
            fluid(f(Fluid::Water, 8, false)),
            ("minecraft:water", vec![falling("false")])
        );
        assert_eq!(
            fluid(f(Fluid::FlowingLava, 6, true)),
            (
                "minecraft:flowing_lava",
                vec![falling("true"), ("level", "6".to_owned())]
            )
        );
    }

    #[test]
    fn the_tags_of_an_entry_are_the_last_the_server_sent() {
        let tags = |n: &str, ids: &[i32]| RegistryTags {
            registry: "minecraft:block".into(),
            tags: vec![(n.to_owned(), ids.to_vec()), ("a".into(), vec![1])],
        };
        let mut d = DebugScreenGame::default();
        d.set_tags(&[tags("old", &[1])]);
        d.set_tags(&[tags("new", &[1, 2])]);
        assert_eq!(d.tags_of("minecraft:block", Some(1)), ["a", "new"]);
        assert_eq!(d.tags_of("minecraft:block", Some(2)), ["new"]);
        assert!(d.tags_of("minecraft:fluid", Some(1)).is_empty());
    }
}
