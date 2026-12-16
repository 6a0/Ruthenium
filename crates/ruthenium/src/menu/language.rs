//! The game's language in the menus: read at start-up and whenever it is chosen, the
//! menus' words follow it, and the Language screen (`LanguageSelectScreen`) chooses it.

use std::time::Duration;

use ruthenium_ui::modern::{LanguageEvent, LanguageKey, LanguageScreen};

use super::*;

/// How long the menus wait at start-up for the game's language before showing in
/// English (it is read on a thread; English shows until then).
pub(super) const LANGUAGE_WAIT: Duration = Duration::from_secs(2);

impl Menu {
    /// The language chosen as the Language screen names it ("name (region)"), its code
    /// where the packs in use don't offer it.
    pub(super) fn language_name(&self) -> String {
        let code = &self.settings.settings.language;
        let languages = self
            .joiner
            .as_ref()
            .map(|j| j.languages().0)
            .unwrap_or_default();
        languages
            .get(code)
            .map_or_else(|| code.clone(), ruthenium_assets::lang::LanguageInfo::label)
    }

    /// Takes in the language read on its thread: the menus speak it from now on, and the
    /// screens on show are laid out again in it. Whether the menus wait for it still (at
    /// start-up, for a moment).
    pub(super) fn language_frame(&mut self) -> bool {
        let Some(j) = &mut self.joiner else {
            return false;
        };
        j.poll_language();
        let generation = j.language_generation();
        // (Before the game's language is first read, at start-up only.)
        let pending =
            j.game().is_some() && generation == 0 && self.started.elapsed() < LANGUAGE_WAIT;
        if generation != self.language_seen {
            self.language_seen = generation;
            if let Some(lang) = j.lang_if_ready() {
                ruthenium_ui::lang::set(Some(lang));
            }
            // Every screen alive is laid out again, and the settings' rows made anew.
            self.scale = None;
            if self.settings_screen.is_some() {
                let page = self.settings_screen.as_ref().map_or(0, |s| s.page());
                if let Some(scale) = self.settings_screen.as_ref().map(|s| s.scale) {
                    let shown = std::mem::replace(&mut self.screen, Screen::Settings);
                    let of = self.settings_of;
                    let transition = self.transition;
                    self.open_settings(scale, of);
                    self.transition = transition;
                    self.screen = shown;
                    if let Some(s) = &mut self.settings_screen {
                        s.turn_to(page);
                    }
                }
            }
        }
        pending
    }

    /// The font options as chosen, for the world's assets built from now on.
    pub(super) fn apply_font_options(&self) {
        let s = &self.settings.settings;
        crate::language::set_font_options(ruthenium_assets::FontOptions {
            uniform: s.force_unicode_font,
            jp: s.japanese_glyph_variants,
        });
    }

    /// Force Unicode Font or Japanese Glyph Variants changed: the HUD's font is made again
    /// with them (here with the world's assets, a reload of the packs in use).
    pub(super) fn font_options_changed(&mut self) {
        self.apply_font_options();
        self.local_packs_changed(true);
    }

    /// Development: the game's language for this run (`--language`), before the game
    /// data is handed over; saved only if a setting changes.
    pub fn set_language_for_run(&mut self, code: &str) {
        self.settings.settings.language = code.to_owned();
        self.settings.bump_revision();
    }

