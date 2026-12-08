//! Commands on the client: the server's command graph parsed as brigadier parses it
//! (`CommandDispatcher`, every argument type of 26.3), which arguments a chat session
//! signs (`SignableCommand`), and what the chat screen suggests as a command is typed
//! (`CommandSuggestions`, [`suggest`]).

mod arguments;
mod block;
pub mod dispatcher;
pub mod error;
mod item;
mod packrat;
pub mod reader;
mod selector;
mod snbt;
pub mod source;
pub mod suggest;
pub mod suggestion;
mod tables;

#[cfg(test)]
mod golden_tests;

pub use arguments::Listed;
pub(crate) use arguments::fixed2;
pub use dispatcher::{Completion, Dispatcher, ParseResults};
pub use error::CommandError;
pub use source::{Source, Target};
pub use suggestion::{Suggestion, Suggestions};

use ruthenium_protocol::commands::CommandTree;

/// The arguments of `command` (without its slash) to sign, in order: their names and
/// what they say (`SignableCommand.of`: the message arguments on the way the parse
/// took, up to a context that went back to the root, as `execute ... run` does).
/// Selectors in messages are read when `permission_level` is 2 or more.
pub fn signable_arguments(
    tree: &CommandTree,
    command: &str,
    permission_level: i32,
) -> Vec<(String, String)> {
    let source = Source {
        selectors: permission_level >= 2,
        ..Source::default()
    };
    let parse = Dispatcher::new(tree, &source).parse(command, 0);
    parse
        .visit_arguments(tree, true)
        .into_iter()
        .filter(|a| a.message)
        .map(|a| (a.name.clone(), parse.input[a.start..a.end].iter().collect()))
        .collect()
}

/// `ClientPacketListener.verifyCommand`: what running a command from a dialog or a
/// click (`sendUnattendedCommand`) needs first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandCheck {
    /// It is sent as it is.
    NoIssues,
    /// It does not parse as a whole command (`isValidCommand`).
    ParseErrors,
    /// It has arguments a chat session would sign.
    SignatureRequired,
    /// It parses only with the player's permissions (restricted nodes, selectors).
    PermissionsRequired,
}

/// Checks `command` (no slash) against the server's graph: parsed with the player's
/// permissions and restricted commands allowed, then with none.
pub fn check_unattended(tree: &CommandTree, command: &str, permission_level: i32) -> CommandCheck {
    let valid = |selectors: bool, deny_restricted: bool| {
        let source = Source {
            selectors,
            deny_restricted,
            ..Source::default()
        };
        let parse = Dispatcher::new(tree, &source).parse(command, 0);
        // `isValidCommand`: all of it read, no errors, and its last node runs.
        !parse.unread() && parse.errors.is_empty() && parse.context.last_child().executable
    };
    if !valid(permission_level >= 2, false) {
        return CommandCheck::ParseErrors;
    }
    if !signable_arguments(tree, command, permission_level).is_empty() {
        return CommandCheck::SignatureRequired;
    }
    if !valid(false, true) {
        return CommandCheck::PermissionsRequired;
    }
    CommandCheck::NoIssues
}
