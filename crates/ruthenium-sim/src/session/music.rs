//! The music and the records (`Minecraft.getSituationalMusic`, `getMusicVolume` and
//! `LevelEventHandler`'s jukebox songs). The music itself is the sound engine's
//! (`ruthenium_audio::music`); this says what the situation asks of it.

use std::borrow::Cow;

use ruthenium_audio::music::Music;
use ruthenium_javamath::mth;

use super::*;
use crate::environment::nbt_to_json;

/// `LevelEvent.SOUND_STOP_JUKEBOX_SONG`.
const LEVEL_EVENT_RECORD_STOPS: i32 = 1011;

/// What the music is asked for in a tick: the situation's music, its volume, and
/// whether the level loading screen is up (no song starts under it).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct MusicSituation {
    pub music: Option<Music>,
    pub volume: f32,
    pub loading: bool,
}

impl Game {
    /// `getSituationalMusic` and `getMusicVolume`: outside a level the menus' music;
    /// in the End under a boss bar that asks for it, the dragon's; else the level's
    /// background music where the camera is (the biome's, else the dimension's),
    /// creative's or under water's where it has them, at the music volume there (the
    /// pale garden's is 0). No screen of Ruthenium's has music of its own (vanilla's
    /// credits do).
    pub(super) fn music_situation(&self) -> MusicSituation {
        let Some(w) = &self.world else {
            return MusicSituation {
                music: Some(Music::MENU),
                volume: 1.0,
                loading: false,
            };
        };
        // The camera's probe, at the camera's quart (not zoomed: neither attribute
        // asks for full resolution).
        let camera = w.player.eye_position().map(mth::floor);
        let biome = w.level.noise_biome_id(camera.map(|v| v >> 2));
        let volume = w.environment.music_volume(biome);
        let loading = w.load.is_some();
        if w.dimension == "minecraft:the_end" && self.hud_text.music_boss() {
            return MusicSituation {
                music: Some(Music::END_BOSS),
                volume,
                loading,
            };
        }
        let abilities = &w.player.abilities;
        let creative = abilities.instabuild && abilities.may_fly;
        let music = w
            .environment
            .background_music(biome)
            .select(creative, w.player.is_under_water())
            .cloned();
        MusicSituation {
            music,
            volume,
            loading,
        }
    }

    /// `MusicManager.tick`, before the sounds' tick.
    pub(super) fn music_tick(&mut self) {
        let s = self.music_situation();
        if let Some(mut engine) = self.sounds.handle().lock() {
            engine.music_tick(s.music.as_ref(), s.volume, s.loading);
        }
    }

    /// `setLevel` (a login, a respawn in another dimension): every sound stops, the
    /// new level's jukeboxes play nothing; in another dimension the song stops too
    /// (`ClientPacketListener.java:1305`) and the wait starts again.
    pub(super) fn music_level_changed(&mut self, dimension_changed: bool) {
        self.sounds.record_level_changed();
        if dimension_changed {
            let s = self.music_situation();
            if let Some(mut engine) = self.sounds.handle().lock() {
                engine.music_stop_playing(s.music.as_ref());
            }
        }
    }

    /// Level events 1010 and 1011 (`LevelEventHandler.java:109-113`): a jukebox starts
    /// the song of the `jukebox_song` registry's entry `data` (an entry there isn't
    /// does nothing) and says what it is; or stops.
    pub(super) fn record_event(&mut self, event: i32, pos: [i32; 3], data: i32) {
        if event == LEVEL_EVENT_RECORD_STARTS {
            if let Some((sound, description)) = self.record_song(data) {
                self.sounds.record_play(pos, sound);
                self.hud_text.now_playing(description);
            }
        } else if event == LEVEL_EVENT_RECORD_STOPS {
            self.sounds.record_stop(pos);
        }
    }

    /// A song of the jukebox registry: its sound event and what it is called, as the
    /// server sent it, else as the game's own entry of that name has it (an entry
    /// neither has is taken for one of vanilla's, which are named so).
    pub(super) fn record_song(&self, id: i32) -> Option<(Cow<'static, str>, Tag)> {
        const REGISTRY: &str = "minecraft:jukebox_song";
        let (_, entries) = self
            .configured
            .registries
            .iter()
            .find(|(r, _)| r == REGISTRY)?;
        let entry = entries.get(usize::try_from(id).ok()?)?;
        let definition = match &entry.data {
            Some(tag) => Some(nbt_to_json(tag)),
            None => self
                .physics
                .as_ref()
                .and_then(|p| p.registries.get(REGISTRY)?.get(&entry.id).cloned()),
        };
        let path = entry.id.strip_prefix("minecraft:").unwrap_or(&entry.id);
        let sound = definition
            .as_ref()
            .and_then(|d| d.get("sound_event"))
            .and_then(|s| match s {
                serde_json::Value::String(s) => Some(s.as_str()),
                serde_json::Value::Object(o) => o.get("sound_id")?.as_str(),
                _ => None,
            })
            .map_or_else(
                || format!("minecraft:music_disc.{path}"),
                |s| {
                    if s.contains(':') {
                        s.to_owned()
                    } else {
                        format!("minecraft:{s}")
                    }
                },
            );
        let description = match &entry.data {
            Some(data) => data
                .as_compound()
                .and_then(|d| d.get("description").cloned()),
            None => None,
        };
        let description = description.unwrap_or_else(|| {
            let key = format!("jukebox_song.{}", entry.id.replace([':', '/'], "."));
            translation(&key, Vec::new())
        });
        Some((Cow::Owned(sound), description))
    }
}
