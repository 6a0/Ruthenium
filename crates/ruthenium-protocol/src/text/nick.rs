//! Nick Hider's swap: the player's own name shown as another, in text that is already put
//! together (translated, its styles on its characters), so that a name inside a
//! translated message (a join or death message, a chat message's sender) is found as
//! well as one in plain words. Only what is shown changes; nothing here reaches what is
//! sent or what a signature is checked against.

use super::Style;

/// What the player's own name is shown as: every name it has had this session (the one
/// it logged in with, and one the server's player list renamed it to since), the longest
/// first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NickSwap {
    names: Vec<Vec<char>>,
    with: Vec<char>,
}

/// Whether `c` can be part of a name: a profile's name is letters, digits and
/// underscores (`StringUtil.isValidPlayerName`), so a name runs on through these and
/// stops at anything else.
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The same letter, whatever its case: names are one name in any case, as the server
/// takes them (`PlayerList.getPlayerByName` ignores case).
fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

impl NickSwap {
    /// `name` shown as `with`; `None` where there is nothing to swap (no name yet, or
    /// the same words).
    pub fn new(name: &str, with: &str) -> Option<NickSwap> {
        NickSwap::of(&[name], with)
    }

    /// Each of `names` shown as `with` (the empty ones, `with` itself and repeats left
    /// out); `None` where that leaves nothing to swap.
    pub fn of(names: &[&str], with: &str) -> Option<NickSwap> {
        let mut kept: Vec<Vec<char>> = Vec::new();
        for name in names {
            let name: Vec<char> = name.chars().collect();
            if !name.is_empty() && !name.iter().copied().eq(with.chars()) && !kept.contains(&name) {
                kept.push(name);
            }
        }
        // (The longest first: one name may begin another.)
        kept.sort_by_key(|n| std::cmp::Reverse(n.len()));
        (!kept.is_empty()).then(|| NickSwap {
            names: kept,
            with: with.chars().collect(),
        })
    }

    /// Whether this swaps `name` for `with` (without making one to compare).
    pub fn is(&self, name: &str, with: &str) -> bool {
        self.is_of(&[name], with)
    }

    /// Whether this is [`NickSwap::of`] `names` and `with` (without making one).
    pub fn is_of(&self, names: &[&str], with: &str) -> bool {
        let equal = |m: &Vec<char>, n: &str| m.iter().copied().eq(n.chars());
        equal(&self.with, with)
            && (names.iter())
                .filter(|n| !n.is_empty() && **n != with)
                .all(|n| self.names.iter().any(|m| equal(m, n)))
            && (self.names.iter()).all(|m| names.iter().any(|n| equal(m, n)))
    }

    /// Swaps every whole occurrence of a name in `chars` (one that is not part of a
    /// longer word: `Developers` and `xDeveloper` are not the name `Developer`), in any
    /// case. Each character put in takes the style of the name's character in its place,
    /// the last one's past its end, so a name in one colour stays in it and the words
    /// about it keep theirs. Says whether anything was swapped.
    pub fn apply(&self, chars: &mut Vec<(char, Style)>) -> bool {
        let mut out: Option<Vec<(char, Style)>> = None;
        let (mut at, mut copied) = (0, 0);
        while at < chars.len() {
            // (The longest name that is there.)
            let found = self
                .names
                .iter()
                .map(Vec::len)
                .zip(&self.names)
                .find(|&(n, name)| {
                    at + n <= chars.len()
                        && (at == 0 || !name_char(chars[at - 1].0))
                        && chars.get(at + n).is_none_or(|&(c, _)| !name_char(c))
                        && chars[at..at + n]
                            .iter()
                            .zip(name)
                            .all(|(&(c, _), &m)| same(c, m))
                });
            let Some((n, _)) = found else {
                at += 1;
                continue;
            };
            let o = out.get_or_insert_with(|| Vec::with_capacity(chars.len()));
            o.extend_from_slice(&chars[copied..at]);
            let styles = &chars[at..at + n];
            o.extend(
                self.with
                    .iter()
                    .enumerate()
                    .map(|(k, &c)| (c, styles[k.min(n - 1)].1)),
            );
            at += n;
            copied = at;
        }
        let Some(mut o) = out else {
            return false;
        };
        o.extend_from_slice(&chars[copied..]);
        *chars = o;
        true
    }

