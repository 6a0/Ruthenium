//! A `CommandSyntaxException` as the client shows it: its message (a translation
//! key and its arguments, as `BrigadierExceptions` and the argument types word them)
//! and where in the command it happened.

use ruthenium_protocol::nbt::{Compound, Tag};

/// `BuiltInExceptionProvider.literalIncorrect`'s message.
pub const LITERAL_INCORRECT: &str = "argument.literal.incorrect";
/// `dispatcherUnknownCommand`.
pub const UNKNOWN_COMMAND: &str = "command.unknown.command";
/// `dispatcherUnknownArgument`.
pub const UNKNOWN_ARGUMENT: &str = "command.unknown.argument";
/// `dispatcherExpectedArgumentSeparator`.
pub const EXPECTED_SEPARATOR: &str = "command.expected.separator";

/// `CommandSyntaxException`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    /// The message's translation key.
    pub key: &'static str,
    /// Its arguments, as text (`translatableEscape`).
    pub args: Vec<String>,
    /// Where it happened (`createWithContext`), in characters of the input; `None`
    /// for one made without (`create`).
    pub cursor: Option<usize>,
}

/// `CommandSyntaxException.CONTEXT_AMOUNT`.
const CONTEXT: usize = 10;

impl CommandError {
    pub fn at(key: &'static str, args: &[&str], cursor: usize) -> CommandError {
        CommandError {
            key,
            args: args.iter().map(|&a| a.to_owned()).collect(),
            cursor: Some(cursor),
        }
    }

    /// One without a place (`create`).
    pub fn bare(key: &'static str, args: &[&str]) -> CommandError {
        CommandError {
            key,
            args: args.iter().map(|&a| a.to_owned()).collect(),
            cursor: None,
        }
    }

    /// `getRawMessage` as a text component.
    pub fn message(&self) -> Tag {
        translatable(
            self.key,
            self.args.iter().map(|a| Tag::String(a.clone())).collect(),
        )
    }

    /// `getContext`: up to ten characters before the place, `...` before them if
    /// there are more, then `<--[HERE]`.
    pub fn context(&self, input: &[char]) -> Option<String> {
        let cursor = self.cursor?.min(input.len());
        let mut out = String::new();
        if cursor > CONTEXT {
            out.push_str("...");
        }
        out.extend(&input[cursor.saturating_sub(CONTEXT)..cursor]);
        out.push_str("<--[HERE]");
        Some(out)
    }

    /// `CommandSuggestions.getExceptionMessage`: the message, with the place
    /// (`command.context.parse_error`) when it has one. The cursor is counted in
    /// UTF-16 units, as Java counts it.
    pub fn shown(&self, input: &[char]) -> Tag {
        match self.context(input) {
            None => self.message(),
            Some(context) => {
                let cursor = self.cursor.unwrap_or(0).min(input.len());
                let units: usize = input[..cursor].iter().map(|c| c.len_utf16()).sum();
                translatable(
                    "command.context.parse_error",
                    vec![
                        self.message(),
                        Tag::String(units.to_string()),
                        Tag::String(context),
                    ],
                )
            }
        }
    }
}

/// A translatable text component with arguments.
pub fn translatable(key: &str, with: Vec<Tag>) -> Tag {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.to_owned()));
    if !with.is_empty() {
        c.put("with", Tag::List(with));
    }
    Tag::Compound(c)
}

/// A plain text component.
pub fn literal(text: &str) -> Tag {
    Tag::String(text.to_owned())
}
