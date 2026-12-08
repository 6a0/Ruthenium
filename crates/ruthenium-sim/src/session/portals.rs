//! What a nether portal does to the screen over the world
//! (`LocalPlayer.handlePortalTransitionEffect`, LocalPlayer.java:957): standing in one,
//! a screen whose `isAllowedInPortal` is false closes (`setScreen(null)`), a container
//! screen with the server told (`closeContainer`). `Screen.isAllowedInPortal` is
//! `isPauseScreen`, but true for the chat (the bed screen with it), the death screen and
//! the credits: so container screens (the lectern's too), a dialog that doesn't pause,
//! the waiting-for-response screen, a sign's editing screen and the game mode switcher
//! close; the Game Menu and the other pause screens, and the dialogs that pause, stay.
//!
//! Which screen shows is the main thread's to say, each frame ([`PortalScreen`]): the
//! session runs the container screens, but a dialog may be shown over one.

use super::{Game, Session, SessionEvent, lock};

/// What a nether portal does to the screen the client shows over the world
/// (`isAllowedInPortal`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PortalScreen {
    /// No screen, or one allowed in portals: the chat, the death screen, the Game Menu
    /// and the client's other pause screens, a dialog that pauses.
    #[default]
    Stays,
    /// One of the client's own that portals close: a dialog that doesn't pause, the
    /// waiting-for-response screen ([`SessionEvent::PortalClosedScreen`]).
    Closes,
    /// The session's container screen (`AbstractContainerScreen`).
    Container,
}

impl Session {
    /// What a portal does to the screen shown over the world this frame
    /// ([`PortalScreen`]); the ticks keep the last said.
    pub fn set_portal_screen(&self, screen: PortalScreen) {
        lock(&self.input).portal_screen = Some(screen);
    }
}

impl Game {
    /// `handlePortalTransitionEffect` found the player in a nether portal this tick: a
    /// container screen closes as Escape closes it (`closeContainer`: the server is
    /// told); a screen of the client's own that portals close goes by the client. A
    /// container screen under such a dialog goes too, its menu left open
    /// (`setScreen(null)` closes no menu: `containerMenu` stays the container's).
    pub(super) fn portal_close_screen(&mut self) {
        match self.portal_screen {
            PortalScreen::Stays => {}
            PortalScreen::Container => {
                if self.container_screen_open() {
                    eprintln!("[menu] a portal closes the container screen");
                    self.close_container();
                }
            }
            PortalScreen::Closes => {
                eprintln!("[menu] a portal closes the screen");
                self.report(SessionEvent::PortalClosedScreen);
                self.portal_drop_container_screen();
            }
        }
    }
}
