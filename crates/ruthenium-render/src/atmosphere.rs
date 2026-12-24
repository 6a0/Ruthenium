//! What the air does to a frame: the fog's colour and reach, the sky's colours and
//! where its sun stands, and what the light map is made from. All of it comes from the
//! dimension's environment attributes as the time of day, the weather and the biomes
//! around the camera move them, read once a tick and blended between ticks as 26.3's
//! camera reads them, and worked out as its `FogRenderer`, `SkyRenderer` and
//! `LightmapRenderStateExtractor` do.
//!
//! Inside water, lava or powder snow the fog is the medium's (found by
//! `terrain::medium`), and with the player's eyes in water the frame is tinted by a
//! picture of it ([`WaterOverlay`]).
//!
//! The effects on the player that change the view are here too ([`EffectSight`]):
//! Blindness and Darkness draw the fog in, darken its colour and hide the sky; Darkness
//! dims the light map and makes it pulse; Night Vision (or a conduit's power under
//! water) lights it and lifts the fog's colour.
//!
//! Not here yet: a boss's fog changes nothing.

use std::sync::Arc;
use std::time::Instant;

use ruthenium_data::v26_3::registries::MobEffect;
use ruthenium_javamath::mth;
use ruthenium_sim::attributes::{Attribute, AttributeSystem, BiomeWeights, Probe, Sample, Value};
use ruthenium_sim::biome::zoomed_cell;
use ruthenium_sim::effect::{INFINITE, Sight};
use ruthenium_sim::environment::Environment;
use ruthenium_sim::player::Pose;
use ruthenium_sim::scene::{ClockSample, Frame, Scene};

use crate::clouds::CloudLook;
use crate::sky::{EndFlashSky, EndSky, OverworldSky, Sky};
use crate::terrain::{CameraPose, LightmapInputs};

/// Degrees to radians, as the game's single-precision constant.
const RADIANS: f32 = 0.017_453_292;

/// The fog of one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fog {
    /// Its colour; the alpha scales how much of it there is.
    pub colour: [f32; 4],
    /// Where the fog of the place starts and where it is complete, in blocks from the
    /// camera in a straight line.
    pub environmental: [f32; 2],
    /// The same for the fog at the edge of the view, in blocks sideways or in height,
    /// whichever is more.
    pub render_distance: [f32; 2],
    /// Where the sky's fog is complete.
    pub sky_end: f32,
}

impl Fog {
    /// No fog at any distance.
    pub const NONE: Fog = Fog {
        colour: [0.0; 4],
        environmental: [f32::MAX; 2],
        render_distance: [f32::MAX; 2],
        sky_end: f32::MAX,
    };

    /// The fog of the place and the fog at the edge of the view as the shaders take
    /// them: each [`fog_line`] of its range.
    pub fn lines(&self) -> [[f32; 2]; 2] {
        [fog_line(self.environmental), fog_line(self.render_distance)]
    }
}

/// A fog that is none up to `start`, all from `end` and in a straight line between
/// (vanilla's linear fog), as the scale and bias with which the shaders work it out in
/// one multiply-add: the amount at a distance `d` is `clamp(d * scale + bias, 0, 1)`
/// (`fog.glsl`). Worked out in double precision, so that each is the nearest single.
///
/// A start at `f32::MAX` or beyond is no fog at all ([`Fog::NONE`]): nothing. An end at
/// or before the start is vanilla's fog that is all there just past the start: a line
/// so steep that it is all there 2^-64 of a block past it. An end that is infinitely
/// far off never brings any fog.
pub fn fog_line([start, end]: [f32; 2]) -> [f32; 2] {
    // A power of two, so that its product with a start is exact.
    const STEEP: f64 = 18_446_744_073_709_551_616.0;
    if start.is_nan() || start >= f32::MAX {
        return [0.0, 0.0];
    }
    let start = f64::from(start.max(f32::MIN));
    let end = f64::from(end);
    if end > start {
        let scale = 1.0 / (end - start);
        [scale as f32, (-start * scale) as f32]
    } else {
        [STEEP as f32, (-start * STEEP) as f32]
    }
}

/// What the camera is in (`FogType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Medium {
    #[default]
    Air,
    Water,
    Lava,
    PowderSnow,
}

/// What the field of view shrinks to in water and lava, with FOV Effects all the way up.
const FLUID_FOV: f32 = 0.857_142_87;

impl Medium {
    /// What the field of view is multiplied by; `effects` is the FOV Effects option, 0
    /// to 1.
    pub fn fov_scale(self, effects: f32) -> f32 {
        match self {
            Medium::Water | Medium::Lava => 1.0 + effects * (FLUID_FOV - 1.0),
            Medium::Air | Medium::PowderSnow => 1.0,
        }
    }

    /// Nothing of the sky is drawn from inside it.
    fn hides_sky(self) -> bool {
        matches!(self, Medium::Lava | Medium::PowderSnow)
    }
}

/// `GameType.SPECTATOR`'s id.
const SPECTATOR: i32 = 3;

/// The picture of water in front of a player whose eyes are in it
/// (`ScreenEffectRenderer.submitWater`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterOverlay {
    /// What the picture is multiplied by, 0xAARRGGBB.
    pub colour: u32,
    /// How far it has slid, in its own widths and heights, as the player turns.
    pub offset: [f32; 2],
}

impl WaterOverlay {
    /// With light `light` (0 to 15) at the eyes in a dimension of that ambient light.
    pub fn new(light: i32, ambient: f32, y_rot: f32, x_rot: f32) -> WaterOverlay {
        let v = light as f32 / 15.0;
        let curved = v / (4.0 - 3.0 * v);
        let brightness = curved + ambient * (1.0 - curved);
        let channel = (brightness * 255.0).floor() as u32 & 0xFF;
        // A tenth of it is there.
        let alpha = (0.1_f32 * 255.0).floor() as u32;
        WaterOverlay {
            colour: alpha << 24 | channel << 16 | channel << 8 | channel,
            offset: [-y_rot / 64.0, x_rot / 64.0],
        }
    }
}

/// What a frame's fog is worked out from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FogInputs {
    pub medium: Medium,
    /// The render distance in chunks.
    pub view_distance: i32,
    /// The attributes at the camera: `fog_color`, `sky_color`, `sunrise_sunset_color`,
    /// `sun_angle` in degrees, the fog's and the sky fog's distances, and water's.
    pub fog_colour: [f32; 3],
    pub sky_colour: [f32; 3],
    pub sunrise: [f32; 4],
    pub sun_angle: f32,
    pub fog_start: f32,
    pub fog_end: f32,
    pub sky_fog_end: f32,
    pub water_fog_colour: [f32; 3],
    pub water_fog_start: f32,
    pub water_fog_end: f32,
    pub rain: f32,
    pub thunder: f32,
    /// How far the rain has drawn the fog in, 0 to 1 ([`rain_fog_target`]).
    pub rain_fog: f32,
    /// The direction the camera looks along.
    pub forward: [f32; 3],
    pub camera_y: f64,
    /// The level's floor, and whether it is a flat world's.
    pub min_y: i32,
    pub flat: bool,
    pub spectator: bool,
    pub fire_resistance: bool,
    /// How well the player sees under water, 0 to 1.
    pub water_vision: f32,
    /// The effects on the player that change the fog.
    pub effects: EffectSight,
}

/// The effects on the player that change the view, as of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EffectSight {
    /// Blindness: its ticks left, or [`INFINITE`].
    pub blindness: Option<i32>,
    /// Darkness: how far it has eased in, 0 to 1.
    pub darkness: Option<f32>,
    /// Night Vision: how strong it is (`GameRenderer.nightVisionScale`), 0 to 1.
    pub night_vision: Option<f32>,
}

impl EffectSight {
    /// The player's effects `partial` of the way from the tick to the next.
    pub fn of(sight: &Sight, partial: f32) -> EffectSight {
        EffectSight {
            blindness: sight.blindness,
            darkness: sight.darkness.map(|b| b.at(partial)),
            night_vision: sight
                .night_vision
                .map(|left| night_vision_scale(left, partial)),
        }
    }

    /// `doesMobEffectBlockSky`: no sky is drawn while blind or in the dark
    /// (`Camera.java:138`, `LevelRenderer.addSkyPass`).
    pub fn hides_sky(&self) -> bool {
        self.blindness.is_some() || self.darkness.is_some()
    }
}

/// How strong Night Vision is with `left` ticks of it (`GameRenderer.nightVisionScale`):
/// all of it, flickering in its last 10 seconds.
pub fn night_vision_scale(left: i32, partial: f32) -> f32 {
    if left == INFINITE || left > 200 {
        1.0
    } else {
        0.7 + mth::sin(f64::from(
            (left as f32 - partial) * std::f32::consts::PI * 0.2,
        )) * 0.3
    }
}

/// How far Darkness lowers the light map this frame (`calculateDarknessScale`, times
/// the Darkness Pulsing option): `gamma` is its blend factor times the option, and it
/// pulses with the player's age, once every 80 ticks.
pub fn darkness_scale(gamma: f32, option: f32, tick_count: i32, partial: f32) -> f32 {
    let darkness = 0.45 * gamma;
    let pulse = mth::cos(f64::from(
        (tick_count as f32 - partial) * std::f32::consts::PI * 0.025,
    ));
    (pulse * darkness).max(0.0) * option
}

/// What the light map's night vision is (`nightVisionEffectIntensity`): Night
/// Vision's strength, else how well the player sees under water while a conduit
/// powers them, else nothing.
pub fn night_vision_factor(effects: &EffectSight, conduit_power: bool, water_vision: f32) -> f32 {
    match effects.night_vision {
        Some(scale) => scale,
        None if water_vision > 0.0 && conduit_power => water_vision,
        None => 0.0,
    }
}

/// Where an effect on the player has the fog, if one does: its start, its end, where
/// the sky's fog ends and where the clouds' does (`BlindnessFogEnvironment`,
/// `DarknessFogEnvironment`). Lava's and powder snow's fogs come before them; they
/// come before water's and the air's, Blindness before Darkness.
pub fn effect_fog(medium: Medium, view_distance: i32, effects: &EffectSight) -> Option<[f32; 4]> {
    if matches!(medium, Medium::Lava | Medium::PowderSnow) {
        return None;
    }
    let reach = (view_distance * 16) as f32;
    let lerp = |t: f32, a: f32, b: f32| a + t * (b - a);
    if let Some(left) = effects.blindness {
        let d = if left == INFINITE {
            5.0
        } else {
            lerp((left as f32 / 20.0).min(1.0), reach, 5.0)
        };
        return Some([d * 0.25, d, d * 0.8, d * 0.8]);
    }
    let blend = effects.darkness?;
    let d = lerp(blend, reach, 15.0);
    Some([d * 0.75, d, d, d])
}

/// How dark an effect makes the fog's colour, given the void's darkness
/// (`getModifiedDarkness`): Blindness all of it until its last second, Darkness as far
/// as it has eased in.
fn effect_darkness(effects: &EffectSight, darkness: f32) -> f32 {
    if let Some(left) = effects.blindness {
        if left != INFINITE && left <= 19 {
            (left as f32 / 20.0).max(darkness)
        } else {
            1.0
        }
    } else if let Some(blend) = effects.darkness {
        blend.max(darkness)
    } else {
        darkness
    }
}

