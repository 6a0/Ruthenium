//! Music, as vanilla 26.3's `MusicManager` plays it: one song at a time of the music the
//! situation asks for (`Minecraft.getSituationalMusic`: the menus', the level's background
//! music by biome, creative's, the dragon's...), a wait between songs drawn from the
//! music's own delays and the Music Frequency option, a song cut short where the new
//! music says it replaces others, and the music's own volume (`audio/music_volume`) faded
//! to over ticks through the category's gain.
//!
//! [`MusicManager`] is the state and the rules; it plays through a [`MusicPlayer`], which
//! the [`Engine`](crate::Engine) is (and tests fake). Who ticks it says what the situation
//! is: the menus outside a world, the game thread in one.

use std::borrow::Cow;

use ruthenium_javamath::random::LegacyRandom;

use crate::engine::{InstanceId, PlayResult};

/// `net.minecraft.sounds.Music`: a song event and the ticks to wait between its songs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Music {
    /// The sound event, namespaced.
    pub event: Cow<'static, str>,
    pub min_delay: i32,
    pub max_delay: i32,
    /// A song of other music playing stops for this one (`replaceCurrentMusic`).
    pub replace_current_music: bool,
}

impl Music {
    const fn of(event: &'static str, min_delay: i32, max_delay: i32, replace: bool) -> Music {
        Music {
            event: Cow::Borrowed(event),
            min_delay,
            max_delay,
            replace_current_music: replace,
        }
    }

    /// The title screen's and every screen's outside a world (`Musics.MENU`).
    pub const MENU: Music = Music::of("minecraft:music.menu", 20, 600, true);
    pub const CREATIVE: Music = Music::of("minecraft:music.creative", 12000, 24000, false);
    pub const CREDITS: Music = Music::of("minecraft:music.credits", 0, 0, true);
    /// The dragon's fight (`END_BOSS`).
    pub const END_BOSS: Music = Music::of("minecraft:music.dragon", 0, 0, true);
    pub const END: Music = Music::of("minecraft:music.end", 6000, 24000, true);
    pub const UNDER_WATER: Music = Music::of("minecraft:music.under_water", 12000, 24000, false);
    pub const GAME: Music = Music::of("minecraft:music.game", 12000, 24000, false);

    /// `Musics.createGameMusic`: a biome's music, with the game's delays.
    pub fn game(event: impl Into<Cow<'static, str>>) -> Music {
        Music {
            event: event.into(),
            ..Music::GAME
        }
    }
}

/// The holder of a sound event in a file or from the network: its id, or the event
/// itself (`{sound_id, range}`); namespaced.
fn sound_event(v: &serde_json::Value) -> Option<String> {
    let id = match v {
        serde_json::Value::String(s) => s.as_str(),
        serde_json::Value::Object(o) => o.get("sound_id")?.as_str()?,
        _ => return None,
    };
    Some(if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    })
}

/// A whole number of the codec's (`NON_NEGATIVE_INT`).
fn delay(v: &serde_json::Value, key: &str) -> Option<i32> {
    let n = i32::try_from(v.get(key)?.as_i64()?).ok()?;
    (n >= 0).then_some(n)
}

impl Music {
    /// `Music.CODEC`: `{sound, min_delay, max_delay, replace_current_music = false}`, as
    /// a file has it or the network's NBT read as JSON (a boolean as a byte).
    pub fn from_json(v: &serde_json::Value) -> Option<Music> {
        let replace = match v.get("replace_current_music") {
            None => false,
            Some(b) => b.as_bool().or_else(|| b.as_i64().map(|n| n != 0))?,
        };
        Some(Music {
            event: Cow::Owned(sound_event(v.get("sound")?)?),
            min_delay: delay(v, "min_delay")?,
            max_delay: delay(v, "max_delay")?,
            replace_current_music: replace,
        })
    }
}

/// The `audio/background_music` environment attribute (`BackgroundMusic`): the music
/// of a place, for most, for creative, and under water.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackgroundMusic {
    pub default: Option<Music>,
    pub creative: Option<Music>,
    pub underwater: Option<Music>,
}

impl BackgroundMusic {
    /// `BackgroundMusic.CODEC`. A music that doesn't read is left out, and so is
    /// everything if the value isn't an object.
    pub fn from_json(v: &serde_json::Value) -> BackgroundMusic {
        let music = |key| v.get(key).and_then(Music::from_json);
        BackgroundMusic {
            default: music("default"),
            creative: music("creative"),
            underwater: music("underwater"),
        }
    }

    /// `select`: under water its own if it has one, else creative's if creative and it
    /// has one, else the default.
    pub fn select(&self, creative: bool, underwater: bool) -> Option<&Music> {
        if underwater && self.underwater.is_some() {
            self.underwater.as_ref()
        } else if creative && self.creative.is_some() {
            self.creative.as_ref()
        } else {
            self.default.as_ref()
        }
    }
}

