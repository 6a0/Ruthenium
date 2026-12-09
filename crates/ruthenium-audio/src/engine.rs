//! The game's side of sound: vanilla's `SoundEngine` and `ChannelAccess` over the
//! mixer's voices.
//!
//! A play resolves its event to one sound with the instance's random, works out the
//! final volume (`clamp(volume) * clamp(category * master)`, skipping a silent one
//! unless it may start silent or is music), takes a voice from the static or the
//! streaming pool (none left: the sound doesn't play, as in vanilla) and starts it as
//! soon as its samples are there: at once from the cache, else when the decoding thread
//! has them. Nothing here reads files or decodes.
//!
//! Ticks follow `tickInGameSound`: the tick count goes on, sounds that follow an entity
//! (`EntityBoundSoundInstance`) move with it or stop when it is gone, a stopped voice's
//! instance is forgotten once it is 20 ticks old, and delayed sounds start when due.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ruthenium_assets::Id;
use ruthenium_javamath::random::JavaRandom;

use crate::cache::{DEFAULT_BUDGET, PcmCache};
use crate::decode::Pcm;
use crate::events::{Choice, Chosen, INTENTIONALLY_EMPTY, SoundEvents, id_key};
use crate::mixer::{Command, Feed, MixerLink, STATIC_VOICES, StreamFeed, VOICES, VoiceParams};
use crate::music::{Music, MusicFrequency, MusicManager, MusicPlayer};
use crate::source::{SoundSource, Volumes};
use crate::spatial::{ListenerCell, Placement};

/// `SoundEngine.MIN_SOURCE_LIFETIME`.
const MIN_SOURCE_LIFETIME: i32 = 20;

/// What a sound follows as it plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    /// Stays where it started.
    None,
    /// An entity, by id (`EntityBoundSoundInstance`).
    Entity(i32),
    /// Whoever played it moves it each tick with [`Engine::instance_set`] and stops it
    /// with [`Engine::instance_stop`] (a `TickableSoundInstance`).
    Caller,
}

/// One sound to play (`SoundInstance`).
#[derive(Debug, Clone, PartialEq)]
pub struct SoundInstance {
    pub event: Cow<'static, str>,
    pub source: SoundSource,
    pub volume: f32,
    pub pitch: f32,
    /// `RandomSource.create(seed)`: picks the event's sound.
    pub seed: i64,
    pub position: [f64; 3],
    pub looping: bool,
    /// Ticks between plays of a sound that loops by playing again.
    pub delay: i32,
    /// `Attenuation.LINEAR` (else none).
    pub linear: bool,
    /// Placed relative to the listener (UI, music).
    pub relative: bool,
    pub follow: Follow,
    pub can_start_silent: bool,
}

impl SoundInstance {
    /// `SimpleSoundInstance(event, source, volume, pitch, random, x, y, z)`.
    pub fn at(
        event: impl Into<Cow<'static, str>>,
        source: SoundSource,
        volume: f32,
        pitch: f32,
        seed: i64,
        position: [f64; 3],
    ) -> SoundInstance {
        SoundInstance {
            event: event.into(),
            source,
            volume,
            pitch,
            seed,
            position,
            looping: false,
            delay: 0,
            linear: true,
            relative: false,
            follow: Follow::None,
            can_start_silent: false,
        }
    }

    /// `SimpleSoundInstance.forUI`: at the listener, no distance.
    pub fn ui(
        event: impl Into<Cow<'static, str>>,
        pitch: f32,
        volume: f32,
        seed: i64,
    ) -> SoundInstance {
        SoundInstance {
            linear: false,
            relative: true,
            ..SoundInstance::at(event, SoundSource::Ui, volume, pitch, seed, [0.0; 3])
        }
    }

    /// `SimpleSoundInstance.forMusic`: a song, at the listener, no distance.
    pub fn music(event: impl Into<Cow<'static, str>>, seed: i64) -> SoundInstance {
        SoundInstance {
            linear: false,
            relative: true,
            ..SoundInstance::at(event, SoundSource::Music, 1.0, 1.0, seed, [0.0; 3])
        }
    }

    /// `SimpleSoundInstance.forJukeboxSong`: a record at the jukebox's centre, loud
    /// (volume 4: heard four times as far).
    pub fn record(
        event: impl Into<Cow<'static, str>>,
        seed: i64,
        position: [f64; 3],
    ) -> SoundInstance {
        SoundInstance::at(event, SoundSource::Records, 4.0, 1.0, seed, position)
    }

    /// `EntityBoundSoundInstance`: starts where the entity is (as floats) and follows it.
    pub fn entity(
        event: impl Into<Cow<'static, str>>,
        source: SoundSource,
        volume: f32,
        pitch: f32,
        seed: i64,
        id: i32,
        position: [f64; 3],
    ) -> SoundInstance {
        SoundInstance {
            follow: Follow::Entity(id),
            ..SoundInstance::at(
                event,
                source,
                volume,
                pitch,
                seed,
                position.map(|v| f64::from(v as f32)),
            )
        }
    }

    /// An `AbstractTickableSoundInstance`: whoever plays it moves it each tick
    /// ([`Follow::Caller`]); it starts where it is put (vanilla's own start at the
    /// origin until their first tick).
    pub fn instance_ticking(
        event: impl Into<Cow<'static, str>>,
        source: SoundSource,
        volume: f32,
        pitch: f32,
        seed: i64,
        position: [f64; 3],
    ) -> SoundInstance {
        SoundInstance {
            follow: Follow::Caller,
            ..SoundInstance::at(event, source, volume, pitch, seed, position)
        }
    }
}

/// What a play came to (`SoundEngine.PlayResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayResult {
    Started(InstanceId),
    StartedSilently(InstanceId),
    NotStarted,
}

