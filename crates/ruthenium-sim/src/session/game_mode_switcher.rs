//! F3 + F4's game mode switcher asking the server for a game mode
//! (`GameModeSwitcherScreen.switchToHoveredGameMode`), and the "[Debug]:" lines in the
//! chat that F3 + G and F3 + F4 print (`KeyboardHandler.debugFeedbackTranslated`).

use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::packets::play;

use super::{Game, Session, lock};
use crate::game_mode_switcher::{GameModeIcon, switch_to};
use crate::item_name::translation;
use crate::tooltip;

impl Session {
    /// The game mode switcher closed on `to` (a game mode id): the server is asked
    /// for it, if the player is in another and is an operator.
    pub fn game_mode_switcher_switch(&self, to: i32) {
        lock(&self.input).game_mode_switch = Some(to);
    }

    /// A debug key's line for the chat: "[Debug]:" then the translation of `key`.
    pub fn game_mode_switcher_feedback(&self, key: &'static str) {
        lock(&self.input).debug_feedback.push(key);
    }
}

/// `decorateDebugComponent` in yellow: "[Debug]:" in bold yellow, a space, then what
/// happened.
fn debug_line(key: &str) -> Tag {
    let prefix = tooltip::flagged(
        tooltip::coloured(translation("debug.prefix", Vec::new()), "yellow"),
        "bold",
    );
    let mut line = Compound::new();
    line.put("text", Tag::String(String::new()));
    let said = vec![
        prefix,
        Tag::String(" ".into()),
        translation(key, Vec::new()),
    ];
    line.put("extra", Tag::List(said));
    Tag::Compound(line)
}

impl Game {
    /// The frame's switch of game mode (`switchToHoveredGameMode`, checked as of now:
    /// `canSwitchGameMode`, not the game mode the player is in, the permission) and its
    /// debug lines.
    pub(super) fn game_mode_switcher_input(&mut self, switch: Option<i32>, feedback: &[&str]) {
        if let Some(to) = switch
            && let Some(w) = &self.world
            && let Some(game_type) = switch_to(
                GameModeIcon::of(to),
                w.player.game_type(),
                w.player.permission_level,
            )
        {
            self.connection.send(play::change_game_mode(game_type));
        }
        for key in feedback {
            self.hud_text
                .client_message(self.hud.ticks(), debug_line(key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_debug_line_is_the_bold_yellow_prefix_then_the_message() {
        let Tag::Compound(line) = debug_line("debug.chunk_boundaries.on") else {
            panic!("a compound");
        };
        let Some(Tag::List(extra)) = line.get("extra") else {
            panic!("its parts");
        };
        assert_eq!(extra.len(), 3);
        let Tag::Compound(prefix) = &extra[0] else {
            panic!("the prefix");
        };
        assert_eq!(
            prefix.get("translate"),
            Some(&Tag::String("debug.prefix".into()))
        );
        assert_eq!(prefix.get("color"), Some(&Tag::String("yellow".into())));
        assert_eq!(prefix.get("bold"), Some(&Tag::Byte(1)));
        assert_eq!(extra[1], Tag::String(" ".into()));
        let Tag::Compound(said) = &extra[2] else {
            panic!("the message");
        };
        assert_eq!(
            said.get("translate"),
            Some(&Tag::String("debug.chunk_boundaries.on".into()))
        );
    }
}