fn lerp3(t: f32, a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| (b[i] - a[i]) * t + a[i])
}

fn rgb24(colour: u32) -> [f32; 3] {
    [
        (colour >> 16 & 0xFF) as f32 / 255.0,
        (colour >> 8 & 0xFF) as f32 / 255.0,
        (colour & 0xFF) as f32 / 255.0,
    ]
}

/// The colour of the air's fog (`AtmosphericFogEnvironment.getBaseColor`): the fog's
/// own, towards the glow of a sunrise when the camera looks at it, then towards the
/// sky's colour the nearer the sky's fog ends.
fn air_colour(i: &FogInputs) -> [f32; 3] {
    let mut colour = i.fog_colour;
    if i.view_distance >= 4 {
        // The sun's side of the sky: west once it is past its height.
        let side = if mth::sin(f64::from(i.sun_angle * RADIANS)) > 0.0 {
            -1.0
        } else {
            1.0
        };
        let towards = i.forward[0] * side;
        let glow = i.sunrise[3];
        if towards > 0.0 && glow > 0.0 {
            colour = lerp3(
                towards * glow,
                colour,
                [i.sunrise[0], i.sunrise[1], i.sunrise[2]],
            );
        }
    }
    // The sky as the weather dims it, a second time over what its attribute says.
    let mut sky = i.sky_colour;
    if i.rain > 0.0 {
        let (dim, dim_blue) = (1.0 - i.rain * 0.5, 1.0 - i.rain * 0.4);
        sky = [
            (sky[0] * dim).clamp(0.0, 1.0),
            (sky[1] * dim).clamp(0.0, 1.0),
            (sky[2] * dim_blue).clamp(0.0, 1.0),
        ];
    }
    if i.thunder > 0.0 {
        sky = sky.map(|c| (c * (1.0 - i.thunder * 0.5)).clamp(0.0, 1.0));
    }
    let chunks = (i.sky_fog_end / 16.0).min(i.view_distance as f32);
    let near = chunks / 32.0;
    let near = if near < 0.0 {
        0.25
    } else if near > 1.0 {
        1.0
    } else {
        0.25 + near * (1.0 - 0.25)
    };
    let mix = 1.0 - f64::from(near).powf(0.25) as f32;
    lerp3(mix, colour, sky)
}

/// A frame's fog (`FogRenderer.setupFog` and `computeFogColor`).
pub fn fog(i: &FogInputs) -> Fog {
    let reach = (i.view_distance * 16) as f32;
    let (colour, start, end, sky_end) = match i.medium {
        Medium::Air => {
            let start = i.fog_start + -160.0 * i.rain_fog;
            let least = i.fog_end.min(96.0);
            let end = least.max(i.fog_end + -256.0 * i.rain_fog);
            (air_colour(i), start, end, reach.min(i.sky_fog_end))
        }
        Medium::Water => {
            let end = i.water_fog_end * i.water_vision.max(0.25);
            (i.water_fog_colour, i.water_fog_start, end, end)
        }
        Medium::Lava => {
            let (start, end) = if i.spectator {
                (-8.0, reach * 0.5)
            } else if i.fire_resistance {
                (0.0, 5.0)
            } else {
                (0.25, 1.0)
            };
            (rgb24(0x99_1900), start, end, end)
        }
        Medium::PowderSnow => {
            let (start, end) = if i.spectator {
                (-8.0, reach * 0.5)
            } else {
                (0.0, 2.0)
            };
            (rgb24(0x9F_BBCC), start, end, end)
        }
    };
    let (start, end, sky_end) = match effect_fog(i.medium, i.view_distance, &i.effects) {
        Some([start, end, sky_end, _]) => (start, end, sky_end),
        None => (start, end, sky_end),
    };
    // Towards the level's floor the void darkens everything but lava and snow, and so
    // do Blindness and Darkness.
    let onset = if i.flat { 1.0_f32 } else { 32.0 };
    let darkness = ((onset + i.min_y as f32 - i.camera_y as f32) / onset).clamp(0.0, 1.0);
    let darkness = effect_darkness(&i.effects, darkness);
    let mut colour = colour;
    if darkness > 0.0 && !matches!(i.medium, Medium::Lava | Medium::PowderSnow) {
        let brightness = (1.0 - darkness) * (1.0 - darkness);
        colour = colour.map(|c| c * brightness);
    }
    // Under water the colour is lifted to full strength by how well the player sees,
    // elsewhere by Night Vision unless Darkness is there.
    let lift = match i.effects.night_vision {
        _ if i.medium == Medium::Water => i.water_vision,
        Some(scale) if i.effects.darkness.is_none() => scale,
        _ => 0.0,
    };
    if colour.iter().all(|c| *c != 0.0) {
        let scale = 1.0 / colour[0].max(colour[1]).max(colour[2]);
        colour = colour.map(|c| c + lift * (c * scale - c));
    }
    let span = (reach / 10.0).clamp(4.0, 64.0);
    Fog {
        colour: [colour[0], colour[1], colour[2], 1.0],
        environmental: [start, end],
        render_distance: [reach - span, reach],
        sky_end,
    }
}

/// What the rain draws the fog in towards: all the way under an open sky where it
/// rains, half where the biome has no rain, not at all with less than sky light 8
/// (`AtmosphericFogEnvironment.updateRainFogState`).
pub fn rain_fog_target(rain: f32, sky_light: u8, precipitation: bool) -> f32 {
    let open = ((f32::from(sky_light) - 8.0) / 7.0).clamp(0.0, 1.0);
    rain * open * if precipitation { 1.0 } else { 0.5 }
}

/// What a running time's shift was worked out for: the time chosen, the clock it
/// shifts and the level it was in.
type TimeShiftKey = (i64, Option<i32>, u64);

/// What a caller chooses about the air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtmosphereOptions {
    /// The terrain is fogged (on unless said otherwise). The sky's own fog stays.
    pub fog: bool,
    /// Block light flickers (on unless said otherwise). Off, two frames of one place
    /// and time are the same picture.
    pub flicker: bool,
    /// The Brightness option, 0 to 1.
    pub brightness: f32,
    /// The Cloud Distance option, in chunks: where the clouds' fog ends at the most.
    pub cloud_range: u32,
    /// The Darkness Pulsing option (`darknessEffectScale`), 0 to 1: how much of the
    /// Darkness effect's dimming and pulse the light map shows.
    pub darkness_effects: f32,
    /// What modules change about the light, the time and the weather drawn (none unless
    /// said otherwise).
    pub overrides: LookOverrides,
    /// The Hide Lightning Flashes option (`hideLightningFlashes`): the sky never flashes
    /// (`ClientLevel.getSkyFlashTime` is 0); the bolts are still drawn.
    pub hide_lightning_flashes: bool,
}

impl Default for AtmosphereOptions {
    fn default() -> AtmosphereOptions {
        AtmosphereOptions {
            fog: true,
            flicker: true,
            brightness: 0.5,
            cloud_range: 128,
            darkness_effects: 1.0,
            overrides: LookOverrides::default(),
            hide_lightning_flashes: false,
        }
    }
}

/// How the world is drawn in place of how the server has it: the Fullbright, Time
/// Changer and Weather Changer modules. Drawing only: the level, the simulation and
/// everything sent keep the server's time and weather (rain drives riptide), and none
/// of this reaches the light engine. `None` everywhere (the default) is vanilla's
/// picture, unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LookOverrides {
    /// The light map's brightness factor in place of the Brightness option (whose
    /// "Bright" is 1.0): 10.0 is a gamma of 1000%. It gives way to Darkness as that
    /// sets in ([`lightmap_brightness`]).
    pub fullbright: Option<f32>,
    /// The time of day the sky and the light are drawn at, in ticks from 0 to 23999
    /// (6000 is noon): the dimension's clock at that time of its current day
    /// ([`drawn_clocks`]).
    pub time_of_day: Option<i64>,
    /// The time drawn runs on from [`Self::time_of_day`] as the server's clock does
    /// (its rate, a frozen game, its daylight cycle and `/time` alike): the server's
    /// clock shifted by what lay between the two when the time was chosen
    /// ([`running_clocks`]). Otherwise it stands still.
    pub time_runs: bool,
}

/// The light map's brightness factor (`LightmapRenderStateExtractor.java:67-70`): the
/// Brightness option less what Darkness takes (its blend factor times the Darkness
/// Pulsing option), `max(0, gamma - darkness)`. Fullbright's
/// strength stands in for the option, and gives way to Darkness as it sets in: with
/// Darkness all there the factor is vanilla's, so the effect is never lifted.
pub fn lightmap_brightness(option: f32, fullbright: Option<f32>, darkness: f32) -> f32 {
    let gamma = match fullbright {
        Some(strength) => strength + (option - strength) * darkness.clamp(0.0, 1.0),
        None => option,
    };
    (gamma - darkness).max(0.0)
}

/// `clocks` with the dimension's `clock` at `time_of_day` (ticks, 0 to 23999) of the
/// day it is on, into `out` (emptied first): the timelines then give the attributes of
/// that time, and the moon its phase of the server's day. A clock the server never set
/// counts as at 0 ticks (`ClientClockManager`), and is added. The other clocks are
/// as they are.
pub fn drawn_clocks(
    clocks: &[ClockSample],
    clock: Option<i32>,
    time_of_day: i64,
    out: &mut Vec<ClockSample>,
) {
    out.clear();
    out.extend_from_slice(clocks);
    let Some(id) = clock else {
        return;
    };
    let at = |total: i64| total - total.rem_euclid(24_000) + time_of_day.rem_euclid(24_000);
    match out.iter_mut().find(|c| c.clock == id) {
        Some(c) => {
            c.total_ticks = at(c.total_ticks);
            c.partial_tick = 0.0;
        }
        None => out.push(ClockSample {
            clock: id,
            total_ticks: at(0),
            partial_tick: 0.0,
            rate: 1.0,
        }),
    }
}

/// `clocks` with the dimension's `clock` running `offset` ticks ahead of the server's
/// (its partial tick and rate as they are), into `out` (emptied first). Without that
/// clock in `clocks` (the server never set it) they are copied as they are.
pub fn running_clocks(
    clocks: &[ClockSample],
    clock: Option<i32>,
    offset: i64,
    out: &mut Vec<ClockSample>,
) {
    out.clear();
    out.extend_from_slice(clocks);
    if let Some(c) = out.iter_mut().find(|c| Some(c.clock) == clock) {
        c.total_ticks += offset;
    }
}

/// What the Time Changer's running time is ahead of the dimension's `clock` in
/// `clocks` (behind, if less than 0) when it is `time_of_day`: the chosen time of the
/// server's current day less the server's time. `None` without that clock.
pub fn running_offset(clocks: &[ClockSample], clock: Option<i32>, time_of_day: i64) -> Option<i64> {
    let c = clocks.iter().find(|c| Some(c.clock) == clock)?;
    Some(time_of_day.rem_euclid(24_000) - c.total_ticks.rem_euclid(24_000))
}

