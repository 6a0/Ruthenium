//! What the debug keys do (`KeyboardHandler.handleDebugKeys`), once
//! [`crate::tooltip_keys`] has said which were pressed: here what the main thread does
//! (the settings they flip, the renderer's work, the chat's lines), and through the
//! session what needs the level ([`DebugAction`]). Each line in the chat is vanilla's:
//! "[Debug]:" in bold yellow (red for the crash countdown's warnings), then the
//! translated message.
//!
//! - F3 + A: every section meshed again; F3 + B: entities' hitboxes, as vanilla draws
//!   them, where the Hitboxes module draws none (the module's own style wins while it
//!   is on, and both hide while the server reduces debug info); F3 + D: the chat
//!   cleared; F3 + H, F3 + T: as before; F3 + C, F3 + I, F3 + N: the session's.
//! - F3 + P flips Pause on Lost Focus; F3 + S writes the atlases to
//!   `screenshots/debug`; F3 + V says the client's version; F3 + Escape pauses (on a
//!   server, the Game Menu shows).
//! - F3 + L: there is no metrics recorder to start (`debugClientMetricsStart`), so the
//!   ten seconds only count the client's ticks: the start line, then vanilla's
//!   `commands.debug.stopped` with what was counted, and no profile file.
//! - Ten seconds of F3 + C crash the game: a panic, or, with Control held, an abort (as
//!   vanilla's native crash).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_sim::keybinds::Action;
use ruthenium_sim::session::{
    DebugAction, debug_feedback, debug_translated, debug_translation, debug_warning, version_lines,
};

use super::{Menu, Screen};
use crate::tooltip_keys::{CrashStep, DebugKey, DebugState};

/// How long F3 + L's profiling runs unless stopped early (`ActiveMetricsRecorder`'s
/// ten seconds, `debug.profiling.start`'s first argument).
const PROFILING_FOR: Duration = Duration::from_secs(10);

/// What the debug keys keep between frames.
#[derive(Debug, Default)]
pub(super) struct DebugKeys {
    /// What F3 + C or F3 + I copied, for the window's clipboard.
    clipboard: Option<String>,
    /// The game directory (vanilla's `gameDirectory`): F3 + S writes under it.
    folder: Option<PathBuf>,
    /// F3 + L's profiling: since when, and the client's ticks then.
    profiling: Option<(Instant, u64)>,
    /// F3 + S's dump, under way.
    dump: Option<std::thread::JoinHandle<Result<usize, String>>>,
}

#[cfg(test)]
impl DebugKeys {
    pub(super) fn start_profiling(&mut self) {
        self.profiling = Some((Instant::now(), 0));
    }

    pub(super) fn profiles(&self) -> bool {
        self.profiling.is_some()
    }
}

/// `Component.keybind`: the key bound to `mapping`, named as the player's language
/// names it (`getTranslatedKeyMessage`).
fn keybind(mapping: &str) -> Tag {
    let mut c = Compound::new();
    c.put("keybind", Tag::String(mapping.to_owned()));
    Tag::Compound(c)
}

/// `TextureUtil.getDebugTexturePath`, from the game directory.
const DEBUG_TEXTURES: &str = "screenshots/debug";

/// `debug.dump_dynamic_textures`'s argument: the folder, underlined, opening it when
/// clicked (`ClickEvent.OpenFile`).
fn dumped_line(folder: &std::path::Path) -> Tag {
    let mut path = Compound::new();
    path.put(
        "text",
        Tag::String(DEBUG_TEXTURES.replace('/', std::path::MAIN_SEPARATOR_STR)),
    );
    path.put("underlined", Tag::Byte(1));
    let mut click = Compound::new();
    click.put("action", Tag::String("open_file".into()));
    click.put(
        "path",
        Tag::String(folder.join(DEBUG_TEXTURES).display().to_string()),
    );
    path.put("click_event", Tag::Compound(click));
    debug_feedback(debug_translation(
        "debug.dump_dynamic_textures",
        vec![Tag::Compound(path)],
    ))
}

