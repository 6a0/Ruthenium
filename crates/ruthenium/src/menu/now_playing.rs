//! The Now Playing toast (`NowPlayingToast` in `ToastManager`): the song playing named
//! beside music notes that turn through colours, slid in from the top left as a song
//! starts and out five seconds later (Music Toast at Pause Menu and Toast), and shown
//! still in the Game Menu while a song plays (at either Pause setting). Drawn in the
//! menus' own style; the timings and the notes' colours are vanilla's.

use ruthenium_sim::item::DYE_COLOURS;
use ruthenium_ui::modern::{Rect, ShapeList, UiScale};
use ruthenium_ui::text::{Fonts, GlyphAtlas, Line, TextList, TextStyle, Weight, fallback};

use crate::settings::MusicToast;

/// `ToastInstance.SLIDE_ANIMATION_DURATION_MS`.
const SLIDE_MS: i64 = 600;
/// `NowPlayingToast.VISIBILITY_DURATION` (times Notification Time, which is 1 here).
const VISIBLE_MS: i64 = 5000;
/// The toast manager is updated by the GUI's tick.
const TICK_MS: i64 = 50;

/// `ColorLerper.Type.MUSIC_NOTE`: 30 ticks a colour, through these dyes'
/// `textureDiffuseColor` at 1.25 times their brightness (white is its own grey).
const NOTE_DYES: [u32; 12] = [
    DYE_COLOURS[0],  // white
    DYE_COLOURS[8],  // light gray
    DYE_COLOURS[3],  // light blue
    DYE_COLOURS[11], // blue
    DYE_COLOURS[9],  // cyan
    DYE_COLOURS[13], // green
    DYE_COLOURS[5],  // lime
    DYE_COLOURS[4],  // yellow
    DYE_COLOURS[1],  // orange
    DYE_COLOURS[6],  // pink
    DYE_COLOURS[14], // red
    DYE_COLOURS[2],  // magenta
];

/// `ColorLerper.getModifiedColor` for the notes.
fn note_dye(i: usize) -> u32 {
    if i == 0 {
        // `-1644826`.
        return 0xFFE6E6E6;
    }
    let src = NOTE_DYES[i];
    let channel = |shift: u32| {
        let v = ((src >> shift) & 0xFF) as f32 * 1.25;
        (v.floor() as i32).clamp(0, 255) as u32
    };
    0xFF00_0000 | channel(16) << 16 | channel(8) << 8 | channel(0)
}

/// `ColorLerper.getLerpedColor(MUSIC_NOTE, tick)` at a whole tick, as ARGB.
pub(crate) fn note_colour(tick: i32) -> u32 {
    const DURATION: i32 = 30;
    let value = tick / DURATION;
    let count = NOTE_DYES.len() as i32;
    let (c1, c2) = (value % count, (value + 1) % count);
    let step = (tick % DURATION) as f32 / DURATION as f32;
    let (a, b) = (note_dye(c1 as usize), note_dye(c2 as usize));
    // `ARGB.srgbLerp`: each channel `a + floor(step * (b - a))`.
    let lerp = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as i32, ((b >> shift) & 0xFF) as i32);
        ((x + (step * (y - x) as f32).floor() as i32) & 0xFF) as u32
    };
    lerp(24) << 24 | lerp(16) << 16 | lerp(8) << 8 | lerp(0)
}

/// `ToastInstance<NowPlayingToast>`: when it slid, whether it is in or going, and
/// `NowPlayingToast`'s own wish.
#[derive(Debug, Clone, PartialEq)]
struct Toast {
    animation_start: Option<i64>,
    became_fully_visible_at: i64,
    showing: bool,
    visible_portion: f32,
    finished: bool,
    /// `updateToast`: shown, until it has slid out.
    update_toast: bool,
    wanted_show: bool,
}

impl Toast {
    fn new() -> Toast {
        Toast {
            animation_start: None,
            became_fully_visible_at: -1,
            showing: false,
            visible_portion: 0.0,
            finished: false,
            update_toast: false,
            wanted_show: false,
        }
    }

