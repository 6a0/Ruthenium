//! The servers' dialogs as screens (`DialogScreen` and the screens it opens), in
//! vanilla's look ([`ruthenium_ui::hud::dialog`]), and what they do
//! (`DialogScreen.runAction`, `handleDialogClickEvent`, `Screen.defaultHandleClickEvent`,
//! `ClientCommonPacketListenerImpl.showDialog` and `clearDialog`,
//! `ClientPacketListener.sendUnattendedCommand`).
//!
//! The screens showing are a stack over what was there before (`base`): a dialog or the
//! waiting screen at the bottom, and over it the warning about custom screens, a link's
//! or a command's confirmation. A dialog's "previous screen" is the base: a dialog
//! opened from another takes the other's (`showDialog`), so the stack never grows by
//! dialogs. Input waits for the frame, which has the font to place it with.
//!
//! The same runner takes a click on the chat's text (`ChatScreen.handleComponentClicked`):
//! the chat screen is then what the screens it opens go back to ([`Back::Chat`]), and a
//! dialog shown over the chat (by a click or by the server) goes back to it too, opened
//! again with what was typed.

use std::sync::Arc;

use ruthenium_protocol::dialog::{self as d, AfterAction, ClickEvent, Dialog, Kind, Text};
use ruthenium_protocol::text::{Active, HoverEvent};
use ruthenium_render::DialogKind;
use ruthenium_sim::command::CommandCheck;
use ruthenium_sim::session::Session;
use ruthenium_ui::hud::ChatTooltip;
use ruthenium_ui::hud::dialog::{
    DialogItem, DialogScreen, DrawContext, Outcome, ScreenKind, UiEvent, UiKey,
};

use super::chat::{ChatMethod, ChatScreen, ExitReason};
use super::{Clipboard, Menu, Screen};

/// What was showing under the dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Back {
    /// The world, no screen.
    #[default]
    World,
    /// The chat screen (`Dialogs::chat` meanwhile), opened again (`setScreen`: `init`).
    Chat,
    /// The Game Menu.
    GameMenu,
    /// A container screen, which the session keeps open meanwhile.
    Container,
    /// A handheld book screen (`Menu::books`).
    Book,
    /// A command block minecart's screen (`Menu::commands`).
    Command,
    /// The connecting screen: a dialog during the configuration.
    Connecting,
}

/// A screen of the stack.
#[derive(Debug)]
struct Shown {
    screen: DialogScreen,
    role: Role,
}

/// What a screen is for.
#[derive(Debug, Clone)]
enum Role {
    Dialog,
    Waiting,
    /// `DialogScreen.WarningScreen`: Disconnect, Back.
    Warning,
    /// `ConfirmLinkScreen` (not trusted): Yes, Copy to Clipboard, No; then `then`.
    Link {
        url: String,
        then: Target,
    },
    /// A command's confirmation: run it (or copy it), or back.
    Command {
        command: String,
        check: CommandCheck,
        then: Target,
    },
}

/// Where a click event runs from (`defaultHandleGameClickEvent`'s `activeScreen`): a
/// dialog's action, which goes on to `Target` after; or the chat screen, which stays (the
/// screens the event opens over it go back to it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickFrom {
    Dialog(Target),
    Chat,
    Book { closed: bool },
}

/// What a dialog's action shows after (`runAction`'s `screenToActivate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The dialog itself (`after_action: none`).
    Current,
    /// What was there before (`close`).
    Base,
    /// The waiting screen (`wait_for_response`).
    Waiting,
}

/// See the module docs.
#[derive(Debug, Default)]
pub(super) struct Dialogs {
    stack: Vec<Shown>,
    base: Back,
    /// Input since the last frame, in GUI units.
    queued: Vec<UiEvent>,
    /// Text for the clipboard, until the client takes it.
    clipboard: Option<String>,
    /// The left button is held.
    held: bool,
    /// The chat screen under them (`Back::Chat`).
    chat: Option<Box<ChatScreen>>,
}

/// `Component.translatable(key, args)`.
fn translated(key: &str, args: Vec<ruthenium_protocol::nbt::Tag>) -> Text {
    let mut c = ruthenium_protocol::nbt::Compound::new();
    c.put(
        "translate",
        ruthenium_protocol::nbt::Tag::String(key.into()),
    );
    c.put("with", ruthenium_protocol::nbt::Tag::List(args));
    Arc::new(ruthenium_protocol::nbt::Tag::Compound(c))
}

/// What vanilla draws under one of its screens (`Screen.extractBackground`), for the
/// screens Ruthenium draws in vanilla's look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScreenBackground {
    /// Nothing: the chat (`ChatScreen.extractBackground` draws none), or no screen.
    Nothing,
    /// In-game UI's dark gradient (`isInGameUi`: `extractTransparentBackground`): a
    /// container screen's, drawn with it.
    Darkened,
    /// The world and the HUD blurred this far (`extractBlurredBackground`, Menu
    /// Background Blur; 0: not blurred), the menu background over them: a dialog's
    /// screens.
    Blurred(u32),
    /// Ruthenium's own menus and their veil.
    Own,
}

/// What a text's hover event shows (`GuiGraphicsExtractor.componentHoverEffect`):
/// `show_text`'s text, `show_item`'s item tooltip, `show_entity`'s lines with advanced
/// tooltips only (F3 + H).
pub(super) fn hover_tooltip(
    active: &Active,
    session: Option<&Session>,
    advanced: bool,
) -> Option<ChatTooltip> {
    match active.hover.as_ref()? {
        HoverEvent::ShowText(text) => Some(ChatTooltip::Text(text.clone())),
        HoverEvent::ShowItem(item) => session?
            .chat_click_item_tooltip(item)
            .map(ChatTooltip::Item),
        HoverEvent::ShowEntity { id, uuid, name } if advanced => Some(ChatTooltip::Lines(
            super::chat_click::entity_lines(id, *uuid, name.as_ref()),
        )),
        _ => None,
    }
}

