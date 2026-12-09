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