/// `commands.debug.stopped`: the seconds and ticks profiled, and the ticks a second,
/// with two decimals.
fn profiling_stopped(seconds: f64, ticks: u64) -> Tag {
    let rate = if seconds > 0.0 {
        ticks as f64 / seconds
    } else {
        0.0
    };
    debug_feedback(debug_translation(
        "commands.debug.stopped",
        vec![
            Tag::String(format!("{seconds:.2}")),
            Tag::String(ticks.to_string()),
            Tag::String(format!("{rate:.2}")),
        ],
    ))
}

/// A line that names whether something is on: `on` or `off` after `key`.
fn on_off(key: &str, on: bool) -> Tag {
    debug_translated(&format!("{key}.{}", if on { "on" } else { "off" }))
}

impl Menu {
    /// Where the game's files go (the data folder): F3 + S writes under it. None: F3 +
    /// S writes nothing.
    pub fn debug_set_folder(&mut self, folder: Option<PathBuf>) {
        self.debug.folder = folder;
    }

    /// What the debug keys need to know of the game.
    pub fn debug_state(&self) -> DebugState {
        let frame = self.session.as_ref().and_then(|s| s.scene().frame());
        DebugState {
            player: frame.is_some(),
            reduced_debug_info: frame.is_some_and(|f| f.hud.reduced_debug_info),
            in_world: self.in_world(),
        }
    }

    /// `showDebugChat`: a line in the chat (none outside a session).
    fn debug_say(&self, line: Tag) {
        if let Some(s) = &self.session {
            s.debug_key(DebugAction::Say(line));
        }
    }

    /// The session's part of a debug key.
    fn debug_session(&self, action: DebugAction) {
        if let Some(s) = &self.session {
            s.debug_key(action);
        }
    }

    /// A debug key's action (`handleDebugKeys`' arms), with Shift held or not.
    pub fn debug_key(
        &mut self,
        key: DebugKey,
        shift: bool,
        renderer: &mut ruthenium_render::Renderer,
    ) {
        if key == DebugKey::ReloadChunks {
            renderer.debug_reload_chunks();
        }
        self.debug_menu_key(key, shift);
    }

    /// A debug key's action but the renderer's.
    fn debug_menu_key(&mut self, key: DebugKey, shift: bool) {
        match key {
            DebugKey::AdvancedTooltips => self.tooltip_toggle_advanced(false),
            DebugKey::ReloadResourcePacks => {
                self.debug_say(debug_translated("debug.reload_resourcepacks.message"));
                self.reload_resource_packs_key(false);
            }
            DebugKey::ReloadChunks => {
                self.debug_say(debug_translated("debug.reload_chunks.message"))
            }
            DebugKey::ShowHitboxes => {
                let on = !self.settings.settings.debug_hitboxes;
                self.settings.settings.debug_hitboxes = on;
                self.mark_settings_changed();
                self.debug_say(on_off("debug.show_hitboxes", on));
            }
            DebugKey::ClearChat => self.debug_session(DebugAction::ClearChat),
            DebugKey::ShowChunkBorders => self.debug_chunk_borders(false),
            DebugKey::SwitchGameMode => self.game_mode_switcher_key(false),
            DebugKey::CopyRecreateCommand => {
                self.debug_session(DebugAction::CopyRecreateCommand { shift })
            }
            DebugKey::Spectate => self.debug_session(DebugAction::Spectate),
            DebugKey::FocusPause => {
                let on = !self.settings.settings.pause_on_lost_focus;
                self.settings.settings.pause_on_lost_focus = on;
                self.mark_settings_changed();
                self.debug_say(on_off("debug.pause_focus", on));
            }
            DebugKey::DumpDynamicTextures => self.debug_dump_textures(),
            DebugKey::Profiling => self.debug_profiling(),
            DebugKey::CopyLocation => self.debug_session(DebugAction::CopyLocation),
            DebugKey::DumpVersion => {
                self.debug_say(debug_translated("debug.version.header"));
                for line in version_lines() {
                    self.debug_say(line);
                }
            }
            DebugKey::Pause => {
                if matches!(self.screen, Screen::Game) {
                    self.pause();
                }
            }
        }
    }