    /// `showNowPlayingToast`: `resetToast`, then `showToast`.
    fn show(&mut self) {
        *self = Toast {
            update_toast: true,
            wanted_show: true,
            ..Toast::new()
        };
    }

    /// `hideNowPlayingToast` (which the next update undoes while it has been in less
    /// than five seconds, as vanilla's does).
    fn hide(&mut self) {
        self.wanted_show = false;
    }

    fn portion(&self, now: i64) -> f32 {
        // (Not yet updated since it was reset: out.)
        let Some(start) = self.animation_start else {
            return 0.0;
        };
        let p = ((now - start) as f32 / SLIDE_MS as f32).clamp(0.0, 1.0);
        let p = p * p;
        if self.showing { p } else { 1.0 - p }
    }

    /// `ToastInstance.update` with `NowPlayingToast.update`; true where the toast ticks
    /// its notes.
    fn update(&mut self, now: i64) -> bool {
        let start = *self.animation_start.get_or_insert_with(|| {
            self.showing = true;
            now
        });
        if self.showing && now - start <= SLIDE_MS {
            self.became_fully_visible_at = now;
        }
        let fully_visible_for = now - self.became_fully_visible_at;
        self.visible_portion = self.portion(now);
        let notes = self.update_toast;
        if self.update_toast {
            self.wanted_show = fully_visible_for < VISIBLE_MS;
        }
        if self.wanted_show != self.showing {
            self.animation_start =
                Some(now - ((1.0 - self.visible_portion) * SLIDE_MS as f32) as i64);
            self.showing = self.wanted_show;
        }
        let was = self.finished;
        let start = self.animation_start.unwrap_or(now);
        self.finished = !self.showing && now - start > SLIDE_MS;
        if self.finished && !was {
            // `onFinishedRendering`.
            self.update_toast = false;
        }
        notes
    }
}

/// What the toast is told each frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Heard<'a> {
    /// The Music Toast option.
    pub option: MusicToast,
    /// `getFinalSoundSourceVolume(MUSIC) > 0`.
    pub music_on: bool,
    /// The song playing's language key (`music.game.sweden`), if one plays.
    pub song: Option<&'a str>,
    /// Toasts the music asked to show, and to hide, so far.
    pub toasts: (u64, u64),
    /// The Game Menu shows (with its buttons).
    pub paused: bool,
}

/// Cached shaped song title, reused across frames while the Now Playing toast shows.
#[derive(Debug, Clone)]
struct CachedTitle {
    title: String,
    size_bits: u32,
    revision: u32,
    line: Line,
}

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub(crate) struct NowPlaying {
    option: Option<MusicToast>,
    /// `ToastManager.nowPlayingToast`: none at Never.
    toast: Option<Toast>,
    seen: Option<(u64, u64)>,
    next_tick: Option<i64>,
    note_tick: i32,
    /// `musicNoteColor` (white until the notes first turn).
    note: Option<u32>,
    cached: Option<CachedTitle>,
    /// Last polled audio state and timestamp, avoiding locking the audio mutex at
    /// 1000+ FPS when `NowPlaying` only ticks every `TICK_MS` (50 ms).
    polled_at: Option<i64>,
    polled_song: Option<String>,
    polled_toasts: (u64, u64),
}

impl NowPlaying {
    /// Runs the ticks due by `now` (ms), then takes in what changed since.
    pub(crate) fn frame(&mut self, now: i64, heard: Heard<'_>) {
        let mut next = self.next_tick.unwrap_or(now);
        while next <= now {
            let toast_notes = self.toast.as_mut().is_some_and(|t| t.update(next));
            // `tickMusicNotes`: from the toast's update and the Game Menu's tick, once a
            // tick at most (its 25 ms apart), and only while a song plays.
            let pause_notes = NowPlaying::in_game_menu(heard);
            if (toast_notes || pause_notes) && heard.song.is_some() {
                self.note_tick += 1;
                self.note = Some(note_colour(self.note_tick));
            }
            next += TICK_MS;
        }
        self.next_tick = Some(next);
        match self.option {
            // `initializeMusicToast`.
            None => {
                self.toast = heard.option.in_pause_menu().then(Toast::new);
            }
            // `setMusicToastDisplayState`.
            Some(o) if o != heard.option => {
                self.toast = heard.option.in_pause_menu().then(|| {
                    let mut t = Toast::new();
                    if heard.option.toasts() && heard.music_on {
                        t.show();
                    }
                    t
                });
            }
            Some(_) => {}
        }
        self.option = Some(heard.option);
        let seen = *self.seen.get_or_insert(heard.toasts);
        if let Some(t) = &mut self.toast {
            // (A song stops before the next starts.)
            if heard.toasts.1 > seen.1 {
                t.hide();
            }
            if heard.toasts.0 > seen.0 {
                t.show();
            }
        }
        self.seen = Some(heard.toasts);
    }