    /// Development: opens the Language screen over the Settings screen (`--screen
    /// language`), once the languages are read.
    pub fn open_language_named(&mut self, pixel_size: (u32, u32)) {
        if let Some(j) = &mut self.joiner {
            while j.language_generation() == 0 && j.game().is_some() && !j.poll_language() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.open_settings_named(pixel_size, None);
        if let Some(scale) = self.scale {
            self.open_language(scale);
        }
    }

    /// Development: the Settings screen on its Language page (`--screen language-page`).
    pub fn open_language_page_named(&mut self, pixel_size: (u32, u32)) {
        self.open_settings_named(pixel_size, None);
        if let Some(s) = &mut self.settings_screen
            && let Some(page) = GAME.iter().position(|g| g.0 == "Language")
        {
            s.turn_to(page);
        }
    }

    /// Opens the Language screen over MC Options.
    pub(super) fn open_language(&mut self, scale: ruthenium_ui::modern::UiScale) {
        let languages = self
            .joiner
            .as_ref()
            .map(|j| j.languages().0)
            .unwrap_or_default()
            .iter()
            .map(|(code, info)| (code.to_owned(), info.label()))
            .collect();
        let mut screen = LanguageScreen::new(
            scale,
            &self.fonts,
            languages,
            &self.settings.settings.language,
        );
        screen
            .states
            .set_reduce_motion(self.settings.settings.reduce_motion);
        screen
            .list
            .set_reduce_motion(self.settings.settings.reduce_motion);
        self.language_screen = Some(Box::new(screen));
        self.transition.change_screen();
        self.screen = Screen::Language;
    }

    /// Done (`onDone`): the language selected is chosen if it is another
    /// (`LanguageManager.setSelected`, `options.languageCode`), saved and read; the server
    /// is told (`Options.broadcastOptions` as the options screen closes). Back: as it was.
    fn language_event(&mut self, e: LanguageEvent) {
        let chosen = self
            .language_screen
            .take()
            .and_then(|s| s.selected().map(str::to_owned));
        if e == LanguageEvent::Done
            && let Some(code) = chosen
            && code != self.settings.settings.language
        {
            self.choose_language(&code);
        }
        self.transition.change_screen();
        self.screen = Screen::Settings;
    }

    /// Puts `code` in use as the game's language.
    pub(super) fn choose_language(&mut self, code: &str) {
        self.settings.settings.language = code.to_owned();
        self.mark_settings_changed();
        let information = self.settings.settings.client_information();
        if let Some(j) = &mut self.joiner {
            j.set_language(code);
            j.information = information.clone();
        }
        if let Some(s) = &self.session {
            s.options_set_information(information);
        }
    }

    /// A key on the Language screen.
    pub(super) fn language_key(
        &mut self,
        scancode: u32,
        down: bool,
        repeat: bool,
        shift: bool,
        shortcut: bool,
        clipboard: &dyn Clipboard,
    ) {
        let Some(ui) = &mut self.language_screen else {
            return;
        };
        if ui.searching() && down {
            let fonts = &self.fonts;
            match scancode {
                SCANCODE_BACKSPACE => ui.edit_search(fonts, |f| f.backspace(shortcut)),
                SCANCODE_DELETE => ui.edit_search(fonts, |f| f.delete(shortcut)),
                SCANCODE_LEFT => ui.edit_search(fonts, |f| f.step(false, shortcut, shift)),
                SCANCODE_RIGHT => ui.edit_search(fonts, |f| f.step(true, shortcut, shift)),
                SCANCODE_HOME => ui.edit_search(fonts, |f| f.home(shift)),
                SCANCODE_END => ui.edit_search(fonts, |f| f.end(shift)),
                SCANCODE_A if shortcut => ui.edit_search(fonts, |f| f.select_all()),
                SCANCODE_V if shortcut => {
                    let line = clipboard.get().unwrap_or_default();
                    let line = line.lines().next().unwrap_or_default().to_owned();
                    ui.edit_search(fonts, |f| f.insert(&line));
                }
                // (Space types a space: its text comes on its own.)
                SCANCODE_SPACE => {}
                _ => return self.language_nav_key(scancode, down, repeat, shift),
            }
            return;
        }
        self.language_nav_key(scancode, down, repeat, shift);
    }

    /// A key that moves on the Language screen or acts on it.
    fn language_nav_key(&mut self, scancode: u32, down: bool, repeat: bool, shift: bool) {
        let Some(ui) = &mut self.language_screen else {
            return;
        };
        let key = match scancode {
            SCANCODE_ESCAPE if !repeat => LanguageKey::Back,
            SCANCODE_TAB if shift => LanguageKey::Previous,
            SCANCODE_TAB => LanguageKey::Next,
            SCANCODE_UP => LanguageKey::Up,
            SCANCODE_DOWN => LanguageKey::Down,
            SCANCODE_RETURN | SCANCODE_KP_ENTER | SCANCODE_SPACE if !repeat => {
                LanguageKey::Activate
            }
            _ => return,
        };
        if let Some(e) = ui.key(key, down) {
            self.clicks += 1;
            self.language_event(e);
        }
    }

    /// The left button went down or up at `(ux, uy)` (UI units).
    pub(super) fn language_button(&mut self, down: bool, ux: f32, uy: f32) {
        let time = self.started.elapsed().as_secs_f64();
        let Some(ui) = &mut self.language_screen else {
            return;
        };
        if let Some(e) = ui.mouse(down, ux, uy, time, &self.fonts) {
            self.clicks += 1;
            self.language_event(e);
        }
    }

    pub(super) fn language_wheel(&mut self, notches: f32) {
        if let Some(ui) = &mut self.language_screen {
            ui.wheel(notches);
        }
    }

    /// Typed text, for the search.
    pub(super) fn language_text(&mut self, text: &str) {
        if let Some(ui) = &mut self.language_screen {
            ui.text_input(text, &self.fonts);
        }
    }

    /// Whether the screen takes typed text (its search has the keys).
    pub(super) fn language_wants_text(&self) -> bool {
        matches!(self.screen, Screen::Language)
            && self.language_screen.as_ref().is_some_and(|s| s.searching())
    }
}