    /// The first debug key of the modifier's hold: the frame stats the modifier's press
    /// flipped go back, when the debug screen's key is the modifier's (vanilla's screen
    /// stays as it was when its key was held for another).
    pub fn debug_undo(&mut self) {
        let binds = self.binds();
        if binds.get(Action::DebugOverlay) == binds.get(Action::DebugModifier) {
            self.toggle_frame_stats();
        }
    }

    /// F3 + L (`debugClientMetricsStart`): started for ten seconds, saying so with the
    /// keys that stop it; pressed again meanwhile, stopped.
    fn debug_profiling(&mut self) {
        if self.debug.profiling.is_some() {
            self.debug_profiling_stop();
            return;
        }
        let Some(ticks) = self
            .session
            .as_ref()
            .and_then(|s| s.view())
            .map(|v| v.ticks)
        else {
            return;
        };
        self.debug.profiling = Some((Instant::now(), ticks));
        self.debug_say(debug_feedback(debug_translation(
            "debug.profiling.start",
            vec![
                Tag::String(PROFILING_FOR.as_secs().to_string()),
                keybind("key.debug.modifier"),
                keybind("key.debug.profiling"),
            ],
        )));
    }

    /// The profiling's end (`onStopped`): the seconds and the client's ticks.
    fn debug_profiling_stop(&mut self) {
        let Some((since, ticks)) = self.debug.profiling.take() else {
            return;
        };
        let now = self
            .session
            .as_ref()
            .and_then(|s| s.view())
            .map_or(ticks, |v| v.ticks);
        let seconds = since.elapsed().as_secs_f64();
        self.debug_say(profiling_stopped(seconds, now.saturating_sub(ticks)));
    }

    /// The world is left (`debugClientMetricsCancel`): the profiling ends without a word.
    pub(super) fn debug_profiling_cancel(&mut self) {
        self.debug.profiling = None;
    }

    /// F3 + S: the atlases written on a thread of their own; the chat says where once
    /// they are.
    fn debug_dump_textures(&mut self) {
        let (Some(folder), Some(game)) = (
            self.debug.folder.clone(),
            self.joiner.as_ref().and_then(|j| j.game()),
        ) else {
            eprintln!("[ruthenium] no game folder to dump the textures in");
            return;
        };
        if self.debug.dump.is_some() {
            return;
        }
        let local = self.packs.local.clone();
        let given = self.packs.given.clone();
        let dir = folder.join(DEBUG_TEXTURES);
        self.debug.dump = Some(std::thread::spawn(move || {
            crate::resource_reload::debug_dump_atlases(&game, &local, &given, &dir)
        }));
    }

    /// The debug keys' frame: the profiling's ten seconds, the dump's end.
    pub fn debug_frame(&mut self) {
        if self
            .debug
            .profiling
            .is_some_and(|(since, _)| since.elapsed() >= PROFILING_FOR)
        {
            self.debug_profiling_stop();
        }
        if self.debug.dump.as_ref().is_some_and(|d| d.is_finished())
            && let Some(dump) = self.debug.dump.take()
        {
            match dump.join() {
                Ok(Ok(n)) => eprintln!("[ruthenium] dumped {n} atlases (F3 + S)"),
                Ok(Err(e)) => eprintln!("[ruthenium] the textures' dump failed: {e}"),
                Err(_) => eprintln!("[ruthenium] the textures' dump failed"),
            }
            if let Some(folder) = &self.debug.folder {
                self.debug_say(dumped_line(folder));
            }
        }
    }

    /// The crash countdown's step (`KeyboardHandler.tick`): its lines, then the crash.
    pub fn debug_crash(&mut self, step: CrashStep) {
        match step {
            CrashStep::Held => self.debug_say(debug_feedback(debug_translation(
                "debug.crash.message",
                vec![keybind("key.debug.modifier"), keybind("key.debug.crash")],
            ))),
            CrashStep::Warning(seconds) => self.debug_say(debug_warning(debug_translation(
                "debug.crash.warning",
                vec![Tag::Int(seconds as i32)],
            ))),
            // A native crash (`Blaze3D.youJustLostTheGame`): no unwinding.
            CrashStep::Crash { control: true } => {
                eprintln!("[ruthenium] Manually triggered debug crash (native)");
                std::process::abort();
            }
            CrashStep::Crash { control: false } => panic!("Manually triggered debug crash"),
        }
    }