/// `Util.getPlatform().openUri`.
fn open_uri(url: &str) {
    if let Err(e) = ruthenium_auth::open_browser(url) {
        eprintln!("[dialog] couldn't open {url}: {e}");
    }
}

/// A dialog in a line, for the log: its type, title, body, inputs and buttons.
pub fn dialog_summary(d: &Dialog, lang: &dyn ruthenium_protocol::text::Lang) -> String {
    let plain = |t: &Text| ruthenium_protocol::text::StyledText::from_nbt_in(t, lang).plain();
    let kind = match &d.kind {
        Kind::Notice { .. } => "notice",
        Kind::Confirmation { .. } => "confirmation",
        Kind::MultiAction { .. } => "multi_action",
        Kind::ServerLinks { .. } => "server_links",
        Kind::DialogList { .. } => "dialog_list",
    };
    let mut buttons: Vec<String> = d.main_actions().iter().map(|b| plain(&b.label)).collect();
    if let Kind::MultiAction { actions, .. } = &d.kind {
        buttons.extend(actions.iter().map(|b| plain(&b.label)));
    }
    if let Some(b) = d.exit_action() {
        buttons.push(format!("exit: {}", plain(&b.label)));
    }
    let inputs: Vec<&str> = d.common.inputs.iter().map(|i| i.key.as_str()).collect();
    format!(
        "{kind} {:?}, {} body part(s), inputs {inputs:?}, buttons {buttons:?}",
        plain(&d.common.title),
        d.common.body.len()
    )
}

impl Menu {
    /// Whether a dialog's screens show.
    pub(super) fn dialog_showing(&self) -> bool {
        matches!(self.screen, Screen::Dialog)
    }

    /// What is drawn under the screen showing, as vanilla's would have it
    /// ([`ScreenBackground`]).
    pub(super) fn screen_background(&self) -> ScreenBackground {
        match self.screen {
            // (`AdvancementsScreen` isn't in-game UI either.)
            Screen::Dialog | Screen::Advancements => {
                ScreenBackground::Blurred(if self.dialog_blur_off {
                    0
                } else {
                    self.settings.settings.game.menu_background_blur
                })
            }
            Screen::Container | Screen::Book | Screen::Command => ScreenBackground::Darkened,
            Screen::Game | Screen::Chat(_) => ScreenBackground::Nothing,
            _ => ScreenBackground::Own,
        }
    }

    /// Whether a nether portal closes the screen of the dialogs on top
    /// (`isAllowedInPortal`, which is `isPauseScreen` for them): a dialog that doesn't
    /// pause, and the waiting screen; the warning and the confirmations
    /// (`ConfirmScreen`s) pause.
    pub(super) fn dialog_closes_in_portal(&self) -> bool {
        if !self.dialog_showing() {
            return false;
        }
        match self.dialogs.stack.last() {
            Some(Shown {
                role: Role::Waiting,
                ..
            }) => true,
            Some(Shown {
                role: Role::Dialog,
                screen,
            }) => matches!(&screen.kind, ScreenKind::Dialog { dialog, .. } if !dialog.common.pause),
            _ => false,
        }
    }

    /// Shows `dialog` as `showDialog` does, without the session's lists and items; the
    /// waiting screen in its place if `waiting`.
    #[cfg(test)]
    pub(super) fn dialog_test_show(&mut self, dialog: Arc<Dialog>, waiting: bool) {
        self.dialog_test_show_items(dialog, Vec::new(), waiting);
    }

    /// Shows `dialog` with resolved `items`, as `showDialog` does.
    #[cfg(test)]
    pub(super) fn dialog_test_show_items(
        &mut self,
        dialog: Arc<Dialog>,
        items: Vec<DialogItem>,
        waiting: bool,
    ) {
        let kind = ScreenKind::Dialog {
            dialog,
            list: Vec::new(),
            items,
        };
        let screen = self.dialog_new_screen(kind);
        if !self.dialog_showing() {
            self.dialogs.base = self.dialog_current_back();
        }
        self.dialogs.stack = vec![Shown {
            screen,
            role: Role::Dialog,
        }];
        self.dialog_enter();
        if waiting {
            self.dialog_activate(Target::Waiting);
        }
    }

    /// What shows under the dialogs now.
    fn dialog_current_back(&self) -> Back {
        match self.screen {
            Screen::Paused => Back::GameMenu,
            Screen::Container => Back::Container,
            Screen::Book => Back::Book,
            Screen::Command => Back::Command,
            Screen::Form(super::FormKind::Connecting, ..) => Back::Connecting,
            Screen::Chat(_) => Back::Chat,
            _ => Back::World,
        }
    }

    /// The dialog's screen for `dialog`, its list and its items made.
    fn dialog_screen(&self, dialog: Arc<Dialog>) -> Option<DialogScreen> {
        let session = self.session.as_ref()?;
        let context = session.dialog_context();
        let list = match &dialog.kind {
            Kind::MultiAction { actions, .. } => actions.clone(),
            Kind::ServerLinks { button_width, .. } => context
                .links
                .iter()
                .map(|l| d::Button {
                    label: l.name(),
                    tooltip: None,
                    width: *button_width,
                    action: Some(d::Action::Click(ClickEvent::OpenUrl(l.link.clone()))),
                })
                .collect(),
            Kind::DialogList {
                dialogs,
                button_width,
                ..
            } => context
                .set(dialogs)
                .into_iter()
                .map(|sub| d::Button {
                    label: sub.common.external_title().clone(),
                    tooltip: None,
                    width: *button_width,
                    action: Some(d::Action::Click(ClickEvent::ShowDialog(
                        d::DialogRef::Inline(sub),
                    ))),
                })
                .collect(),
            _ => Vec::new(),
        };
        let items = session
            .dialog_items(&dialog)
            .into_iter()
            .map(|(stack, tooltip)| DialogItem { stack, tooltip })
            .collect();
        let kind = ScreenKind::Dialog {
            dialog,
            list,
            items,
        };
        Some(self.dialog_new_screen(kind))
    }

