//! Brigadier's suggestions (`Suggestion`, `IntegerSuggestion`, `Suggestions`,
//! `SuggestionsBuilder`) and `SharedSuggestionProvider`'s ways of filling them.
//!
//! Places are in characters of the command (Java counts UTF-16 units; they are the
//! same unless the command holds characters past the first plane).

use std::cmp::Ordering;

use ruthenium_protocol::nbt::Tag;

/// `Suggestion` (or an `IntegerSuggestion`, with its value).
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub tooltip: Option<Tag>,
    /// `IntegerSuggestion.value`.
    pub int: Option<i32>,
}

impl Suggestion {
    /// `apply`: the input with the range replaced by the text.
    pub fn apply(&self, input: &str) -> String {
        let chars: Vec<char> = input.chars().collect();
        if self.start == 0 && self.end == chars.len() {
            return self.text.clone();
        }
        let mut out: String = chars[..self.start.min(chars.len())].iter().collect();
        out.push_str(&self.text);
        if self.end < chars.len() {
            out.extend(&chars[self.end..]);
        }
        out
    }

    /// `expand`: the same suggestion over a wider range, the command's characters in
    /// the gaps (no longer an integer one, unless the range is the same).
    fn expand(&self, command: &[char], start: usize, end: usize) -> Suggestion {
        if (start, end) == (self.start, self.end) {
            return self.clone();
        }
        let mut text = String::new();
        if start < self.start {
            text.extend(&command[start..self.start]);
        }
        text.push_str(&self.text);
        if end > self.end {
            text.extend(&command[self.end..end]);
        }
        Suggestion {
            start,
            end,
            text,
            tooltip: self.tooltip.clone(),
            int: None,
        }
    }

    /// `compareToIgnoreCase` (an integer suggestion compares by value with another,
    /// else by its text, minding case).
    fn compare_ignore_case(&self, b: &Suggestion) -> Ordering {
        match (self.int, b.int) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => java_compare(&self.text, &b.text),
            _ => java_compare_ignore_case(&self.text, &b.text),
        }
    }
}