    /// Where the toast is drawn now, from 0 (out) to 1 (in), if it is: only at Pause
    /// Menu and Toast, not under the Game Menu (which shows its own).
    pub(crate) fn sliding(&self, now: i64, heard: Heard<'_>) -> Option<f32> {
        let t = self.toast.as_ref()?;
        let drawn = heard.option.toasts()
            && !heard.paused
            && !t.finished
            && t.animation_start.is_some()
            && heard.song.is_some();
        // (Vanilla moves it each tick; here each frame, by the same curve.)
        drawn.then(|| t.portion(now))
    }

    /// The Game Menu's still toast (`PauseScreen.rendersNowPlayingToast`).
    pub(crate) fn in_game_menu(heard: Heard<'_>) -> bool {
        heard.paused && heard.option.in_pause_menu() && heard.music_on && heard.song.is_some()
    }

    /// The notes' colour, as ARGB.
    pub(crate) fn note(&self) -> u32 {
        self.note.unwrap_or(0xFFFF_FFFF)
    }

    /// Drops the cached shaped title once the toast is no longer drawn.
    pub(crate) fn clear_cached_line(&mut self) {
        self.cached = None;
    }

    /// Draws the toast with `title` (the song's name), `portion` of it slid in from the
    /// left (1 for the Game Menu's) at `top`, its notes in `note` (ARGB), reusing the
    /// shaped title across frames.
    pub(crate) fn draw(
        &mut self,
        (title, portion, note, top): (&str, f32, u32, f32),
        scale: &UiScale,
        fonts: &Fonts,
        atlas: &GlyphAtlas,
        shapes: &mut ShapeList,
        text: &mut TextList,
    ) {
        let style = TextStyle {
            size: 14.0 * scale.px,
            weight: Weight::SEMIBOLD,
            tracking: 0.0,
        };
        let size_bits = style.size.to_bits();
        let revision = fallback::revision();
        let hit = self.cached.as_ref().is_some_and(|c| {
            c.size_bits == size_bits && c.revision == revision && c.title == title
        });
        if !hit {
            self.cached = Some(CachedTitle {
                title: title.to_owned(),
                size_bits,
                revision,
                line: fonts.shape(title, style),
            });
        }
        let line = &self.cached.as_ref().unwrap().line;
        let width = 16.0 + 22.0 + 12.0 + line.width / scale.px + 18.0;
        let r = Rect {
            x: MARGIN - (width + MARGIN) * (1.0 - portion),
            y: top,
            w: width,
            h: 40.0,
        };
        shapes.rounded(scale, r, 14.0, [0.06, 0.07, 0.12, 0.78]);
        notes(scale, shapes, r.x + 16.0, r.y + 9.0, argb(note));
        // `DyeColor.LIGHT_GRAY.getTextColor()`.
        let grey = 0xD3 as f32 / 255.0;
        text.line(
            atlas,
            line,
            (r.x + 16.0 + 22.0 + 12.0) * scale.px,
            (r.y + 25.0) * scale.px,
            [grey, grey, grey, 1.0],
        );
    }
}