impl PlayResult {
    pub fn id(self) -> Option<InstanceId> {
        match self {
            PlayResult::Started(id) | PlayResult::StartedSilently(id) => Some(id),
            PlayResult::NotStarted => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(u64);

impl InstanceId {
    #[cfg(test)]
    pub(crate) fn for_test(n: u64) -> InstanceId {
        InstanceId(n)
    }
}

/// What an entity is to a sound that follows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityState {
    pub position: [f64; 3],
    pub silent: bool,
}

/// Asks for samples off the engine's thread; the answers come back as
/// [`Engine::decoded`] and [`Engine::stream_opened`].
pub trait Fetch: Send {
    fn decode(&mut self, file: &Id);
    fn stream(&mut self, slot: u16, file: &Id, looping: bool);
}

#[derive(Debug)]
struct Instance {
    sound: SoundInstance,
    random: JavaRandom,
    /// The sound the last play chose.
    chosen: Option<Chosen>,
    /// The voice, while it holds one (`instanceToChannel`).
    slot: Option<u16>,
    /// The voice has stopped (`ChannelHandle.isStopped`).
    released: bool,
    delete_time: i32,
    /// A followed entity is gone or the caller stopped it (`stop()` of a tickable).
    stopped: bool,
    /// The linear range its voice was given as it started: fixed while it plays
    /// (`SoundEngine.play` sets `linearAttenuation` once).
    range: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    /// Waiting for its samples.
    Waiting(InstanceId),
    Playing(InstanceId),
}

/// See the module docs.
pub struct Engine {
    events: Arc<SoundEvents>,
    link: Option<MixerLink>,
    fetch: Option<Box<dyn Fetch>>,
    volumes: Volumes,
    tick_count: i32,
    next_id: u64,
    instances: HashMap<InstanceId, Instance>,
    slots: Box<[Slot]>,
    /// Voice parameters waiting for their samples, by slot.
    waiting_params: Box<[Option<(VoiceParams, bool)>]>,
    ticking: Vec<InstanceId>,
    queued: Vec<(InstanceId, i32)>,
    cache: PcmCache,
    /// Files being decoded, and the slots waiting for each.
    decoding: HashMap<String, Vec<u16>>,
    listener: Arc<ListenerCell>,
    warned: HashSet<String>,
    /// Files that could not be decoded or opened since the sounds were set (a reload):
    /// they are not read again on every play. (Vanilla keeps a failed buffer's future
    /// too, until the next reload.)
    failed: HashSet<String>,
    /// The file each slot waiting for its stream asked for.
    streaming: Box<[Option<String>]>,
    /// Incremented on every `set_sounds` so stale callbacks from an old loader thread
    /// cannot poison the next session's cache, failed set, or voice slots.
    generation: u64,
    /// Plays dropped because no output was open.
    pub dropped: u64,
    /// `gainBySource`: a category's gain on top of its slider (the music's fade).
    gain_by_source: [f32; SoundSource::COUNT],
    /// `MusicManager`: the songs.
    music: MusicManager,
    /// Seeds for the songs' own generators (`createUnseededRandom`).
    music_seeds: JavaRandom,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("events", &self.events.len())
            .field("loaded", &self.link.is_some())
            .field("instances", &self.instances.len())
            .finish_non_exhaustive()
    }
}

impl Engine {
    pub fn new(listener: Arc<ListenerCell>) -> Engine {
        Engine {
            events: Arc::default(),
            link: None,
            fetch: None,
            volumes: Volumes::default(),
            tick_count: 0,
            next_id: 0,
            instances: HashMap::new(),
            slots: vec![Slot::Free; VOICES].into_boxed_slice(),
            waiting_params: vec![None; VOICES].into_boxed_slice(),
            ticking: Vec::new(),
            queued: Vec::new(),
            cache: PcmCache::new(DEFAULT_BUDGET),
            decoding: HashMap::new(),
            listener,
            warned: HashSet::new(),
            failed: HashSet::new(),
            streaming: vec![None; VOICES].into_boxed_slice(),
            generation: 0,
            dropped: 0,
            gain_by_source: [1.0; SoundSource::COUNT],
            music: MusicManager::default(),
            music_seeds: JavaRandom::new(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as i64),
            ),
        }
    }