/// `String.compareTo`, by UTF-16 units.
fn java_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `Character.toUpperCase` / `toLowerCase` of one character (one that would become
/// several stays as it is).
fn upper(c: char) -> char {
    let mut u = c.to_uppercase();
    match (u.next(), u.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

pub(super) fn lower(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// `toLowerCase(Locale.ROOT)`, a character for a character.
pub fn lowercase(s: &str) -> String {
    s.chars().map(lower).collect()
}

/// `String.compareToIgnoreCase`.
fn java_compare_ignore_case(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars(), b.chars());
    loop {
        match (x.next(), y.next()) {
            (Some(p), Some(q)) => {
                if p != q && !(p.is_ascii() && q.is_ascii() && p.eq_ignore_ascii_case(&q)) {
                    let (p, q) = (upper(p), upper(q));
                    if p != q {
                        let (p, q) = (lower(p), lower(q));
                        if p != q {
                            return p.cmp(&q);
                        }
                    }
                }
            }
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

/// `Suggestions`: a range of the command and what may go there.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Suggestions {
    pub start: usize,
    pub end: usize,
    pub list: Vec<Suggestion>,
}

impl Suggestions {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// `Suggestions.create`: over the range all of them cover, each widened to it, each
    /// once, sorted (`compareToIgnoreCase`, stable).
    pub fn create(command: &[char], suggestions: Vec<Suggestion>) -> Suggestions {
        if suggestions.is_empty() {
            return Suggestions::default();
        }
        let start = suggestions.iter().map(|s| s.start).min().unwrap_or(0);
        let end = suggestions.iter().map(|s| s.end).max().unwrap_or(0);
        let mut list = java_set_order(
            suggestions
                .into_iter()
                .map(|s| s.expand(command, start, end)),
        );
        list.sort_by(Suggestion::compare_ignore_case);
        Suggestions { start, end, list }
    }

    /// `Suggestions.merge`: one as it is, several made into one.
    pub fn merge(command: &[char], mut input: Vec<Suggestions>) -> Suggestions {
        match input.len() {
            0 => Suggestions::default(),
            1 => input.pop().unwrap_or_default(),
            _ => {
                let all = java_set_order(input.into_iter().flat_map(|s| s.list));
                Suggestions::create(command, all)
            }
        }
    }
}

/// `String.hashCode`.
fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)))
}

/// `Suggestion.hashCode` (`Objects.hash(range, text, tooltip)`, and the value for an
/// integer one) of one without a tooltip.
fn java_hash(s: &Suggestion) -> i32 {
    let range = 31i32
        .wrapping_add(s.start as i32)
        .wrapping_mul(31)
        .wrapping_add(s.end as i32);
    let h = 31i32
        .wrapping_add(range)
        .wrapping_mul(31)
        .wrapping_add(java_string_hash(&s.text))
        .wrapping_mul(31);
    match s.int {
        Some(v) => 31i32.wrapping_add(h).wrapping_mul(31).wrapping_add(v),
        None => h,
    }
}

/// The suggestions put in a `HashSet` and read back: each once, in the order of the
/// set's table (`HashMap.hash`'s bucket at the size the table grew to), the order they
/// came within a bucket. Only ties of `compareToIgnoreCase` (`b` and `B`) keep this
/// order through the sort after. With tooltips, whose hashes are not made here, they
/// stay in the order they came.
fn java_set_order(items: impl Iterator<Item = Suggestion>) -> Vec<Suggestion> {
    let mut out = Vec::new();
    dedup_into(&mut out, items);
    if out.iter().any(|s| s.tooltip.is_some()) {
        return out;
    }
    let mut capacity = 16usize;
    while out.len() * 4 > capacity * 3 {
        capacity *= 2;
    }
    let bucket = |s: &Suggestion| {
        let h = java_hash(s) as u32;
        (h ^ (h >> 16)) as usize & (capacity - 1)
    };
    let mut keyed: Vec<(usize, Suggestion)> = out.into_iter().map(|s| (bucket(&s), s)).collect();
    keyed.sort_by_key(|(b, _)| *b);
    keyed.into_iter().map(|(_, s)| s).collect()
}

/// Each suggestion once (the `HashSet` they go through), in the order first seen.
fn dedup_into(out: &mut Vec<Suggestion>, items: impl Iterator<Item = Suggestion>) {
    let mut seen: std::collections::HashMap<(usize, usize, String, Option<i32>), Vec<usize>> =
        std::collections::HashMap::new();
    for s in items {
        let key = (s.start, s.end, s.text.clone(), s.int);
        let same = seen.entry(key).or_default();
        if same.iter().any(|&i| out[i].tooltip == s.tooltip) {
            continue;
        }
        same.push(out.len());
        out.push(s);
    }
}

/// `SuggestionsBuilder`: suggestions for the input from `start` on.
#[derive(Debug, Clone)]
pub struct Builder {
    input: Vec<char>,
    lower: Vec<char>,
    start: usize,
    /// `remaining`, kept.
    rest: String,
    result: Vec<Suggestion>,
}

impl Builder {
    /// For `input` (already cut at the caret), from `start`.
    pub fn new(input: &[char], start: usize) -> Builder {
        let start = start.min(input.len());
        Builder {
            input: input.to_vec(),
            lower: input.iter().map(|&c| lower(c)).collect(),
            start,
            rest: input[start..].iter().collect(),
            result: Vec::new(),
        }
    }

    pub fn input(&self) -> &[char] {
        &self.input
    }

    pub fn start(&self) -> usize {
        self.start
    }

    /// `getRemaining`.
    pub fn remaining(&self) -> String {
        self.rest.clone()
    }

    /// `getRemainingLowerCase`.
    pub fn remaining_lower(&self) -> String {
        self.lower[self.start..].iter().collect()
    }

    /// `suggest(text)`: not the text that is already there.
    pub fn suggest(&mut self, text: &str) {
        self.suggest_with(text, None);
    }

    /// `suggest(text, tooltip)`.
    pub fn suggest_with(&mut self, text: &str, tooltip: Option<Tag>) {
        if text == self.rest {
            return;
        }
        self.result.push(Suggestion {
            start: self.start,
            end: self.input.len(),
            text: text.to_owned(),
            tooltip,
            int: None,
        });
    }

    /// `suggest(int)`: even when it is there already.
    pub fn suggest_int(&mut self, value: i32) {
        self.result.push(Suggestion {
            start: self.start,
            end: self.input.len(),
            text: value.to_string(),
            tooltip: None,
            int: Some(value),
        });
    }

    /// `add`: another builder's suggestions.
    pub fn add(&mut self, other: Builder) {
        self.result.extend(other.result);
    }

    /// `createOffset`: a new builder from `start`.
    pub fn offset(&self, start: usize) -> Builder {
        let start = start.min(self.input.len());
        Builder {
            input: self.input.clone(),
            lower: self.lower.clone(),
            start,
            rest: self.input[start..].iter().collect(),
            result: Vec::new(),
        }
    }

    /// `restart`.
    pub fn restart(&self) -> Builder {
        self.offset(self.start)
    }

    /// `build`.
    pub fn build(self) -> Suggestions {
        Suggestions::create(&self.input, self.result)
    }
}

/// `SharedSuggestionProvider.matchesSubStr`: `input` starts with `pattern`, or does
/// after one of its `.`, `_` or `/`.
pub fn matches_sub_str(pattern: &str, input: &str) -> bool {
    let mut index = 0;
    loop {
        if input[index..].starts_with(pattern) {
            return true;
        }
        match input[index..].find(['.', '_', '/']) {
            Some(i) => index += i + 1,
            None => return false,
        }
    }
}

/// `SharedSuggestionProvider.suggest`: each value the input so far starts, or a part
/// of it after a separator, ignoring case.
pub fn suggest<'a>(values: impl IntoIterator<Item = &'a str>, b: &mut Builder) {
    let prefix = b.remaining_lower();
    for name in values {
        let matched = if name.is_ascii() {
            matches_sub_str(&prefix, &name.to_ascii_lowercase())
        } else {
            matches_sub_str(&prefix, &lowercase(name))
        };
        if matched {
            b.suggest(name);
        }
    }
}

