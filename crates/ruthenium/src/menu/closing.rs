//! The client's screens the server or a portal closes. A server's
//! `ClientboundContainerClosePacket` runs `LocalPlayer.clientSideCloseContainer`, whose
//! `setScreen(null)` closes whatever screen is open (ClientPacketListener.java:1525,
//! LocalPlayer.java:355); standing in a nether portal closes a screen not allowed in
//! portals (`handlePortalTransitionEffect`, LocalPlayer.java:961). The session closes
//! its own screens (the container screens, the death screen) and tells of the rest:
//! [`SessionEvent::ScreenClosed`], [`SessionEvent::PortalClosedScreen`].
//!
//! [`SessionEvent::ScreenClosed`]: ruthenium_sim::session::SessionEvent::ScreenClosed
//! [`SessionEvent::PortalClosedScreen`]: ruthenium_sim::session::SessionEvent::PortalClosedScreen

use ruthenium_sim::session::PortalScreen;

use super::chat::ExitReason;
use super::{FormKind, Menu, Screen};

impl Menu {
    /// The server closed the screen: the chat (and the bed screen), the Game Menu with
    /// its options and Ruthenium's screens over it, the HUD editor, the chat's
    /// restrictions and the dialogs go to the world. The container screens and the
    /// death screen are the session's (it opens a new death screen for a dead player);
    /// the connecting, loading and pack prompt screens aren't closed (no level, or no
    /// screen of the world's, behind them).
    pub(super) fn closing_server_closed(&mut self) {
        let ours = self.game_menu_open()
            || matches!(
                self.screen,
                Screen::Chat(_)
                    | Screen::Dialog
                    | Screen::Book
                    | Screen::Advancements
                    | Screen::HudEditor
                    | Screen::GameModeSwitcher(_)
                    | Screen::Form(FormKind::Restrictions, ..)
            );
        if ours {
            eprintln!("[menu] the server closed the screen");
            self.closing_to_world();
        }
    }

    /// A portal closes the screen of the client's own shown over the world, if it is
    /// still one that portals close.
    pub(super) fn closing_portal(&mut self) {
        if self.closing_portal_screen() == PortalScreen::Closes {
            eprintln!("[menu] a portal closed the screen");
            self.closing_to_world();
        }
    }

    /// What a nether portal does to the screen shown now (`isAllowedInPortal`): the
    /// session's container screen closes, a dialog that doesn't pause and the waiting
    /// screen close, and so does the game mode switcher (`GameModeSwitcherScreen` is no
    /// pause screen, GameModeSwitcherScreen.java:150); the rest (the chat, the Game Menu
    /// and the other pause screens, the death screen) stay.
    pub(super) fn closing_portal_screen(&self) -> PortalScreen {
        match self.screen {
            Screen::Container => PortalScreen::Container,
            Screen::Dialog if self.dialog_closes_in_portal() => PortalScreen::Closes,
            Screen::GameModeSwitcher(_) => PortalScreen::Closes,
            _ => PortalScreen::Stays,
        }
    }