    /// Monotonic reload generation, incremented on each [`Self::set_sounds`].
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The events of the packs, and what fetches their samples. Returns the new
    /// generation token for loader callbacks.
    pub fn set_sounds(&mut self, events: Arc<SoundEvents>, fetch: Box<dyn Fetch>) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.stop_all();
        self.cache.clear();
        self.decoding.clear();
        self.failed.clear();
        self.warned.clear();
        self.streaming.fill(None);
        self.events = events;
        self.fetch = Some(fetch);
        self.generation
    }

    pub fn events(&self) -> &SoundEvents {
        &self.events
    }

    /// The events in use, shared (for the names commands suggest).
    pub fn shared_events(&self) -> Arc<SoundEvents> {
        self.events.clone()
    }

    /// A mixer's rings: the output is open. What played before is stopped (vanilla
    /// reloads its sound engine for a new device).
    pub fn attach(&mut self, link: MixerLink) {
        self.detach();
        self.link = Some(link);
    }

    /// The output closed: every sound stops, and its voices go with its mixer.
    pub fn detach(&mut self) {
        self.stop_all();
        self.link = None;
        self.slots.fill(Slot::Free);
        self.waiting_params.fill(None);
    }

    /// Sounds can play (`loaded`).
    pub fn is_loaded(&self) -> bool {
        self.link.is_some() && self.fetch.is_some()
    }

    pub fn volumes(&self) -> Volumes {
        self.volumes
    }

    /// A slider moved: the playing sounds of that category (all of them for master) take
    /// the new volume at once (`refreshCategoryVolume`).
    pub fn set_volume(&mut self, source: SoundSource, value: f32) {
        self.volumes.set(source, value.clamp(0.0, 1.0));
        self.pump();
        let ids: Vec<InstanceId> = self.instances.keys().copied().collect();
        for id in ids {
            let i = &self.instances[&id];
            if source == SoundSource::Master || i.sound.source == source {
                self.refresh(id);
            }
        }
    }

    pub fn set_volumes(&mut self, volumes: Volumes) {
        for s in SoundSource::ALL {
            if volumes.get(s) != self.volumes.get(s) {
                self.set_volume(s, volumes.get(s));
            }
        }
    }

    /// Voices in use, static and streaming (`getChannelDebugString`).
    pub fn voices_in_use(&self) -> (usize, usize) {
        let used =
            |r: std::ops::Range<usize>| self.slots[r].iter().filter(|s| **s != Slot::Free).count();
        (used(0..STATIC_VOICES), used(STATIC_VOICES..VOICES))
    }

    pub fn tick_count(&self) -> i32 {
        self.tick_count
    }

    pub fn cache(&self) -> &PcmCache {
        &self.cache
    }

    /// `SoundEngine.play`.
    pub fn play(&mut self, sound: SoundInstance) -> PlayResult {
        self.pump();
        if !self.is_loaded() {
            self.dropped += 1;
            return PlayResult::NotStarted;
        }
        let id = self.new_instance(sound);
        let result = self.start(id);
        if result == PlayResult::NotStarted {
            self.instances.remove(&id);
        }
        result
    }

    /// `SoundEngine.playDelayed`: plays `delay` ticks from now.
    pub fn play_delayed(&mut self, sound: SoundInstance, delay: i32) -> InstanceId {
        let id = self.new_instance(sound);
        self.queued.push((id, self.tick_count + delay));
        id
    }

    fn new_instance(&mut self, sound: SoundInstance) -> InstanceId {
        self.next_id += 1;
        let id = InstanceId(self.next_id);
        self.instances.insert(
            id,
            Instance {
                random: JavaRandom::new(sound.seed),
                sound,
                chosen: None,
                slot: None,
                released: false,
                delete_time: 0,
                stopped: false,
                range: None,
            },
        );
        id
    }

    /// `clamp(volume) * clamp(final category volume) * the category's gain`.
    fn final_volume(&self, volume: f32, source: SoundSource) -> f32 {
        volume.clamp(0.0, 1.0)
            * self.volumes.final_volume(source).clamp(0.0, 1.0)
            * self.gain_by_source[source.index()]
    }

    /// The instance's volume with its sound's (`getVolume`), and pitch (`getPitch`).
    fn volume_and_pitch(i: &Instance) -> (f32, f32) {
        let c = i.chosen.as_ref();
        (
            i.sound.volume * c.map_or(1.0, |c| c.volume),
            i.sound.pitch * c.map_or(1.0, |c| c.pitch),
        )
    }

    fn start(&mut self, id: InstanceId) -> PlayResult {
        if !self.is_loaded() {
            return PlayResult::NotStarted;
        }
        let events = self.events.clone();
        let Some(i) = self.instances.get_mut(&id) else {
            return PlayResult::NotStarted;
        };
        if i.sound.event == INTENTIONALLY_EMPTY {
            return PlayResult::NotStarted;
        }
        let chosen = match events.choose(&i.sound.event, &mut i.random) {
            Choice::Sound(c) => c,
            Choice::Unknown => {
                let event = i.sound.event.to_string();
                if self.warned.insert(event.clone()) {
                    eprintln!("[sound] Unable to play unknown soundEvent: {event}");
                }
                return PlayResult::NotStarted;
            }
            Choice::Empty => {
                let event = i.sound.event.to_string();
                if self.warned.insert(event.clone()) {
                    eprintln!("[sound] Unable to play empty soundEvent: {event}");
                }
                return PlayResult::NotStarted;
            }
        };
        i.chosen = Some(chosen);
        let (volume, pitch) = Engine::volume_and_pitch(i);
        let chosen = i.chosen.clone().expect("just set");
        let attenuation = chosen.attenuation(volume);
        let source = i.sound.source;
        let final_volume = self.final_volume(volume, source);
        let i = &self.instances[&id];
        let silently = final_volume == 0.0;
        if silently && !i.sound.can_start_silent && source != SoundSource::Music {
            return PlayResult::NotStarted;
        }
        let Some(slot) = self.free_slot(chosen.stream) else {
            return PlayResult::NotStarted;
        };
        let params = VoiceParams {
            gain: final_volume,
            pitch: pitch.clamp(0.5, 2.0),
            place: Placement {
                position: i.sound.position.map(|v| v as f32),
                relative: i.sound.relative,
                max_distance: i.sound.linear.then_some(attenuation),
            },
        };
        // `shouldLoopAutomatically`: looping with no delay; a stream loops itself.
        let looping = i.sound.looping && i.sound.delay <= 0;
        let tickable = i.sound.follow != Follow::None;
        let i = self.instances.get_mut(&id).expect("present");
        i.slot = Some(slot);
        i.range = params.place.max_distance;
        i.released = false;
        i.delete_time = self.tick_count + MIN_SOURCE_LIFETIME;
        self.slots[usize::from(slot)] = Slot::Waiting(id);
        let file = chosen.file_id();
        let key = id_key(&file);
        if self.failed.contains(&key) {
            // It failed before: it plays nothing, as then.
            self.release(slot);
        } else if chosen.stream {
            self.waiting_params[usize::from(slot)] = Some((params, false));
            self.streaming[usize::from(slot)] = Some(key);
            if let Some(f) = self.fetch.as_mut() {
                f.stream(slot, &file, looping);
            }
        } else {
            self.waiting_params[usize::from(slot)] = Some((params, looping));
            match self.cache.get(&key) {
                Some(pcm) => self.begin(slot, Feed::Static(pcm)),
                None => {
                    let first = !self.decoding.contains_key(&key);
                    self.decoding.entry(key).or_default().push(slot);
                    if first && let Some(f) = self.fetch.as_mut() {
                        f.decode(&file);
                    }
                }
            }
        }
        if tickable && !self.ticking.contains(&id) {
            self.ticking.push(id);
        }
        if silently {
            PlayResult::StartedSilently(id)
        } else {
            PlayResult::Started(id)
        }
    }

    /// A free voice of the pool (`CountingChannelPool.acquire`).
    fn free_slot(&self, stream: bool) -> Option<u16> {
        let range = if stream {
            STATIC_VOICES..VOICES
        } else {
            0..STATIC_VOICES
        };
        range
            .into_iter()
            .find(|&s| self.slots[s] == Slot::Free)
            .map(|s| s as u16)
    }

    /// Starts a waiting voice with its samples.
    fn begin(&mut self, slot: u16, feed: Feed) {
        let s = usize::from(slot);
        let (Slot::Waiting(id), Some((params, looping))) =
            (self.slots[s], self.waiting_params[s].take())
        else {
            return;
        };
        let Some(link) = self.link.as_mut() else {
            return;
        };
        match link.commands.push(Command::Play {
            slot,
            feed,
            params,
            looping,
        }) {
            Ok(()) => self.slots[s] = Slot::Playing(id),
            Err(_) => self.release(slot),
        }
    }

    /// A file's samples arrived (or couldn't be had: then it is not decoded again until
    /// the sounds are set anew).
    pub fn decoded(&mut self, file: &Id, pcm: Result<Arc<Pcm>, String>) {
        self.decoded_once(file, pcm, true);
    }

    /// Like [`Self::decoded`], ignoring callbacks from a previous `set_sounds` generation.
    pub(crate) fn decoded_gen(
        &mut self,
        generation: u64,
        file: &Id,
        pcm: Result<Arc<Pcm>, String>,
    ) {
        if generation == self.generation {
            self.decoded_once(file, pcm, true);
        }
    }

    /// A file couldn't be decoded for now (too much sound is decoded at once): the next
    /// play tries again.
    pub fn decoded_for_now(&mut self, file: &Id, why: String) {
        self.decoded_once(file, Err(why), false);
    }

    pub(crate) fn decoded_for_now_gen(&mut self, generation: u64, file: &Id, why: String) {
        if generation == self.generation {
            self.decoded_once(file, Err(why), false);
        }
    }

    fn decoded_once(&mut self, file: &Id, pcm: Result<Arc<Pcm>, String>, lasting: bool) {
        self.pump();
        let key = id_key(file);
        let slots = self.decoding.remove(&key).unwrap_or_default();
        match pcm {
            Ok(pcm) => {
                self.cache.insert(key, pcm.clone());
                for slot in slots {
                    self.begin(slot, Feed::Static(pcm.clone()));
                }
            }
            Err(e) => {
                if self.warned.insert(key.clone()) {
                    eprintln!("[sound] {key}: {e}");
                }
                if lasting {
                    self.failed.insert(key);
                }
                for slot in slots {
                    if matches!(self.slots[usize::from(slot)], Slot::Waiting(_)) {
                        self.release(slot);
                    }
                }
            }
        }
    }

    /// A stream is ready to play in `slot` (or couldn't be opened).
    pub fn stream_opened(&mut self, slot: u16, feed: Result<StreamFeed, String>) {
        self.stream_opened_gen(self.generation, slot, feed);
    }

    pub(crate) fn stream_opened_gen(
        &mut self,
        generation: u64,
        slot: u16,
        feed: Result<StreamFeed, String>,
    ) {
        if generation != self.generation {
            return;
        }
        self.pump();
        let file = self
            .streaming
            .get_mut(usize::from(slot))
            .and_then(Option::take);
        match feed {
            Ok(feed) => self.begin(slot, Feed::Stream(Box::new(feed))),
            Err(e) => {
                eprintln!("[sound] stream: {e}");
                if let Some(file) = file {
                    self.failed.insert(file);
                }
                if matches!(self.slots.get(usize::from(slot)), Some(Slot::Waiting(_))) {
                    self.release(slot);
                }
            }
        }
    }

    /// The voice is free again (`ChannelHandle.release`).
    fn release(&mut self, slot: u16) {
        let s = usize::from(slot);
        if let Slot::Waiting(id) | Slot::Playing(id) = self.slots[s]
            && let Some(i) = self.instances.get_mut(&id)
            && i.slot == Some(slot)
        {
            i.released = true;
        }
        self.slots[s] = Slot::Free;
        self.waiting_params[s] = None;
    }

    /// Takes back the voices the mixer finished (`scheduleTick`'s release of stopped
    /// channels); their samples are dropped here, never in the mixer.
    pub fn pump(&mut self) {
        let mut done: Vec<u16> = Vec::new();
        if let Some(link) = self.link.as_mut() {
            while let Ok(r) = link.retired.pop() {
                done.push(r.slot);
                drop(r.feed);
            }
        }
        for slot in done {
            if matches!(self.slots.get(usize::from(slot)), Some(Slot::Playing(_))) {
                self.release(slot);
            }
        }
    }

    /// `SoundEngine.stop(instance)`.
    pub fn stop(&mut self, id: InstanceId) {
        self.pump();
        let Some(slot) = self.instances.get(&id).and_then(|i| i.slot) else {
            return;
        };
        match self.slots[usize::from(slot)] {
            Slot::Playing(p) if p == id => {
                if let Some(link) = self.link.as_mut() {
                    let _ = link.commands.push(Command::Stop { slot });
                }
            }
            // Its samples never came: nothing to stop in the mixer.
            Slot::Waiting(w) if w == id => self.release(slot),
            _ => {}
        }
    }

    /// `SoundEngine.stop(sound, source)`: by event and category; neither stops all.
    pub fn stop_matching(&mut self, event: Option<&str>, source: Option<SoundSource>) {
        if event.is_none() && source.is_none() {
            self.stop_all();
            return;
        }
        let ids: Vec<InstanceId> = self
            .instances
            .iter()
            .filter(|(_, i)| i.slot.is_some() && !i.released)
            .filter(|(_, i)| source.is_none_or(|s| i.sound.source == s))
            .filter(|(_, i)| event.is_none_or(|e| i.sound.event == e))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.stop(id);
        }
    }

    /// `stopAll`: every voice stops and every instance is forgotten.
    pub fn stop_all(&mut self) {
        self.pump();
        for slot in 0..VOICES {
            match self.slots[slot] {
                Slot::Playing(_) => {
                    if let Some(link) = self.link.as_mut() {
                        let _ = link.commands.push(Command::Stop { slot: slot as u16 });
                    }
                    // Freed when the mixer hands it back; forgotten now.
                }
                Slot::Waiting(_) => self.release(slot as u16),
                Slot::Free => {}
            }
        }
        self.instances.clear();
        self.ticking.clear();
        self.queued.clear();
    }

    /// Whether a sound is still playing or about to (`isActive`).
    pub fn is_active(&self, id: InstanceId) -> bool {
        self.instances.get(&id).is_some_and(|i| i.slot.is_some())
            || self.queued.iter().any(|(q, _)| *q == id)
    }

    /// Moves a [`Follow::Caller`] sound: its volume, pitch and place for this tick,
    /// sent to its voice by the next [`Engine::tick`] (as `tickInGameSound` does after
    /// the instance's own `tick`). Its range stays the one it started with.
    pub fn instance_set(&mut self, id: InstanceId, volume: f32, pitch: f32, position: [f64; 3]) {
        if let Some(i) = self.instances.get_mut(&id) {
            i.sound.volume = volume;
            i.sound.pitch = pitch;
            i.sound.position = position;
        }
    }

    /// Stops a [`Follow::Caller`] sound at the next tick (`AbstractTickableSoundInstance.stop`).
    pub fn instance_stop(&mut self, id: InstanceId) {
        if let Some(i) = self.instances.get_mut(&id) {
            i.stopped = true;
            i.sound.looping = false;
        }
    }

    /// Sends an instance's current volume, pitch and place to its voice.
    fn refresh(&mut self, id: InstanceId) {
        let Some(i) = self.instances.get(&id) else {
            return;
        };
        let Some(slot) = i.slot else { return };
        let (volume, pitch) = Engine::volume_and_pitch(i);
        let gain = self.final_volume(volume, i.sound.source);
        let s = usize::from(slot);
        let update = |p: VoiceParams| VoiceParams {
            gain,
            pitch: pitch.clamp(0.5, 2.0),
            place: Placement {
                position: i.sound.position.map(|v| v as f32),
                ..p.place
            },
        };
        match self.slots[s] {
            Slot::Waiting(w) if w == id => {
                if let Some((p, _)) = self.waiting_params[s].as_mut() {
                    *p = update(*p);
                }
            }
            Slot::Playing(p) if p == id => {
                let Some(link) = self.link.as_mut() else {
                    return;
                };
                // The placement's range and relativity don't change once playing.
                let i = &self.instances[&id];
                let params = VoiceParams {
                    gain,
                    pitch: pitch.clamp(0.5, 2.0),
                    place: Placement {
                        position: i.sound.position.map(|v| v as f32),
                        relative: i.sound.relative,
                        max_distance: i.range,
                    },
                };
                let _ = link.commands.push(Command::Set { slot, params });
            }
            _ => {}
        }
    }

    /// `SoundEngine.tick`: `entity` says where a followed entity is, `None` once it
    /// is gone.
    pub fn tick(&mut self, paused: bool, entity: &dyn Fn(i32) -> Option<EntityState>) {
        self.pump();
        if paused {
            // `tickMusicWhenPaused`: finished music is forgotten.
            self.instances
                .retain(|_, i| !(i.sound.source == SoundSource::Music && i.released));
            return;
        }
        self.tick_count += 1;
        for id in self.ticking.clone() {
            let Some(i) = self.instances.get_mut(&id) else {
                continue;
            };
            let mut stop = false;
            if let Follow::Entity(e) = i.sound.follow {
                match entity(e) {
                    Some(state) => {
                        // `canPlaySound`: a silent entity's sound stops.
                        stop |= state.silent;
                        i.sound.position = state.position.map(|v| f64::from(v as f32));
                        if crate::loader::trace() {
                            eprintln!(
                                "[sound] {} follows entity {e} to {:?}",
                                i.sound.event, i.sound.position
                            );
                        }
                    }
                    None => {
                        i.stopped = true;
                        i.sound.looping = false;
                    }
                }
            }
            if stop || i.stopped {
                self.stop(id);
            } else {
                self.refresh(id);
            }
        }
        // Forget what has stopped and is old enough; a sound that loops by playing again
        // is queued to.
        let tick = self.tick_count;
        let done: Vec<InstanceId> = self
            .instances
            .iter()
            .filter(|(_, i)| i.slot.is_some() && i.released && i.delete_time <= tick)
            .map(|(id, _)| *id)
            .collect();
        for id in done {
            let i = self.instances.get_mut(&id).expect("present");
            i.slot = None;
            if i.sound.looping && i.sound.delay > 0 {
                let delay = i.sound.delay;
                self.queued.push((id, tick + delay));
            } else {
                self.instances.remove(&id);
            }
            self.ticking.retain(|t| *t != id);
        }
        let (due, later): (Vec<_>, Vec<_>) = self.queued.drain(..).partition(|(_, at)| tick >= *at);
        self.queued = later;
        for (id, _) in due {
            if let Some(Follow::Entity(e)) = self.instances.get(&id).map(|i| i.sound.follow)
                && let Some(state) = entity(e)
                && let Some(i) = self.instances.get_mut(&id)
            {
                i.sound.position = state.position.map(|v| f64::from(v as f32));
            }
            if self.start(id) == PlayResult::NotStarted {
                self.instances.remove(&id);
                self.ticking.retain(|t| *t != id);
            }
        }
    }

    /// Where the listener is now, for sounds delayed by their distance.
    pub fn listener_position(&self) -> [f32; 3] {
        self.listener.load().map_or([0.0; 3], |l| l.position)
    }

    /// Where the listener is now, if a listener has been placed yet.
    pub fn listener_if_set(&self) -> Option<[f32; 3]> {
        self.listener.load().map(|l| l.position)
    }

    /// `updateCategoryVolume`: a category's gain (0 to 1) on top of its slider; its
    /// playing sounds take it at once.
    pub fn music_set_category_gain(&mut self, source: SoundSource, gain: f32) {
        self.gain_by_source[source.index()] = gain.clamp(0.0, 1.0);
        self.pump();
        let ids: Vec<InstanceId> = self.instances.keys().copied().collect();
        for id in ids {
            if source == SoundSource::Master || self.instances[&id].sound.source == source {
                self.refresh(id);
            }
        }
    }

    /// `MusicManager.tick`, before the sounds' tick: `music` is what the situation
    /// asks for, `volume` its volume, and no song starts while a level `loading`.
    pub fn music_tick(&mut self, music: Option<&Music>, volume: f32, loading: bool) {
        self.pump();
        let mut manager = std::mem::take(&mut self.music);
        manager.tick(self, music, volume, loading);
        self.music = manager;
    }

    /// `MusicManager.stopPlaying` (another dimension): `situation` is the music the
    /// new situation asks for.
    pub fn music_stop_playing(&mut self, situation: Option<&Music>) {
        let mut manager = std::mem::take(&mut self.music);
        manager.stop_playing(self, situation);
        self.music = manager;
    }

    /// The Music Frequency option changed (`setMinutesBetweenSongs`), against the music
    /// of the last tick.
    pub fn music_set_frequency(&mut self, frequency: MusicFrequency) {
        let situation = self.music.last_music().cloned();
        self.music.set_frequency(frequency, situation.as_ref());
    }

    /// The Music Frequency option as the game starts (no new wait).
    pub fn music_start_with(&mut self, frequency: MusicFrequency) {
        self.music.start_with(frequency);
    }

    /// `showNowPlayingToastIfNeeded`.
    pub fn music_show_toast_if_needed(&mut self) {
        self.music.show_toast_if_needed();
    }

    pub fn music(&self) -> &MusicManager {
        &self.music
    }

    /// `getCurrentMusicTranslationKey` with `NowPlayingToast`'s dots: what the song
    /// playing is called in the language files (`music.game.sweden`).
    pub fn music_now_playing(&self) -> Option<String> {
        let id = self.music.current()?;
        let chosen = self.instances.get(&id)?.chosen.as_ref()?;
        let name = &chosen.name;
        let key = if name.namespace() == "minecraft" {
            name.path().to_owned()
        } else {
            format!("{}.{}", name.namespace(), name.path())
        };
        Some(key.replace('/', "."))
    }
}