/// `filterResources`: the ids (full, as `namespace:path`) the input matches: the
/// whole id if it names a namespace, else its namespace or path.
pub(super) fn filter_resources<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    contents: &str,
    mut take: impl FnMut(&'a str),
) {
    let namespaced = contents.contains(':');
    for id in ids {
        if namespaced {
            if matches_sub_str(contents, id) {
                take(id);
            }
        } else {
            let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
            if matches_sub_str(contents, namespace) || matches_sub_str(contents, path) {
                take(id);
            }
        }
    }
}

/// `suggestResource(values, builder)`.
pub fn suggest_resource<'a>(ids: impl IntoIterator<Item = &'a str>, b: &mut Builder) {
    let contents = lowercase(&b.remaining());
    filter_resources(ids, &contents, |id| b.suggest(id));
}

/// `suggestResource(values, builder, prefix)`: after a prefix (`#` for tags), which
/// the input may have begun.
pub fn suggest_resource_prefixed<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    b: &mut Builder,
    prefix: &str,
) {
    let contents = lowercase(&b.remaining());
    if contents.is_empty() {
        for id in ids {
            b.suggest(&format!("{prefix}{id}"));
        }
        return;
    }
    let common = contents
        .chars()
        .zip(prefix.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    if common > 0 {
        let stripped = contents[common..].to_owned();
        filter_resources(ids, &stripped, |id| b.suggest(&format!("{prefix}{id}")));
    }
}

/// `suggestResource(values, builder, id, tooltip)`.
pub fn suggest_resource_with<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    b: &mut Builder,
    tooltip: impl Fn(&str) -> Tag,
) {
    let contents = lowercase(&b.remaining());
    let mut found = Vec::new();
    filter_resources(ids, &contents, |id| found.push(id));
    for id in found {
        b.suggest_with(id, Some(tooltip(id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn sub_strings_match_after_separators() {
        assert!(matches_sub_str("st", "stone"));
        assert!(matches_sub_str("br", "stone_bricks"));
        assert!(matches_sub_str("", "x"));
        assert!(matches_sub_str("b", "a.b/c"));
        assert!(!matches_sub_str("one", "stone"));
        assert!(matches_sub_str("c", "a.b/c"));
    }

    #[test]
    fn suggestions_merge_widen_and_sort_as_brigadiers() {
        let input = chars("/tp ab");
        let mut b = Builder::new(&input, 4);
        b.suggest("abc");
        b.suggest("Abd");
        b.suggest("ab"); // what is there already
        let mut other = b.offset(5);
        other.suggest("bx");
        b.add(other);
        let s = b.build();
        assert_eq!((s.start, s.end), (4, 6));
        let texts: Vec<&str> = s.list.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["abc", "Abd", "abx"]);
        // Integers sort by value.
        let mut b = Builder::new(&chars("x "), 2);
        for v in [10, 2, 1] {
            b.suggest_int(v);
        }
        let texts: Vec<String> = b.build().list.into_iter().map(|s| s.text).collect();
        assert_eq!(texts, ["1", "2", "10"]);
    }

    #[test]
    fn ties_keep_the_order_of_javas_hash_set() {
        // `Suggestions.create` over brigadier's `HashSet`, as 26.3's brigadier orders them.
        let order = |spec: &str| {
            let input = chars("abc");
            let mut b = Builder::new(&input, 3);
            for c in spec.chars() {
                b.suggest(&c.to_string());
            }
            b.build()
                .list
                .into_iter()
                .map(|s| s.text)
                .collect::<String>()
        };
        assert_eq!(order("Bb"), "Bb");
        assert_eq!(order("bB"), "Bb");
        let upper_first: String = ('A'..='Z').chain('a'..='z').collect();
        let lower_last: String = upper_first.chars().rev().collect();
        let java = "AabBcCdDEefFgGhHIijJkKlLMmnNoOpPQqrRsStTUuvVwWxXYyzZ";
        assert_eq!(order(&upper_first), java);
        assert_eq!(order(&lower_last), java);
    }

    #[test]
    fn a_suggestion_replaces_its_range() {
        let s = Suggestion {
            start: 4,
            end: 6,
            text: "stone".into(),
            tooltip: None,
            int: None,
        };
        assert_eq!(s.apply("/tp st ~"), "/tp stone ~");
        assert_eq!(s.apply("/tp st"), "/tp stone");
    }

    #[test]
    fn resources_match_by_namespace_or_path() {
        let ids = ["minecraft:stone", "minecraft:oak_log", "mod:stone_x"];
        let found = |input: &str, prefix: &str| {
            let input = chars(input);
            let mut b = Builder::new(&input, 0);
            if prefix.is_empty() {
                suggest_resource(ids, &mut b);
            } else {
                suggest_resource_prefixed(ids, &mut b, prefix);
            }
            b.build()
                .list
                .into_iter()
                .map(|s| s.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(found("st", ""), ["minecraft:stone", "mod:stone_x"]);
        assert_eq!(found("log", ""), ["minecraft:oak_log"]);
        assert_eq!(found("minecraft:o", ""), ["minecraft:oak_log"]);
        assert_eq!(found("mod", ""), ["mod:stone_x"]);
        assert_eq!(found("#st", "#"), ["#minecraft:stone", "#mod:stone_x"]);
        assert!(found("st", "#").is_empty());
        assert_eq!(found("", "#").len(), 3);
    }
}