    fn dialog_new_screen(&self, kind: ScreenKind) -> DialogScreen {
        DialogScreen::new(kind)
    }

    /// Shows the stack's top: the dialog screens over the world, keys let go.
    fn dialog_enter(&mut self) {
        if matches!(self.screen, Screen::Chat(_)) {
            self.chat_removed(ExitReason::Interrupted);
            // (Kept for when the dialogs go, as their previous screen.)
            if self.dialogs.base == Back::Chat
                && let Screen::Chat(chat) = std::mem::replace(&mut self.screen, Screen::Dialog)
            {
                self.dialogs.chat = Some(chat);
            }
        }
        self.options_gone();
        self.pause = None;
        self.game.release(self.session.as_ref());
        self.screen = Screen::Dialog;
    }

    /// `showDialog`: a dialog opens, in the place of a dialog or the waiting screen
    /// (taking their previous screen), else over what shows.
    pub(super) fn dialog_open(&mut self, dialog: Arc<Dialog>) {
        let Some(screen) = self.dialog_screen(dialog.clone()) else {
            return;
        };
        let _ = dialog;
        let shown = Shown {
            screen,
            role: Role::Dialog,
        };
        let warning_on_top = matches!(
            self.dialogs.stack.last(),
            Some(Shown {
                role: Role::Warning,
                ..
            })
        );
        if self.dialog_showing() && warning_on_top {
            // (`updateReturnScreen`: the warning stays, and returns to the new one.)
            let under = self.dialogs.stack.len() - 1;
            if under > 0 && matches!(self.dialogs.stack[0].role, Role::Dialog | Role::Waiting) {
                self.dialogs.stack[0] = shown;
            } else {
                self.dialogs.stack.insert(0, shown);
            }
            return;
        }
        if !self.dialog_showing() {
            self.dialogs.base = self.dialog_current_back();
        }
        self.dialogs.stack = vec![shown];
        self.dialog_enter();
    }

    /// `clearDialog`: a dialog showing goes back to its previous screen (under the
    /// warning, the warning returns there).
    pub(super) fn dialog_clear(&mut self) {
        if !self.dialog_showing() {
            return;
        }
        match self.dialogs.stack.last().map(|s| &s.role) {
            Some(Role::Warning) => {
                if self.dialogs.stack.len() > 1
                    && matches!(self.dialogs.stack[0].role, Role::Dialog)
                {
                    self.dialogs.stack.remove(0);
                }
            }
            Some(Role::Dialog) => self.dialog_activate(Target::Base),
            _ => {}
        }
    }

    /// Goes to what an action shows after.
    fn dialog_activate(&mut self, target: Target) {
        match target {
            Target::Current => {
                // Back to the dialog under what was opened over it.
                self.dialogs.stack.truncate(1);
                if self.dialogs.stack.is_empty() {
                    self.dialog_to_base();
                }
            }
            Target::Base => self.dialog_to_base(),
            Target::Waiting => {
                let screen = self.dialog_new_screen(ScreenKind::Waiting {
                    since: std::time::Instant::now(),
                });
                self.dialogs.stack = vec![Shown {
                    screen,
                    role: Role::Waiting,
                }];
            }
        }
    }

    /// The dialogs go: back to what was there before them.
    pub(super) fn dialog_to_base(&mut self) {
        self.dialogs.stack.clear();
        self.dialogs.queued.clear();
        if !self.dialog_showing() {
            return;
        }
        match self.dialogs.base {
            Back::World => self.enter_game(),
            Back::GameMenu => self.pause(),
            Back::Container => {
                self.screen = Screen::Container;
            }
            Back::Book => {
                if self.books.screen.is_some() {
                    self.screen = Screen::Book;
                } else {
                    self.enter_game();
                }
            }
            Back::Command => {
                if self.commands.screen.is_some() {
                    self.screen = Screen::Command;
                } else {
                    self.enter_game();
                }
            }
            Back::Connecting => self.connecting_form(ruthenium_net::connection::Stage::Joining),
            Back::Chat => match self.dialogs.chat.take() {
                Some(mut chat) => {
                    chat.chat_click_reopen(&self.chat_history);
                    let bed = chat.in_bed();
                    self.screen = Screen::Chat(chat);
                    // (`Gui.tick`: the bed screen of a player up since closes.)
                    if bed && !self.bed {
                        self.woke_up();
                    }
                }
                None => self.enter_game(),
            },
        }
    }

    /// Whether the dialog that is up came before the player was in the world.
    pub(super) fn dialog_while_joining(&self) -> bool {
        matches!(self.screen, Screen::Dialog) && self.dialogs.base == Back::Connecting
    }

    /// A dialog as the configuration's are, over the joining screen.
    #[cfg(test)]
    pub(super) fn dialog_shown_while_joining(&mut self) {
        self.screen = Screen::Dialog;
        self.dialogs.base = Back::Connecting;
    }

    /// The level is in while a dialog shows: the world comes after it.
    pub(super) fn dialog_over_world(&mut self) {
        if self.dialogs.base == Back::Connecting {
            self.dialogs.base = Back::World;
        }
    }

