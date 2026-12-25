//! The advancements screen and the toasts in the window: the screen opened by the
//! advancements key (`Minecraft.handleKeybinds`, `keyAdvancements`), laid out and drawn
//! through [`ruthenium_ui::hud::advancements::AdvancementsScreen`] from the tree the
//! session publishes; the toasts (`Gui.toastManager`) through
//! [`ruthenium_ui::hud::toast::ToastManager`], over every screen.

use ruthenium_protocol::advancement::SeenAdvancements;
use ruthenium_render::DialogKind;
use ruthenium_ui::hud::advancements::{
    AdvancementDrawContext, AdvancementOutcome, AdvancementTabChoice, AdvancementsScreen,
};
use ruthenium_ui::hud::dialog::UiEvent;
use ruthenium_ui::hud::toast::{
    SystemText, SystemToastId, ToastDrawContext, ToastManager, ToastSound,
};
use ruthenium_ui::modern::toast::SystemToastCache;

use super::chat::ExitReason;
use super::{Menu, Screen};

/// The advancements' state held by [`Menu`].
#[derive(Debug, Default)]
pub(super) struct Advancements {
    pub(super) screen: Option<AdvancementsScreen>,
    /// `ClientAdvancements.selectedTab`, for the connection.
    pub(super) choice: AdvancementTabChoice,
    pub(super) queued: Vec<UiEvent>,
    pub(super) toasts: ToastManager,
    /// System toasts laid out and shaped once per `(text, gui_scale)` across frames.
    pub(super) toast_cache: SystemToastCache,
    /// Sounds the toasts played since the client last took them.
    pub(super) sounds: Vec<ToastSound>,
    /// Development (`--advancements off`): no screen and no toasts.
    pub(super) off: bool,
    /// What was sent, for the tests.
    #[cfg(test)]
    pub(super) sent: Vec<SeenAdvancements>,
}

impl Menu {
    /// Development: whether the advancements screen opens and toasts show.
    pub fn advancement_set_enabled(&mut self, on: bool) {
        self.advancements.off = !on;
    }

    pub(super) fn advancement_showing(&self) -> bool {
        matches!(self.screen, Screen::Advancements)
    }

    /// `handleKeybinds`: the advancements key opens the screen
    /// (`setScreen(new AdvancementsScreen(...))`, whose `init` tells the server the tab).
    pub(super) fn advancement_open(&mut self) {
        if self.advancements.off {
            return;
        }
        let Some(view) = self.session.as_ref().map(|s| s.advancements()) else {
            return;
        };
        if matches!(self.screen, Screen::Chat(_)) {
            self.chat_removed(ExitReason::Interrupted);
        }
        self.pause = None;
        self.game.release(self.session.as_ref());
        let mut out = Vec::new();
        let screen = AdvancementsScreen::open(&mut self.advancements.choice, &view, &mut out);
        self.advancements.screen = Some(screen);
        self.advancements.queued.clear();
        self.screen = Screen::Advancements;
        self.advancement_outcomes(out);
    }

    /// `removed`: the listener goes, `ServerboundSeenAdvancementsPacket.closedScreen`
    /// is sent.
    fn advancement_removed(&mut self) {
        self.advancements.queued.clear();
        if self.advancements.screen.take().is_some() {
            self.advancement_send(SeenAdvancements::ClosedScreen);
        }
    }

    /// Sends `ServerboundSeenAdvancementsPacket` through the session.
    fn advancement_send(&mut self, action: SeenAdvancements) {
        #[cfg(test)]
        self.advancements.sent.push(action.clone());
        if let Some(s) = self.session.as_ref() {
            s.advancement_seen(action);
        }
    }

    /// Closes the screen (Done, Escape, the advancements key) and returns to the world.
    pub(super) fn advancement_close(&mut self) {
        self.advancement_removed();
        if matches!(self.screen, Screen::Advancements) {
            self.enter_game();
        }
    }

    /// The session ended: the screen, the selected tab and the toasts go
    /// (`Hud.onDisconnected`: `toastManager().clear()`), but a failed reload's notice.
    pub(super) fn advancement_session_over(&mut self) {
        self.advancements.screen = None;
        self.advancements.queued.clear();
        self.advancements.choice = AdvancementTabChoice::default();
        self.advancements.toasts.clear_session();
    }

    /// A system toast (`SystemToast.add`), whatever `--advancements` says.
    pub(super) fn system_toast(&mut self, id: SystemToastId, title: &str, message: Option<&str>) {
        self.advancements
            .toasts
            .add_system(id, system_text(title, message));
    }

    /// `SystemToast.addOrUpdate`.
    pub(super) fn system_toast_update(
        &mut self,
        id: SystemToastId,
        title: &str,
        message: Option<&str>,
    ) {
        let text = system_text(title, message);
        self.advancements.toasts.add_or_update_system(id, text);
    }

    /// `SystemToast.forceHide`.
    pub(super) fn system_toast_hide(&mut self, id: SystemToastId) {
        self.advancements.toasts.hide_system(id);
    }