    /// `setScreen(null)` from a screen of the client's: it goes (`removed`: a chat
    /// screen's text is kept as the draft, as for any interrupted one; the options are
    /// saved; the packs chosen aren't taken, as without `onClose`), and the world shows
    /// with the keys held now (`KeyMapping.restoreToggleStatesOnScreenClosed`, and
    /// `setAll` as the mouse is grabbed): see [`Menu::enter_game`].
    fn closing_to_world(&mut self) {
        self.chat_removed(ExitReason::Interrupted);
        // (A chat screen under the dialogs was put away as they opened.)
        self.dialog_session_over();
        self.book_session_over();
        // (The packs' lists go uncommitted, as vanilla's `setScreen(null)`.)
        self.closing_packs_dropped();
        match self.screen {
            Screen::HudEditor => self.hud_editor_gone(),
            Screen::Language => self.language_screen = None,
            _ => {}
        }
        if self.settings_screen.take().is_some() {
            self.save_settings();
        }
        self.enter_game();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ruthenium_protocol::dialog::Dialog;
    use ruthenium_protocol::nbt::{Compound, Tag};
    use ruthenium_sim::input::Key;
    use ruthenium_sim::session::PortalScreen;

    use super::super::chat::ChatMethod;
    use super::super::{FormKind, Menu, Screen};
    use crate::account::Accounts;
    use crate::settings::SettingsFile;

    fn menu() -> Menu {
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.layout((1600, 900));
        m.screen = Screen::Game;
        m
    }

    /// A notice dialog that pauses or not.
    fn notice(pause: bool) -> Arc<Dialog> {
        let mut c = Compound::new();
        c.put("type", Tag::String("minecraft:notice".into()));
        c.put("title", Tag::String("Hi".into()));
        c.put("pause", Tag::Byte(i8::from(pause)));
        Arc::new(Dialog::from_tag(&Tag::Compound(c)).unwrap())
    }

    /// The W key, held while a screen closes.
    const W: u32 = 26;

    #[test]
    fn a_servers_close_closes_the_chat_keeping_the_draft_and_the_keys_held() {
        let mut m = menu();
        m.open_chat(ChatMethod::Message);
        m.text_input("half a message");
        m.key_event(W, true, false);
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game));
        assert_eq!(
            m.chat_drafts.latest().map(|d| d.text.as_str()),
            Some("half a message")
        );
        // `setAll` as the mouse is grabbed: W walks again (not on macOS, where vanilla
        // doesn't read the keys again).
        assert_eq!(m.game.holds(Key::scancode(W)), !cfg!(target_os = "macos"));
        // The chat opens again with it.
        m.open_chat(ChatMethod::Message);
        assert!(matches!(&m.screen, Screen::Chat(c) if c.text() == "half a message"));
    }

    #[test]
    fn a_servers_close_closes_the_game_menu_its_options_and_dialogs() {
        let mut m = menu();
        m.pause();
        assert!(matches!(m.screen, Screen::Paused));
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game));
        // MC Options over the Game Menu.
        m.pause();
        let scale = m.scale.unwrap();
        m.open_settings(scale, super::super::SettingsOf::Game);
        assert!(matches!(m.screen, Screen::Settings));
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game) && m.settings_screen.is_none());
        // A dialog, over the chat: both go, the chat's text kept as the draft.
        m.open_chat(ChatMethod::Message);
        m.text_input("typed");
        m.dialog_test_show(notice(true), false);
        assert!(m.dialog_showing());
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game) && !m.dialog_showing());
        assert_eq!(
            m.chat_drafts.latest().map(|d| d.text.as_str()),
            Some("typed")
        );
        // Nothing for the world, the container screen (the session's) or the death
        // screen's form.
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game));
        m.screen = Screen::Container;
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Container));
        m.session_form(FormKind::Died, "You Died!", &[], Vec::new());
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Form(FormKind::Died, ..)));
    }

    #[test]
    fn a_portal_closes_dialogs_that_dont_pause_and_the_waiting_screen_only() {
        let mut m = menu();
        assert_eq!(m.closing_portal_screen(), PortalScreen::Stays);
        m.screen = Screen::Container;
        assert_eq!(m.closing_portal_screen(), PortalScreen::Container);
        // (The session closes a container screen itself.)
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Container));
        m.screen = Screen::Game;
        // The chat and the Game Menu stay.
        m.open_chat(ChatMethod::Message);
        assert_eq!(m.closing_portal_screen(), PortalScreen::Stays);
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Chat(_)));
        m.chat_removed(super::super::chat::ExitReason::Intentional);
        m.screen = Screen::Game;
        m.pause();
        assert_eq!(m.closing_portal_screen(), PortalScreen::Stays);
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Paused));
        m.enter_game();
        // A dialog that pauses stays; one that doesn't goes, and so does the waiting
        // screen.
        m.dialog_test_show(notice(true), false);
        assert_eq!(m.closing_portal_screen(), PortalScreen::Stays);
        m.closing_portal();
        assert!(m.dialog_showing());
        m.dialog_test_show(notice(false), false);
        assert_eq!(m.closing_portal_screen(), PortalScreen::Closes);
        m.key_event(W, true, false);
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Game));
        assert_eq!(m.game.holds(Key::scancode(W)), !cfg!(target_os = "macos"));
        m.dialog_test_show(notice(true), true);
        assert_eq!(m.closing_portal_screen(), PortalScreen::Closes);
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Game));
    }

    /// The game mode switcher is no pause screen: a portal closes it, and so does the
    /// server's close, without asking for a game mode.
    #[test]
    fn a_portal_or_the_server_closes_the_game_mode_switcher() {
        let switcher = || {
            Screen::GameModeSwitcher(Box::new(
                ruthenium_sim::game_mode_switcher::GameModeSwitcher::new(0, None),
            ))
        };
        let mut m = menu();
        m.screen = switcher();
        assert_eq!(m.closing_portal_screen(), PortalScreen::Closes);
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Game));
        m.screen = switcher();
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game));
    }

    #[test]
    fn book_screen_closes_on_server_close_stays_in_portal_and_tracks_page_turns() {
        let mut m = menu();
        m.book_open_view(vec![Arc::new(Tag::String("Hello".into()))].into());
        assert!(matches!(m.screen, Screen::Book));
        assert!(!m.wants_text_input());
        // Book screens inherit Screen.isPauseScreen() == true -> allowed in portals.
        assert_eq!(m.closing_portal_screen(), PortalScreen::Stays);
        m.closing_portal();
        assert!(matches!(m.screen, Screen::Book));
        // PageTurn outcome increments page_turns counter.
        m.book_outcome(ruthenium_ui::hud::book::BookOutcome::PageTurn);
        assert_eq!(m.take_page_turns(), 1);
        assert_eq!(m.take_page_turns(), 0);
        // Server ContainerClose closes the book screen back to world.
        m.closing_server_closed();
        assert!(matches!(m.screen, Screen::Game) && m.books.screen.is_none());

        // Edit mode requests text input; RunCommand closes the book screen.
        m.book_open_edit(
            ruthenium_sim::inventory::Hand::Main,
            vec!["Draft".into()],
            "Developer".into(),
        );
        assert!(matches!(m.screen, Screen::Book) && m.wants_text_input());
        m.book_outcome(ruthenium_ui::hud::book::BookOutcome::ClickEvent(
            ruthenium_protocol::dialog::ClickEvent::RunCommand("/say hi".into()),
        ));
        assert!(matches!(m.screen, Screen::Game) && m.books.screen.is_none());
    }
}