    /// The session is gone: the dialogs with it.
    pub(super) fn dialog_session_over(&mut self) {
        self.dialogs.stack.clear();
        self.dialogs.queued.clear();
        self.dialogs.chat = None;
    }

    /// `DialogScreen.runAction`.
    fn dialog_run(&mut self, event: Option<ClickEvent>, after: AfterAction) {
        let target = match after {
            AfterAction::None => Target::Current,
            AfterAction::Close => Target::Base,
            AfterAction::WaitForResponse => Target::Waiting,
        };
        match event {
            Some(event) => self.click_run(event, ClickFrom::Dialog(target)),
            None => self.dialog_activate(target),
        }
    }

    /// A click on the chat's text (`ChatScreen.handleComponentClicked`'s
    /// `defaultHandleGameClickEvent(event, minecraft, this)`).
    pub(super) fn chat_click_run(&mut self, event: ClickEvent) {
        self.click_run(event, ClickFrom::Chat);
    }

    /// A click on a book's text (`BookViewScreen.handleClickEvent`): if `closed` is true
    /// (`run_command`), the book was closed first so any confirmation returns to the world;
    /// otherwise any confirmation returns to the book.
    pub(super) fn book_click_run(&mut self, event: ClickEvent, closed: bool) {
        self.click_run(event, ClickFrom::Book { closed });
    }

    /// `Screen.defaultHandleGameClickEvent` and `defaultHandleClickEvent` from `from`.
    fn click_run(&mut self, event: ClickEvent, from: ClickFrom) {
        // (Where what the event opens goes back to.)
        let then = match from {
            ClickFrom::Dialog(target) => target,
            ClickFrom::Chat | ClickFrom::Book { .. } => Target::Base,
        };
        // A dialog's action goes on to its target; the chat stays as it is
        // (`screen() != activeScreen` only then).
        let done = |menu: &mut Menu| {
            if let ClickFrom::Dialog(target) = from {
                menu.dialog_activate(target);
            }
        };
        match event {
            ClickEvent::RunCommand(command) => {
                if self.session.is_none() {
                    return;
                }
                self.click_over_chat(from);
                self.dialog_command(d::trim_slash(&command).to_owned(), then);
            }
            ClickEvent::ShowDialog(r) => {
                let found = self
                    .session
                    .as_ref()
                    .and_then(|s| s.dialog_context().resolve_ref(&r));
                match found {
                    Some(dialog) => self.dialog_open(dialog),
                    None => done(self),
                }
            }
            ClickEvent::Custom { id, payload } => {
                if let Some(s) = &self.session {
                    s.dialog_custom_action(&id, payload);
                }
                done(self);
            }
            // `clickUrlAction`: nothing without Web Links; the confirmation first with
            // Prompt on Links (`ConfirmLinkScreen`, not trusted), which goes back after;
            // the screen stays either way.
            ClickEvent::OpenUrl(url) => {
                let s = &self.settings.settings;
                if !s.chat_links {
                    return;
                }
                if !s.chat_links_prompt {
                    open_uri(&url);
                    return;
                }
                self.click_over_chat(from);
                let screen = self.dialog_new_screen(ScreenKind::Confirm {
                    title: d::translatable("chat.link.confirm"),
                    message: d::literal(&shown_url(&url)),
                    warning: Some(d::translatable("chat.link.warning")),
                    buttons: vec![
                        (d::translatable("gui.yes"), 100),
                        (d::translatable("chat.copy"), 100),
                        (d::translatable("gui.no"), 100),
                    ],
                });
                self.dialogs.stack.push(Shown {
                    screen,
                    role: Role::Link { url, then },
                });
            }
            ClickEvent::CopyToClipboard(value) => {
                self.dialogs.clipboard = Some(value);
                done(self);
            }
            // `insertText(command, true)`: the chat's edit box takes it; a dialog's screen
            // does nothing with it.
            ClickEvent::SuggestCommand(command) => {
                if from == ClickFrom::Chat {
                    self.chat_suggest(|chat, ctx, _| chat.chat_click_suggest(&command, ctx));
                }
                done(self);
            }
            // (A page is a book's.)
            ClickEvent::ChangePage(_) => {
                eprintln!("[dialog] Don't know how to handle {event:?}");
                done(self);
            }
        }
    }

    /// The chat or book screen, when a click on its text opens a screen over it: put away
    /// under the dialogs' screens (`removed`), to come back after them.
    fn click_over_chat(&mut self, from: ClickFrom) {
        match from {
            ClickFrom::Chat if matches!(self.screen, Screen::Chat(_)) => {
                self.dialogs.stack.clear();
                self.dialogs.base = Back::Chat;
                self.dialog_enter();
            }
            ClickFrom::Book { closed: false } if matches!(self.screen, Screen::Book) => {
                self.dialogs.stack.clear();
                self.dialogs.base = Back::Book;
                self.dialog_enter();
            }
            ClickFrom::Book { closed: true } => {
                self.dialogs.stack.clear();
                self.dialogs.base = Back::World;
                self.dialog_enter();
            }
            _ => {}
        }
    }