/// The Music Frequency option (`MusicManager.MusicFrequency`): the longest wait between
/// songs in a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MusicFrequency {
    /// At most 20 minutes.
    #[default]
    Default,
    /// At most 10 minutes.
    Frequent,
    /// Five seconds.
    Constant,
}

impl MusicFrequency {
    pub const ALL: [MusicFrequency; 3] = [
        MusicFrequency::Default,
        MusicFrequency::Frequent,
        MusicFrequency::Constant,
    ];

    /// As `options.txt` writes it (`getSerializedName`).
    pub fn name(self) -> &'static str {
        match self {
            MusicFrequency::Default => "DEFAULT",
            MusicFrequency::Frequent => "FREQUENT",
            MusicFrequency::Constant => "CONSTANT",
        }
    }

    pub fn from_name(name: &str) -> Option<MusicFrequency> {
        MusicFrequency::ALL.into_iter().find(|f| f.name() == name)
    }

    /// The longest wait, in ticks.
    fn max_frequency(self) -> i32 {
        match self {
            MusicFrequency::Default => 20 * 1200,
            MusicFrequency::Frequent => 10 * 1200,
            MusicFrequency::Constant => 0,
        }
    }

    /// `getNextSongDelay`: no music, the longest wait; Constant, 100 ticks; else a wait
    /// between the music's delays, each held to the longest.
    fn next_song_delay(self, music: Option<&Music>, random: &mut LegacyRandom) -> i32 {
        let Some(music) = music else {
            return self.max_frequency();
        };
        if self == MusicFrequency::Constant {
            return 100;
        }
        let max = self.max_frequency();
        next_int(random, music.min_delay.min(max), music.max_delay.min(max))
    }
}

/// `Mth.nextInt`: from `min` to `max`, both included.
fn next_int(random: &mut LegacyRandom, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        random.next_int(max - min + 1) + min
    }
}

/// `Mth.clamp` for floats.
fn clamp(v: f32, min: f32, max: f32) -> f32 {
    if v < min { min } else { v.min(max) }
}

/// What the music plays through.
pub trait MusicPlayer {
    /// Plays a song of `event` (`SimpleSoundInstance.forMusic`).
    fn music_play(&mut self, event: &str) -> PlayResult;
    /// Stops the song (`SoundManager.stop`): `None` is one that never started, which
    /// stops nothing.
    fn music_stop(&mut self, id: Option<InstanceId>);
    /// `SoundManager.isActive`.
    fn music_is_active(&self, id: InstanceId) -> bool;
    /// `updateCategoryVolume(MUSIC, gain)`.
    fn music_set_gain(&mut self, gain: f32);
}

/// The song playing, or the one asked for that didn't start.
#[derive(Debug, Clone, PartialEq)]
struct Current {
    event: Cow<'static, str>,
    id: Option<InstanceId>,
}

/// See the module docs. The Now Playing toast hears of songs by counters: each start
/// that shows it and each stop that hides it counts one.
#[derive(Debug, Clone)]
pub struct MusicManager {
    random: LegacyRandom,
    current: Option<Current>,
    frequency: MusicFrequency,
    current_gain: f32,
    next_song_delay: i32,
    toast_shown: bool,
    /// The situation's music at the last tick, for what asks between ticks
    /// (`getSituationalMusic` there).
    last_music: Option<Music>,
    toasts_shown: u64,
    toasts_hidden: u64,
    /// Songs asked for so far.
    started: u64,
}

/// `MusicManager.STARTING_DELAY`.
const STARTING_DELAY: i32 = 100;

impl Default for MusicManager {
    /// `RandomSource.create()`: a generator of its own, seeded from the clock.
    fn default() -> MusicManager {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i64);
        MusicManager::new(seed, MusicFrequency::Default)
    }
}

impl MusicManager {
    /// With the frequency the options start with (the constructor's: the first wait
    /// stays 100 ticks).
    pub fn new(seed: i64, frequency: MusicFrequency) -> MusicManager {
        MusicManager {
            random: LegacyRandom::new(seed),
            current: None,
            frequency,
            current_gain: 1.0,
            next_song_delay: STARTING_DELAY,
            toast_shown: false,
            last_music: None,
            toasts_shown: 0,
            toasts_hidden: 0,
            started: 0,
        }
    }

    /// The frequency, without a new wait (the options read at start-up).
    pub fn start_with(&mut self, frequency: MusicFrequency) {
        self.frequency = frequency;
    }