impl super::Menu {
    /// The Now Playing toast's frame: what the music says, and what to draw (the song's
    /// name, how far in, the notes' colour), if anything.
    pub(super) fn now_playing_frame(
        &mut self,
        now_instant: std::time::Instant,
    ) -> Option<(String, f32, u32, f32)> {
        let joiner = self.joiner.as_mut()?;
        let now = now_instant
            .saturating_duration_since(self.started)
            .as_millis() as i64;
        let paused = matches!(self.screen, super::Screen::Paused);
        let need_poll = paused
            || self
                .now_playing
                .polled_at
                .is_none_or(|t| now.saturating_sub(t) >= TICK_MS);
        if need_poll {
            let sound = joiner.sound().clone();
            let engine = sound.lock()?;
            self.now_playing.polled_song = engine.music_now_playing();
            self.now_playing.polled_toasts = engine.music().toasts();
            self.now_playing.polled_at = Some(now);
        }
        let song = self.now_playing.polled_song.take();
        let toasts = self.now_playing.polled_toasts;
        let s = &self.settings.settings.sound;
        let heard = Heard {
            option: s.music_toast,
            music_on: s.final_music_volume() > 0.0,
            song: song.as_deref(),
            toasts,
            paused,
        };
        self.now_playing.frame(now, heard);
        let portion = if NowPlaying::in_game_menu(heard) {
            Some(1.0)
        } else {
            self.now_playing.sliding(now, heard)
        };
        self.now_playing.polled_song = song;
        let portion = portion?;
        let key = self.now_playing.polled_song.as_deref()?;
        // (`Component.translatable`: the key itself where the language has none; the
        // language once the game's data has loaded, without waiting for it.)
        let title = joiner
            .data_if_ready()
            .and_then(|_| joiner.server_lang().get(key).cloned())
            .unwrap_or_else(|| key.to_owned());
        // Top left, as vanilla's, but under the title's account chip.
        let top = match (&self.screen, &self.title) {
            (super::Screen::Title, Some(t)) => {
                let chip = t.chip_rect();
                chip.y + chip.h + 8.0
            }
            _ => MARGIN,
        };
        Some((title, portion, self.now_playing.note(), top))
    }
}

/// The toast's distance from the window's edges.
const MARGIN: f32 = 16.0;

fn argb(c: u32) -> [f32; 4] {
    let ch = |s: u32| ((c >> s) & 0xFF) as f32 / 255.0;
    [ch(16), ch(8), ch(0), ch(24)]
}

