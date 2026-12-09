//! Rain as the client sees it: the levels the server's game events set, and where it
//! falls (`Level.precipitationAt`): a column open to the sky (full sky light: no block
//! above that dampens light or closes the face between it and the next), with nothing
//! above in the motion-blocking heightmap, in a biome warm enough for rain.
//!
//! Movement reads the server's: a riptide trident needs water or rain. What the client
//! makes of the weather for itself (the rain's splashes and sound, drips, a lightning
//! rod's sparks) follows the weather drawn: the Weather Changer's, faded in and out
//! ([`WeatherLook`]), or the server's.

use crate::biome::Precipitation;
use crate::blocks::{BlockTags, Blocks};
use crate::world::Level;
use ruthenium_javamath::mth;

/// `ClientboundGameEventPacket` events that set the weather.
pub const START_RAINING: u8 = 1;
pub const STOP_RAINING: u8 = 2;
pub const RAIN_LEVEL_CHANGE: u8 = 7;
pub const THUNDER_LEVEL_CHANGE: u8 = 8;

/// A level's rain and thunder (`Level.rainLevel`, `thunderLevel`; the client sets
/// the previous tick's values with them, so the levels never blend).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Weather {
    pub rain: f32,
    pub thunder: f32,
    /// `canHaveWeather`: a dimension with sky light, no ceiling, not the End.
    pub possible: bool,
}

impl Weather {
    /// For a dimension (`Level.canHaveWeather`).
    pub fn new(has_sky_light: bool, has_ceiling: bool, dimension: &str) -> Weather {
        Weather {
            possible: has_sky_light && !has_ceiling && dimension != "minecraft:the_end",
            ..Weather::default()
        }
    }

    /// `handleGameEvent`'s weather events; `false` for any other event.
    pub fn game_event(&mut self, event: u8, param: f32) -> bool {
        match event {
            // Starting sets the level to 0 and stopping to 1: the level changes that
            // follow in the same tick put them right.
            START_RAINING => self.rain = 0.0,
            STOP_RAINING => self.rain = 1.0,
            RAIN_LEVEL_CHANGE => self.rain = clamp(param),
            THUNDER_LEVEL_CHANGE => self.thunder = clamp(param),
            _ => return false,
        }
        true
    }

    /// `isRaining`: above 0.2 (the float level against the double 0.2).
    pub fn is_raining(&self) -> bool {
        self.possible && f64::from(self.rain) > 0.2
    }

    /// `isThundering`: thunder times rain above 0.9.
    pub fn is_thundering(&self) -> bool {
        self.possible && f64::from(self.thunder * self.rain) > 0.9
    }
}

/// The rain and thunder levels drawn ([`WeatherLook`]) as of the tick before and the
/// tick (`oRainLevel`, `rainLevel`, `oThunderLevel`, `thunderLevel`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherLevels {
    pub rain: [f32; 2],
    pub thunder: [f32; 2],
}

impl WeatherLevels {
    /// The rain level and the thunder level `partial` of the way through the tick
    /// (`getRainLevel`, `getThunderLevel`: thunder counts as far as it rains).
    pub fn at(&self, partial: f32) -> (f32, f32) {
        let rain = ruthenium_javamath::mth::lerp(partial, self.rain[0], self.rain[1]);
        let thunder = ruthenium_javamath::mth::lerp(partial, self.thunder[0], self.thunder[1]);
        (rain, thunder * rain)
    }
}

/// How far a drawn level moves in a tick: the server's own step as its weather
/// changes (`ServerLevel.advanceWeatherCycle`, ServerLevel.java:761-771).
pub const WEATHER_STEP: f32 = 0.01;

/// The Weather Changer's rain and thunder as the client draws them: the levels it asks
/// for (its goal), reached a hundredth a tick from wherever the drawn levels stand, as
/// the server's own weather comes and goes; turned off, the drawn levels go back the
/// same way to the server's, and from there are the server's again. A new level starts
/// at the goal. Where the level can have no weather it is the server's.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WeatherLook {
    /// Rain and thunder asked for, 0 to 1; none: the server's.
    goal: Option<[f32; 2]>,
    /// The levels drawn while they are not the server's.
    levels: Option<WeatherLevels>,
}

