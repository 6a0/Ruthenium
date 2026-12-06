//! The music's rules against 26.3's own `MusicManager` (`music_golden`: its `tick` run
//! headless over scripted situations, songs and option changes), and what the golden
//! cases show only by a hash.

use super::*;
use crate::music_golden::CASES;

/// The golden tool's case generator.
struct Cases(u64);

impl Cases {
    fn next(&mut self) -> i32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as i32
    }

    fn below(&mut self, n: i32) -> i32 {
        self.next() % n
    }

    /// A seed of two draws, the first the high half.
    fn seed(&mut self) -> i64 {
        let high = i64::from(self.next());
        let low = i64::from(self.next()) & 0xFFFF_FFFF;
        (high << 32) ^ low
    }

    /// The situation's music: none, one of the tool's own (short delays), or vanilla's.
    fn pick(&mut self) -> usize {
        let r = self.below(16);
        if r < 3 {
            0
        } else if r < 8 {
            8 + self.below(5) as usize
        } else {
            1 + self.below(7) as usize
        }
    }
}

/// FNV-1a over little-endian words, as the tool hashes.
#[derive(Debug)]
struct Hash(u64);

impl Hash {
    fn word(&mut self, word: i32) {
        for byte in word.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100_0000_01b3);
        }
    }
}

fn pool() -> Vec<Option<Music>> {
    let own = |name: &'static str, min, max, replace| Music {
        event: Cow::Borrowed(name),
        min_delay: min,
        max_delay: max,
        replace_current_music: replace,
    };
    vec![
        None,
        Some(Music::MENU),
        Some(Music::CREATIVE),
        Some(Music::CREDITS),
        Some(Music::END_BOSS),
        Some(Music::END),
        Some(Music::UNDER_WATER),
        Some(Music::GAME),
        Some(own("minecraft:test.a", 0, 40, false)),
        Some(own("minecraft:test.b", 10, 30, true)),
        Some(own("minecraft:test.c", 5, 5, false)),
        Some(own("minecraft:test.d", 0, 0, false)),
        Some(own("minecraft:test.e", 30, 200, true)),
    ]
}

/// The tool's sound manager: a play is refused one time in 20, silent one in 5 of the
/// rest, and lasts 1 to 400 ticks; a stop ends it at once.
struct Script<'a> {
    cases: &'a mut Cases,
    hash: &'a mut Hash,
    pool: &'a [Option<Music>],
    tick: i32,
    playing: Option<InstanceId>,
    until: i32,
    ids: u64,
}

impl MusicPlayer for Script<'_> {
    fn music_play(&mut self, event: &str) -> PlayResult {
        let i = self
            .pool
            .iter()
            .position(|m| m.as_ref().is_some_and(|m| m.event == event))
            .expect("a music of the pool");
        let result = if self.cases.below(20) == 0 {
            PlayResult::NotStarted
        } else {
            self.ids += 1;
            let id = InstanceId::for_test(self.ids);
            let silent = self.cases.below(5) == 0;
            self.playing = Some(id);
            self.until = self.tick + 1 + self.cases.below(400);
            if silent {
                PlayResult::StartedSilently(id)
            } else {
                PlayResult::Started(id)
            }
        };
        let ordinal = match result {
            PlayResult::Started(_) => 0,
            PlayResult::StartedSilently(_) => 1,
            PlayResult::NotStarted => 2,
        };
        for w in [1, i as i32, ordinal] {
            self.hash.word(w);
        }
        result
    }

    fn music_stop(&mut self, id: Option<InstanceId>) {
        let playing = id.is_some() && id == self.playing;
        self.hash.word(2);
        self.hash.word(i32::from(playing));
        if playing {
            self.playing = None;
        }
    }

    fn music_is_active(&self, id: InstanceId) -> bool {
        self.playing == Some(id) && self.tick < self.until
    }

    fn music_set_gain(&mut self, gain: f32) {
        self.hash.word(3);
        // `SoundSource.MUSIC`'s ordinal.
        self.hash.word(1);
        self.hash.word(gain.to_bits() as i32);
    }
}

const VOLUMES: [f32; 4] = [1.0, 0.0, 0.5, 0.25];

/// The toasts asked for since the last look, as the tool's toast manager hears them.
fn toasts(music: &MusicManager, seen: &mut (u64, u64), hash: &mut Hash) {
    let (shown, hidden) = music.toasts();
    // (One at most between two looks.)
    if shown > seen.0 {
        hash.word(4);
    }
    if hidden > seen.1 {
        hash.word(5);
    }
    *seen = (shown, hidden);
}

/// Every case of the golden tool: the same plays, stops, gains and toasts, and the same
/// state after every tick, as 26.3's own class.
#[test]
fn ticks_as_vanillas_music_manager_does() {
    let pool = pool();
    let mut cases = Cases(0x4d75_7369_6347_6f6c);
    let index = |current: Option<&Current>| -> i32 {
        current.map_or(-1, |c| {
            pool.iter()
                .position(|m| m.as_ref().is_some_and(|m| m.event == c.event))
                .unwrap() as i32
        })
    };
    for (n, &(plays_want, delay_want, hash_want)) in CASES.iter().enumerate() {
        let seed = cases.seed();
        let frequency = MusicFrequency::ALL[cases.below(3) as usize];
        let ticks = 600 + cases.below(1400);
        let mut situation = pool[cases.pick()].clone();
        let mut volume = 1.0f32;
        let mut loading = false;
        let mut music = MusicManager::new(seed, frequency);
        let mut hash = Hash(0xcbf2_9ce4_8422_2325);
        let mut plays = 0;
        let mut shown = (0, 0);
        let (mut playing, mut until, mut ids) = (None, 0, 0);
        for tick in 0..ticks {
            if cases.below(100) == 0 {
                situation = pool[cases.pick()].clone();
            }
            if cases.below(150) == 0 {
                volume = VOLUMES[cases.below(4) as usize];
            }
            if cases.below(300) == 0 {
                loading = !loading;
            }
            let action = cases.below(400);
            let mut script = Script {
                cases: &mut cases,
                hash: &mut hash,
                pool: &pool,
                tick,
                playing,
                until,
                ids,
            };
            match action {
                0 => music.stop_playing(&mut script, situation.as_ref()),
                1 => {
                    if let Some(s) = &situation {
                        music.stop_playing_music(&mut script, s, situation.as_ref());
                    }
                }
                2 => {
                    let f = MusicFrequency::ALL[script.cases.below(3) as usize];
                    music.set_frequency(f, situation.as_ref());
                }
                3 => music.show_toast_if_needed(),
                _ => {}
            }
            toasts(&music, &mut shown, script.hash);
            let before = music.started;
            music.tick(&mut script, situation.as_ref(), volume, loading);
            toasts(&music, &mut shown, script.hash);
            (playing, until, ids) = (script.playing, script.until, script.ids);
            plays += (music.started - before) as u32;
            hash.word(music.next_song_delay);
            hash.word(music.current_gain.to_bits() as i32);
            hash.word(i32::from(music.toast_shown));
            hash.word(index(music.current.as_ref()));
        }
        assert_eq!(
            (plays, music.next_song_delay, hash.0),
            (plays_want, delay_want, hash_want),
            "case {n}"
        );
    }
}