    /// `sendUnattendedCommand`: sent if it parses, needs no signature and no permissions;
    /// else the confirmation over the dialog.
    fn dialog_command(&mut self, command: String, then: Target) {
        let Some(s) = &self.session else {
            return;
        };
        let check = s.dialog_check_command(&command);
        if check == CommandCheck::NoIssues {
            s.dialog_send_command(&command);
            self.dialog_activate(then);
            return;
        }
        let key = match check {
            CommandCheck::ParseErrors => "multiplayer.confirm_command.parse_errors",
            CommandCheck::SignatureRequired => "multiplayer.confirm_command.signature_required",
            _ => "multiplayer.confirm_command.permissions_required",
        };
        let accept = match check {
            CommandCheck::SignatureRequired
                if then == Target::Base && self.dialogs.base == Back::World =>
            {
                "multiplayer.confirm_command.suggest_command"
            }
            // (`CommonComponents.GUI_COPY_TO_CLIPBOARD`.)
            CommandCheck::SignatureRequired => "chat.copy",
            _ => "multiplayer.confirm_command.run_command",
        };
        let mut yellow = ruthenium_protocol::nbt::Compound::new();
        yellow.put(
            "text",
            ruthenium_protocol::nbt::Tag::String(command.clone()),
        );
        yellow.put(
            "color",
            ruthenium_protocol::nbt::Tag::String("yellow".into()),
        );
        let screen = self.dialog_new_screen(ScreenKind::Confirm {
            title: d::translatable("multiplayer.confirm_command.title"),
            message: translated(key, vec![ruthenium_protocol::nbt::Tag::Compound(yellow)]),
            warning: None,
            buttons: vec![
                (d::translatable(accept), 150),
                (d::translatable("gui.back"), 150),
            ],
        });
        self.dialogs.stack.push(Shown {
            screen,
            role: Role::Command {
                command,
                check,
                then,
            },
        });
    }

    /// What a screen asked for.
    fn dialog_outcome(&mut self, o: Outcome) {
        let role = match self.dialogs.stack.last() {
            Some(s) => s.role.clone(),
            None => return,
        };
        match (o, role) {
            (Outcome::Click, _) => self.clicks += 1,
            (Outcome::Copy(text), _) => self.dialogs.clipboard = Some(text),
            (Outcome::Run(event, after), Role::Dialog) => self.dialog_run(event, after),
            // `onClose`: the cancel action, then back to the previous screen.
            (Outcome::Close(event), Role::Dialog) => self.dialog_run(event, AfterAction::Close),
            (Outcome::Warning, _) => {
                let disconnect = d::translatable("menu.disconnect");
                let screen = self.dialog_new_screen(ScreenKind::Confirm {
                    title: d::translatable("menu.custom_screen_info.title"),
                    message: d::translatable("menu.custom_screen_info.contents"),
                    warning: None,
                    buttons: vec![(disconnect, 150), (d::translatable("gui.back"), 150)],
                });
                self.dialogs.stack.push(Shown {
                    screen,
                    role: Role::Warning,
                });
            }
            (Outcome::Pressed(0), Role::Warning) => {
                eprintln!("[dialog] disconnected: custom screen rejected");
                self.dialog_session_over();
                self.leave();
            }
            (Outcome::Pressed(_) | Outcome::Escape, Role::Warning) => {
                self.dialogs.stack.pop();
                if self.dialogs.stack.is_empty() {
                    self.dialog_to_base();
                }
            }
            (Outcome::Pressed(i), Role::Link { url, then }) => {
                match i {
                    0 => open_uri(&url),
                    1 => self.dialogs.clipboard = Some(url),
                    _ => {}
                }
                self.dialog_activate(then);
            }
            (Outcome::Escape, Role::Link { then, .. }) => self.dialog_activate(then),
            (
                Outcome::Pressed(0),
                Role::Command {
                    command,
                    check,
                    then,
                },
            ) => match check {
                CommandCheck::SignatureRequired
                    if then == Target::Base && self.dialogs.base == Back::World =>
                {
                    self.dialog_to_base();
                    self.open_chat(ChatMethod::Command);
                    // (Typed as the chat's own text, so its suggestions follow.)
                    self.chat_suggest(|chat, ctx, _| chat.type_text(&command, ctx));
                }
                CommandCheck::SignatureRequired => {
                    self.dialogs.clipboard = Some(format!("/{command}"));
                    self.dialog_activate(then);
                }
                _ => {
                    if let Some(s) = &self.session {
                        s.dialog_send_command(&command);
                    }
                    self.dialog_activate(then);
                }
            },
            // Back: to the screen it opened over (the chat, under none).
            (Outcome::Pressed(_) | Outcome::Escape, Role::Command { .. }) => {
                self.dialogs.stack.pop();
                if self.dialogs.stack.is_empty() {
                    self.dialog_to_base();
                }
            }
            (Outcome::Back, Role::Waiting) => self.dialog_to_base(),
            _ => {}
        }
    }

    /// Input over the dialogs, for the next frame.
    pub(super) fn dialog_input(&mut self, e: UiEvent) {
        self.dialogs.queued.push(e);
    }

    /// The pointer in GUI units.
    fn dialog_pointer(&self) -> (f64, f64) {
        self.gui_pointer().map_or((-1.0, -1.0), |p| (p.x, p.y))
    }

    /// Text a dialog's screen put on the clipboard since the last call.
    pub fn dialog_take_clipboard(&mut self) -> Option<String> {
        self.dialogs.clipboard.take()
    }

    /// A key went down over the dialogs.
    pub(super) fn dialog_key(
        &mut self,
        scancode: u32,
        shift: bool,
        shortcut: bool,
        clipboard: &dyn Clipboard,
    ) {
        let paste = shortcut && scancode == ruthenium_ui::hud::dialog::scancode::V;
        self.dialog_input(UiEvent::Key(UiKey {
            scancode,
            shift,
            ctrl: shortcut,
            clipboard: paste.then(|| clipboard.get()).flatten(),
        }));
    }

    pub(super) fn dialog_text(&mut self, text: &str) {
        for c in text.chars() {
            self.dialog_input(UiEvent::Char(c));
        }
    }

