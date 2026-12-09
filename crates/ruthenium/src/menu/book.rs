//! Handheld book screens (`BookViewScreen`, `BookEditScreen`, `BookSignScreen`) in the
//! window: opened by `SessionEvent::OpenBookView` (server `minecraft:open_book`) or
//! `SessionEvent::OpenBookEdit` (using a writable book), laid out and drawn through
//! [`ruthenium_ui::hud::book::BookScreen`], with Nick Hider synced from the renderer's
//! active swap each frame.

use std::sync::Arc;

use ruthenium_protocol::dialog::ClickEvent;
use ruthenium_protocol::nbt::Tag;
use ruthenium_sim::inventory::Hand;
use ruthenium_ui::hud::book::{BookDrawContext, BookOutcome, BookScreen};
use ruthenium_ui::hud::dialog::{UiEvent, UiKey, scancode};

use super::chat::ExitReason;
use super::{Clipboard, Menu, Screen};

/// Handheld book screen state held by [`Menu`].
#[derive(Debug, Default)]
pub(super) struct Books {
    pub(super) screen: Option<BookScreen>,
    pub(super) queued: Vec<UiEvent>,
    pub(super) clipboard: Option<String>,
}

impl Menu {
    pub(super) fn book_showing(&self) -> bool {
        matches!(self.screen, Screen::Book)
    }

    /// `ClientPacketListener.handleOpenBook`: opens `BookViewScreen` for the held book.
    pub(super) fn book_open_view(&mut self, pages: Arc<[Arc<Tag>]>) {
        self.book_enter(BookScreen::view(pages));
    }

    /// `LocalPlayer.openItemGui`: opens `BookEditScreen` for the held writable book.
    pub(super) fn book_open_edit(&mut self, hand: Hand, pages: Vec<String>, owner: String) {
        self.book_enter(BookScreen::edit(hand, pages, owner));
    }

    fn book_enter(&mut self, screen: BookScreen) {
        if matches!(self.screen, Screen::Chat(_)) {
            self.chat_removed(ExitReason::Interrupted);
        }
        if matches!(self.screen, Screen::Settings) {
            self.settings_screen = None;
            self.save_settings();
        }
        self.dialog_session_over();
        self.pause = None;
        self.game.release(self.session.as_ref());
        self.books.screen = Some(screen);
        self.books.queued.clear();
        self.screen = Screen::Book;
    }

    /// Closes the book screen and returns to the world.
    pub(super) fn book_close(&mut self) {
        self.books.screen = None;
        self.books.queued.clear();
        if matches!(self.screen, Screen::Book) {
            self.enter_game();
        }
    }

    /// Drops any book screen state when leaving a session or closed by the server.
    pub(super) fn book_session_over(&mut self) {
        self.books.screen = None;
        self.books.queued.clear();
        self.books.clipboard = None;
    }

    pub(super) fn book_wants_text(&self) -> bool {
        self.book_showing()
            && self
                .books
                .screen
                .as_ref()
                .is_some_and(BookScreen::wants_text_input)
    }

    /// Text a book screen copied to the clipboard since the last call.
    pub fn book_take_clipboard(&mut self) -> Option<String> {
        self.books.clipboard.take()
    }

    fn book_pointer(&self) -> (f64, f64) {
        self.gui_pointer().map_or((-1.0, -1.0), |p| (p.x, p.y))
    }

    pub(super) fn book_key(
        &mut self,
        scancode_in: u32,
        shift: bool,
        shortcut: bool,
        clipboard: &dyn Clipboard,
    ) {
        let paste = shortcut && scancode_in == scancode::V;
        self.books.queued.push(UiEvent::Key(UiKey {
            scancode: scancode_in,
            shift,
            ctrl: shortcut,
            clipboard: paste.then(|| clipboard.get()).flatten(),
        }));
    }

    pub(super) fn book_text(&mut self, text: &str) {
        for c in text.chars() {
            self.books.queued.push(UiEvent::Char(c));
        }
    }

    pub(super) fn book_button(&mut self, button: u8, down: bool, shift: bool) {
        let (x, y) = self.book_pointer();
        self.books.queued.push(if down {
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

    pub(super) fn book_moved(&mut self) {
        let (x, y) = self.book_pointer();
        self.books.queued.push(UiEvent::Moved { x, y });
    }

    /// Lays out, processes queued events, and draws the book screen into `frame`.
    pub(super) fn book_draw_frame(
        &mut self,
        frame: &mut ruthenium_render::DialogFrame<'_>,
        size: [i32; 2],
    ) -> Vec<BookOutcome> {
        let (px, py) = self.book_pointer();
        let advanced = self.settings.settings.advanced_tooltips;
        let container_preview = self.container_preview_style();
        let session = self.session.as_ref();
        let queued = std::mem::take(&mut self.books.queued);
        let Some(screen) = self.books.screen.as_mut() else {
            frame.layers.begin();
            return Vec::new();
        };
        screen.layout(size, frame.font);
        let mut out = Vec::new();
        for e in queued {
            out.extend(screen.event(e, frame.font));
        }
        screen.pointer(px, py);
        let tip = screen
            .text_hover()
            .and_then(|a| super::dialog::hover_tooltip(a, session, advanced));
        screen.set_text_tooltip(tip);
        let cx = BookDrawContext {
            sprites: frame.sprites,
            font: frame.font,
            lang: frame.lang,
            book_texture: frame.book_texture,
            nick: frame.nick,
            container_preview,
        };
        screen.draw(frame.layers, &cx);
        out
    }

    pub(super) fn book_outcome(&mut self, outcome: BookOutcome) {
        match outcome {
            BookOutcome::Close => self.book_close(),
            BookOutcome::Click => self.clicks += 1,
            BookOutcome::PageTurn => self.page_turns += 1,
            BookOutcome::Copy(text) => self.books.clipboard = Some(text),
            BookOutcome::Save { hand, pages, title } => {
                if let Some(s) = &self.session {
                    s.edit_book(hand, pages, title);
                }
            }
            BookOutcome::ClickEvent(event) => {
                if matches!(event, ClickEvent::RunCommand(_)) {
                    // `BookViewScreen.handleClickEvent`: closes the book before running
                    // the command (`BookViewScreen.java:238-241`).
                    self.book_close();
                    self.book_click_run(event, true);
                } else {
                    self.book_click_run(event, false);
                }
            }
        }
    }
}