/// Two beamed notes, 22 by 22, drawn: heads, stems and the beam.
fn notes(scale: &UiScale, shapes: &mut ShapeList, x: f32, y: f32, colour: [f32; 4]) {
    let head = |cx: f32, cy: f32| Rect {
        x: cx - 4.0,
        y: cy - 3.2,
        w: 8.0,
        h: 6.4,
    };
    shapes.rounded(scale, head(x + 4.5, y + 18.0), 3.2, colour);
    shapes.rounded(scale, head(x + 16.5, y + 16.0), 3.2, colour);
    let stem = |sx: f32, top: f32, bottom: f32| Rect {
        x: sx,
        y: top,
        w: 2.0,
        h: bottom - top,
    };
    shapes.rounded(scale, stem(x + 6.8, y + 3.0, y + 18.0), 1.0, colour);
    shapes.rounded(scale, stem(x + 18.8, y + 1.0, y + 16.0), 1.0, colour);
    shapes.rounded(
        scale,
        Rect {
            x: x + 6.8,
            y: y + 1.0,
            w: 14.0,
            h: 4.0,
        },
        1.5,
        colour,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("now_playing_golden.rs");

    /// `ColorLerper.getLerpedColor(MUSIC_NOTE, tick)` for two turns through the dyes.
    #[test]
    fn notes_turn_through_vanillas_colours() {
        for (tick, want) in MUSIC_NOTE_COLOURS.iter().enumerate() {
            assert_eq!(note_colour(tick as i32), *want, "tick {tick}");
        }
    }

    fn heard(option: MusicToast, toasts: (u64, u64)) -> Heard<'static> {
        Heard {
            option,
            music_on: true,
            song: Some("music.game.sweden"),
            toasts,
            paused: false,
        }
    }

    /// A song that starts slides the toast in from the next tick over 600 ms (squared),
    /// keeps it in for five seconds and slides it out; then it is gone until the next
    /// song.
    #[test]
    fn the_toast_slides_in_stays_five_seconds_and_goes() {
        let mut n = NowPlaying::default();
        let on = MusicToast::PauseAndToast;
        n.frame(0, heard(on, (0, 0)));
        assert_eq!(n.sliding(0, heard(on, (0, 0))), None);
        // A song starts at 1000 ms: out until the tick at 1050.
        n.frame(1000, heard(on, (1, 0)));
        let at = |n: &mut NowPlaying, ms| {
            n.frame(ms, heard(on, (1, 0)));
            n.sliding(ms, heard(on, (1, 0)))
        };
        assert_eq!(at(&mut n, 1000), None);
        assert_eq!(at(&mut n, 1050), Some(0.0));
        assert_eq!(at(&mut n, 1350), Some(0.25));
        assert_eq!(at(&mut n, 1650), Some(1.0));
        // In for five seconds from 1650 (the last tick of the slide), then out.
        assert_eq!(at(&mut n, 6600), Some(1.0));
        assert_eq!(at(&mut n, 6950), Some(0.75));
        assert_eq!(at(&mut n, 7250), Some(0.0));
        assert_eq!(at(&mut n, 7300), None);
        // The notes turned once a tick while it was up, the last tick included.
        assert_eq!(n.note_tick, 126);
        assert_eq!(n.note(), note_colour(126));
        assert_eq!(at(&mut n, 9000), None);
        assert_eq!(n.note_tick, 126);
        // The music asking to hide it while it is in changes nothing (vanilla's update
        // shows it again), and the next song shows it anew.
        n.frame(9050, heard(on, (2, 0)));
        n.frame(9100, heard(on, (2, 1)));
        assert_eq!(at(&mut n, 9400).map(|p| p > 0.0), Some(true));
        // Pause Menu alone: no toast; Never: none in the Game Menu either.
        let mut n = NowPlaying::default();
        n.frame(0, heard(MusicToast::Pause, (0, 0)));
        n.frame(50, heard(MusicToast::Pause, (1, 0)));
        n.frame(500, heard(MusicToast::Pause, (1, 0)));
        assert_eq!(n.sliding(500, heard(MusicToast::Pause, (1, 0))), None);
        let paused = Heard {
            paused: true,
            ..heard(MusicToast::Pause, (1, 0))
        };
        assert!(NowPlaying::in_game_menu(paused));
        assert!(!NowPlaying::in_game_menu(Heard {
            option: MusicToast::Never,
            ..paused
        }));
        assert!(!NowPlaying::in_game_menu(Heard {
            music_on: false,
            ..paused
        }));
        assert!(!NowPlaying::in_game_menu(Heard {
            song: None,
            ..paused
        }));
        // The Game Menu's turns the notes too.
        let before = n.note_tick;
        n.frame(1000, paused);
        assert_eq!(n.note_tick, before + 10);
    }

    /// Switched to Pause Menu and Toast with music on, the toast shows at once
    /// (`setMusicToastDisplayState`); the toasts asked for before it was are not.
    #[test]
    fn switching_to_the_toast_shows_it() {
        let mut n = NowPlaying::default();
        n.frame(0, heard(MusicToast::Never, (3, 2)));
        n.frame(50, heard(MusicToast::PauseAndToast, (3, 2)));
        n.frame(400, heard(MusicToast::PauseAndToast, (3, 2)));
        let s = n.sliding(400, heard(MusicToast::PauseAndToast, (3, 2)));
        assert_eq!(s, Some(0.25));
        // Not with the music silent.
        let silent = |option| Heard {
            music_on: false,
            ..heard(option, (3, 2))
        };
        let mut n = NowPlaying::default();
        n.frame(0, silent(MusicToast::Never));
        n.frame(50, silent(MusicToast::PauseAndToast));
        n.frame(400, silent(MusicToast::PauseAndToast));
        assert_eq!(n.sliding(400, silent(MusicToast::PauseAndToast)), None);
    }
}