    /// `tick`: `music` is the situation's (`getSituationalMusic`), `volume` its volume
    /// (`getMusicVolume`); while `loading` (the level loading screen) no song starts.
    pub fn tick(
        &mut self,
        player: &mut dyn MusicPlayer,
        music: Option<&Music>,
        volume: f32,
        loading: bool,
    ) {
        self.last_music = music.cloned();
        if self.current.is_some()
            && self.current_gain != volume
            && !self.fade(player, music, volume)
        {
            return;
        }
        let Some(music) = music else {
            self.next_song_delay = self.next_song_delay.max(STARTING_DELAY);
            return;
        };
        if let Some(current) = &self.current {
            if music.replace_current_music && music.event != current.event {
                player.music_stop(current.id);
                self.next_song_delay = next_int(&mut self.random, 0, music.min_delay / 2);
            }
            if !current.id.is_some_and(|id| player.music_is_active(id)) {
                self.current = None;
                let next = self
                    .frequency
                    .next_song_delay(Some(music), &mut self.random);
                self.next_song_delay = self.next_song_delay.min(next);
            }
        }
        self.next_song_delay = self.next_song_delay.min(music.max_delay);
        if self.current.is_none() && !loading {
            self.next_song_delay -= 1;
            if self.next_song_delay <= 0 {
                self.start_playing(player, music);
            }
        }
    }

    /// `startPlaying`.
    fn start_playing(&mut self, player: &mut dyn MusicPlayer, music: &Music) {
        self.started += 1;
        let result = player.music_play(&music.event);
        match result {
            PlayResult::Started(_) => {
                self.toasts_shown += 1;
                self.toast_shown = true;
            }
            PlayResult::StartedSilently(_) => self.toast_shown = false,
            PlayResult::NotStarted => {}
        }
        self.current = Some(Current {
            event: music.event.clone(),
            id: result.id(),
        });
        self.next_song_delay = i32::MAX;
    }

    /// `showNowPlayingToastIfNeeded`: the music's slider moved up from silence.
    pub fn show_toast_if_needed(&mut self) {
        if !self.toast_shown {
            self.toasts_shown += 1;
            self.toast_shown = true;
        }
    }

    /// `stopPlaying(music)`: only a song of that music; `situation` as for
    /// [`Self::stop_playing`].
    pub fn stop_playing_music(
        &mut self,
        player: &mut dyn MusicPlayer,
        music: &Music,
        situation: Option<&Music>,
    ) {
        if self.is_playing(music) {
            self.stop_playing(player, situation);
        }
    }

    /// `stopPlaying` (a new dimension): the song stops, and the wait starts again from
    /// the situation's music (`getSituationalMusic` now), with 100 ticks more.
    pub fn stop_playing(&mut self, player: &mut dyn MusicPlayer, situation: Option<&Music>) {
        if let Some(current) = self.current.take() {
            player.music_stop(current.id);
            self.toasts_hidden += 1;
        }
        self.next_song_delay =
            self.frequency.next_song_delay(situation, &mut self.random) + STARTING_DELAY;
    }

    /// `fadePlaying`: the gain a step closer to `volume` (slowly up, quickly down);
    /// faded to nothing, the song stops. False once there is no song.
    fn fade(&mut self, player: &mut dyn MusicPlayer, music: Option<&Music>, volume: f32) -> bool {
        if self.current.is_none() {
            return false;
        }
        if self.current_gain == volume {
            return true;
        }
        if self.current_gain < volume {
            self.current_gain += clamp(self.current_gain, 5.0E-4, 0.005);
            if self.current_gain > volume {
                self.current_gain = volume;
            }
        } else {
            self.current_gain = 0.03 * volume + 0.97 * self.current_gain;
            if (self.current_gain - volume).abs() < 1.0E-4 || self.current_gain < volume {
                self.current_gain = volume;
            }
        }
        self.current_gain = clamp(self.current_gain, 0.0, 1.0);
        if self.current_gain <= 1.0E-4 {
            self.stop_playing(player, music);
            false
        } else {
            player.music_set_gain(self.current_gain);
            true
        }
    }

    /// `isPlayingMusic`.
    pub fn is_playing(&self, music: &Music) -> bool {
        self.current
            .as_ref()
            .is_some_and(|c| c.event == music.event)
    }

    /// `setMinutesBetweenSongs`: the option changed; a new wait from the situation's
    /// music.
    pub fn set_frequency(&mut self, frequency: MusicFrequency, situation: Option<&Music>) {
        self.frequency = frequency;
        self.next_song_delay = frequency.next_song_delay(situation, &mut self.random);
    }

    /// The situation's music at the last tick: what a caller between ticks takes for
    /// `getSituationalMusic`.
    pub fn last_music(&self) -> Option<&Music> {
        self.last_music.as_ref()
    }

    pub fn frequency(&self) -> MusicFrequency {
        self.frequency
    }

    /// The song playing (or asked for).
    pub fn current(&self) -> Option<InstanceId> {
        self.current.as_ref().and_then(|c| c.id)
    }

    /// The ticks until the next song may start.
    pub fn next_song_delay(&self) -> i32 {
        self.next_song_delay
    }

    pub fn gain(&self) -> f32 {
        self.current_gain
    }

    /// How many times the Now Playing toast was asked to show, and to hide.
    pub fn toasts(&self) -> (u64, u64) {
        (self.toasts_shown, self.toasts_hidden)
    }
}

#[cfg(test)]
#[path = "music_tests.rs"]
mod tests;