    /// The system toasts' titles, showing or waiting.
    #[cfg(test)]
    pub(super) fn toast_titles(&self) -> Vec<String> {
        let texts = self.advancements.toasts.system_texts();
        texts.into_iter().map(|(_, t)| t.title.clone()).collect()
    }

    /// The GUI's scale for a window `pixel_size` large.
    pub(super) fn gui_scale_for(&self, pixel_size: (u32, u32)) -> ruthenium_ui::GuiScale {
        ruthenium_ui::GuiScale::new(
            pixel_size.0,
            pixel_size.1,
            self.settings.settings.game.gui_scale,
            self.settings.settings.force_unicode_font,
        )
    }

    /// `handleSelectAdvancementsTab`: `setSelectedTab(tab, false)`, which an open screen
    /// hears of.
    pub(super) fn advancement_select(&mut self, tab: Option<std::sync::Arc<str>>) {
        let showing = self.advancement_showing();
        let screen = self.advancements.screen.as_mut().filter(|_| showing);
        let mut out = Vec::new();
        self.advancements.choice.set(tab, false, screen, &mut out);
        self.advancement_outcomes(out);
    }

    pub(super) fn advancement_toast(
        &mut self,
        display: std::sync::Arc<ruthenium_sim::advancements::Display>,
    ) {
        if !self.advancements.off {
            self.advancements.toasts.add_advancement(display);
        }
    }

    pub(super) fn advancement_recipe_toast(
        &mut self,
        station: ruthenium_sim::item::Stack,
        result: ruthenium_sim::item::Stack,
    ) {
        if !self.advancements.off {
            self.advancements.toasts.add_recipe(station, result);
        }
    }

    /// A key while the screen shows: Escape and the advancements key close it
    /// (`keyPressed`: `grabMouse`, which is `setScreen(null)`).
    pub(super) fn advancement_key(&mut self, scancode: u32, down: bool, repeat: bool) {
        if !down || repeat {
            return;
        }
        let key = ruthenium_sim::input::Key::scancode(scancode);
        let advancements = self
            .binds()
            .on(key)
            .any(|a| a == ruthenium_sim::keybinds::Action::Advancements);
        if scancode == super::SCANCODE_ESCAPE || advancements {
            self.advancement_close();
        }
    }

    fn advancement_pointer(&self) -> (f64, f64) {
        self.gui_pointer().map_or((-1.0, -1.0), |p| (p.x, p.y))
    }

    pub(super) fn advancement_button(&mut self, button: u8, down: bool, shift: bool) {
        let (x, y) = self.advancement_pointer();
        self.advancements.queued.push(if down {
            UiEvent::Press {
                x,
                y,
                button,
                shift,
            }
        } else {
            UiEvent::Release { x, y, button }
        });
    }

    pub(super) fn advancement_moved(&mut self) {
        let (x, y) = self.advancement_pointer();
        self.advancements.queued.push(UiEvent::Moved { x, y });
    }

    /// The wheel, scaled as vanilla's screens get it.
    pub(super) fn advancement_wheel(&mut self, amount: f64) {
        let (x, y) = self.advancement_pointer();
        self.advancements
            .queued
            .push(UiEvent::Scroll { x, y, amount });
    }

    fn advancement_outcomes(&mut self, out: Vec<AdvancementOutcome>) {
        for o in out {
            match o {
                AdvancementOutcome::Seen(action) => self.advancement_send(action),
                AdvancementOutcome::Click => self.clicks += 1,
                AdvancementOutcome::Close => self.advancement_close(),
            }
        }
    }

    /// The sounds the toasts played since the last call (`ui.toast.in` and the rest).
    pub fn take_toast_sounds(&mut self) -> Vec<ToastSound> {
        std::mem::take(&mut self.advancements.sounds)
    }

    /// The frame's part: the screen synced with the session's tree, its input taken in
    /// and drawn; then the toasts updated (`Gui.update`) and drawn over everything.
    pub(super) fn advancement_frame(
        &mut self,
        renderer: &mut ruthenium_render::Renderer,
        pixel_size: (u32, u32),
        now: std::time::Instant,
    ) {
        let showing = self.advancement_showing();
        // A screen put away for another (`setScreen`) is removed.
        if self.advancements.screen.is_some() && !showing {
            self.advancement_removed();
        }
        if !showing && self.advancements.toasts.is_empty() {
            return;
        }
        let gui = self.gui_scale_for(pixel_size);
        let size = [gui.width as i32, gui.height as i32];
        let millis = now.saturating_duration_since(self.started).as_millis() as i64;
        if showing {
            self.dialog_layers_active = true;
            let out = renderer.dialog_frame(DialogKind::Advancements, |frame| {
                let Some(mut f) = frame else {
                    return Vec::new();
                };
                self.advancement_draw_frame(&mut f, size, millis)
            });
            self.advancement_outcomes(out);
        }
        // `ToastManager.update`, each frame; a system toast's slots as it is drawn now.
        let (fonts, factor) = (&self.fonts, gui.scale as f32);
        let a = &mut self.advancements;
        let slots = |t: &SystemText| a.toast_cache.slots(fonts, t, factor);
        let sounds = a.toasts.update_measured(millis, 1.0, &slots);
        a.sounds.extend(sounds);
        if !self.advancements.toasts.is_empty() && self.hud {
            self.dialog_layers_active = true;
            let toasts = &mut self.advancements.toasts;
            renderer.dialog_frame(DialogKind::Toasts, |frame| {
                if let Some(f) = frame {
                    let cx = ToastDrawContext {
                        sprites: f.sprites,
                        font: f.font,
                        lang: f.lang,
                    };
                    toasts.draw(f.layers, &cx, size);
                }
            });
        }
    }