/// `Level.canHaveWeather`: a dimension with sky light, no ceiling, not the End.
fn can_have_weather(frame: &Frame) -> bool {
    let environment = &frame.environment;
    environment.has_skylight && !environment.has_ceiling && &*frame.dimension != "minecraft:the_end"
}

/// The rain level and the thunder level drawn `partial` of the way through the tick
/// (`getRainLevel`, `getThunderLevel`: thunder counts as far as it rains): the
/// server's, or the Weather Changer's as the session fades it, where the level can have
/// weather.
pub fn weather_levels(frame: &Frame, partial: f32) -> (f32, f32) {
    match frame.drawn_weather {
        Some(drawn) if can_have_weather(frame) => drawn.at(partial),
        _ => (frame.rain, frame.thunder * frame.rain),
    }
}

/// What a frame looks like for the air it is seen through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub fog: Fog,
    pub sky: Sky,
    pub lightmap: LightmapInputs,
    pub water: Option<WaterOverlay>,
    /// What the sky's light lacks to its full strength, as of the tick (`getSkyDarken`).
    pub sky_darken: i32,
    /// The clouds' colour and height, and where they have faded out.
    pub clouds: CloudLook,
    pub cloud_fog_end: f32,
}

/// Where the clouds have faded out (`FogData.cloudEnd`): in the air at the Cloud
/// Distance or where the `cloud_fog_end_distance` attribute says, if that is nearer;
/// inside anything else where its fog is complete.
pub fn cloud_fog_end(medium: Medium, range: u32, attribute: f32, environmental_end: f32) -> f32 {
    match medium {
        Medium::Air => ((range * 16) as f32).min(attribute),
        Medium::Water | Medium::Lava | Medium::PowderSnow => environmental_end,
    }
}

fn float(v: Value) -> f32 {
    v.float()
}

fn rgb(v: Value) -> [f32; 3] {
    v.rgb()
}

fn argb(v: Value) -> [f32; 4] {
    v.argb()
}

/// The air of the level being drawn, from one frame to the next.
#[derive(Debug)]
pub(crate) struct Atmosphere {
    /// The dimension's environment and its attributes, compiled.
    environment: Option<Arc<Environment>>,
    system: Option<AttributeSystem>,
    /// The sun's turn and the moon's phase over the camera as last drawn, 0 to 1: what a
    /// clock shows.
    pub day: f32,
    pub moon: f32,
    /// The biome of a chunk that is not loaded.
    plains: u16,
    probe: Probe,
    /// The level and the tick the probe was last moved on at.
    epoch: u64,
    tick: Option<u64>,
    rain_fog: f32,
    last_frame: Option<Instant>,
    /// How much brighter or darker block light is than usual, and the generator it
    /// wanders by.
    flicker: f32,
    random: u64,
    /// What the light map was last made from: it changes once a tick.
    lightmap: LightmapInputs,
    /// The clocks as the Time Changer has them (kept for their room).
    clocks: Vec<ClockSample>,
    /// A running time's shift from the server's clock, and the time chosen, the clock
    /// and the level it was taken for.
    time_shift: Option<(TimeShiftKey, i64)>,
}

impl Atmosphere {
    pub fn new() -> Atmosphere {
        Atmosphere {
            environment: None,
            system: None,
            plains: 0,
            probe: Probe::default(),
            epoch: 0,
            tick: None,
            rain_fog: 0.0,
            last_frame: None,
            flicker: 0.0,
            random: 0x9E37_79B9_7F4A_7C15,
            lightmap: LightmapInputs::default(),
            clocks: Vec::new(),
            time_shift: None,
            day: 0.0,
            moon: 0.0,
        }
    }