    pub(super) fn dialog_button(&mut self, button: u8, down: bool, shift: bool) {
        let (x, y) = self.dialog_pointer();
        if button == 1 {
            self.dialogs.held = down;
        }
        self.dialog_input(if down {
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

    pub(super) fn dialog_moved(&mut self) {
        let (x, y) = self.dialog_pointer();
        self.dialog_input(UiEvent::Moved { x, y });
    }

    pub(super) fn dialog_wheel(&mut self, amount: f32) {
        let (x, y) = self.dialog_pointer();
        self.dialog_input(UiEvent::Scroll {
            x,
            y,
            amount: f64::from(amount),
        });
    }

    /// Draws the top dialog into `f` (the body of [`Self::dialog_frame`]).
    pub(super) fn dialog_draw_frame(
        &mut self,
        pixel_size: (u32, u32),
        f: &mut ruthenium_render::DialogFrame<'_>,
    ) -> Vec<Outcome> {
        let gui = ruthenium_ui::GuiScale::new(
            pixel_size.0,
            pixel_size.1,
            self.settings.settings.game.gui_scale,
            self.settings.settings.force_unicode_font,
        );
        let size = [gui.width as i32, gui.height as i32];
        let millis = self.started.elapsed().as_millis() as i64;
        let (px, py) = self.dialog_pointer();
        let showing = self.dialog_showing();
        let blur = match self.screen_background() {
            ScreenBackground::Blurred(r) => r,
            _ => 0,
        };
        let advanced = self.settings.settings.advanced_tooltips;
        let container_preview = self.container_preview_style();
        let session = self.session.as_ref();
        let queued = std::mem::take(&mut self.dialogs.queued);
        f.layers.begin();
        let Some(top) = self.dialogs.stack.last_mut().filter(|_| showing) else {
            return Vec::new();
        };
        top.screen.layout(size, f.font, f.lang);
        let mut out = Vec::new();
        for e in queued {
            out.extend(top.screen.event(e, f.font));
        }
        top.screen.pointer(px, py);
        // The body text under the pointer: its hover event, shown over the screen.
        let tip = top
            .screen
            .text_hover()
            .and_then(|a| hover_tooltip(a, session, advanced));
        top.screen.set_text_tooltip(tip);
        let cx = DrawContext {
            sprites: f.sprites,
            font: f.font,
            lang: f.lang,
            millis,
            background: f.background,
            blur,
            container_preview,
        };
        top.screen.draw(f.layers, &cx);
        out
    }

    /// The frame's part: the input taken in, what it asked for done, and the screen on
    /// top laid out and drawn for the renderer.
    pub(super) fn dialog_frame(
        &mut self,
        renderer: &mut ruthenium_render::Renderer,
        pixel_size: (u32, u32),
    ) {
        if !self.dialog_showing() && !self.book_showing() && !self.command_showing() {
            if !self.dialogs.queued.is_empty() {
                self.dialogs.queued.clear();
            }
            if self.dialog_layers_active {
                renderer.clear_dialog_layers();
                self.dialog_layers_active = false;
            }
            return;
        }
        self.dialog_layers_active = true;
        if !self.dialog_showing() {
            let gui = ruthenium_ui::GuiScale::new(
                pixel_size.0,
                pixel_size.1,
                self.settings.settings.game.gui_scale,
                self.settings.settings.force_unicode_font,
            );
            let size = [gui.width as i32, gui.height as i32];
            if self.command_showing() {
                // (Drawn from the GUI's sprites alone, as the toasts are.)
                let outcomes = renderer.dialog_frame(DialogKind::Toasts, |frame| {
                    frame.map_or_else(Vec::new, |mut f| self.command_draw_frame(&mut f, size))
                });
                for o in outcomes {
                    self.command_outcome(o);
                }
                return;
            }
            let outcomes = renderer.dialog_frame(DialogKind::Book, |frame| {
                let Some(mut f) = frame else {
                    return Vec::new();
                };
                self.book_draw_frame(&mut f, size)
            });
            for o in outcomes {
                self.book_outcome(o);
            }
            return;
        }
        let outcomes = renderer.dialog_frame(DialogKind::Dialog, |frame| match frame {
            Some(mut f) => self.dialog_draw_frame(pixel_size, &mut f),
            None => {
                self.dialogs.queued.clear();
                Vec::new()
            }
        });
        for o in outcomes {
            self.dialog_outcome(o);
        }
    }

    /// `Minecraft.getQuickActionsDialog`: the quick actions key in the world.
    pub(super) fn dialog_quick_actions(&mut self) {
        let dialog = self
            .session
            .as_ref()
            .and_then(|s| s.dialog_context().quick_actions());
        if let Some(d) = dialog {
            self.dialog_open(d);
        }
    }

    /// The Game Menu's button for the server's dialogs (`PauseScreen.getCustomAdditions`):
    /// its dialog, and what the button says.
    pub(super) fn dialog_pause_addition(&mut self) -> Option<(Arc<Dialog>, String)> {
        let d = self.session.as_ref()?.dialog_context().pause_addition()?;
        let lang = self.joiner.as_mut().map(|j| j.server_lang());
        let empty = std::collections::HashMap::new();
        let lang = lang.as_deref().unwrap_or(&empty);
        let label =
            ruthenium_protocol::text::StyledText::from_nbt_in(d.common.external_title(), lang)
                .plain();
        Some((d, self.mods.nick_text(label)))
    }
}

/// The address `url` as the confirmation shows it. What would colour or hide the words
/// after it (`§`, which starts a formatting code), turn their order round or pass for an
/// empty place is shown percent-encoded, as a browser's address bar does; so is all of
/// the server's name that is not ASCII. The prompt has 15 lines, so of a name too long
/// for it the end is shown, which says whose it is, and of the rest the beginning. What
/// opens is the address itself.
fn shown_url(url: &str) -> String {
    const NAME: usize = 100;
    const REST: usize = 300;
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..]
        .find(['/', '?', '#', '\\'])
        .map_or(url.len(), |i| start + i);
    let encoded = |part: &str, name: bool| {
        let mut shown = String::with_capacity(part.len());
        for c in part.chars() {
            let hides = matches!(
                c,
                '§' | '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}'
                    | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
                    | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
                    | '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}'
                    | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}'
                    | '\u{FFF0}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}'
            );
            if hides || name && !c.is_ascii() {
                for b in c.encode_utf8(&mut [0; 4]).bytes() {
                    shown.push_str(&format!("%{b:02X}"));
                }
            } else {
                shown.push(c);
            }
        }
        shown
    };
    let mut shown = url[..start].to_owned();
    // (All ASCII by now.)
    let name = encoded(&url[start..end], true);
    if name.len() > NAME {
        shown.push('…');
        shown.push_str(&name[name.len() - NAME..]);
    } else {
        shown.push_str(&name);
    }
    let rest = encoded(&url[end..], false);
    match rest.char_indices().nth(REST) {
        Some((cut, _)) => {
            shown.push_str(&rest[..cut]);
            shown.push('…');
        }
        None => shown.push_str(&rest),
    }
    shown
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ruthenium_assets::font::{Glyph, Picture};
    use ruthenium_protocol::dialog::ClickEvent;
    use ruthenium_protocol::text::{Active, Style};
    use ruthenium_ui::hud::dialog::Outcome;
    use ruthenium_ui::hud::{ChatHits, ChatPose, ChatShown, HitLine};

    use super::super::chat::ChatMethod;
    use super::super::{Menu, Screen};
    use super::Role;

    /// A menu with the chat open, "hello" typed, and over the chat's bottom line a word
    /// (24 units from x 4, y 191 to 200) that does `active`.
    fn chat_with(active: Active) -> Menu {
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        m.open_chat(ChatMethod::Message);
        m.chat_suggest(|chat, ctx, _| chat.type_text("hello", ctx));
        let glyph = Glyph {
            advance: 6.0,
            bold_offset: 1.0,
            shadow_offset: 1.0,
            picture: Some(Picture {
                right: 5.0,
                top: 0.0,
                bottom: 8.0,
                width: 5,
                height: 8,
            }),
        };
        let style = Style {
            active: Some(0),
            ..Style::default()
        };
        let hits = ChatHits {
            lines: vec![HitLine {
                pose: ChatPose::chat(1.0),
                x: 0,
                y: 191,
                opacity: 1.0,
                chars: vec![(glyph, style); 4],
                actives: vec![active].into(),
            }],
            tips: Vec::new(),
        };
        if let Screen::Chat(chat) = &mut m.screen {
            chat.shown(ChatShown {
                hits,
                ..ChatShown::default()
            });
        }
        m
    }

    fn click(event: ClickEvent) -> Active {
        Active {
            click: Some(event),
            ..Active::default()
        }
    }

    fn chat_text(m: &Menu) -> Option<&str> {
        match &m.screen {
            Screen::Chat(chat) => Some(chat.text()),
            _ => None,
        }
    }

    const ON: (f64, f64) = (10.0, 195.0);

    /// Black words, or words turned round, would hide where a link goes.
    #[test]
    fn a_links_address_is_shown_whole_and_plain() {
        let url = "https://example.com/§0\u{202E}a\u{200B}ä";
        let mut m = chat_with(click(ClickEvent::OpenUrl(url.into())));
        assert!(m.chat_click(ON, false, Instant::now()));
        let top = m.dialogs.stack.last().unwrap();
        let shown = format!("{:?}", top.screen);
        let plain = "https://example.com/%C2%A70%E2%80%AEa%E2%80%8Bä";
        assert!(shown.contains(plain), "{shown}");
        // What is copied, or opened, is the address.
        m.dialog_outcome(Outcome::Pressed(1));
        assert_eq!(m.dialog_take_clipboard().as_deref(), Some(url));
        assert_eq!(
            super::shown_url("http://a.b/c?d=e%20f"),
            "http://a.b/c?d=e%20f"
        );
        // Whose it is shows however much comes before or after it.
        let filler = "\u{FFA0}\u{2800}".repeat(400);
        let shown = super::shown_url(&format!("https://google.com{filler}@evil.com/{filler}"));
        assert!(shown.starts_with("https://…") && shown.contains("@evil.com/%EF%BE%A0"));
        assert!(
            shown.ends_with('…') && shown.chars().count() < 450,
            "{shown}"
        );
        assert_eq!(super::shown_url("https://ä.b?ä"), "https://%C3%A4.b?ä");
    }

    #[test]
    fn a_link_asks_first_in_vanillas_words_and_goes_back_to_the_chat() {
        let url = "https://example.com/a";
        let mut m = chat_with(click(ClickEvent::OpenUrl(url.into())));
        // Off the word: nothing.
        assert!(!m.chat_click((40.0, 195.0), false, Instant::now()));
        assert!(m.chat_click(ON, false, Instant::now()));
        assert!(m.dialog_showing());
        let top = m.dialogs.stack.last().unwrap();
        assert!(matches!(&top.role, Role::Link { url: u, .. } if u == url));
        let shown = format!("{:?}", top.screen);
        for key in [
            "chat.link.confirm",
            "chat.link.warning",
            "gui.yes",
            "chat.copy",
            "gui.no",
        ] {
            assert!(shown.contains(key), "{key} in {shown}");
        }
        assert!(!shown.contains("confirmTrusted"));
        // The chat was put away as something else took its place: the draft is kept.
        assert_eq!(
            m.chat_drafts.latest().map(|d| d.text.as_str()),
            Some("hello")
        );
        // Copy to Clipboard: the link copied, and back to the chat as it was.
        m.dialog_outcome(Outcome::Pressed(1));
        assert_eq!(m.dialog_take_clipboard().as_deref(), Some(url));
        assert_eq!(chat_text(&m), Some("hello"));
        // No, and Escape: back to the chat too.
        assert!(m.chat_click(ON, false, Instant::now()));
        m.dialog_outcome(Outcome::Pressed(2));
        assert_eq!(chat_text(&m), Some("hello"));
        assert!(m.chat_click(ON, false, Instant::now()));
        m.dialog_outcome(Outcome::Escape);
        assert_eq!(chat_text(&m), Some("hello"));
        // Without Web Links, the click is taken and does nothing.
        m.settings.settings.chat_links = false;
        assert!(m.chat_click(ON, false, Instant::now()));
        assert_eq!(chat_text(&m), Some("hello"));
    }

    #[test]
    fn a_suggestion_a_copy_and_a_page_leave_the_chat_open() {
        let mut m = chat_with(click(ClickEvent::SuggestCommand("/say hi".into())));
        assert!(m.chat_click(ON, false, Instant::now()));
        assert_eq!(chat_text(&m), Some("/say hi"));
        let mut m = chat_with(click(ClickEvent::CopyToClipboard("copied".into())));
        assert!(m.chat_click(ON, false, Instant::now()));
        assert_eq!(m.dialog_take_clipboard().as_deref(), Some("copied"));
        assert_eq!(chat_text(&m), Some("hello"));
        let mut m = chat_with(click(ClickEvent::ChangePage(2)));
        assert!(m.chat_click(ON, false, Instant::now()));
        assert_eq!(chat_text(&m), Some("hello"));
    }

    #[test]
    fn shift_puts_the_insertion_at_the_caret_and_passes_the_click_on() {
        let mut m = chat_with(Active {
            click: Some(ClickEvent::SuggestCommand("/no".into())),
            insertion: Some(" world".into()),
            ..Active::default()
        });
        assert!(!m.chat_click(ON, true, Instant::now()));
        assert_eq!(chat_text(&m), Some("hello world"));
        // Only a click event: Shift finds nothing.
        let mut m = chat_with(click(ClickEvent::SuggestCommand("/no".into())));
        assert!(!m.chat_click(ON, true, Instant::now()));
        assert_eq!(chat_text(&m), Some("hello"));
        // An insertion alone: no click without Shift.
        let mut m = chat_with(Active {
            insertion: Some("x".into()),
            ..Active::default()
        });
        assert!(!m.chat_click(ON, false, Instant::now()));
        assert_eq!(chat_text(&m), Some("hello"));
    }

    #[test]
    fn the_chats_own_links_do_nothing_here() {
        for id in ["minecraft:internal/expand_chat_queue", "minecraft:custom"] {
            let mut m = chat_with(click(ClickEvent::Custom {
                id: id.into(),
                payload: None,
            }));
            assert!(m.chat_click(ON, false, Instant::now()));
            assert_eq!(chat_text(&m), Some("hello"));
        }
    }
    #[test]
    fn a_dialog_blurs_the_world_by_menu_background_blur_and_the_other_screens_do_not() {
        use super::ScreenBackground::*;
        use crate::account::Accounts;
        use crate::settings::SettingsFile;
        let mut m = Menu::new(None, Accounts::disabled(), SettingsFile::transient());
        assert_eq!(m.screen_background(), Own);
        m.open_chat(ChatMethod::Message);
        assert_eq!(m.screen_background(), Nothing);
        m.screen = Screen::Container;
        assert_eq!(m.screen_background(), Darkened);
        m.screen = Screen::Game;
        assert_eq!(m.screen_background(), Nothing);
        let d = ruthenium_protocol::dialog::Dialog::from_tag(
            &ruthenium_protocol::nbt::Tag::Compound({
                let mut c = ruthenium_protocol::nbt::Compound::new();
                c.put(
                    "type",
                    ruthenium_protocol::nbt::Tag::String("notice".into()),
                );
                c.put("title", ruthenium_protocol::nbt::Tag::String("t".into()));
                c
            }),
        )
        .unwrap();
        m.dialog_test_show(std::sync::Arc::new(d), false);
        assert_eq!(m.screen_background(), Blurred(5));
        m.settings.settings.game.menu_background_blur = 2;
        assert_eq!(m.screen_background(), Blurred(2));
        m.set_dialog_blur(false);
        assert_eq!(m.screen_background(), Blurred(0));
    }

    #[test]
    fn a_body_texts_hover_shows_its_text_and_an_entity_only_with_advanced_tooltips() {
        use ruthenium_protocol::nbt::Tag;
        use ruthenium_protocol::text::HoverEvent;
        use ruthenium_ui::hud::ChatTooltip;
        let text = Active {
            hover: Some(HoverEvent::ShowText(std::sync::Arc::new(Tag::String(
                "t".into(),
            )))),
            ..Active::default()
        };
        assert!(matches!(
            super::hover_tooltip(&text, None, false),
            Some(ChatTooltip::Text(_))
        ));
        let entity = Active {
            hover: Some(HoverEvent::ShowEntity {
                id: "minecraft:pig".into(),
                uuid: 7,
                name: None,
            }),
            ..Active::default()
        };
        assert_eq!(super::hover_tooltip(&entity, None, false), None);
        assert!(matches!(
            super::hover_tooltip(&entity, None, true),
            Some(ChatTooltip::Lines(_))
        ));
        assert_eq!(super::hover_tooltip(&Active::default(), None, true), None);
    }
}