    /// The same for words without styles.
    pub fn apply_str(&self, text: &str) -> String {
        let mut chars: Vec<(char, Style)> = text.chars().map(|c| (c, Style::default())).collect();
        if !self.apply(&mut chars) {
            return text.to_owned();
        }
        chars.into_iter().map(|(c, _)| c).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::text::StyledText;

    fn chars(text: &StyledText) -> Vec<(char, Style)> {
        text.spans
            .iter()
            .flat_map(|s| s.text.chars().map(|c| (c, s.style)))
            .collect()
    }

    fn plain(chars: &[(char, Style)]) -> String {
        chars.iter().map(|(c, _)| c).collect()
    }

    fn swap() -> NickSwap {
        NickSwap::new("Developer", "You").unwrap()
    }

    #[test]
    fn the_name_is_swapped_as_a_whole_word_in_any_case() {
        let s = swap();
        for (text, shown) in [
            ("Developer joined the game", "You joined the game"),
            ("<Developer> hi", "<You> hi"),
            (
                "hi @developer, and DEVELOPER's dog",
                "hi @You, and You's dog",
            ),
            ("Developer Developer", "You You"),
            ("Developer", "You"),
            ("[Developer]", "[You]"),
            // Part of another word or name: left alone.
            (
                "Developers Developer2 Developer_ xDeveloper _Developer",
                "Developers Developer2 Developer_ xDeveloper _Developer",
            ),
            ("Developé Developer", "Developé You"),
            ("Develope", "Develope"),
            ("", ""),
        ] {
            assert_eq!(s.apply_str(text), shown, "{text:?}");
        }
        // A longer name for a shorter one, and one with the name in it (not swapped
        // again).
        let long = NickSwap::new("Dev", "Developer Dev").unwrap();
        assert_eq!(long.apply_str("Dev, Dev!"), "Developer Dev, Developer Dev!");
        assert!(!s.apply(&mut Vec::new()));
    }

    #[test]
    fn a_name_the_player_was_renamed_to_is_swapped_as_well() {
        let s = NickSwap::of(&["Developer", "", "Dev", "You", "Dev"], "You").unwrap();
        assert_eq!(
            s.apply_str("Dev and Developer, not Devs: dev"),
            "You and You, not Devs: You"
        );
        // (Each is found once, the longer first; what is put in is not looked at again.)
        let s = NickSwap::of(&["Dev", "Developer"], "Dev Developer").unwrap();
        assert_eq!(s.apply_str("Developer Dev"), "Dev Developer Dev Developer");
        assert!(s.is_of(&["Developer", "Dev"], "Dev Developer"));
        assert!(s.is_of(&["Developer", "Dev", "Dev", ""], "Dev Developer"));
        assert!(!s.is_of(&["Developer"], "Dev Developer"));
        assert!(!s.is_of(&["Developer", "Dev", "Kai"], "Dev Developer"));
        assert!(!s.is_of(&["Developer", "Dev"], "Dev"));
        assert_eq!(NickSwap::of(&["You", ""], "You"), None);
    }

    #[test]
    fn there_is_nothing_to_swap_without_a_name_or_with_the_same_one() {
        assert_eq!(NickSwap::new("", "You"), None);
        assert_eq!(NickSwap::new("Developer", "Developer"), None);
        let s = swap();
        assert!(s.is("Developer", "You"));
        assert!(!s.is("Developer", "Yo") && !s.is("developer", "You"));
    }

    #[test]
    fn the_words_about_the_name_keep_their_styles_and_the_name_its_own() {
        let yellow = Style {
            color: Some(0xFF_FF55),
            ..Style::default()
        };
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        // A name of two colours, in a line of a third.
        let mut line: Vec<(char, Style)> = "<".chars().map(|c| (c, bold)).collect();
        line.extend("Deve".chars().map(|c| (c, yellow)));
        line.extend("loper".chars().map(|c| (c, Style::default())));
        line.extend("> hi".chars().map(|c| (c, bold)));
        assert!(swap().apply(&mut line));
        assert_eq!(plain(&line), "<You> hi");
        let styles: Vec<Style> = line.iter().map(|(_, s)| *s).collect();
        assert_eq!(
            styles,
            [bold, yellow, yellow, yellow, bold, bold, bold, bold]
        );
        // A longer one takes the last character's style past the name's end.
        let mut line: Vec<(char, Style)> = "De".chars().map(|c| (c, yellow)).collect();
        line.push(('v', Style::default()));
        line.push(('!', bold));
        NickSwap::new("dev", "Somebody").unwrap().apply(&mut line);
        assert_eq!(plain(&line), "Somebody!");
        assert!(line[..2].iter().all(|(_, s)| *s == yellow));
        assert!(line[2..8].iter().all(|(_, s)| *s == Style::default()) && line[8].1 == bold);
    }

    #[test]
    fn a_name_inside_a_translated_message_is_swapped() {
        let lang: HashMap<String, String> = [
            ("chat.type.text", "<%s> %s"),
            ("multiplayer.player.joined", "%s joined the game"),
            ("death.attack.player", "%1$s was slain by %2$s"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let s = swap();
        for (json, shown) in [
            (
                serde_json::json!({"translate": "chat.type.text", "with": [{"text": "Developer", "color": "gold"}, "hello developer"]}),
                "<You> hello You",
            ),
            (
                serde_json::json!({"translate": "multiplayer.player.joined", "color": "yellow", "with": ["Developer"]}),
                "You joined the game",
            ),
            (
                serde_json::json!({"translate": "death.attack.player", "with": ["Zed", {"text": "", "extra": ["Devel", {"text": "oper", "bold": true}]}]}),
                "Zed was slain by You",
            ),
        ] {
            let text = StyledText::from_json_in(&json, &lang);
            let mut line = chars(&text);
            let before = line.clone();
            assert!(s.apply(&mut line), "{json}");
            assert_eq!(plain(&line), shown);
            // What is before the name keeps its style.
            assert_eq!(line[0].1, before[0].1);
        }
        // A name of two styles: "You" is three characters into its first part.
        let death = StyledText::from_json_in(
            &serde_json::json!({"translate": "death.attack.player", "with": ["Zed", {"text": "", "extra": ["Devel", {"text": "oper", "bold": true}]}]}),
            &lang,
        );
        let mut line = chars(&death);
        s.apply(&mut line);
        assert!(line[line.len() - 3..].iter().all(|(_, s)| !s.bold));
        // The joined message's name is yellow as the message is.
        let joined = StyledText::from_json_in(
            &serde_json::json!({"translate": "multiplayer.player.joined", "color": "yellow", "with": ["Developer"]}),
            &lang,
        );
        let mut line = chars(&joined);
        s.apply(&mut line);
        assert_eq!(line[0].1.color, Some(0xFF_FF55));
    }
}