impl WeatherLook {
    /// What the Weather Changer asks for now (none while it is off).
    pub fn set_goal(&mut self, goal: Option<[f32; 2]>) {
        self.goal = goal.map(|g| g.map(clamp));
    }

    /// A new level: drawn at the goal from its first tick, or as the server has it.
    pub fn restart(&mut self) {
        self.levels = self.goal.map(|[rain, thunder]| WeatherLevels {
            rain: [rain; 2],
            thunder: [thunder; 2],
        });
    }

    /// One tick of the level whose weather the server has as `server`.
    pub fn tick(&mut self, server: &Weather) {
        if !server.possible || (self.goal.is_none() && self.levels.is_none()) {
            self.levels = None;
            return;
        }
        let theirs = [server.rain, server.thunder];
        let goal = self.goal.unwrap_or(theirs);
        let now = self.levels.map_or(theirs, |l| [l.rain[1], l.thunder[1]]);
        let step = |from: f32, to: f32| {
            if (to - from).abs() <= WEATHER_STEP {
                to
            } else {
                from + WEATHER_STEP.copysign(to - from)
            }
        };
        let next = [step(now[0], goal[0]), step(now[1], goal[1])];
        self.levels = (self.goal.is_some() || next != theirs).then_some(WeatherLevels {
            rain: [now[0], next[0]],
            thunder: [now[1], next[1]],
        });
    }

    /// The levels drawn while they are not the server's.
    pub fn levels(&self) -> Option<WeatherLevels> {
        self.levels
    }

    /// `server` with the levels drawn as of the tick.
    pub fn applied(&self, server: Weather) -> Weather {
        match self.levels {
            Some(l) => Weather {
                rain: l.rain[1],
                thunder: l.thunder[1],
                ..server
            },
            None => server,
        }
    }
}

/// `Mth.clamp` to 0..1 (NaN stays NaN).
fn clamp(v: f32) -> f32 {
    if v < 0.0 { 0.0 } else { v.min(1.0) }
}

/// The chance a thunderstorm strikes a chunk the server ticks, each tick: one in this
/// many (`ServerLevel.tickThunder`, ServerLevel.java:553).
pub const THUNDER_CHANCE: i32 = 100_000;
/// The chunks thunder strikes in around a player: within this many chunks
/// (`DistanceManager.naturalSpawnChunkCounter`, a `FixedPlayerDistanceChunkTracker(8)`),
/// and among those, ones whose middle is nearer than 128 blocks
/// (`ChunkMap.playerIsCloseEnoughForSpawning`).
const THUNDER_CHUNKS: i32 = 8;
const THUNDER_REACH_SQR: f64 = 16384.0;

/// The chunks around `position` in which the server's storm would strike
/// (`ServerChunkCache.tickSpawningChunk` → `tickThunder`): those its spawning counts
/// (within 8 chunks either way, the middle nearer than 128 blocks) that are also in the
/// simulation distance (`inEntityTickingRange`), in rows; none around a spectator.
pub fn thunder_chunks(position: [f64; 3], simulation_distance: i32) -> Vec<(i32, i32)> {
    let reach = THUNDER_CHUNKS.min(simulation_distance.max(0));
    let (cx, cz) = (mth::floor(position[0]) >> 4, mth::floor(position[2]) >> 4);
    let mut out = Vec::new();
    for z in cz - reach..=cz + reach {
        for x in cx - reach..=cx + reach {
            // `euclideanDistanceSquared`: from the chunk's middle (block 8).
            let dx = f64::from(x * 16 + 8) - position[0];
            let dz = f64::from(z * 16 + 8) - position[2];
            if dx * dx + dz * dz < THUNDER_REACH_SQR {
                out.push((x, z));
            }
        }
    }
    out
}

/// The sky's flashes (`ClientLevel.skyFlashTime`), and the lightning the Weather
/// Changer's storm makes for itself where the server's sky has none.
///
/// What is drawn of a flash follows the weather drawn: a storm the server has, drawn as
/// clear or rain, does not flash (its bolts stay: they are the world's, and set fire). A
/// storm drawn where the server has none strikes about as often as the server's would
/// around the player: each tick, one chance in 100000 per chunk the server would strike
/// in ([`thunder_chunks`]). Such a bolt is the client's alone: it flashes, sounds its
/// thunder and is drawn, and nothing is sent or changed in the level.
#[derive(Debug, Clone, PartialEq)]
pub struct Lightning {
    /// `skyFlashTime`.
    sky_flash: i32,
    /// The drawn storm's own bolts, where they struck.
    bolts: Vec<([f64; 3], crate::entity::lightning::Bolt)>,
    random: ruthenium_javamath::random::JavaRandom,
    /// The drawn storm strikes by itself (the Weather Changer's Lightning setting).
    pub drawn_strikes: bool,
}