    /// Lays out, takes the queued input, and draws the screen into `frame`.
    pub(super) fn advancement_draw_frame(
        &mut self,
        f: &mut ruthenium_render::DialogFrame<'_>,
        size: [i32; 2],
        millis: i64,
    ) -> Vec<AdvancementOutcome> {
        let (px, py) = self.advancement_pointer();
        let blur = match self.screen_background() {
            super::dialog::ScreenBackground::Blurred(r) => r,
            _ => 0,
        };
        let view = self.session.as_ref().map(|s| s.advancements());
        let queued = std::mem::take(&mut self.advancements.queued);
        let mut out = Vec::new();
        let a = &mut self.advancements;
        let Some(screen) = a.screen.as_mut() else {
            f.layers.begin();
            return out;
        };
        screen.layout(size);
        if let Some(view) = &view {
            screen.sync(&mut a.choice, view, &mut out);
        }
        for e in queued {
            screen.event(&mut a.choice, e, &mut out);
        }
        screen.pointer(px, py);
        let cx = AdvancementDrawContext {
            sprites: f.sprites,
            font: f.font,
            lang: f.lang,
            background: f.background,
            blur,
            textures: &f.advancement_textures,
            nick: f.nick,
            millis,
        };
        screen.draw(f.layers, &cx);
        out
    }
}

/// A system toast's words.
fn system_text(title: &str, message: Option<&str>) -> SystemText {
    SystemText {
        title: title.to_owned(),
        message: message.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use ruthenium_sim::session::Session;

    use super::super::{Menu, Screen};
    use crate::account::Accounts;
    use crate::settings::SettingsFile;

    /// L, the advancements key's default (SDL scancode 15).
    const L: u32 = 15;
    const ESCAPE: u32 = 41;

    fn menu() -> Menu {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        let (session, _remote) = Session::advancement_test_session();
        m.session = Some(session);
        m.screen = Screen::Game;
        m
    }

    struct NoClipboard;

    impl super::super::Clipboard for NoClipboard {
        fn get(&self) -> Option<String> {
            None
        }

        fn set(&self, _: &str) {}
    }

    fn press(m: &mut Menu, scancode: u32) {
        m.key(scancode, true, false, false, false, &NoClipboard);
        m.key(scancode, false, false, false, false, &NoClipboard);
    }

    /// `handleKeybinds`: the advancements key opens the screen in the world;
    /// `keyPressed`: the key again, or Escape, closes it back to the world. In the chat
    /// it is typed, not a key binding; with the screen off (`--advancements off`)
    /// nothing opens.
    #[test]
    fn the_advancements_key_opens_and_closes_the_screen() {
        let mut m = menu();
        press(&mut m, L);
        assert!(matches!(m.screen, Screen::Advancements));
        assert!(m.advancements.screen.is_some());
        // A held repeat doesn't close it.
        m.key(L, true, true, false, false, &NoClipboard);
        assert!(matches!(m.screen, Screen::Advancements));
        press(&mut m, L);
        assert!(matches!(m.screen, Screen::Game));
        assert!(m.advancements.screen.is_none());
        // `removed`: the server hears the screen closed (no tab to open in an empty tree).
        assert_eq!(m.advancements.sent, [super::SeenAdvancements::ClosedScreen]);
        press(&mut m, L);
        press(&mut m, ESCAPE);
        assert!(matches!(m.screen, Screen::Game));
        m.open_chat(super::super::chat::ChatMethod::Message);
        press(&mut m, L);
        assert!(matches!(m.screen, Screen::Chat(_)));
        m.screen = Screen::Game;
        m.advancement_set_enabled(false);
        press(&mut m, L);
        assert!(matches!(m.screen, Screen::Game));
    }

    /// The pointer's buttons, its moves and the wheel reach the screen's queue.
    #[test]
    fn the_mouse_goes_to_the_screen() {
        let mut m = menu();
        press(&mut m, L);
        m.mouse_moved(800.0, 450.0, 0.0, 0.0);
        m.other_mouse_button(3, true);
        m.wheel(1.0, (0.0, 1.0));
        let queued = &m.advancements.queued;
        assert!(matches!(
            queued[0],
            ruthenium_ui::hud::dialog::UiEvent::Moved { .. }
        ));
        assert!(matches!(
            queued[1],
            ruthenium_ui::hud::dialog::UiEvent::Press { button: 3, .. }
        ));
        assert!(
            matches!(queued[2], ruthenium_ui::hud::dialog::UiEvent::Scroll { amount, .. } if amount > 0.0)
        );
    }
}