    /// The window has been out of focus long enough over the world, and Pause on Lost
    /// Focus (F3 + P) is on: the Game Menu opens (`Minecraft.tick`'s
    /// `pauseOnLostFocus` check).
    pub(super) fn debug_pauses_on_focus_loss(&self) -> bool {
        matches!(self.screen, Screen::Game)
            && self.settings.settings.pause_on_lost_focus
            && self.game.should_pause()
    }

    /// The debug keys' copied text, for the window's clipboard.
    pub fn debug_take_clipboard(&mut self) -> Option<String> {
        self.debug.clipboard.take()
    }

    /// The session copied `text` for a debug key.
    pub(super) fn debug_copied(&mut self, text: String) {
        self.debug.clipboard = Some(text);
    }
}

/// F3 + B's hitboxes, as vanilla draws them, while they are on (`shown`) and debug info
/// is not reduced (the `entity_hitboxes` entry is not allowed then).
pub(super) fn debug_hitboxes(
    shown: bool,
    reduced_debug_info: bool,
) -> Option<ruthenium_render::HitboxStyle> {
    (shown && !reduced_debug_info).then(ruthenium_render::HitboxStyle::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_are_vanillas() {
        let Tag::Compound(line) = profiling_stopped(10.0, 200) else {
            panic!("a compound");
        };
        let Some(Tag::List(extra)) = line.get("extra") else {
            panic!("its parts");
        };
        let said = extra[2].as_compound().unwrap();
        assert_eq!(said.string("translate"), Some("commands.debug.stopped"));
        assert_eq!(
            said.list("with"),
            [
                Tag::String("10.00".into()),
                Tag::String("200".into()),
                Tag::String("20.00".into())
            ]
        );
        let Tag::Compound(line) = dumped_line(std::path::Path::new("/data")) else {
            panic!("a compound");
        };
        let Some(Tag::List(extra)) = line.get("extra") else {
            panic!("its parts");
        };
        let said = extra[2].as_compound().unwrap();
        assert_eq!(
            said.string("translate"),
            Some("debug.dump_dynamic_textures")
        );
        let path = said.list("with")[0].as_compound().unwrap().clone();
        assert_eq!(path.get("underlined"), Some(&Tag::Byte(1)));
        let click = path.get("click_event").unwrap().as_compound().unwrap();
        assert_eq!(click.string("action"), Some("open_file"));
        assert!(click.string("path").unwrap().ends_with("debug"));
        assert_eq!(
            on_off("debug.pause_focus", false),
            debug_translated("debug.pause_focus.off")
        );
    }

    /// F3 + P and F3 + B flip their settings, which are saved; F3 + B's hitboxes show
    /// only with the debug info.
    #[test]
    fn the_flipped_settings_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let path = crate::settings::SettingsFile::path_in(tmp.path());
        let mut m = Menu::new(
            None,
            crate::account::Accounts::disabled(),
            crate::settings::SettingsFile::load(path.clone()),
        );
        assert!(m.settings().pause_on_lost_focus);
        assert!(!m.settings().debug_hitboxes);
        m.debug_menu_key(DebugKey::FocusPause, false);
        m.debug_menu_key(DebugKey::ShowHitboxes, false);
        assert!(m.settings_changed.is_some());
        m.save_settings();
        let again = crate::settings::SettingsFile::load(path);
        assert!(!again.settings.pause_on_lost_focus);
        assert!(again.settings.debug_hitboxes);
        assert!(debug_hitboxes(true, false).is_some());
        assert!(debug_hitboxes(true, true).is_none());
        assert!(debug_hitboxes(false, false).is_none());
        // Out of focus over the world: no pause with the option off, a pause with it on.
        m.screen = Screen::Game;
        m.game.set_focus(false, None);
        std::thread::sleep(Duration::from_millis(520));
        assert!(!m.debug_pauses_on_focus_loss());
        m.debug_menu_key(DebugKey::FocusPause, false);
        assert!(m.debug_pauses_on_focus_loss());
    }
}