impl Default for Lightning {
    fn default() -> Lightning {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i64);
        Lightning::new(seed)
    }
}

impl Lightning {
    pub fn new(seed: i64) -> Lightning {
        Lightning {
            sky_flash: 0,
            bolts: Vec::new(),
            random: ruthenium_javamath::random::JavaRandom::new(seed),
            drawn_strikes: true,
        }
    }

    /// A bolt flashed (`setSkyFlashTime(2)`).
    pub fn flash(&mut self) {
        self.sky_flash = crate::entity::lightning::SKY_FLASH_TICKS;
    }

    /// `ClientLevel.tick`: the flash runs down (ClientLevel.java:306-308), frozen or not.
    pub fn level_tick(&mut self) {
        if self.sky_flash > 0 {
            self.sky_flash -= 1;
        }
    }

    /// A new level: no flash, no bolts of its own.
    pub fn restart(&mut self) {
        self.sky_flash = 0;
        self.bolts.clear();
    }

    /// `skyFlashTime` as drawn: none while a storm the server has is drawn as no storm
    /// (`server` is the server's weather, `drawn` the one drawn).
    pub fn shown(&self, server: &Weather, drawn: &Weather) -> i32 {
        if server.is_thundering() && !drawn.is_thundering() {
            0
        } else {
            self.sky_flash
        }
    }

    /// The drawn storm's own bolts as `tickEntities` would tick them, into `out` (their
    /// flashes are taken here), then a new strike where the storm is drawn and the
    /// server has none (`tickThunder` for each of `chunks`, the chunks around the player
    /// it would strike in; rain must fall where it strikes, `isRainingAt` by the drawn
    /// weather). The new bolt ticks from the next tick, as a bolt the server sends.
    pub fn drawn_tick(
        &mut self,
        sky: &Sky<'_>,
        server: &Weather,
        chunks: impl FnOnce() -> Vec<(i32, i32)>,
        out: &mut Vec<crate::entity::lightning::BoltEvent>,
    ) {
        let mut flashed = false;
        self.bolts.retain_mut(|(position, bolt)| {
            let tick = bolt.tick(false);
            flashed |= tick.flash;
            if tick.sounds.is_some() || tick.flash {
                out.push(crate::entity::lightning::BoltEvent {
                    position: *position,
                    tick,
                });
            }
            !tick.discard
        });
        if flashed {
            self.flash();
        }
        if !self.drawn_strikes || server.is_thundering() || !sky.weather.is_thundering() {
            return;
        }
        // One draw for all the chunks: below their number, it names the one struck.
        let draw = self.random.next_int(THUNDER_CHANCE);
        if draw as usize >= ((2 * THUNDER_CHUNKS + 1) * (2 * THUNDER_CHUNKS + 1)) as usize {
            return;
        }
        let chunks = chunks();
        let Some(&(cx, cz)) = chunks.get(draw as usize) else {
            return;
        };
        // `getBlockRandomPos`'s place in the chunk, then `findLightningTargetAround`:
        // the top of the column (lightning rods and the living in it aside).
        let x = cx * 16 + self.random.next_int(16);
        let z = cz * 16 + self.random.next_int(16);
        if !sky.level.has_chunk(cx, cz) {
            return;
        }
        let mut y = sky.motion_blocking_height(x, z);
        if y == sky.level.min_y() - 1 {
            y += 2;
        }
        if !sky.is_raining_at([x, y, z]) {
            return;
        }
        let seed =
            (i64::from(self.random.next(32)) << 32).wrapping_add(i64::from(self.random.next(32)));
        // `Vec3.atBottomCenterOf`.
        let position = [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5];
        self.bolts
            .push((position, crate::entity::lightning::Bolt::new(seed)));
    }

