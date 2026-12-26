//! A command block minecart's screen (`MinecartCommandBlockEditScreen`) in the window:
//! opened by `SessionEvent::OpenCommandCart`, laid out and drawn through
//! [`ruthenium_ui::hud::command::CommandScreen`], its suggestions asked of the server as
//! the chat's are.

use ruthenium_sim::entity::CommandCart;
use ruthenium_ui::hud::command::{CommandDrawContext, CommandOutcome, CommandScreen};
use ruthenium_ui::hud::dialog::{UiEvent, UiKey, scancode};

use super::chat::ExitReason;
use super::{Clipboard, Menu, Screen};

/// The command screen's state held by [`Menu`].
#[derive(Debug, Default)]
pub(super) struct Commands {
    pub(super) screen: Option<CommandScreen>,
    queued: Vec<UiEvent>,
    clipboard: Option<String>,
}

impl Menu {
    pub(super) fn command_showing(&self) -> bool {
        matches!(self.screen, Screen::Command)
    }

    /// `LocalPlayer.openMinecartCommandBlock`.
    pub(super) fn command_open(&mut self, entity: i32, cart: CommandCart) {
        if matches!(self.screen, Screen::Chat(_)) {
            self.chat_removed(ExitReason::Interrupted);
        }
        self.options_gone();
        self.dialog_session_over();
        self.pause = None;
        self.game.release(self.session.as_ref());
        self.commands.screen = Some(CommandScreen::new(
            entity,
            &cart.command,
            cart.last_output,
            cart.track_output,
        ));
        self.commands.queued.clear();
        self.screen = Screen::Command;
    }

    /// The minecart is gone, and its screen with it, also from under a dialog.
    pub(super) fn command_gone(&mut self, entity: i32) {
        if self.commands.screen.as_ref().map(|s| s.entity) == Some(entity) {
            self.command_close();
        }
    }

    fn command_close(&mut self) {
        self.commands.screen = None;
        self.commands.queued.clear();
        if self.command_showing() {
            self.enter_game();
        }
    }

    /// Drops the screen's state when leaving a session or closed by the server.
    pub(super) fn command_session_over(&mut self) {
        self.commands = Commands::default();
    }

    pub(super) fn command_output(
        &mut self,
        entity: i32,
        output: Option<std::sync::Arc<ruthenium_protocol::nbt::Tag>>,
    ) {
        if let Some(s) = &mut self.commands.screen
            && s.entity == entity
        {
            s.set_output(output);
        }
    }

    pub(super) fn command_wants_text(&self) -> bool {
        self.command_showing()
            && (self.commands.screen.as_ref()).is_some_and(CommandScreen::wants_text_input)
    }

    /// Text the screen copied to the clipboard since the last call.
    pub(super) fn command_take_clipboard(&mut self) -> Option<String> {
        self.commands.clipboard.take()
    }

    fn command_pointer(&self) -> (f64, f64) {
        self.gui_pointer().map_or((-1.0, -1.0), |p| (p.x, p.y))
    }

    pub(super) fn command_key(
        &mut self,
        code: u32,
        shift: bool,
        shortcut: bool,
        clipboard: &dyn Clipboard,
    ) {
        let paste = shortcut && code == scancode::V;
        self.commands.queued.push(UiEvent::Key(UiKey {
            scancode: code,
            shift,
            ctrl: shortcut,
            clipboard: paste.then(|| clipboard.get()).flatten(),
        }));
    }

    pub(super) fn command_text(&mut self, text: &str) {
        self.commands.queued.extend(text.chars().map(UiEvent::Char));
    }

    pub(super) fn command_button(&mut self, button: u8, down: bool, shift: bool) {
        let (x, y) = self.command_pointer();
        self.commands.queued.push(if down {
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

    pub(super) fn command_moved(&mut self) {
        let (x, y) = self.command_pointer();
        self.commands.queued.push(UiEvent::Moved { x, y });
    }

    pub(super) fn command_wheel(&mut self, amount: f64) {
        let (x, y) = self.command_pointer();
        (self.commands.queued).push(UiEvent::Scroll { x, y, amount });
    }

    /// Lays out, processes queued events, and draws the screen into `frame`.
    pub(super) fn command_draw_frame(
        &mut self,
        frame: &mut ruthenium_render::DialogFrame<'_>,
        size: [i32; 2],
    ) -> Vec<CommandOutcome> {
        let (px, py) = self.command_pointer();
        let queued = std::mem::take(&mut self.commands.queued);
        let answers = self.suggest_answers();
        let auto = self.settings.settings.auto_suggestions;
        let Some(screen) = self.commands.screen.as_mut() else {
            frame.layers.begin();
            return Vec::new();
        };
        screen.layout(size);
        screen.pointer(px, py);
        let mut out = Vec::new();
        super::with_suggest_ctx(self.session.as_ref(), auto, |mut ctx| {
            if let Some(ctx) = ctx.as_deref_mut() {
                for a in answers {
                    let (start, length) = (a.start.max(0) as usize, a.length.max(0) as usize);
                    screen.suggest_answered(start, length, a.entries, ctx);
                }
                screen.suggest_frame(ctx);
            }
            for e in queued {
                out.extend(screen.event(e, frame.font, ctx.as_deref_mut()));
            }
        });
        let cx = CommandDrawContext {
            sprites: frame.sprites,
            font: frame.font,
            lang: frame.lang,
            nick: frame.nick,
        };
        screen.draw(frame.layers, &cx);
        out
    }

    pub(super) fn command_outcome(&mut self, outcome: CommandOutcome) {
        let Some(entity) = self.commands.screen.as_ref().map(|s| s.entity) else {
            return;
        };
        match outcome {
            CommandOutcome::Close => self.command_close(),
            CommandOutcome::Click => self.clicks += 1,
            CommandOutcome::Copy(text) => self.commands.clipboard = Some(text),
            CommandOutcome::Track(on) => {
                if let Some(s) = &self.session {
                    s.command_cart_track(entity, on);
                }
            }
            CommandOutcome::Done {
                command,
                track_output,
            } => {
                if let Some(s) = &self.session {
                    s.set_command_cart(entity, command, track_output);
                }
                self.command_close();
            }
        }
    }
}

#[cfg(test)]
mod tests;