    /// A number from 0 up to 1.
    fn chance(&mut self) -> f32 {
        // xorshift64*: the game's own generator for this is seeded from the clock.
        self.random ^= self.random >> 12;
        self.random ^= self.random << 25;
        self.random ^= self.random >> 27;
        (self.random.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32
    }

    /// The look of the frame `frame` seen from `camera`, which is in `medium`, `partial`
    /// of the way from its tick to the next, at `now`.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        frame: &Frame,
        partial: f32,
        camera: &CameraPose,
        medium: Medium,
        scene: &Scene,
        view_distance: i32,
        now: Instant,
        options: &AtmosphereOptions,
    ) -> Look {
        let environment = &frame.environment;
        if !self
            .environment
            .as_ref()
            .is_some_and(|e| Arc::ptr_eq(e, environment))
            || self.epoch != frame.epoch
        {
            // `Level.canHaveWeather`.
            self.system = Some(AttributeSystem::new(environment, can_have_weather(frame)));
            self.plains = environment
                .biomes
                .iter()
                .position(|b| b.id == "minecraft:plains")
                .unwrap_or(0) as u16;
            self.environment = Some(environment.clone());
            self.epoch = frame.epoch;
            self.probe.reset();
            self.tick = None;
            // (Nothing eases by the time since another level's last frame.)
            self.last_frame = None;
            self.rain_fog = 0.0;
            self.flicker = 0.0;
        }
        let block = camera.position.map(|c| c.floor() as i32);
        let dims = scene.with_terrain(|t| t.dims());
        let overrides = &options.overrides;
        let (rain, thunder) = weather_levels(frame, partial);
        let clock = environment.default_clock;
        // A running time keeps the shift it had while the time chosen, the clock and the
        // level stay.
        let running = overrides
            .time_of_day
            .filter(|_| overrides.time_runs)
            .and_then(|time| {
                let key = (time, clock, frame.epoch);
                match self.time_shift {
                    Some((k, offset)) if k == key => Some(offset),
                    _ => {
                        let offset = running_offset(&frame.clocks, clock, time)?;
                        self.time_shift = Some((key, offset));
                        Some(offset)
                    }
                }
            });
        if running.is_none() {
            self.time_shift = None;
        }
        let clocks = match (running, overrides.time_of_day) {
            (Some(offset), _) => {
                running_clocks(&frame.clocks, clock, offset, &mut self.clocks);
                &self.clocks[..]
            }
            (None, Some(time)) => {
                drawn_clocks(
                    &frame.clocks,
                    environment.default_clock,
                    time,
                    &mut self.clocks,
                );
                &self.clocks[..]
            }
            (None, None) => &frame.clocks[..],
        };
        let ticked = self.tick != Some(frame.ticks);
        if ticked && let Some(system) = &self.system {
            // Where no chunk is loaded the client has plains.
            let plains = self.plains;
            let (weights, biome) = scene.with_terrain(|t| {
                let weights = BiomeWeights::sample(camera.position, |x, y, z| {
                    t.biome_cell([x, y, z]).unwrap_or(plains)
                });
                (
                    weights,
                    t.biome_cell(block.map(|c| c >> 2)).unwrap_or(plains),
                )
            });
            // The client level's own layers: the sky flashes for lightning.
            let flashing = frame.sky_flash > 0 && !options.hide_lightning_flashes;
            self.probe.tick_flashing(
                system,
                &Sample {
                    clocks,
                    rain,
                    thunder,
                    biomes: Some(&weights),
                    biome: Some(biome),
                },
                flashing,
            );
            // As many steps of the flicker as ticks went by (a few at most count).
            let steps = self
                .tick
                .map_or(1, |last| frame.ticks.saturating_sub(last).clamp(1, 20));
            for _ in 0..steps {
                let wander = (self.chance() - self.chance()) * self.chance() * self.chance();
                self.flicker = (self.flicker + wander * 0.1) * 0.9;
            }
            self.tick = Some(frame.ticks);
        }
        let read = |a: Attribute| self.probe.value(a, partial);
        let player = &frame.player;
        // The light map is the player's (`LightmapRenderStateExtractor` reads
        // `minecraft.player`); the fog and the sky the camera entity's (`FogRenderer`,
        // `Camera.extractRenderState`), a spectated one's when there is one.
        let effects = EffectSight::of(&player.sight, partial);
        let seen_by = EffectSight::of(
            frame.camera_sight.as_ref().unwrap_or(&player.sight),
            partial,
        );
        if ticked {
            // `LightmapRenderStateExtractor.extract`, at the frame that follows a tick.
            let darkness =
                player.sight.darkness.map_or(0.0, |b| b.at(partial)) * options.darkness_effects;
            // `LightmapRenderStateExtractor.java:56-64`: End flash raises `sky_factor`
            // (a third as much under a boss bar that creates world fog) unless flashes
            // are hidden.
            let mut sky_factor = float(read(Attribute::SkyLightFactor));
            if let Some(flash) = frame.end_flash
                && !options.hide_lightning_flashes
            {
                let intensity = flash.intensity(partial);
                sky_factor += if frame.boss_world_fog {
                    intensity / 3.0
                } else {
                    intensity
                };
            }
            self.lightmap = LightmapInputs {
                sky_factor,
                block_factor: 1.4 + if options.flicker { self.flicker } else { 0.0 },
                block_light_tint: rgb(read(Attribute::BlockLightTint)),
                sky_light_color: rgb(read(Attribute::SkyLightColor)),
                ambient_color: rgb(read(Attribute::AmbientLightColor)),
                night_vision_color: rgb(read(Attribute::NightVisionColor)),
                night_vision_factor: night_vision_factor(
                    &effects,
                    player.sight.conduit_power,
                    player.water_vision,
                ),
                darkness_scale: darkness_scale(
                    darkness,
                    options.darkness_effects,
                    player.tick_count,
                    partial,
                ),
                boss_overlay_darkening: 0.0,
                brightness: lightmap_brightness(options.brightness, overrides.fullbright, darkness),
            };
        }
        // The rain draws the fog in over a few ticks, by the frame's share of a tick.
        let elapsed = self.last_frame.map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f32()
        });
        self.last_frame = Some(now);
        // Only the air's fog takes part: inside anything else it stays as it was.
        if medium == Medium::Air && (rain > 0.0 || self.rain_fog != 0.0) {
            let (sky_light, precipitation) = scene.with_terrain(|t| {
                let light = t.probe(block).map_or(15, |p| p.sky_light);
                let cell = zoomed_cell(dims.biome_seed, block);
                let biome = t.biome_cell(cell).unwrap_or(self.plains);
                let rains = environment
                    .biomes
                    .get(usize::from(biome))
                    .is_none_or(|b| b.has_precipitation);
                (light, rains)
            });
            let target = rain_fog_target(rain, sky_light, precipitation);
            let ticks = elapsed * 1000.0 / frame.ms_per_tick.max(1.0);
            // (At most all the way: after a long gap between frames the step would overshoot.)
            self.rain_fog += (target - self.rain_fog) * (ticks * 0.2).min(1.0);
        }
        let sun_angle = float(read(Attribute::SunAngle));
        self.day = sun_angle / 360.0;
        self.moon = f32::from(read(Attribute::MoonPhase).moon_phase()) / 8.0;
        let sky_colour = rgb(read(Attribute::SkyColor));
        let sunrise = argb(read(Attribute::SunriseSunsetColor));
        let mut fog = fog(&FogInputs {
            medium,
            view_distance,
            fog_colour: rgb(read(Attribute::FogColor)),
            sky_colour,
            sunrise,
            sun_angle,
            fog_start: float(read(Attribute::FogStartDistance)),
            fog_end: float(read(Attribute::FogEndDistance)),
            sky_fog_end: float(read(Attribute::SkyFogEndDistance)),
            water_fog_colour: rgb(read(Attribute::WaterFogColor)),
            water_fog_start: float(read(Attribute::WaterFogStartDistance)),
            water_fog_end: float(read(Attribute::WaterFogEndDistance)),
            rain,
            thunder,
            rain_fog: self.rain_fog,
            forward: camera.axes()[0],
            camera_y: camera.position[1],
            min_y: dims.min_section << 4,
            flat: dims.flat,
            spectator: frame.player.game_type == SPECTATOR,
            fire_resistance: frame
                .player
                .effects
                .iter()
                .any(|e| e.0 == MobEffect::FireResistance.id() as i32),
            water_vision: frame.player.water_vision,
            effects: seen_by,
        });
        let cloud_fog_end = match effect_fog(medium, view_distance, &seen_by) {
            Some([.., clouds]) => clouds,
            None => cloud_fog_end(
                medium,
                options.cloud_range,
                float(read(Attribute::CloudFogEndDistance)),
                fog.environmental[1],
            ),
        };
        if !options.fog {
            fog.environmental = Fog::NONE.environmental;
            fog.render_distance = Fog::NONE.render_distance;
        }
        let sky = match environment.skybox.trim_start_matches("minecraft:") {
            _ if medium.hides_sky() || seen_by.hides_sky() => Sky::None,
            "none" => Sky::None,
            "end" => Sky::End(EndSky {
                flash: frame.end_flash.map(|f| EndFlashSky {
                    intensity: f.intensity(partial),
                    x_angle: f.x_angle,
                    y_angle: f.y_angle,
                }),
            }),
            _ => {
                // The horizon: the sea's level, or a flat world's floor.
                let horizon = if dims.flat {
                    f64::from(dims.min_section << 4)
                } else {
                    63.0
                };
                let moon_phase = read(Attribute::MoonPhase).moon_phase();
                // `SkyRenderer.shouldRenderDarkDisc`: the player's eyes (wherever the
                // camera is) below the horizon, and not under water.
                let player = &frame.player;
                let old = player.old_position[1];
                let eye_y = old
                    + f64::from(partial) * (player.position[1] - old)
                    + f64::from(player.eye_height);
                Sky::Overworld(OverworldSky {
                    colour: sky_colour,
                    sunrise,
                    sun_angle: sun_angle * RADIANS,
                    moon_angle: float(read(Attribute::MoonAngle)) * RADIANS,
                    star_angle: float(read(Attribute::StarAngle)) * RADIANS,
                    moon_phase,
                    rain_brightness: 1.0 - rain,
                    star_brightness: float(read(Attribute::StarBrightness)),
                    dark_disc: eye_y - horizon < 0.0 && !player.eye_in_water,
                })
            }
        };
        let player = &frame.player;
        // (Only with the camera in the eyes: `LevelExtractor` sets `isEyeInWater` only in
        // the first person.)
        let water = (player.eye_in_water
            && player.game_type != SPECTATOR
            && player.pose != Pose::Sleeping
            && frame.camera_type.is_first_person())
        .then(|| {
            let mut eye = player.position;
            eye[1] += f64::from(player.eye_height);
            let light = scene.with_terrain(|t| t.probe(eye.map(|c| c.floor() as i32)));
            // What the sky lacks to its full light, as of the tick.
            let lacks = (15.0 - float(self.probe.value(Attribute::SkyLightLevel, 1.0))) as i32;
            let light = light.map_or(15 - lacks, |p| {
                (i32::from(p.sky_light) - lacks).max(i32::from(p.block_light))
            });
            WaterOverlay::new(
                light.max(0),
                environment.ambient_light,
                camera.y_rot,
                camera.x_rot,
            )
        });
        Look {
            fog,
            sky,
            lightmap: self.lightmap,
            water,
            sky_darken: (15.0 - float(self.probe.value(Attribute::SkyLightLevel, 1.0))) as i32,
            clouds: CloudLook {
                colour: argb(read(Attribute::CloudColor)),
                height: float(read(Attribute::CloudHeight)),
            },
            cloud_fog_end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clear noon in the overworld at render distance 12, looking south.
    fn noon() -> FogInputs {
        FogInputs {
            medium: Medium::Air,
            view_distance: 12,
            fog_colour: rgb24(0xC0_D8FF),
            sky_colour: rgb24(0x78_A7FF),
            sunrise: [0.0; 4],
            sun_angle: 0.0,
            fog_start: 0.0,
            fog_end: 1024.0,
            sky_fog_end: 512.0,
            water_fog_colour: rgb24(0x05_0533),
            water_fog_start: -8.0,
            water_fog_end: 96.0,
            rain: 0.0,
            thunder: 0.0,
            rain_fog: 0.0,
            forward: [0.0, 0.0, 1.0],
            camera_y: 80.0,
            min_y: -64,
            flat: false,
            spectator: false,
            fire_resistance: false,
            water_vision: 1.0,
            effects: EffectSight::default(),
        }
    }

    /// Vanilla's linear fog as its shader writes it.
    fn linear(d: f32, [start, end]: [f32; 2]) -> f32 {
        if d <= start {
            0.0
        } else if d >= end {
            1.0
        } else {
            (d - start) / (end - start)
        }
    }

    /// The shaders' fog of a line (`fog.glsl`).
    fn along(d: f32, [scale, bias]: [f32; 2]) -> f32 {
        d.mul_add(scale, bias).clamp(0.0, 1.0)
    }

    #[test]
    fn a_fog_s_line_is_vanilla_s_linear_fog() {
        // The ranges the game makes: the edge of the view at 2 and 32 chunks, the air,
        // rain, water, lava, powder snow, blindness, and the fixture's.
        let ranges = [
            [28.0, 32.0],
            [512.0 - 51.2, 512.0],
            [0.0, 1024.0],
            [-80.0, 896.0],
            [-8.0, 96.0],
            [0.25, 1.0],
            [-8.0, 96.0],
            [0.0, 2.0],
            [1.25, 5.0],
            [3.0, 19.0],
            [6.0, 12.5],
        ];
        for range in ranges {
            let line = fog_line(range);
            // Within a few steps of a single-precision float near 1, everywhere: far
            // less than one step of a colour's byte.
            for i in 0..=4000 {
                let d = range[0] - 2.0 + (range[1] - range[0] + 4.0) * i as f32 / 4000.0;
                let (want, got) = (linear(d, range), along(d, line));
                assert!((want - got).abs() < 2e-5, "{range:?} at {d}: {want} {got}");
            }
            // Nothing at the start and before it, all at the end and after it.
            assert!(along(range[0], line) < 1e-6, "{range:?}");
            assert_eq!(along(range[0] - 1.0, line), 0.0);
            assert!(along(range[1], line) > 1.0 - 1e-6, "{range:?}");
            assert_eq!(along(range[1] + 1.0, line), 1.0);
        }
        // No fog: nothing, however far.
        assert_eq!(fog_line([f32::MAX; 2]), [0.0, 0.0]);
        assert_eq!(fog_line([f32::INFINITY; 2]), [0.0, 0.0]);
        assert_eq!(Fog::NONE.lines(), [[0.0, 0.0]; 2]);
        for d in [0.0, 1.0, 1e30, f32::MAX] {
            assert_eq!(along(d, fog_line([f32::MAX; 2])), 0.0);
        }
        // An end infinitely far off: never any.
        assert_eq!(along(1e30, fog_line([10.0, f32::INFINITY])), 0.0);
        // An end at or before the start: all of it just past the start, as vanilla's.
        for range in [[16.0, 16.0], [16.0, 4.0], [0.0, 0.0], [-8.0, -8.0]] {
            let line = fog_line(range);
            assert_eq!(along(range[0] - 0.001, line), 0.0, "{range:?}");
            assert_eq!(along(range[0], line), 0.0, "{range:?}");
            let past = f32::from_bits(range[0].to_bits() + 1).max(range[0] + 1e-6);
            assert_eq!(along(past, line), 1.0, "{range:?}");
            assert_eq!(along(1000.0, line), 1.0, "{range:?}");
        }
        let fog = Fog {
            colour: [0.0; 4],
            environmental: [3.0, 19.0],
            render_distance: [6.0, 12.5],
            sky_end: 0.0,
        };
        assert_eq!(fog.lines(), [fog_line([3.0, 19.0]), fog_line([6.0, 12.5])]);
        assert_eq!(fog_line([3.0, 19.0]), [1.0 / 16.0, -3.0 / 16.0]);
    }

    #[test]
    fn the_clouds_fade_out_at_their_distance_or_in_the_medium_s_fog() {
        assert_eq!(cloud_fog_end(Medium::Air, 128, 2048.0, 192.0), 2048.0);
        assert_eq!(cloud_fog_end(Medium::Air, 64, 2048.0, 192.0), 1024.0);
        assert_eq!(cloud_fog_end(Medium::Air, 128, 300.0, 192.0), 300.0);
        for m in [Medium::Water, Medium::Lava, Medium::PowderSnow] {
            assert_eq!(cloud_fog_end(m, 128, 2048.0, 24.0), 24.0);
        }
    }

    #[test]
    fn the_edge_of_the_view_is_fogged_over_its_last_tenth() {
        let f = fog(&noon());
        // 192 blocks: the last 19.2 of them.
        assert_eq!(f.render_distance, [192.0 - 19.2, 192.0]);
        assert_eq!(f.environmental, [0.0, 1024.0]);
        assert_eq!(f.sky_end, 192.0);
        // Never less than 4 blocks of it, never more than 64.
        let near = fog(&FogInputs {
            view_distance: 2,
            ..noon()
        });
        assert_eq!(near.render_distance, [28.0, 32.0]);
        let far = fog(&FogInputs {
            view_distance: 64,
            ..noon()
        });
        assert_eq!(far.render_distance, [1024.0 - 64.0, 1024.0]);
        // The sky's fog ends where the attribute says, if that is nearer.
        assert_eq!(far.sky_end, 512.0);
    }

    #[test]
    fn the_fog_takes_some_of_the_skys_colour() {
        let i = noon();
        let f = fog(&i);
        // The sky's fog ends 12 chunks out: 0.25 + 12 / 32 * 0.75 of the way, and the
        // fourth root of that is what stays of the fog's own colour.
        let stays = f64::from(0.25_f32 + 12.0 / 32.0 * 0.75).powf(0.25) as f32;
        for c in 0..3 {
            let want = (i.sky_colour[c] - i.fog_colour[c]) * (1.0 - stays) + i.fog_colour[c];
            assert_eq!(f.colour[c], want);
        }
        assert_eq!(f.colour[3], 1.0);
        // With the sky's fog at 32 chunks or beyond, none of the sky is in it.
        let far = fog(&FogInputs {
            view_distance: 32,
            ..i
        });
        assert_eq!(far.colour[..3], i.fog_colour);
        // Rain dims the sky that is mixed in, blue less than the rest.
        let wet = fog(&FogInputs { rain: 1.0, ..i });
        let dimmed = (i.sky_colour[2] * 0.6 - i.fog_colour[2]) * (1.0 - stays) + i.fog_colour[2];
        assert_eq!(wet.colour[2], dimmed);
        // Thunder halves what the rain left of it.
        let storm = fog(&FogInputs {
            rain: 1.0,
            thunder: 1.0,
            ..i
        });
        let halved =
            (i.sky_colour[2] * 0.6 * 0.5 - i.fog_colour[2]) * (1.0 - stays) + i.fog_colour[2];
        assert_eq!(storm.colour[2], halved);
        assert!(storm.colour[0] < wet.colour[0]);
    }

    #[test]
    fn a_sunset_colours_the_fog_only_towards_the_sun() {
        let glow = [1.0, 0.5, 0.2, 0.8];
        // An evening sun stands in the west (-x). At 32 chunks none of the sky is
        // mixed in, so what is left is the fog's colour and the glow.
        let evening = FogInputs {
            sunrise: glow,
            sun_angle: 80.0,
            view_distance: 32,
            ..noon()
        };
        let base = evening.fog_colour;
        let looking = |forward| fog(&FogInputs { forward, ..evening }).colour;
        let west = looking([-1.0, 0.0, 0.0]);
        assert_eq!(looking([1.0, 0.0, 0.0])[..3], base);
        assert_eq!(looking([0.0, 0.0, 1.0])[..3], base);
        for c in 0..3 {
            assert_eq!(west[c], (glow[c] - base[c]) * 0.8 + base[c]);
        }
        // Half turned towards it, half the glow.
        assert_eq!(
            looking([-0.5, 0.0, 0.75])[0],
            (glow[0] - base[0]) * (0.5 * 0.8) + base[0]
        );
        // A morning sun stands in the east.
        let morning = FogInputs {
            sun_angle: 280.0,
            forward: [1.0, 0.0, 0.0],
            ..evening
        };
        assert_eq!(fog(&morning).colour, west);
        // Under four chunks of view there is no glow in the fog.
        let short = FogInputs {
            view_distance: 3,
            forward: [-1.0, 0.0, 0.0],
            ..evening
        };
        assert_eq!(
            fog(&short).colour,
            fog(&FogInputs {
                sunrise: [0.0; 4],
                ..short
            })
            .colour
        );
    }

    #[test]
    fn rain_draws_the_fog_in() {
        let i = FogInputs {
            rain_fog: 0.5,
            ..noon()
        };
        // Half of 160 blocks nearer at its start and half of 256 at its end.
        assert_eq!(fog(&i).environmental, [-80.0, 1024.0 - 128.0]);
        // Its end never comes nearer than 96 blocks, or than it was.
        let nether = FogInputs {
            fog_start: 10.0,
            fog_end: 96.0,
            rain_fog: 1.0,
            ..noon()
        };
        assert_eq!(fog(&nether).environmental, [-150.0, 96.0]);
        let short = FogInputs {
            fog_end: 40.0,
            rain_fog: 1.0,
            ..noon()
        };
        assert_eq!(fog(&short).environmental[1], 40.0);
        // What the rain is headed for: nothing under a roof, half in a desert.
        assert_eq!(rain_fog_target(1.0, 15, true), 1.0);
        assert_eq!(rain_fog_target(1.0, 15, false), 0.5);
        assert_eq!(rain_fog_target(0.5, 15, true), 0.5);
        assert_eq!(rain_fog_target(1.0, 8, true), 0.0);
        assert_eq!(rain_fog_target(1.0, 0, true), 0.0);
        assert_eq!(rain_fog_target(1.0, 12, true), 4.0 / 7.0);
    }

    #[test]
    fn the_void_darkens_the_fog() {
        let clear = fog(&noon()).colour;
        // 32 blocks above the floor and higher: as it is.
        assert_eq!(
            fog(&FogInputs {
                camera_y: -32.0,
                ..noon()
            })
            .colour,
            clear
        );
        // Halfway down: a quarter of the brightness. At the floor: black.
        let half = fog(&FogInputs {
            camera_y: -48.0,
            ..noon()
        })
        .colour;
        for c in 0..3 {
            assert_eq!(half[c], clear[c] * 0.25);
        }
        let floor = fog(&FogInputs {
            camera_y: -64.0,
            ..noon()
        })
        .colour;
        assert_eq!(floor, [0.0, 0.0, 0.0, 1.0]);
        // A flat world darkens only within a block of its floor.
        let flat = FogInputs {
            flat: true,
            ..noon()
        };
        assert_eq!(
            fog(&FogInputs {
                camera_y: -63.0,
                ..flat
            })
            .colour,
            clear
        );
        let low = fog(&FogInputs {
            camera_y: -63.5,
            ..flat
        })
        .colour;
        assert_eq!(low[0], clear[0] * 0.25);
        // Lava glows whatever the depth.
        let lava = FogInputs {
            medium: Medium::Lava,
            camera_y: -64.0,
            ..noon()
        };
        assert_eq!(fog(&lava).colour, [0.6, 25.0 / 255.0, 0.0, 1.0]);
    }

    #[test]
    fn fluids_narrow_the_view() {
        assert_eq!(Medium::Water.fov_scale(1.0), 0.857_142_87);
        assert_eq!(Medium::Lava.fov_scale(1.0), 0.857_142_87);
        assert_eq!(Medium::Water.fov_scale(0.0), 1.0);
        assert_eq!(Medium::Air.fov_scale(1.0), 1.0);
        assert_eq!(Medium::PowderSnow.fov_scale(1.0), 1.0);
        // From water the sky is seen, from lava and powder snow it is not.
        assert!(!Medium::Air.hides_sky() && !Medium::Water.hides_sky());
        assert!(Medium::Lava.hides_sky() && Medium::PowderSnow.hides_sky());
    }

    /// A frame's look in `medium` above a level lit by full sky light, as `change` has
    /// the frame.
    fn look(medium: Medium, rain_fog: f32, change: impl Fn(&mut Frame)) -> (Look, f32) {
        look_with(medium, rain_fog, AtmosphereOptions::default(), change)
    }

    /// [`look`] with `options`.
    fn look_with(
        medium: Medium,
        rain_fog: f32,
        options: AtmosphereOptions,
        change: impl Fn(&mut Frame),
    ) -> (Look, f32) {
        let mut world = crate::terrain::testing::World::new(&[(0, 0)]);
        world.publish();
        let mut frame = Frame::new(
            Instant::now(),
            Arc::new(Environment {
                skybox: "minecraft:overworld".into(),
                has_skylight: true,
                ..Environment::default()
            }),
            Arc::from("minecraft:overworld"),
        );
        frame.player.position = [8.5, 4.0, 8.5];
        frame.player.eye_height = 1.62;
        change(&mut frame);
        let camera = CameraPose {
            position: [8.5, 5.62, 8.5],
            y_rot: 64.0,
            x_rot: 0.0,
            fov: 70.0,
        };
        let mut air = Atmosphere::new();
        let now = Instant::now();
        let step = |air: &mut Atmosphere, at: Instant| {
            air.update(&frame, 1.0, &camera, medium, &world.scene, 12, at, &options)
        };
        step(&mut air, now);
        air.rain_fog = rain_fog;
        let look = step(&mut air, now + std::time::Duration::from_millis(50));
        (look, air.rain_fog)
    }

    #[test]
    fn a_frame_takes_the_mediums_look() {
        let sky = |medium| look(medium, 0.0, |_| {}).0.sky;
        assert!(matches!(sky(Medium::Air), Sky::Overworld(_)));
        assert!(matches!(sky(Medium::Water), Sky::Overworld(_)));
        assert_eq!(sky(Medium::Lava), Sky::None);
        assert_eq!(sky(Medium::PowderSnow), Sky::None);
        // Rain draws the air's fog in; inside water it waits.
        let rain = |f: &mut Frame| f.rain = 1.0;
        assert!(look(Medium::Air, 0.5, rain).1 > 0.5);
        assert_eq!(look(Medium::Water, 0.5, rain).1, 0.5);
        // Lava's fog is the player's: further with fire resistance, or as a spectator.
        let lava =
            |change: &dyn Fn(&mut Frame)| look(Medium::Lava, 0.0, change).0.fog.environmental;
        assert_eq!(lava(&|_| {}), [0.25, 1.0]);
        let id = MobEffect::FireResistance.id() as i32;
        assert_eq!(lava(&|f| f.player.effects.push((id, 0, 100))), [0.0, 5.0]);
        assert_eq!(
            lava(&|f| f.player.effects.push((id + 1, 0, 100))),
            [0.25, 1.0]
        );
        assert_eq!(lava(&|f| f.player.game_type = SPECTATOR), [-8.0, 96.0]);
        // Water's by how well the player sees in it.
        let reach = |vision| {
            let set = |f: &mut Frame| f.player.water_vision = vision;
            look(Medium::Water, 0.0, set).0.fog.environmental[1]
        };
        assert_eq!((reach(1.0), reach(0.0)), (96.0, 24.0));
    }

    /// However long no world was drawn (the menus, a proxy's configuration), the rain
    /// draws the fog in no further than it goes, and another level starts without any.
    #[test]
    fn the_rains_fog_does_not_overshoot_after_a_gap() {
        let mut world = crate::terrain::testing::World::new(&[(0, 0)]);
        world.publish();
        let mut frame = Frame::new(
            Instant::now(),
            Arc::new(Environment {
                skybox: "minecraft:overworld".into(),
                has_skylight: true,
                ..Environment::default()
            }),
            Arc::from("minecraft:overworld"),
        );
        frame.rain = 1.0;
        frame.player.position = [8.5, 4.0, 8.5];
        let camera = CameraPose {
            position: [8.5, 5.62, 8.5],
            y_rot: 64.0,
            x_rot: 0.0,
            fov: 70.0,
        };
        let mut air = Atmosphere::new();
        let start = Instant::now();
        let mut step = |frame: &Frame, seconds: u64| {
            let at = start + std::time::Duration::from_secs(seconds);
            let options = AtmosphereOptions::default();
            air.update(
                frame,
                1.0,
                &camera,
                Medium::Air,
                &world.scene,
                12,
                at,
                &options,
            );
            air.rain_fog
        };
        step(&frame, 0);
        let fog = step(&frame, 60);
        assert!(fog > 0.0 && fog <= 1.0, "{fog}");
        frame.epoch += 1;
        assert_eq!(step(&frame, 120), 0.0);
    }

    #[test]
    fn the_dark_disc_is_under_the_players_eyes_below_the_horizon_out_of_water() {
        let disc = |medium, change: &dyn Fn(&mut Frame)| match look(medium, 0.0, change).0.sky {
            Sky::Overworld(s) => s.dark_disc,
            other => panic!("no overworld sky: {other:?}"),
        };
        // The eyes are at 5.62, below the sea's level.
        assert!(disc(Medium::Air, &|_| {}));
        // Under water it is not drawn, though the sky is.
        assert!(!disc(Medium::Water, &|f| f.player.eye_in_water = true));
        // It is the player's eyes that count, not the camera, which stays below.
        let raised = |f: &mut Frame| {
            f.player.old_position[1] = 60.0;
            f.player.position[1] = 62.0;
        };
        assert!(!disc(Medium::Air, &raised));
        // ... where they are as far into the tick as the frame is: all the way.
        let sunk = |f: &mut Frame| {
            f.player.old_position[1] = 70.0;
            f.player.position[1] = 60.0;
        };
        assert!(disc(Medium::Air, &sunk));
    }

    #[test]
    fn water_is_before_the_eyes_of_a_player_in_it() {
        let water = |change: &dyn Fn(&mut Frame)| {
            let set = |f: &mut Frame| {
                f.player.eye_in_water = true;
                change(f);
            };
            look(Medium::Water, 0.0, set).0.water
        };
        let full = water(&|_| {}).expect("the picture of water");
        assert_eq!((full.colour, full.offset), (0x19FF_FFFF, [-1.0, 0.0]));
        assert_eq!(water(&|f| f.player.eye_in_water = false), None);
        assert_eq!(water(&|f| f.player.game_type = SPECTATOR), None);
        assert_eq!(water(&|f| f.player.pose = Pose::Sleeping), None);
        // Nor with the camera out of the eyes (F5).
        let behind = |f: &mut Frame| {
            f.camera_type = ruthenium_sim::perspective::CameraType::ThirdPersonBack;
        };
        assert_eq!(water(&behind), None);
        // A storm takes 5 levels of the sky's light (15 towards 4 by 0.527): 10 are left.
        let storm = water(&|f| {
            f.rain = 1.0;
            f.thunder = 1.0;
        });
        let dim = WaterOverlay::new(10, 0.0, 64.0, 0.0);
        assert_eq!(storm, Some(dim));
        assert!(dim.colour < full.colour);
    }

    #[test]
    fn the_water_before_the_eyes_is_as_bright_as_its_light() {
        // Full light is white, none is black, and a tenth of it is there.
        assert_eq!(WaterOverlay::new(15, 0.0, 0.0, 0.0).colour, 0x19FF_FFFF);
        assert_eq!(WaterOverlay::new(0, 0.0, 0.0, 0.0).colour, 0x1900_0000);
        // Light 12 is 0.8, which curves to 0.5.
        assert_eq!(WaterOverlay::new(12, 0.0, 0.0, 0.0).colour, 0x197F_7F7F);
        // The Nether's ambient light lifts it a tenth of the way to white.
        assert_eq!(WaterOverlay::new(0, 0.1, 0.0, 0.0).colour, 0x1919_1919);
        // It slides against the turn, once its width in 64 degrees.
        let turned = WaterOverlay::new(15, 0.0, 64.0, -32.0);
        assert_eq!(turned.offset, [-1.0, -0.5]);
    }

    #[test]
    fn what_the_camera_is_in_sets_its_own_fog() {
        let water = fog(&FogInputs {
            medium: Medium::Water,
            ..noon()
        });
        assert_eq!(water.environmental, [-8.0, 96.0]);
        assert_eq!(water.sky_end, 96.0);
        // Seen at full strength: the colour's largest channel is 1.
        assert_eq!(water.colour[2], 1.0);
        assert_eq!(water.colour[0], (5.0 / 255.0) / (51.0 / 255.0));
        // A player who has just gone under sees a quarter as far, in the colour as
        // it is.
        let fresh = fog(&FogInputs {
            medium: Medium::Water,
            water_vision: 0.0,
            ..noon()
        });
        assert_eq!(fresh.environmental[1], 24.0);
        assert_eq!(fresh.colour[..3], rgb24(0x05_0533));
        let lava = FogInputs {
            medium: Medium::Lava,
            ..noon()
        };
        assert_eq!(fog(&lava).environmental, [0.25, 1.0]);
        assert_eq!(
            fog(&FogInputs {
                fire_resistance: true,
                ..lava
            })
            .environmental,
            [0.0, 5.0]
        );
        assert_eq!(
            fog(&FogInputs {
                spectator: true,
                ..lava
            })
            .environmental,
            [-8.0, 96.0]
        );
        let snow = FogInputs {
            medium: Medium::PowderSnow,
            ..noon()
        };
        assert_eq!(fog(&snow).environmental, [0.0, 2.0]);
        assert_eq!(fog(&snow).colour[..3], rgb24(0x9F_BBCC));
        // The edge of the view is fogged the same in all of them.
        assert_eq!(fog(&snow).render_distance, fog(&noon()).render_distance);
    }

    /// An overworld whose sky is black at night by a day timeline on clock 0, as
    /// `timeline/day.json` darkens it, and which can have weather unless `ceiling`.
    fn day_and_night(ceiling: bool) -> Arc<Environment> {
        let day = serde_json::json!({
            "clock": "minecraft:overworld",
            "period_ticks": 24000,
            "tracks": {
                "minecraft:visual/sky_color": {
                    "keyframes": [
                        {"ticks": 133, "value": "#ffffff"},
                        {"ticks": 11867, "value": "#ffffff"},
                        {"ticks": 13670, "value": "#000000"},
                        {"ticks": 22330, "value": "#000000"}
                    ],
                    "modifier": "multiply"
                },
                "minecraft:visual/sky_light_factor": {
                    "keyframes": [
                        {"ticks": 730, "value": 1.0},
                        {"ticks": 11270, "value": 1.0},
                        {"ticks": 13140, "value": 0.24},
                        {"ticks": 22860, "value": 0.24}
                    ],
                    "modifier": "multiply"
                }
            }
        });
        let mut attributes = serde_json::Map::new();
        attributes.insert("minecraft:visual/sky_color".into(), "#78a7ff".into());
        Arc::new(Environment {
            dimension_type: "minecraft:overworld".into(),
            skybox: "minecraft:overworld".into(),
            has_skylight: true,
            has_ceiling: ceiling,
            attributes,
            timelines: vec![ruthenium_sim::environment::Timeline {
                id: "minecraft:day".into(),
                clock: Some(0),
                definition: day,
            }],
            clocks: vec!["minecraft:overworld".into()],
            default_clock: Some(0),
            ..Environment::default()
        })
    }

    /// The look of an outdoor frame of `environment` at the overworld clock's `ticks`,
    /// as `change` has the frame, with `overrides`: after two ticks and a frame.
    fn drawn(
        environment: &Arc<Environment>,
        ticks: i64,
        overrides: LookOverrides,
        change: impl Fn(&mut Frame),
    ) -> Look {
        let options = AtmosphereOptions {
            overrides,
            ..AtmosphereOptions::default()
        };
        drawn_with(environment, ticks, options, change)
    }

    /// [`drawn`] with `options`.
    fn drawn_with(
        environment: &Arc<Environment>,
        ticks: i64,
        options: AtmosphereOptions,
        change: impl Fn(&mut Frame),
    ) -> Look {
        let mut world = crate::terrain::testing::World::new(&[(0, 0)]);
        world.publish();
        let mut frame = Frame::new(
            Instant::now(),
            environment.clone(),
            Arc::from("minecraft:overworld"),
        );
        frame.player.position = [8.5, 70.0, 8.5];
        frame.player.eye_height = 1.62;
        frame.clocks = vec![ClockSample {
            clock: 0,
            total_ticks: ticks,
            partial_tick: 0.25,
            rate: 1.0,
        }];
        change(&mut frame);
        let camera = CameraPose {
            position: [8.5, 71.62, 8.5],
            y_rot: 64.0,
            x_rot: 0.0,
            fov: 70.0,
        };
        let mut air = Atmosphere::new();
        let now = Instant::now();
        let mut look = None;
        for k in 0..3u32 {
            frame.ticks = u64::from(k.min(1));
            let at = now + std::time::Duration::from_millis(50 * u64::from(k));
            look = Some(air.update(
                &frame,
                1.0,
                &camera,
                Medium::Air,
                &world.scene,
                12,
                at,
                &options,
            ));
        }
        look.expect("three frames")
    }

    fn sky_colour(look: &Look) -> [f32; 3] {
        match look.sky {
            Sky::Overworld(s) => s.colour,
            other => panic!("no overworld sky: {other:?}"),
        }
    }

    #[test]
    fn lightning_flashes_the_sky_and_its_light_unless_flashes_are_hidden() {
        let env = day_and_night(false);
        let options = AtmosphereOptions::default();
        let midnight = 3 * 24_000 + 18_000;
        let dark = drawn_with(&env, midnight, options, |_| {});
        let flash = |f: &mut Frame| f.sky_flash = 1;
        let lit = drawn_with(&env, midnight, options, flash);
        // ClientLevel.java:268-271: the sky 0.22 of the way to (0.8, 0.8, 1), the light
        // map's sky at full strength.
        let night = sky_colour(&dark);
        let towards = [0.8f32, 0.8, 1.0];
        let expected: [f32; 3] = std::array::from_fn(|i| (towards[i] - night[i]) * 0.22 + night[i]);
        assert_eq!(sky_colour(&lit), expected);
        assert!(dark.lightmap.sky_factor < 1.0);
        assert_eq!(lit.lightmap.sky_factor, 1.0);
        // The fog takes the sky's colour in: it is lighter too.
        assert!(lit.fog.colour[2] > dark.fog.colour[2], "{:?}", lit.fog);
        // Hide Lightning Flashes: as if there were none.
        let hidden = AtmosphereOptions {
            hide_lightning_flashes: true,
            ..options
        };
        assert_eq!(drawn_with(&env, midnight, hidden, flash), dark);
    }

    #[test]
    fn end_flash_brightens_lightmap_and_draws_sky_quad() {
        use ruthenium_sim::weather::EndFlashSample;
        let mut env = (*day_and_night(false)).clone();
        env.skybox = "minecraft:end".into();
        let env = Arc::new(env);
        let options = AtmosphereOptions::default();
        let sample = EndFlashSample {
            old_intensity: 0.6,
            intensity: 0.9,
            x_angle: -30.0,
            y_angle: 45.0,
        };
        let base = drawn_with(&env, 600, options, |_| {});
        let flashed = drawn_with(&env, 600, options, |f| f.end_flash = Some(sample));
        let boss_fog = drawn_with(&env, 600, options, |f| {
            f.end_flash = Some(sample);
            f.boss_world_fog = true;
        });
        let hidden = drawn_with(
            &env,
            600,
            AtmosphereOptions {
                hide_lightning_flashes: true,
                ..options
            },
            |f| f.end_flash = Some(sample),
        );
        // `drawn_with` samples at partial = 0.0 (`old_intensity == 0.6`) or 1.0 (`intensity == 0.9`);
        // verify the exact delta against `sample.intensity`!
        let delta_full = flashed.lightmap.sky_factor - base.lightmap.sky_factor;
        let delta_boss = boss_fog.lightmap.sky_factor - base.lightmap.sky_factor;
        assert!(
            delta_full > 0.5,
            "expected End flash sky_factor boost, got {delta_full}"
        );
        assert!(
            (delta_boss - delta_full / 3.0).abs() < 1e-5,
            "boss world fog should divide boost by 3: full={delta_full}, boss={delta_boss}"
        );
        // `hide_lightning_flashes` suppresses the lightmap contribution (`LightmapRenderStateExtractor.java:57`),
        // while `Sky::End` still carries the flash quad (`SkyRenderer.java:108-113, 140-143`).
        assert_eq!(hidden.lightmap.sky_factor, base.lightmap.sky_factor);
        match (flashed.sky, hidden.sky) {
            (Sky::End(a), Sky::End(b)) => {
                let fa = a.flash.expect("sky flash present");
                let fb = b
                    .flash
                    .expect("sky flash stays under hide_lightning_flashes");
                assert_eq!(fa, fb);
                assert_eq!((fa.x_angle, fa.y_angle), (-30.0, 45.0));
                assert!((fa.intensity - delta_full).abs() < 1e-5);
            }
            other => panic!("expected End sky: {other:?}"),
        }
    }

    #[test]
    fn the_time_changer_draws_the_sky_and_light_of_its_time_of_the_servers_day() {
        let env = day_and_night(false);
        let days = 3 * 24_000;
        let none = LookOverrides::default();
        let noon = drawn(&env, days + 6000, none, |_| {});
        let midnight = drawn(&env, days + 18_000, none, |_| {});
        // Not the same picture to begin with.
        assert_ne!(sky_colour(&noon), sky_colour(&midnight));
        assert!(midnight.lightmap.sky_factor < noon.lightmap.sky_factor);
        // At midnight, drawn at noon: the server's noon, sky, light and all.
        let at_noon = LookOverrides {
            time_of_day: Some(6000),
            ..none
        };
        assert_eq!(drawn(&env, days + 18_000, at_noon, |_| {}), noon);
        // And at noon drawn at midnight, the server's midnight.
        let at_midnight = LookOverrides {
            time_of_day: Some(18_000),
            ..none
        };
        assert_eq!(drawn(&env, days + 6000, at_midnight, |_| {}), midnight);
    }

    #[test]
    fn the_weather_changer_draws_its_weather_where_the_level_can_have_any() {
        use ruthenium_sim::weather::WeatherLevels;
        let env = day_and_night(false);
        let none = LookOverrides::default();
        let storm = |f: &mut Frame| {
            f.rain = 1.0;
            f.thunder = 1.0;
        };
        let clear = drawn(&env, 6000, none, |_| {});
        let stormy = drawn(&env, 6000, none, storm);
        assert_ne!(clear, stormy);
        assert!(stormy.sky_darken > clear.sky_darken);
        let levels = |rain: f32, thunder: f32| WeatherLevels {
            rain: [rain; 2],
            thunder: [thunder; 2],
        };
        let drawn_storm = |f: &mut Frame| f.drawn_weather = Some(levels(1.0, 1.0));
        let drawn_clear = |f: &mut Frame| {
            storm(f);
            f.drawn_weather = Some(levels(0.0, 0.0));
        };
        assert_eq!(drawn(&env, 6000, none, drawn_storm), stormy);
        assert_eq!(drawn(&env, 6000, none, drawn_clear), clear);
        // Under a ceiling there is no weather to draw: the server's stands.
        let roofed = day_and_night(true);
        assert_eq!(
            drawn(&roofed, 6000, none, drawn_storm),
            drawn(&roofed, 6000, none, |_| {})
        );
        // The frame keeps the server's weather for the rest of the game.
        let mut frame = Frame::new(Instant::now(), env.clone(), Arc::from("minecraft:the_end"));
        frame.rain = 0.5;
        drawn_storm(&mut frame);
        assert_eq!(weather_levels(&frame, 1.0), (0.5, 0.0));
        frame.dimension = Arc::from("minecraft:overworld");
        assert_eq!(weather_levels(&frame, 1.0), (1.0, 1.0));
        // A fade drawn between its ticks.
        frame.drawn_weather = Some(WeatherLevels {
            rain: [0.5, 0.51],
            thunder: [0.0, 0.01],
        });
        let (rain, thunder) = weather_levels(&frame, 0.5);
        assert_eq!(rain, 0.505);
        assert_eq!(thunder, 0.005 * 0.505);
        frame.drawn_weather = None;
        frame.thunder = 0.5;
        assert_eq!(weather_levels(&frame, 0.5), (0.5, 0.25));
        assert_eq!(frame.rain, 0.5);
    }

    #[test]
    fn a_running_time_is_the_servers_clock_shifted_to_the_time_chosen() {
        let clock = |total: i64| ClockSample {
            clock: 0,
            total_ticks: total,
            partial_tick: 0.25,
            rate: 1.0,
        };
        // Chosen noon (6000) at the server's 3 days and 1000 ticks: 5000 ahead.
        let at = [clock(3 * 24_000 + 1000), clock(7)];
        let at = [at[0], ClockSample { clock: 1, ..at[1] }];
        assert_eq!(running_offset(&at, Some(0), 6000), Some(5000));
        assert_eq!(running_offset(&at, Some(0), 0), Some(-1000));
        assert_eq!(running_offset(&at, Some(2), 6000), None);
        assert_eq!(running_offset(&at, None, 6000), None);
        // From there it runs with the server's clock, its partial tick and rate kept.
        let mut out = Vec::new();
        let later = [clock(3 * 24_000 + 1500), at[1]];
        running_clocks(&later, Some(0), 5000, &mut out);
        assert_eq!(out, [clock(3 * 24_000 + 6500), at[1]]);
        running_clocks(&later, None, 5000, &mut out);
        assert_eq!(out, later);
        // Drawn: chosen at the server's midnight, then as the server's day goes on, the
        // sky of noon and as far again.
        let env = day_and_night(false);
        let days = 3 * 24_000;
        let none = LookOverrides::default();
        let running = LookOverrides {
            time_of_day: Some(6000),
            time_runs: true,
            ..none
        };
        assert_eq!(
            drawn(&env, days + 18_000, running, |_| {}),
            drawn(&env, days + 6000, none, |_| {})
        );
        let mut world = crate::terrain::testing::World::new(&[(0, 0)]);
        world.publish();
        let mut frame = Frame::new(
            Instant::now(),
            env.clone(),
            Arc::from("minecraft:overworld"),
        );
        frame.player.position = [8.5, 70.0, 8.5];
        frame.clocks = vec![clock(days + 18_000)];
        let camera = CameraPose {
            position: [8.5, 71.62, 8.5],
            y_rot: 64.0,
            x_rot: 0.0,
            fov: 70.0,
        };
        let options = AtmosphereOptions {
            overrides: running,
            ..AtmosphereOptions::default()
        };
        let mut air = Atmosphere::new();
        let look = |air: &mut Atmosphere, frame: &Frame| {
            air.update(
                frame,
                1.0,
                &camera,
                Medium::Air,
                &world.scene,
                12,
                Instant::now(),
                &options,
            );
            air.time_shift.map(|s| s.1)
        };
        assert_eq!(look(&mut air, &frame), Some(-12_000));
        // The server's clock moves on 4000 ticks: the shift stays.
        frame.clocks = vec![clock(days + 22_000)];
        frame.ticks = 1;
        assert_eq!(look(&mut air, &frame), Some(-12_000));
        assert_eq!(air.clocks[0].total_ticks, days + 10_000);
        // A new level takes a new shift.
        frame.epoch += 1;
        assert_eq!(look(&mut air, &frame), Some(-16_000));
    }

    #[test]
    fn fullbright_sets_the_light_maps_brightness_and_gives_way_to_darkness() {
        let env = day_and_night(false);
        let bright = LookOverrides {
            fullbright: Some(10.0),
            ..LookOverrides::default()
        };
        assert_eq!(drawn(&env, 6000, bright, |_| {}).lightmap.brightness, 10.0);
        let plain = drawn(&env, 6000, LookOverrides::default(), |_| {});
        assert_eq!(plain.lightmap.brightness, 0.5);
        // Off, the option less the darkness, exactly (`max(0, gamma - darkness)`).
        for option in [0.0, 0.25, 0.5, 1.0] {
            assert_eq!(lightmap_brightness(option, None, 0.0), option);
            assert_eq!(
                lightmap_brightness(option, None, 0.75),
                (option - 0.75).max(0.0)
            );
        }
        // On, its strength; with Darkness all there, vanilla's factor; between, between.
        assert_eq!(lightmap_brightness(0.5, Some(10.0), 0.0), 10.0);
        assert_eq!(lightmap_brightness(0.5, Some(10.0), 1.0), 0.0);
        assert_eq!(lightmap_brightness(1.0, Some(10.0), 1.0), 0.0);
        let half = lightmap_brightness(0.5, Some(10.0), 0.5);
        assert_eq!(half, 10.0 + (0.5 - 10.0) * 0.5 - 0.5);
        // The Darkness Effects option at 40%: what vanilla leaves of the option, lifted
        // by what is left of fullbright.
        let some = lightmap_brightness(0.5, Some(10.0), 0.4);
        assert!(some > lightmap_brightness(0.5, None, 0.4) && some < 10.0);
    }

    /// Blindness for `left` ticks, as of a frame.
    fn blind(left: i32) -> EffectSight {
        EffectSight {
            blindness: Some(left),
            ..EffectSight::default()
        }
    }

    /// Darkness eased in this far, as of a frame.
    fn dark(blend: f32) -> EffectSight {
        EffectSight {
            darkness: Some(blend),
            ..EffectSight::default()
        }
    }

    #[test]
    fn blindness_and_darkness_draw_the_fog_in_and_darken_it() {
        let with = |medium, effects| {
            fog(&FogInputs {
                medium,
                effects,
                ..noon()
            })
        };
        let clear = fog(&noon());
        // Blindness: 5 blocks, all black, the sky's fog at four fifths.
        let f = with(Medium::Air, blind(INFINITE));
        assert_eq!((f.environmental, f.sky_end), ([1.25, 5.0], 4.0));
        assert_eq!(f.colour, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(with(Medium::Air, blind(20)).environmental, [1.25, 5.0]);
        // In its last second it lets go: half way out at 10 ticks left (192 blocks at
        // render distance 12), the colour a quarter as bright.
        let f = with(Medium::Air, blind(10));
        assert_eq!(f.environmental, [24.625, 98.5]);
        assert_eq!(f.sky_end, 98.5 * 0.8);
        for c in 0..3 {
            assert_eq!(f.colour[c], clear.colour[c] * 0.25);
        }
        // Darkness: 15 blocks when all there, its fog starting at three quarters.
        let f = with(Medium::Air, dark(1.0));
        assert_eq!((f.environmental, f.sky_end), ([11.25, 15.0], 15.0));
        assert_eq!(f.colour, [0.0, 0.0, 0.0, 1.0]);
        let f = with(Medium::Air, dark(0.5));
        assert_eq!((f.environmental, f.sky_end), ([77.625, 103.5], 103.5));
        for c in 0..3 {
            assert_eq!(f.colour[c], clear.colour[c] * 0.25);
        }
        // Present but not yet eased in, it still holds the fog to the render distance.
        let f = with(Medium::Air, dark(0.0));
        assert_eq!((f.environmental, f.colour), ([144.0, 192.0], clear.colour));
        // Blindness comes before Darkness, and before water's fog; lava's and powder
        // snow's come before both.
        let both = EffectSight {
            blindness: Some(INFINITE),
            darkness: Some(0.5),
            night_vision: None,
        };
        assert_eq!(with(Medium::Air, both).environmental, [1.25, 5.0]);
        assert_eq!(
            with(Medium::Water, blind(INFINITE)).environmental,
            [1.25, 5.0]
        );
        assert_eq!(with(Medium::Water, dark(1.0)).environmental, [11.25, 15.0]);
        assert_eq!(
            with(Medium::Lava, blind(INFINITE)).environmental,
            [0.25, 1.0]
        );
        assert_eq!(
            with(Medium::PowderSnow, dark(1.0)).environmental,
            [0.0, 2.0]
        );
        // And the clouds: where the effect's sky fog ends, lava's own inside lava.
        assert_eq!(
            effect_fog(Medium::Air, 12, &blind(INFINITE)),
            Some([1.25, 5.0, 4.0, 4.0])
        );
        assert_eq!(
            effect_fog(Medium::Air, 12, &dark(1.0)),
            Some([11.25, 15.0, 15.0, 15.0])
        );
        assert_eq!(effect_fog(Medium::Lava, 12, &dark(1.0)), None);
        assert_eq!(effect_fog(Medium::Air, 12, &EffectSight::default()), None);
        assert!(blind(0).hides_sky() && dark(0.0).hides_sky());
        assert!(!EffectSight::default().hides_sky());
    }

    #[test]
    fn night_vision_lifts_the_fog_unless_darkness_is_there() {
        let nv = |darkness| EffectSight {
            night_vision: Some(1.0),
            darkness,
            blindness: None,
        };
        // A dim evening fog, nothing of it at full strength.
        let dusk = FogInputs {
            fog_colour: rgb24(0x30_4060),
            sky_colour: rgb24(0x20_3050),
            ..noon()
        };
        let clear = fog(&dusk);
        let lit = fog(&FogInputs {
            effects: nv(None),
            ..dusk
        });
        // Lifted until its strongest channel is full.
        let top = clear.colour[0].max(clear.colour[1]).max(clear.colour[2]);
        assert!(top < 1.0);
        assert_eq!(lit.colour[0].max(lit.colour[1]).max(lit.colour[2]), 1.0);
        // Not with Darkness, even before it has eased in.
        let dim = fog(&FogInputs {
            effects: nv(Some(0.0)),
            ..dusk
        });
        assert_eq!(dim.colour, clear.colour);
        // Under water how well the player sees lifts it instead.
        let water = |effects| {
            fog(&FogInputs {
                medium: Medium::Water,
                water_vision: 0.0,
                effects,
                ..noon()
            })
        };
        assert_eq!(water(nv(None)), water(EffectSight::default()));
    }

    #[test]
    fn night_vision_flickers_in_its_last_ten_seconds() {
        assert_eq!(night_vision_scale(INFINITE, 0.5), 1.0);
        assert_eq!(night_vision_scale(201, 1.0), 1.0);
        let last: Vec<f32> = (0..=200).map(|t| night_vision_scale(t, 0.0)).collect();
        assert!(last.iter().all(|s| (0.4..=1.0).contains(s)), "{last:?}");
        // `0.7 + sin(t * pi / 5) * 0.3`: a full swing every 10 ticks.
        assert!((last[200] - 0.7).abs() < 1e-3);
        assert!((night_vision_scale(193, 0.5) - 1.0).abs() < 1e-3);
        assert!((night_vision_scale(198, 0.5) - 0.4).abs() < 1e-3);
        // The light map takes it, else a conduit's power under water, else nothing.
        let on = EffectSight {
            night_vision: Some(0.55),
            ..EffectSight::default()
        };
        assert_eq!(night_vision_factor(&on, true, 0.9), 0.55);
        let none = EffectSight::default();
        assert_eq!(night_vision_factor(&none, true, 0.9), 0.9);
        assert_eq!(night_vision_factor(&none, true, 0.0), 0.0);
        assert_eq!(night_vision_factor(&none, false, 0.9), 0.0);
    }

    #[test]
    fn darkness_pulses_the_light_map_every_80_ticks() {
        // At its deepest 0.45, gone half the time.
        assert_eq!(darkness_scale(1.0, 1.0, 0, 0.0), 0.45);
        assert_eq!(darkness_scale(1.0, 1.0, 80, 0.0), 0.45);
        assert_eq!(darkness_scale(1.0, 1.0, 40, 0.0), 0.0);
        assert!(darkness_scale(1.0, 1.0, 20, 0.0).abs() < 1e-3);
        // The partial tick goes back in time (`tickCount - partialTick`).
        assert_eq!(darkness_scale(1.0, 1.0, 1, 1.0), 0.45);
        // Eased in half way, and the option at 40% (the blend times it, then it again).
        assert_eq!(
            darkness_scale(0.5 * 0.4, 0.4, 0, 0.0),
            0.45 * (0.5 * 0.4) * 0.4
        );
        assert_eq!(darkness_scale(0.0, 1.0, 0, 0.0), 0.0);
    }

    #[test]
    fn a_frame_takes_the_effects_on_the_player() {
        use ruthenium_sim::effect::Blend;
        let all_there = Some(Blend {
            previous: 1.0,
            factor: 1.0,
        });
        let dark = |f: &mut Frame| {
            f.player.sight.darkness = all_there;
            f.player.tick_count = 1;
        };
        let (l, _) = look(Medium::Air, 0.0, dark);
        assert_eq!(l.sky, Sky::None);
        assert_eq!(
            (l.fog.environmental, l.cloud_fog_end),
            ([11.25, 15.0], 15.0)
        );
        // Drawn at the tick's end (partial 1.0), one tick in: the pulse at its deepest.
        assert_eq!(l.lightmap.darkness_scale, 0.45);
        assert_eq!(l.lightmap.brightness, 0.0);
        // Darkness Pulsing off: the light as without it; the fog stays.
        let off = AtmosphereOptions {
            darkness_effects: 0.0,
            ..AtmosphereOptions::default()
        };
        let (l, _) = look_with(Medium::Air, 0.0, off, dark);
        assert_eq!(
            (l.lightmap.darkness_scale, l.lightmap.brightness),
            (0.0, 0.5)
        );
        assert_eq!(l.fog.environmental, [11.25, 15.0]);
        // Blindness.
        let (l, _) = look(Medium::Air, 0.0, |f| {
            f.player.sight.blindness = Some(INFINITE)
        });
        assert_eq!(l.sky, Sky::None);
        assert_eq!((l.fog.environmental, l.cloud_fog_end), ([1.25, 5.0], 4.0));
        assert_eq!(l.lightmap.darkness_scale, 0.0);
        // Night Vision lights the light map; the sky stays.
        let (l, _) = look(Medium::Air, 0.0, |f| {
            f.player.sight.night_vision = Some(INFINITE)
        });
        assert!(matches!(l.sky, Sky::Overworld(_)));
        assert_eq!(l.lightmap.night_vision_factor, 1.0);
        // A conduit's power, by how well the player sees under water.
        let conduit = |f: &mut Frame| {
            f.player.sight.conduit_power = true;
            f.player.water_vision = 0.75;
        };
        let (l, _) = look(Medium::Water, 0.0, conduit);
        assert_eq!(l.lightmap.night_vision_factor, 0.75);
        let (l, _) = look(Medium::Air, 0.0, |_| {});
        assert_eq!(
            (l.lightmap.night_vision_factor, l.lightmap.darkness_scale),
            (0.0, 0.0)
        );
    }

    /// Spectating: the fog and the sky are the camera entity's; the light map stays the
    /// player's.
    #[test]
    fn a_spectated_entitys_effects_are_what_the_camera_sees_by() {
        use ruthenium_sim::effect::Sight;
        let blind = Sight {
            blindness: Some(INFINITE),
            ..Sight::default()
        };
        // A blind entity, seen through by a player who isn't.
        let (l, _) = look(Medium::Air, 0.0, |f| f.camera_sight = Some(blind));
        assert_eq!(l.sky, Sky::None);
        assert_eq!((l.fog.environmental, l.cloud_fog_end), ([1.25, 5.0], 4.0));
        // A blind player spectating an entity without effects sees clearly.
        let (clear, _) = look(Medium::Air, 0.0, |_| {});
        let (l, _) = look(Medium::Air, 0.0, |f| {
            f.player.sight = blind;
            f.camera_sight = Some(Sight::default());
        });
        assert_eq!(l, clear);
        // Night Vision: the entity's lifts the fog's colour, not the light map; the
        // player's lights the light map even through another's eyes.
        let nv = Sight {
            night_vision: Some(INFINITE),
            ..Sight::default()
        };
        let (l, _) = look(Medium::Air, 0.0, |f| f.camera_sight = Some(nv));
        assert_eq!(l.lightmap.night_vision_factor, 0.0);
        let (own, _) = look(Medium::Air, 0.0, |f| f.player.sight = nv);
        assert_eq!(l.fog.colour, own.fog.colour);
        let (l, _) = look(Medium::Air, 0.0, |f| {
            f.player.sight = nv;
            f.camera_sight = Some(Sight::default());
        });
        assert_eq!(l.lightmap.night_vision_factor, 1.0);
        assert_eq!(l.fog.colour, clear.fog.colour);
    }

    #[test]
    fn a_drawn_clock_keeps_its_day_and_the_other_clocks() {
        let clock = |clock, total_ticks| ClockSample {
            clock,
            total_ticks,
            partial_tick: 0.5,
            rate: 1.0,
        };
        let mut out = vec![clock(7, 7)];
        let clocks = [clock(0, 5 * 24_000 + 13_000), clock(1, 99)];
        drawn_clocks(&clocks, Some(0), 6000, &mut out);
        assert_eq!(
            out,
            [
                ClockSample {
                    partial_tick: 0.0,
                    ..clock(0, 5 * 24_000 + 6000)
                },
                clock(1, 99)
            ]
        );
        // Before the first day, within it; a time of day out of range wraps.
        drawn_clocks(&[clock(0, -100)], Some(0), 24_000 + 500, &mut out);
        assert_eq!(out[0].total_ticks, -24_000 + 500);
        // A clock the server never set counts from 0, and is added.
        drawn_clocks(&clocks[1..], Some(0), 18_000, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!((out[1].clock, out[1].total_ticks), (0, 18_000));
        // A dimension with no clock of its own has nothing to change.
        drawn_clocks(&clocks, None, 6000, &mut out);
        assert_eq!(out, clocks);
    }
}