impl MusicPlayer for Engine {
    fn music_play(&mut self, event: &str) -> PlayResult {
        let seed = (i64::from(self.music_seeds.next(32)) << 32)
            .wrapping_add(i64::from(self.music_seeds.next(32)));
        let result = self.play(SoundInstance::music(event.to_owned(), seed));
        if crate::loader::trace() {
            eprintln!("[sound] music {event}: {result:?}");
        }
        result
    }

    fn music_stop(&mut self, id: Option<InstanceId>) {
        if let Some(id) = id {
            self.stop(id);
        }
    }

    fn music_is_active(&self, id: InstanceId) -> bool {
        self.is_active(id)
    }

    fn music_set_gain(&mut self, gain: f32) {
        self.music_set_category_gain(SoundSource::Music, gain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::SoundsJson;
    use crate::mixer::Mixer;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Asked {
        decodes: Vec<String>,
        streams: Vec<(u16, String, bool)>,
    }

    struct FakeFetch(Arc<Mutex<Asked>>);

    impl Fetch for FakeFetch {
        fn decode(&mut self, file: &Id) {
            self.0.lock().unwrap().decodes.push(id_key(file));
        }
        fn stream(&mut self, slot: u16, file: &Id, looping: bool) {
            self.0
                .lock()
                .unwrap()
                .streams
                .push((slot, id_key(file), looping));
        }
    }

    const SOUNDS: &str = r#"{
        "hit": {"sounds": [{"name": "hit1", "volume": 0.5, "pitch": 1.5}]},
        "big": {"sounds": [{"name": "big", "attenuation_distance": 8}]},
        "song": {"sounds": [{"name": "song", "stream": true}]},
        "music.test": {"sounds": [{"name": "music/game/tune", "stream": true}]},
        "empty": {"sounds": []}
    }"#;

    struct Rig {
        engine: Engine,
        mixer: Mixer,
        asked: Arc<Mutex<Asked>>,
    }

    fn rig() -> Rig {
        let listener = Arc::new(ListenerCell::default());
        let mut engine = Engine::new(listener.clone());
        let (events, w) = SoundEvents::load(
            [SoundsJson {
                namespace: "minecraft",
                pack: "test",
                bytes: SOUNDS.as_bytes(),
                limits: ruthenium_assets::Limits::trusted(),
            }],
            |_| true,
        );
        assert!(w.is_empty());
        let asked = Arc::new(Mutex::new(Asked::default()));
        engine.set_sounds(Arc::new(events), Box::new(FakeFetch(asked.clone())));
        let (mixer, link) = Mixer::new(48_000, listener);
        engine.attach(link);
        Rig {
            engine,
            mixer,
            asked,
        }
    }

    fn pcm(frames: usize) -> Arc<Pcm> {
        Arc::new(Pcm {
            channels: 1,
            rate: 48_000,
            samples: vec![16384; frames].into_boxed_slice(),
        })
    }

    fn hit(at: [f64; 3]) -> SoundInstance {
        SoundInstance::at("minecraft:hit", SoundSource::Players, 1.0, 1.0, 7, at)
    }

    fn render(m: &mut Mixer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        m.render(&mut out);
        out
    }

    const NONE: &dyn Fn(i32) -> Option<EntityState> = &|_| None;

    #[test]
    fn a_first_play_waits_for_its_samples_then_the_cache_serves() {
        let mut r = rig();
        let id = r.engine.play(hit([0.0, 0.0, -2.0])).id().unwrap();
        assert_eq!(
            r.asked.lock().unwrap().decodes,
            ["minecraft:sounds/hit1.ogg"]
        );
        assert_eq!(r.engine.voices_in_use(), (1, 0));
        assert!(render(&mut r.mixer, 64).iter().all(|s| *s == 0.0));
        let file = Id::minecraft("sounds/hit1.ogg").unwrap();
        r.engine.decoded(&file, Ok(pcm(48_000)));
        // Volume 0.5 (the sound's), pitch 1.5, straight ahead.
        let out = render(&mut r.mixer, 256);
        let front = 0.5 + 0.095_662_1;
        // Two blocks away of 16.
        assert!(
            (out[200] - 0.5 * 0.5 * 0.875 * front).abs() < 1e-4,
            "{}",
            out[200]
        );
        assert!(r.engine.is_active(id));
        // A second play is served from the cache: no new decode.
        r.engine.play(hit([0.0; 3]));
        assert_eq!(r.asked.lock().unwrap().decodes.len(), 1);
        assert_eq!(r.engine.voices_in_use(), (2, 0));
    }

    /// A file that could not be decoded or opened is not read again on every play: a
    /// pack's broken 64 MiB file would be inflated each time the server plays it.
    #[test]
    fn a_failed_file_is_not_fetched_again_until_the_sounds_are_set() {
        let mut r = rig();
        let file = Id::minecraft("sounds/hit1.ogg").unwrap();
        r.engine.play(hit([0.0; 3]));
        r.engine.decoded(&file, Err("broken".into()));
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        for _ in 0..5 {
            r.engine.play(hit([0.0; 3]));
        }
        assert_eq!(r.asked.lock().unwrap().decodes.len(), 1);
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        // A stream that would not open, likewise.
        let song =
            || SoundInstance::at("minecraft:song", SoundSource::Music, 1.0, 1.0, 7, [0.0; 3]);
        r.engine.play(song());
        let slot = r.asked.lock().unwrap().streams[0].0;
        r.engine.stream_opened(slot, Err("broken".into()));
        r.engine.play(song());
        assert_eq!(r.asked.lock().unwrap().streams.len(), 1);
        // Refused for now only (too much sound decoded at once): the next play asks again.
        let big = Id::minecraft("sounds/big.ogg").unwrap();
        let big_play =
            || SoundInstance::at("minecraft:big", SoundSource::Players, 1.0, 1.0, 7, [0.0; 3]);
        r.engine.play(big_play());
        r.engine.decoded_for_now(&big, "too much at once".into());
        r.engine.play(big_play());
        assert_eq!(r.asked.lock().unwrap().decodes.len(), 3);
        // A reload forgets the failures.
        let (events, _) = SoundEvents::load(
            [SoundsJson {
                namespace: "minecraft",
                pack: "test",
                bytes: SOUNDS.as_bytes(),
                limits: ruthenium_assets::Limits::trusted(),
            }],
            |_| true,
        );
        r.engine
            .set_sounds(Arc::new(events), Box::new(FakeFetch(r.asked.clone())));
        r.engine.play(hit([0.0; 3]));
        assert_eq!(r.asked.lock().unwrap().decodes.len(), 4);
    }

    #[test]
    fn volumes_are_clamped_and_multiplied() {
        let mut r = rig();
        r.engine.set_volume(SoundSource::Master, 0.5);
        r.engine.set_volume(SoundSource::Players, 0.8);
        let mut loud = hit([0.0, 0.0, -1.0]);
        loud.volume = 3.0; // 3 * 0.5 = 1.5, clamped to 1, and a range of 1.5 * 16.
        r.engine
            .decoded(&Id::minecraft("sounds/hit1.ogg").unwrap(), Ok(pcm(48_000)));
        r.engine.play(loud);
        let out = render(&mut r.mixer, 256);
        let front = 0.5 + 0.095_662_1;
        // 1 (clamped) * 0.4 (category * master); 1 block away of 24.
        let want = 0.5 * 0.4 * (1.0 - 1.0 / 24.0) * front;
        assert!((out[200] - want).abs() < 1e-4, "{} {want}", out[200]);
        // The slider moves a playing sound at once.
        r.engine.set_volume(SoundSource::Players, 0.2);
        let out = render(&mut r.mixer, 256);
        assert!((out[200] - want / 4.0).abs() < 1e-4);
        // Master moves every category.
        r.engine.set_volume(SoundSource::Master, 0.25);
        let out = render(&mut r.mixer, 256);
        assert!((out[200] - want / 8.0).abs() < 1e-4);
    }

    #[test]
    fn silent_and_unknown_sounds_do_not_start() {
        let mut r = rig();
        r.engine.set_volume(SoundSource::Players, 0.0);
        assert_eq!(r.engine.play(hit([0.0; 3])), PlayResult::NotStarted);
        let mut silent = hit([0.0; 3]);
        silent.can_start_silent = true;
        assert!(matches!(
            r.engine.play(silent),
            PlayResult::StartedSilently(_)
        ));
        let mut music = hit([0.0; 3]);
        music.source = SoundSource::Music;
        r.engine.set_volume(SoundSource::Music, 0.0);
        assert!(matches!(
            r.engine.play(music),
            PlayResult::StartedSilently(_)
        ));
        for event in ["minecraft:nope", "minecraft:empty", INTENTIONALLY_EMPTY] {
            let mut s = hit([0.0; 3]);
            s.event = event.into();
            assert_eq!(r.engine.play(s), PlayResult::NotStarted, "{event}");
        }
    }

    #[test]
    fn the_pools_hold_vanillas_numbers() {
        let mut r = rig();
        for n in 0..STATIC_VOICES {
            assert!(r.engine.play(hit([0.0; 3])).id().is_some(), "{n}");
        }
        assert_eq!(r.engine.play(hit([0.0; 3])), PlayResult::NotStarted);
        let song = || SoundInstance::ui("minecraft:song", 1.0, 1.0, 0);
        for _ in 0..8 {
            assert!(r.engine.play(song()).id().is_some());
        }
        assert_eq!(r.engine.play(song()), PlayResult::NotStarted);
        assert_eq!(r.engine.voices_in_use(), (247, 8));
        assert_eq!(r.asked.lock().unwrap().streams.len(), 8);
    }

    #[test]
    fn stopping_frees_the_voice_and_the_instance_goes_after_20_ticks() {
        let mut r = rig();
        r.engine
            .decoded(&Id::minecraft("sounds/hit1.ogg").unwrap(), Ok(pcm(480_000)));
        let id = r.engine.play(hit([0.0; 3])).id().unwrap();
        render(&mut r.mixer, 64);
        r.engine.stop(id);
        render(&mut r.mixer, 256);
        r.engine.pump();
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        for _ in 0..19 {
            r.engine.tick(false, NONE);
            assert!(r.engine.is_active(id));
        }
        r.engine.tick(false, NONE);
        assert!(!r.engine.is_active(id));
        // A sound waiting for its samples just lets its voice go.
        let waiting = r
            .engine
            .play(SoundInstance::ui("minecraft:big", 1.0, 1.0, 0));
        assert_eq!(r.engine.voices_in_use(), (1, 0));
        r.engine.stop(waiting.id().unwrap());
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        r.engine
            .decoded(&Id::minecraft("sounds/big.ogg").unwrap(), Ok(pcm(100)));
        assert_eq!(r.mixer.playing(), 0);
        render(&mut r.mixer, 64);
        assert_eq!(r.mixer.playing(), 0);
    }

    #[test]
    fn stop_by_event_and_category() {
        let mut r = rig();
        r.engine
            .decoded(&Id::minecraft("sounds/hit1.ogg").unwrap(), Ok(pcm(480_000)));
        r.engine
            .decoded(&Id::minecraft("sounds/big.ogg").unwrap(), Ok(pcm(480_000)));
        r.engine.play(hit([0.0; 3]));
        let mut block =
            SoundInstance::at("minecraft:big", SoundSource::Blocks, 1.0, 1.0, 0, [0.0; 3]);
        r.engine.play(block.clone());
        block.source = SoundSource::Players;
        r.engine.play(block);
        render(&mut r.mixer, 64);
        r.engine
            .stop_matching(Some("minecraft:big"), Some(SoundSource::Players));
        render(&mut r.mixer, 128);
        r.engine.pump();
        assert_eq!(r.mixer.playing(), 2);
        r.engine.stop_matching(None, Some(SoundSource::Players));
        render(&mut r.mixer, 128);
        assert_eq!(r.mixer.playing(), 1);
        r.engine.stop_matching(None, None);
        render(&mut r.mixer, 128);
        assert_eq!(r.mixer.playing(), 0);
    }

    #[test]
    fn an_entity_sound_follows_it_and_stops_when_it_is_gone() {
        let mut r = rig();
        r.engine
            .decoded(&Id::minecraft("sounds/big.ogg").unwrap(), Ok(pcm(480_000)));
        let s = SoundInstance::entity(
            "minecraft:big",
            SoundSource::Hostile,
            1.0,
            1.0,
            0,
            5,
            [4.0, 0.0, 0.0],
        );
        let id = r.engine.play(s).id().unwrap();
        let out = render(&mut r.mixer, 256);
        // 4 blocks right of 8: half the gain, all on the right.
        assert!(out[400].abs() < 1e-6 && (out[401] - 0.25).abs() < 1e-4);
        r.engine.tick(false, &|e| {
            (e == 5).then_some(EntityState {
                position: [-6.0, 0.0, 0.0],
                silent: false,
            })
        });
        let out = render(&mut r.mixer, 256);
        assert!((out[400] - 0.5 * 0.25).abs() < 1e-4 && out[401].abs() < 1e-6);
        r.engine.tick(false, NONE);
        render(&mut r.mixer, 256);
        r.engine.pump();
        assert_eq!(r.mixer.playing(), 0);
        assert!(r.engine.is_active(id));
    }

    /// A tickable sound: its player moves it each tick, its range stays what it started
    /// with, and it stops when told (`tickInGameSound`, `SoundEngine.play`).
    #[test]
    fn a_ticking_sound_takes_its_values_each_tick_and_stops_when_told() {
        let mut r = rig();
        r.engine
            .decoded(&Id::minecraft("sounds/big.ogg").unwrap(), Ok(pcm(480_000)));
        // Volume 2: a gain of 1 (clamped) and a range of 2 * 8 blocks.
        let s = SoundInstance::instance_ticking(
            "minecraft:big",
            SoundSource::Players,
            2.0,
            1.0,
            0,
            [4.0, 0.0, 0.0],
        );
        assert_eq!(s.follow, Follow::Caller);
        let id = r.engine.play(s).id().unwrap();
        let out = render(&mut r.mixer, 256);
        assert!(out[400].abs() < 1e-6 && (out[401] - 0.5 * 0.75).abs() < 1e-4);
        // Moved before the tick: the values reach the voice with it, the range doesn't
        // shrink with the volume.
        r.engine.instance_set(id, 0.5, 1.0, [-6.0, 0.0, 0.0]);
        let out = render(&mut r.mixer, 256);
        assert!(out[400].abs() < 1e-6 && (out[401] - 0.5 * 0.75).abs() < 1e-4);
        r.engine.tick(false, NONE);
        let out = render(&mut r.mixer, 256);
        let want = 0.5 * 0.5 * (1.0 - 6.0 / 16.0);
        assert!(
            (out[400] - want).abs() < 1e-4 && out[401].abs() < 1e-6,
            "{}",
            out[400]
        );
        // No entity to lose: it plays on until stopped.
        for _ in 0..30 {
            r.engine.tick(false, NONE);
        }
        render(&mut r.mixer, 256);
        assert_eq!(r.mixer.playing(), 1);
        r.engine.instance_stop(id);
        r.engine.tick(false, NONE);
        render(&mut r.mixer, 256);
        r.engine.pump();
        assert_eq!(r.mixer.playing(), 0);
        assert!(r.engine.is_active(id));
        for _ in 0..20 {
            r.engine.tick(false, NONE);
        }
        assert!(!r.engine.is_active(id));
    }

    #[test]
    fn delayed_sounds_start_when_due() {
        let mut r = rig();
        r.engine
            .decoded(&Id::minecraft("sounds/big.ogg").unwrap(), Ok(pcm(480_000)));
        let id = r
            .engine
            .play_delayed(SoundInstance::ui("minecraft:big", 1.0, 1.0, 0), 3);
        r.engine.tick(false, NONE);
        r.engine.tick(false, NONE);
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        assert!(r.engine.is_active(id));
        r.engine.tick(false, NONE);
        assert_eq!(r.engine.voices_in_use(), (1, 0));
    }

    #[test]
    fn a_stream_starts_when_opened() {
        let mut r = rig();
        let id = r
            .engine
            .play(SoundInstance::ui("minecraft:song", 1.0, 1.0, 0))
            .id()
            .unwrap();
        let (slot, file, looping) = r.asked.lock().unwrap().streams[0].clone();
        assert_eq!(
            (file.as_str(), looping, usize::from(slot) >= STATIC_VOICES),
            ("minecraft:sounds/song.ogg", false, true)
        );
        let (mut tx, rx) = rtrb::RingBuffer::new(1000);
        tx.push(1000).unwrap();
        r.engine.stream_opened(
            slot,
            Ok(StreamFeed {
                channels: 1,
                rate: 48_000,
                samples: rx,
                ended: Arc::default(),
            }),
        );
        render(&mut r.mixer, 64);
        assert_eq!(r.mixer.playing(), 1);
        assert!(r.engine.is_active(id));
    }

    #[test]
    fn a_new_output_stops_everything() {
        let mut r = rig();
        r.engine.play(hit([0.0; 3]));
        let (mixer, link) = Mixer::new(44_100, Arc::new(ListenerCell::default()));
        r.engine.attach(link);
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        r.engine.detach();
        assert_eq!(r.engine.play(hit([0.0; 3])), PlayResult::NotStarted);
        drop(mixer);
    }

    #[test]
    fn stale_generation_callbacks_are_ignored_after_set_sounds() {
        let mut r = rig();
        let old_gen = r.engine.generation();
        let file = Id::minecraft("sounds/hit.ogg").unwrap();
        // Trigger a reload that advances the engine's generation.
        r.engine.set_sounds(
            Arc::new(SoundEvents::default()),
            Box::new(FakeFetch(Arc::default())),
        );
        assert!(r.engine.generation() > old_gen);
        // Stale decoded PCM and stream-open callbacks from the old generation are ignored.
        r.engine.decoded_gen(old_gen, &file, Ok(pcm(4800)));
        assert!(r.engine.cache.get(&id_key(&file)).is_none());
        let (_, rx) = rtrb::RingBuffer::new(64);
        r.engine.stream_opened_gen(
            old_gen,
            STATIC_VOICES as u16,
            Ok(StreamFeed {
                channels: 1,
                rate: 48_000,
                samples: rx,
                ended: Arc::default(),
            }),
        );
        assert_eq!(r.engine.voices_in_use(), (0, 0));
    }

    /// `gainBySource` multiplies into every sound of its category, playing ones at once:
    /// the music's fade.
    #[test]
    fn a_category_gain_multiplies_its_sounds() {
        let mut r = rig();
        r.engine
            .decoded(&Id::minecraft("sounds/hit1.ogg").unwrap(), Ok(pcm(48_000)));
        r.engine.play(hit([0.0, 0.0, -1.0]));
        let full = render(&mut r.mixer, 256)[200];
        r.engine.music_set_category_gain(SoundSource::Players, 0.5);
        let out = render(&mut r.mixer, 256);
        assert!((out[200] - full / 2.0).abs() < 1e-4, "{} {full}", out[200]);
        // Another category's gain leaves it be; a gain over 1 is held to 1.
        r.engine.music_set_category_gain(SoundSource::Music, 0.1);
        r.engine.music_set_category_gain(SoundSource::Players, 3.0);
        let out = render(&mut r.mixer, 256);
        assert!((out[200] - full).abs() < 1e-4, "{} {full}", out[200]);
    }

    /// The music plays through the engine: a song of the situation's music after its
    /// wait, called by its file in the language files, faded through the category.
    #[test]
    fn the_music_plays_a_song_and_names_it() {
        let mut r = rig();
        let tune = Music {
            event: "minecraft:music.test".into(),
            min_delay: 0,
            max_delay: 0,
            replace_current_music: false,
        };
        assert_eq!(r.engine.music_now_playing(), None);
        r.engine.music_tick(Some(&tune), 1.0, false);
        let id = r.engine.music().current().expect("a song");
        assert!(r.engine.is_active(id));
        assert_eq!(r.engine.music().toasts(), (1, 0));
        assert_eq!(
            r.engine.music_now_playing().as_deref(),
            Some("music.game.tune")
        );
        assert_eq!(r.asked.lock().unwrap().streams.len(), 1);
        // The music's volume falls: the gain follows, three hundredths a tick.
        r.engine.music_tick(Some(&tune), 0.0, false);
        assert_eq!(r.engine.music().gain(), 0.97);
        assert_eq!(r.engine.gain_by_source[SoundSource::Music.index()], 0.97);
        // Stopped for another dimension, the toast hides.
        r.engine.music_stop_playing(Some(&tune));
        render(&mut r.mixer, 64);
        r.engine.pump();
        assert_eq!(r.engine.voices_in_use(), (0, 0));
        assert_eq!(r.engine.music().toasts(), (1, 1));
        assert_eq!(r.engine.music_now_playing(), None);
    }
}
