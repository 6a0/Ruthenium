//! What the player may send and see of the chat (`ChatAbilities`, `ChatRestriction`), as
//! the Chat option restricts it (`chatVisibility`, `Minecraft.computeChatAbilities`):
//! Commands Only takes away players' messages, sent and received; Hidden takes away
//! commands and the server's own messages too. What the client says itself always shows.
//!
//! The launcher's and the profile's restrictions (`DISABLED_BY_LAUNCHER`,
//! `DISABLED_BY_PROFILE`) are not read.

use ruthenium_protocol::packets::ChatVisibility;

/// Where a message in the chat came from (`GuiMessageSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatSource {
    /// Players' messages, their errors and disguised chat.
    Player,
    /// The server's own messages (`addServerSystemMessage`).
    SystemServer,
    /// The client's own lines (`addClientSystemMessage`): shown whatever the option.
    SystemClient,
}

/// Why the chat is restricted (`ChatRestriction`), of those the client knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRestriction {
    /// Chat: Hidden.
    ChatAndCommandsDisabledByOptions,
    /// Chat: Commands Only.
    ChatDisabledByOptions,
}

impl ChatRestriction {
    /// What it says (`display`), a translation key.
    pub fn key(self) -> &'static str {
        match self {
            ChatRestriction::ChatAndCommandsDisabledByOptions => {
                "chat_restriction.chat_and_commands_disabled_by_options"
            }
            ChatRestriction::ChatDisabledByOptions => "chat_restriction.chat_disabled_by_options",
        }
    }

    /// The same in English (the menus' words).
    pub fn english(self) -> &'static str {
        match self {
            ChatRestriction::ChatAndCommandsDisabledByOptions => {
                "Chat is restricted in client settings."
            }
            ChatRestriction::ChatDisabledByOptions => {
                "Player chat is restricted in client settings."
            }
        }
    }
}

/// See the module docs. The default restricts nothing (`NO_RESTRICTIONS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChatAbilities {
    restriction: Option<ChatRestriction>,
}

impl ChatAbilities {
    /// `computeChatAbilities` with the Chat option at `visibility`.
    pub fn of(visibility: ChatVisibility) -> ChatAbilities {
        let restriction = match visibility {
            ChatVisibility::Full => None,
            ChatVisibility::System => Some(ChatRestriction::ChatDisabledByOptions),
            ChatVisibility::Hidden => Some(ChatRestriction::ChatAndCommandsDisabledByOptions),
        };
        ChatAbilities { restriction }
    }

    /// Why it is restricted (`restrictions`).
    pub fn restrictions(&self) -> impl Iterator<Item = ChatRestriction> + use<> {
        self.restriction.into_iter()
    }

    /// `hasAnyRestrictions`.
    pub fn has_any_restrictions(&self) -> bool {
        self.restriction.is_some()
    }

    /// `canSendMessages` (`disablePlayerMessages` takes it with either restriction).
    pub fn can_send_messages(&self) -> bool {
        self.restriction.is_none()
    }

    /// `canSendCommands` (`disableCommands`: Hidden only).
    pub fn can_send_commands(&self) -> bool {
        self.restriction != Some(ChatRestriction::ChatAndCommandsDisabledByOptions)
    }

    /// `canReceivePlayerMessages`.
    pub fn can_receive_player_messages(&self) -> bool {
        self.can_send_messages()
    }

    /// `canReceiveSystemMessages`.
    pub fn can_receive_system_messages(&self) -> bool {
        self.can_send_commands()
    }

    /// `visibleMessagesFilter`: whether a message from `source` shows in the chat.
    pub fn shows(&self, source: ChatSource) -> bool {
        match source {
            ChatSource::SystemClient => true,
            ChatSource::Player => self.can_receive_player_messages(),
            ChatSource::SystemServer => self.can_receive_system_messages(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_chat_option_takes_away_what_vanillas_restrictions_do() {
        let full = ChatAbilities::of(ChatVisibility::Full);
        assert_eq!(full, ChatAbilities::default());
        assert!(!full.has_any_restrictions());
        assert!(full.can_send_messages() && full.can_send_commands());
        assert!(full.can_receive_player_messages() && full.can_receive_system_messages());

        let system = ChatAbilities::of(ChatVisibility::System);
        assert_eq!(
            system.restrictions().collect::<Vec<_>>(),
            [ChatRestriction::ChatDisabledByOptions]
        );
        assert!(!system.can_send_messages() && system.can_send_commands());
        assert!(!system.can_receive_player_messages() && system.can_receive_system_messages());

        let hidden = ChatAbilities::of(ChatVisibility::Hidden);
        assert_eq!(
            hidden.restrictions().collect::<Vec<_>>(),
            [ChatRestriction::ChatAndCommandsDisabledByOptions]
        );
        assert!(!hidden.can_send_messages() && !hidden.can_send_commands());
        assert!(!hidden.can_receive_player_messages() && !hidden.can_receive_system_messages());
    }

    #[test]
    fn the_clients_own_lines_always_show() {
        use ChatSource::*;
        let shown = |v| [Player, SystemServer, SystemClient].map(|s| ChatAbilities::of(v).shows(s));
        assert_eq!(shown(ChatVisibility::Full), [true, true, true]);
        assert_eq!(shown(ChatVisibility::System), [false, true, true]);
        assert_eq!(shown(ChatVisibility::Hidden), [false, false, true]);
    }
}