    /// The drawn storm's bolts, to draw.
    pub fn bolt_records(&self) -> impl Iterator<Item = crate::entity::lightning::BoltRecord> + '_ {
        self.bolts
            .iter()
            .map(|(position, bolt)| crate::entity::lightning::BoltRecord {
                position: *position,
                seed: bolt.seed(),
            })
    }
}

/// The blocks and tags weather reads.
#[derive(Debug, Clone, Copy)]
pub struct Sky<'a> {
    pub level: &'a Level,
    /// The weather it rains by: the level's (the server's), or for what the client makes
    /// of it for itself, the one drawn ([`WeatherLook::applied`]).
    pub weather: Weather,
    pub blocks: &'a Blocks,
    pub tags: &'a BlockTags,
}

impl Sky<'_> {
    /// `Level.isRainingAt`.
    pub fn is_raining_at(&self, pos: [i32; 3]) -> bool {
        self.precipitation_at(pos) == Precipitation::Rain
    }

    /// `Level.precipitationAt`.
    pub fn precipitation_at(&self, pos: [i32; 3]) -> Precipitation {
        if !self.weather.is_raining()
            || !self.can_see_sky(pos)
            || self.motion_blocking_height(pos[0], pos[2]) > pos[1]
        {
            return Precipitation::None;
        }
        let sea_level = self.level.biomes.sea_level;
        self.level.biome(pos).precipitation_at(pos, sea_level)
    }

    /// `canSeeSky`: full sky light, which only comes straight down. The light is the
    /// one the column's sky light sources give (`ChunkSkyLightSources`): every block
    /// from the highest occluded edge up. A column in no chunk is lit.
    pub fn can_see_sky(&self, pos: [i32; 3]) -> bool {
        pos[1] >= self.lowest_sky_source(pos[0], pos[2])
    }

    /// `ChunkSkyLightSources.getLowestSourceY` for a column: the lowest y sky light
    /// reaches unblocked, from the top of its highest section that isn't all air down
    /// to the first occluded edge; `i32::MIN` when it reaches the bottom.
    fn lowest_sky_source(&self, x: i32, z: i32) -> i32 {
        let level = self.level;
        let Some(top) = level.top_filled_section(x, z, |s| self.blocks.is_air(s)) else {
            return i32::MIN;
        };
        let Some(top) = top else {
            return i32::MIN;
        };
        let mut above = 0;
        let mut y = level.min_y() + (top as i32 + 1) * 16;
        while y > level.min_y() {
            y -= 1;
            let below = level.block(x, y, z);
            if self.blocks.sky_edge_occluded(above, below) {
                return y + 1;
            }
            above = below;
        }
        i32::MIN
    }

    /// `getHeight(MOTION_BLOCKING)`: one above the highest block in the
    /// `blocks_motion_in_heightmap` tag or with a fluid; the level's bottom where there
    /// is none or no chunk.
    pub fn motion_blocking_height(&self, x: i32, z: i32) -> i32 {
        let level = self.level;
        let bottom = level.min_y();
        if !level.has_chunk(x >> 4, z >> 4) {
            return bottom;
        }
        let blocks = |s: u32| {
            self.tags.is(s, "minecraft:blocks_motion_in_heightmap")
                || !self.blocks.fluid(s).is_empty()
        };
        (bottom..bottom + level.height())
            .rev()
            .find(|&y| blocks(level.block(x, y, z)))
            .map_or(bottom, |y| y + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruthenium_prepare::exporters::{BlockPhysics, ShapeData, StatePhysics};

    #[test]
    fn rain_starts_above_a_fifth() {
        let mut w = Weather::new(true, false, "minecraft:overworld");
        let mut level = 0.0f32;
        for _ in 0..19 {
            level += 0.01;
            assert!(w.game_event(RAIN_LEVEL_CHANGE, level));
        }
        // 0.19000001 is above 0.19, and not above 0.2.
        assert!(!w.is_raining());
        level += 0.01;
        w.game_event(RAIN_LEVEL_CHANGE, level);
        assert!(w.is_raining());
        // Starting sets it to 0, stopping to 1; levels clamp to 0..1.
        w.game_event(START_RAINING, 0.0);
        assert_eq!(w.rain, 0.0);
        w.game_event(STOP_RAINING, 0.0);
        assert_eq!(w.rain, 1.0);
        w.game_event(RAIN_LEVEL_CHANGE, 3.0);
        assert_eq!(w.rain, 1.0);
        w.game_event(THUNDER_LEVEL_CHANGE, -1.0);
        assert_eq!(w.thunder, 0.0);
        assert!(!w.is_thundering());
        w.game_event(THUNDER_LEVEL_CHANGE, 1.0);
        assert!(w.is_thundering());
        assert!(!w.game_event(3, 0.0));
    }

    #[test]
    fn no_weather_without_a_sky_or_in_the_end() {
        for (sky, ceiling, dimension, possible) in [
            (true, false, "minecraft:overworld", true),
            (false, false, "minecraft:the_nether", false),
            (true, true, "x:roofed", false),
            (true, false, "minecraft:the_end", false),
        ] {
            let mut w = Weather::new(sky, ceiling, dimension);
            w.game_event(RAIN_LEVEL_CHANGE, 1.0);
            assert_eq!(w.is_raining(), possible, "{dimension}");
        }
    }

    /// States 0 air, 1 stone (dampens light), 2 granite (no light effect), 3 polished
    /// granite (dampens light by 1), 4 diorite (shuts the sky out with its lower
    /// face).
    fn world() -> (Level, Blocks, BlockTags) {
        let cube = |full| ShapeData {
            coords: [vec![0.0, 1.0], vec![0.0, 1.0], vec![0.0, 1.0]],
            full: vec![full],
        };
        let state = |light_dampening, occlusion: [u32; 2]| StatePhysics {
            shape: 0,
            flags: 0,
            friction: 0.6,
            speed_factor: 1.0,
            jump_factor: 1.0,
            bounce: 0.0,
            fluid: 0,
            sturdy: 0,
            offset: None,
            outline: 0,
            interaction_shape: 0,
            interaction: 0,
            destroy_time: 0.0,
            light_dampening,
            light_emission: 0,
            light_shape: false,
            occlusion: [occlusion[0], occlusion[1], 0, 0, 0, 0],
        };
        let blocks = Blocks::new(&BlockPhysics {
            shapes: vec![cube(false), cube(true)],
            states: vec![
                state(0, [0, 0]),
                state(15, [1, 1]),
                state(0, [0, 0]),
                state(1, [0, 0]),
                state(0, [1, 0]),
            ],
        });
        let mut level = Level::new(-64, 384);
        level.add_empty_chunk(0, 0);
        level.weather = Weather::new(true, false, "minecraft:overworld");
        level.weather.rain = 1.0;
        level.biomes.climates = std::sync::Arc::new(vec![crate::biome::Climate::PLAINS]);
        let mut tags = BlockTags::new();
        tags.set(
            "minecraft:blocks_motion_in_heightmap",
            ["minecraft:stone", "minecraft:granite"],
        );
        (level, blocks, tags)
    }

    #[test]
    fn rain_falls_to_the_open_sky() {
        let at = |level: &Level, blocks: &Blocks, tags: &BlockTags, y: i32| {
            Sky {
                level,
                weather: level.weather,
                blocks,
                tags,
            }
            .is_raining_at([4, y, 4])
        };
        let (mut level, blocks, tags) = world();
        for state in 0..5 {
            level.set_block(4, 70, 4, 0);
            level.set_block(4, 71, 4, state);
            // Below and in the block; above it, the sky.
            let covered = state == 1 || state == 2 || state == 3 || state == 4;
            assert_eq!(!covered, at(&level, &blocks, &tags, 60), "state {state}");
            assert!(at(&level, &blocks, &tags, 72), "state {state}");
        }
        // A block of rain (air) over the roof's top; under the ground nothing.
        level.set_block(4, 71, 4, 0);
        assert!(at(&level, &blocks, &tags, 60));
        // 0.2 as a float is above the double 0.2: raining; 0.19 isn't.
        level.weather.rain = 0.2;
        assert!(at(&level, &blocks, &tags, 60));
        level.weather.rain = 0.19;
        assert!(!at(&level, &blocks, &tags, 60));
    }

    #[test]
    fn thunder_strikes_in_the_chunks_the_server_would_strike_in() {
        // Within 8 chunks either way, the middle nearer than 128 blocks: from a chunk's
        // middle, the 193 chunks less than 8 away; the simulation distance narrows it.
        let middle = [8.0, 64.0, 8.0];
        assert_eq!(thunder_chunks(middle, 12).len(), 193);
        assert_eq!(thunder_chunks(middle, 8).len(), 193);
        assert_eq!(thunder_chunks(middle, 2).len(), 25);
        assert_eq!(thunder_chunks(middle, 0), vec![(0, 0)]);
        // Off the middle the circle moves with the player, the square with its chunk.
        let edge = thunder_chunks([15.9, 64.0, -0.1], 12);
        assert!(
            edge.contains(&(8, 0)) && !edge.contains(&(-8, 0)),
            "{edge:?}"
        );
        assert!(
            edge.iter()
                .all(|&(x, z)| x.abs() <= 8 && (z + 1).abs() <= 8)
        );
    }

    #[test]
    fn the_sky_flashes_as_the_weather_drawn_lets_it() {
        let mut l = Lightning::new(1);
        let clear = Weather::new(true, false, "minecraft:overworld");
        let storm = Weather {
            rain: 1.0,
            thunder: 1.0,
            ..clear
        };
        let rain = Weather {
            thunder: 0.0,
            ..storm
        };
        assert_eq!(l.shown(&clear, &clear), 0);
        // A bolt's flash: two ticks of the level's.
        l.flash();
        assert_eq!(l.shown(&clear, &clear), 2);
        l.level_tick();
        assert_eq!(l.shown(&clear, &clear), 1);
        // The server's storm drawn as clear or rain: no flash; drawn as a storm, or a bolt
        // under the server's clear sky: the flash.
        assert_eq!(l.shown(&storm, &clear), 0);
        assert_eq!(l.shown(&storm, &rain), 0);
        assert_eq!(l.shown(&storm, &storm), 1);
        assert_eq!(l.shown(&clear, &storm), 1);
        assert_eq!(l.shown(&rain, &clear), 1);
        l.level_tick();
        l.level_tick();
        assert_eq!(l.shown(&storm, &storm), 0);
        l.flash();
        l.restart();
        assert_eq!(l.shown(&clear, &clear), 0);
    }

    #[test]
    fn a_storm_drawn_under_a_clear_sky_strikes_by_itself_as_often_as_the_servers() {
        let (mut level, blocks, tags) = world();
        level.set_block(3, 70, 5, 1);
        level.weather.rain = 0.0;
        let server = level.weather;
        let drawn = Weather {
            rain: 1.0,
            thunder: 1.0,
            ..server
        };
        let sky = |weather| Sky {
            level: &level,
            weather,
            blocks: &blocks,
            tags: &tags,
        };
        // As many chunks as there can be, all the one loaded: one chance in 100000 for
        // each, a tick.
        let all = || vec![(0, 0); 17 * 17];
        let run = |l: &mut Lightning, sky: &Sky<'_>, server: &Weather, ticks: u32| {
            let (mut strikes, mut flashed, mut sounds) = (Vec::new(), 0, 0);
            for _ in 0..ticks {
                let mut out = Vec::new();
                l.drawn_tick(sky, server, all, &mut out);
                strikes.extend(l.bolts.iter().filter(|b| b.1.is_new()).map(|b| b.0));
                sounds += out.iter().filter(|e| e.tick.sounds.is_some()).count();
                if l.shown(server, &sky.weather) > 0 {
                    flashed += 1;
                }
                l.level_tick();
            }
            (strikes, flashed, sounds)
        };
        let mut l = Lightning::new(7);
        let (strikes, flashed, sounds) = run(&mut l, &sky(drawn), &server, 100_000);
        // 289 in 100000 a tick: about 289 strikes in 100000 ticks.
        assert!((240..340).contains(&strikes.len()), "{}", strikes.len());
        // Each sounds once, from its first tick on (the last may not have ticked yet).
        let unticked = l.bolts.iter().filter(|b| b.1.is_new()).count();
        assert_eq!(sounds + unticked, strikes.len());
        assert!(flashed >= 2 * sounds, "{flashed} ticks flashed");
        // Where it struck: in the chunk, on top of what is there (the stone at 3, 70, 5),
        // at a block's bottom middle.
        for p in &strikes {
            assert!(
                (0.0..16.0).contains(&p[0]) && (0.0..16.0).contains(&p[2]),
                "{p:?}"
            );
            assert_eq!(p[0].fract(), 0.5);
            let want = if (p[0], p[2]) == (3.5, 5.5) {
                71.0
            } else {
                -64.0
            };
            assert_eq!(p[1], want, "{p:?}");
        }
        // Not where the server has a storm of its own, nor where none is drawn, nor when
        // told not to, nor where no rain falls (a desert).
        let mut l = Lightning::new(7);
        assert_eq!(run(&mut l, &sky(drawn), &drawn, 20_000).0.len(), 0);
        assert_eq!(run(&mut l, &sky(server), &server, 20_000).0.len(), 0);
        let rain = Weather {
            thunder: 0.0,
            ..drawn
        };
        assert_eq!(run(&mut l, &sky(rain), &server, 20_000).0.len(), 0);
        l.drawn_strikes = false;
        assert_eq!(run(&mut l, &sky(drawn), &server, 20_000).0.len(), 0);
        let mut desert = level.clone();
        // (Its neighbours too: the biome a block is in can be a neighbour's.)
        for (x, z) in [
            (-1, -1),
            (-1, 0),
            (-1, 1),
            (0, -1),
            (0, 1),
            (1, -1),
            (1, 0),
            (1, 1),
        ] {
            desert.add_empty_chunk(x, z);
        }
        desert.biomes.climates =
            std::sync::Arc::new(vec![crate::biome::Climate::new(false, 2.0, None)]);
        let dry = Sky {
            level: &desert,
            weather: drawn,
            blocks: &blocks,
            tags: &tags,
        };
        let mut l = Lightning::new(7);
        let (strikes, flashed, _) = run(&mut l, &dry, &server, 20_000);
        assert_eq!((strikes.len(), flashed), (0, 0));
    }

    #[test]
    fn the_drawn_weather_fades_a_hundredth_a_tick_and_back_to_the_servers() {
        let mut server = Weather::new(true, false, "minecraft:overworld");
        let mut look = WeatherLook::default();
        // Nothing asked: the server's, untouched.
        look.tick(&server);
        assert_eq!(look.levels(), None);
        assert_eq!(look.applied(server), server);
        // A storm asked for under a clear sky: both levels climb a hundredth a tick, the
        // tick before kept for the frames between.
        look.set_goal(Some([1.0, 1.0]));
        look.tick(&server);
        let l = look.levels().unwrap();
        assert_eq!((l.rain, l.thunder), ([0.0, 0.01], [0.0, 0.01]));
        assert_eq!(l.at(0.5), (0.005, 0.005 * 0.005));
        look.tick(&server);
        assert_eq!(look.levels().unwrap().rain, [0.01, 0.02]);
        for _ in 0..200 {
            look.tick(&server);
        }
        let l = look.levels().unwrap();
        assert_eq!((l.rain, l.thunder), ([1.0; 2], [1.0; 2]));
        assert_eq!(look.applied(server).rain, 1.0);
        assert!(look.applied(server).is_thundering());
        // Rain without thunder: only the thunder goes, from where it stands.
        look.set_goal(Some([1.0, 0.0]));
        look.tick(&server);
        assert_eq!(look.levels().unwrap().thunder, [1.0, 0.99]);
        // Turned off: back to the server's (it rains a little meanwhile), then the
        // server's from there on.
        look.set_goal(None);
        server.rain = 0.5;
        let mut ticks = 0;
        while look.levels().is_some() {
            look.tick(&server);
            ticks += 1;
            assert!(ticks < 200);
        }
        // (The thunder's 99 hundredths, and a last step for the floats' rounding.)
        assert_eq!(ticks, 100);
        assert_eq!(look.applied(server), server);
        // A new level starts at the goal; without one, at the server's.
        look.set_goal(Some([1.0, 0.0]));
        look.restart();
        assert_eq!(look.levels().unwrap().rain, [1.0, 1.0]);
        look.set_goal(None);
        look.restart();
        assert_eq!(look.levels(), None);
        // Where there can be no weather, none is drawn.
        look.set_goal(Some([1.0, 1.0]));
        look.tick(&Weather::new(true, false, "minecraft:the_end"));
        assert_eq!(look.levels(), None);
    }
}
