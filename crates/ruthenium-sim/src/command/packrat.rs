//! Vanilla's packrat parser (`net.minecraft.util.parsing.packrat`): rules made of
//! terms, each rule's result kept per place in the input (`CachedParseState`), the
//! values of a rule's terms in a stack of frames (`Scope`), and only the errors
//! found furthest in kept (`ErrorCollector.LongestOnly`), which is what the
//! suggestions are made from (`Grammar.parseForSuggestions`).
//!
//! The SNBT grammar (`SnbtGrammar`) and the item predicate's
//! (`ComponentPredicateParser`) are built on it; a rule's result is a [`Val`].

use std::rc::Rc;

use ruthenium_protocol::nbt::Tag;

use super::error::{CommandError, LITERAL_INCORRECT};
use super::reader::java_whitespace;
use super::suggestion::{self, Builder, Suggestions};

/// `Atom`: a name a rule or a value is kept under.
pub(super) type Atom = u16;

/// What a rule gives (`T` in vanilla's generic rules).
#[derive(Debug, Clone)]
pub(super) enum Val {
    Unit,
    Str(Rc<str>),
    Tag(Rc<Tag>),
    Int(i64),
    /// A list of values (`Term.repeated` and the like).
    List(Rc<Vec<Val>>),
    /// A pair (an SNBT compound's entry, a signed exponent, an integer literal's
    /// parts), by the grammar's own meaning.
    Pair(Rc<(Val, Val)>),
}

impl Val {
    pub fn str(&self) -> &str {
        match self {
            Val::Str(s) => s,
            _ => "",
        }
    }

    pub fn tag(&self) -> Option<&Tag> {
        match self {
            Val::Tag(t) => Some(t),
            _ => None,
        }
    }

    pub fn int(&self) -> i64 {
        match self {
            Val::Int(i) => *i,
            _ => 0,
        }
    }

    pub fn list(&self) -> &[Val] {
        match self {
            Val::List(l) => l,
            _ => &[],
        }
    }
}

/// Why a parse failed where it did: a `DelayedException` (made with the place the
/// errors were found at), or an exception made already.
#[derive(Debug, Clone)]
pub(super) enum Reason {
    Delayed(&'static str, Vec<String>),
    Error(CommandError),
}

impl Reason {
    pub fn delayed(key: &'static str) -> Reason {
        Reason::Delayed(key, Vec::new())
    }
}

/// `SuggestionSupplier`: what may go where a parse failed.
#[derive(Debug, Clone)]
pub(super) enum Supply {
    Empty,
    /// A terminal's characters.
    Chars(&'static [char]),
    /// Fixed values (`SnbtOperations.BUILTIN_IDS`).
    Values(&'static [&'static str]),
    /// `ResourceSuggestion`: a lookup's ids, by the lookup's kind.
    Resources(u8),
}

/// What the grammar asks of the place it is used in: the ids its lookups know
/// (`ResourceLookupRule`), the checks of a value they found, and its rules' actions
/// that need the outside (`ComponentPredicateParser.Context`).
pub(super) trait Lookups {
    /// `validateElement`: the value for the id, or the exception (made at `cursor`).
    fn validate(&self, kind: u8, cursor: usize, id: &str) -> Result<Val, CommandError>;
    /// `possibleResources`.
    fn resources(&self, kind: u8) -> Vec<String>;
}

/// No lookups.
pub(super) struct NoLookups;

impl Lookups for NoLookups {
    fn validate(&self, _: u8, cursor: usize, _: &str) -> Result<Val, CommandError> {
        Err(CommandError::at("argument.id.invalid", &[], cursor))
    }
    fn resources(&self, _: u8) -> Vec<String> {
        Vec::new()
    }
}

/// `Rule.RuleAction`: the rule's value from its scope, or `None` (an error stored).
pub(super) type Action = Rc<dyn Fn(&mut State<'_>) -> Option<Val>>;

/// Which characters a terminal accepts.
#[derive(Clone, Copy)]
pub(super) enum Accept {
    /// Those it lists.
    Listed,
    /// Those the function accepts (`NUMBER_LOOKEAHEAD`).
    By(fn(char) -> bool),
}

/// `Term`.
#[derive(Clone)]
pub(super) enum Term {
    Seq(Vec<Term>),
    Alt(Vec<Term>),
    Opt(Box<Term>),
    /// `Term.repeated`.
    Repeated {
        rule: Atom,
        list: Atom,
        min: usize,
    },
    /// `Term.repeatedWithTrailingSeparator` / `WithoutTrailingSeparator`.
    RepeatedSep {
        rule: Atom,
        list: Atom,
        sep: Box<Term>,
        min: usize,
        trailing: bool,
    },
    /// `positiveLookahead` / `negativeLookahead`.
    Look(Box<Term>, bool),
    Marker(Atom, Val),
    Cut,
    Fail(Reason),
    /// A rule, its value kept under `store` (`named`, `namedWithAlias`).
    Ref {
        rule: Atom,
        store: Atom,
    },
    /// `StringReaderTerms.character` / `characters` (`TerminalCharacters`).
    Chars(&'static [char], Accept),
}

impl Term {
    pub fn seq(t: impl IntoIterator<Item = Term>) -> Term {
        Term::Seq(t.into_iter().collect())
    }
    pub fn alt(t: impl IntoIterator<Item = Term>) -> Term {
        Term::Alt(t.into_iter().collect())
    }
    pub fn opt(t: Term) -> Term {
        Term::Opt(Box::new(t))
    }
    pub fn ch(c: &'static [char]) -> Term {
        Term::Chars(c, Accept::Listed)
    }
    pub fn named(rule: Atom) -> Term {
        Term::Ref { rule, store: rule }
    }
    pub fn alias(rule: Atom, store: Atom) -> Term {
        Term::Ref { rule, store }
    }
    pub fn ahead(t: Term) -> Term {
        Term::Look(Box::new(t), true)
    }
}

/// A rule (`Rule`): terms and an action, or one of the readers of the command's own
/// kinds (`net.minecraft.util.parsing.packrat.commands`).
pub(super) enum Rule {
    /// `Rule.WrappedTerm`.
    Wrapped(Term, Action),
    /// `NumberRunParseRule`: a run of the characters, not starting or ending with `_`.
    NumberRun {
        accept: fn(char) -> bool,
        no_value: &'static str,
        underscore: &'static str,
    },
    /// `GreedyPredicateParseRule` (and `GreedyPatternParseRule` of one class of
    /// characters): `min` to `max` of the characters.
    Greedy {
        min: usize,
        max: usize,
        accept: fn(char) -> bool,
        error: Reason,
    },
    /// `UnquotedStringParseRule`.
    Unquoted { min: usize, error: &'static str },
    /// `IdentifierParseRule`.
    Identifier,
    /// `ResourceLookupRule`: an id (by the rule `id`) the lookup `kind` checks.
    Lookup { id: Atom, kind: u8 },
    /// `TagParseRule`: an SNBT value, read by a parser of its own.
    TagParse,
}

/// `Dictionary` and the top rule (`Grammar`).
pub(super) struct Grammar {
    names: Vec<&'static str>,
    rules: Vec<Option<Rc<Rule>>>,
    pub top: Atom,
}

impl Grammar {
    pub fn new() -> Grammar {
        Grammar {
            names: Vec::new(),
            rules: Vec::new(),
            top: 0,
        }
    }

    /// `Atom.of`.
    pub fn atom(&mut self, name: &'static str) -> Atom {
        self.names.push(name);
        self.rules.push(None);
        (self.names.len() - 1) as Atom
    }

    /// `Dictionary.put`.
    pub fn put(&mut self, atom: Atom, rule: Rule) {
        self.put_shared(atom, Rc::new(rule));
    }

    /// `Dictionary.put` of a rule another name has (`ResourceOrIdArgument`'s value).
    pub fn put_shared(&mut self, atom: Atom, rule: Rc<Rule>) {
        let slot = &mut self.rules[usize::from(atom)];
        assert!(
            slot.is_none(),
            "Trying to override rule: {}",
            self.names[usize::from(atom)]
        );
        *slot = Some(rule);
    }

    /// The rule a name has.
    pub fn rule(&self, atom: Atom) -> Rc<Rule> {
        self.rules[usize::from(atom)]
            .clone()
            .unwrap_or_else(|| panic!("Unbound rule <{}>", self.names[usize::from(atom)]))
    }

    /// A rule with terms and an action (`Dictionary.putComplex`).
    pub fn put_complex(
        &mut self,
        atom: Atom,
        term: Term,
        action: impl Fn(&mut State<'_>) -> Option<Val> + 'static,
    ) {
        self.put(atom, Rule::Wrapped(term, Rc::new(action)));
    }

    /// `Grammar.parseForCommands`: the value, or the first exception of the errors
    /// found furthest; the reader is left where the parse ended.
    pub fn parse_for_commands(
        &self,
        input: &[char],
        cursor: &mut usize,
        lookups: &dyn Lookups,
    ) -> Result<Val, CommandError> {
        let mut state = State::new(self, lookups, input, *cursor);
        let result = state.parse_top();
        *cursor = state.cursor;
        if let Some(v) = result {
            return Ok(v);
        }
        let at = state.errors.cursor().max(0) as usize;
        // The first entry's exception (they are all `CommandSyntaxException`s here).
        // (With none, vanilla throws an `IllegalStateException`, which no grammar
        // reaches.)
        Err(match state.errors.entries.into_iter().next() {
            Some((_, Reason::Delayed(key, args))) => CommandError {
                key,
                args,
                cursor: Some(at),
            },
            Some((_, Reason::Error(e))) => e,
            None => CommandError::at("argument.nbt.expected.value", &[], at),
        })
    }

    /// `Grammar.parseForSuggestions`: what the errors found furthest say may go there.
    pub fn parse_for_suggestions(&self, b: &Builder, lookups: &dyn Lookups) -> Suggestions {
        let input = b.input().to_vec();
        let mut state = State::new(self, lookups, &input, b.start());
        state.parse_top();
        if state.errors.entries.is_empty() {
            return Suggestions::default();
        }
        let mut out = b.offset(state.errors.cursor().max(0) as usize);
        for (supply, _) in &state.errors.entries {
            match supply {
                Supply::Empty => {}
                Supply::Chars(cs) => {
                    let values: Vec<String> = cs.iter().map(|c| c.to_string()).collect();
                    suggestion::suggest(values.iter().map(String::as_str), &mut out);
                }
                Supply::Values(v) => suggestion::suggest(v.iter().copied(), &mut out),
                Supply::Resources(kind) => {
                    let ids = lookups.resources(*kind);
                    suggestion::suggest_resource(ids.iter().map(String::as_str), &mut out);
                }
            }
        }
        out.build()
    }
}

/// `ErrorCollector.LongestOnly`.
#[derive(Default)]
pub(super) struct Collector {
    entries: Vec<(Supply, Reason)>,
    last: Option<usize>,
}

impl Collector {
    fn discard_shorter(&mut self, cursor: usize) {
        if self.last.is_none_or(|l| cursor > l) {
            self.last = Some(cursor);
            self.entries.clear();
        }
    }

    pub fn store(&mut self, cursor: usize, supply: Supply, reason: Reason) {
        self.discard_shorter(cursor);
        if self.last == Some(cursor) {
            self.entries.push((supply, reason));
        }
    }

    fn finish(&mut self, cursor: usize) {
        self.discard_shorter(cursor);
    }

    /// `cursor`: where the errors kept were found (-1 for none).
    pub fn cursor(&self) -> i64 {
        self.last.map_or(-1, |l| l as i64)
    }
}

/// A slot of the scope's stack.
#[derive(Clone)]
enum Slot {
    /// A frame's start, with the start of the frame below.
    Frame(usize),
    Entry(Atom, Option<Val>),
}

/// `Scope`: the values of the rules being parsed, a frame for each.
pub(super) struct Scope {
    stack: Vec<Slot>,
    marker: usize,
}

impl Scope {
    fn new() -> Scope {
        Scope {
            stack: vec![Slot::Frame(0)],
            marker: 0,
        }
    }

    fn top(&self) -> usize {
        self.stack.len() - 1
    }

    fn value_index(&self, atoms: &[Atom]) -> Option<usize> {
        (self.marker + 1..self.stack.len())
            .rev()
            .find(|&i| matches!(&self.stack[i], Slot::Entry(a, _) if atoms.contains(a)))
    }

    fn push_frame(&mut self) {
        self.stack.push(Slot::Frame(self.marker));
        self.marker = self.top();
    }

    fn pop_frame(&mut self) {
        let Slot::Frame(previous) = self.stack[self.marker] else {
            unreachable!()
        };
        self.stack.truncate(self.marker);
        self.marker = previous;
    }

    /// `splitFrame`: a new frame with the current one's names, no values.
    fn split_frame(&mut self) {
        let from = self.marker + 1;
        let to = self.stack.len();
        self.push_frame();
        for i in from..to {
            if let Slot::Entry(a, _) = self.stack[i] {
                self.stack.push(Slot::Entry(a, None));
            }
        }
    }

    fn clear_frame_values(&mut self) {
        for slot in &mut self.stack[self.marker + 1..] {
            if let Slot::Entry(_, v) = slot {
                *v = None;
            }
        }
    }

    /// `mergeFrame`: the top frame's values over the one below, place by place.
    fn merge_frame(&mut self) {
        let Slot::Frame(previous) = self.stack[self.marker] else {
            unreachable!()
        };
        let (mut prev, mut cur) = (previous, self.marker);
        let top = self.top();
        while cur < top {
            prev += 1;
            cur += 1;
            let Slot::Entry(key, value) = self.stack[cur].clone() else {
                unreachable!()
            };
            match &mut self.stack[prev] {
                Slot::Entry(old, old_value) if *old == key => {
                    if value.is_some() {
                        *old_value = value;
                    }
                }
                slot => *slot = Slot::Entry(key, value),
            }
        }
        self.stack.truncate(prev + 1);
        self.marker = previous;
    }

    /// `put`.
    pub fn put(&mut self, atom: Atom, value: Option<Val>) {
        match self.value_index(&[atom]) {
            Some(i) => self.stack[i] = Slot::Entry(atom, value),
            None => self.stack.push(Slot::Entry(atom, value)),
        }
    }

    /// `get`.
    pub fn get(&self, atom: Atom) -> Option<&Val> {
        self.get_any(&[atom])
    }

    /// `getAny`: the value of the name found first, from the top.
    pub fn get_any(&self, atoms: &[Atom]) -> Option<&Val> {
        match self.value_index(atoms).map(|i| &self.stack[i]) {
            Some(Slot::Entry(_, v)) => v.as_ref(),
            _ => None,
        }
    }

    /// `getOrThrow` (a value the terms made sure of).
    pub fn must(&self, atom: Atom) -> Val {
        self.get(atom).cloned().unwrap_or(Val::Unit)
    }

    fn single_frame(&self) -> bool {
        self.marker == 0
    }
}

/// `CachedParseState.CacheEntry`.
#[derive(Clone)]
enum Cached {
    Negative,
    Hit(Val, usize),
}

/// `StringReaderParserState`: the input, where the parse is, the rules' results by
/// place, the errors and the scope.
pub(super) struct State<'a> {
    grammar: &'a Grammar,
    pub lookups: &'a dyn Lookups,
    pub input: &'a [char],
    pub cursor: usize,
    cache: Vec<Vec<(Atom, Option<Cached>)>>,
    pub errors: Collector,
    pub scope: Scope,
}

impl<'a> State<'a> {
    pub fn new(
        grammar: &'a Grammar,
        lookups: &'a dyn Lookups,
        input: &'a [char],
        cursor: usize,
    ) -> State<'a> {
        State {
            grammar,
            lookups,
            input,
            cursor,
            cache: Vec::new(),
            errors: Collector::default(),
            scope: Scope::new(),
        }
    }

    /// `ParseState.parseTopRule`.
    fn parse_top(&mut self) -> Option<Val> {
        let result = self.parse(self.grammar.top);
        if result.is_some() {
            self.errors.finish(self.cursor);
        }
        assert!(self.scope.single_frame(), "Malformed scope");
        result
    }

    /// `store` (the errors of a silent state go nowhere).
    pub fn store(&mut self, cursor: usize, supply: Supply, reason: Reason) {
        self.errors.store(cursor, supply, reason);
    }

    /// `StringReader.canRead`.
    pub fn can_read(&self) -> bool {
        self.cursor < self.input.len()
    }

    /// `StringReader.skipWhitespace`.
    pub fn skip_whitespace(&mut self) {
        while self.can_read() && java_whitespace(self.input[self.cursor]) {
            self.cursor += 1;
        }
    }

    /// `readUnquotedString`.
    pub fn read_unquoted(&mut self) -> String {
        let start = self.cursor;
        while self.can_read() && super::reader::unquoted_char(self.input[self.cursor]) {
            self.cursor += 1;
        }
        self.input[start..self.cursor].iter().collect()
    }

    /// `CachedParseState.parse`: the rule's result here, from the cache if it was
    /// parsed here before.
    pub fn parse(&mut self, rule: Atom) -> Option<Val> {
        let mark = self.cursor;
        if self.cache.len() <= mark {
            self.cache.resize_with(mark + 1, Vec::new);
        }
        let index = match self.cache[mark].iter().position(|(a, _)| *a == rule) {
            Some(i) => match &self.cache[mark][i].1 {
                Some(Cached::Negative) => return None,
                Some(Cached::Hit(v, after)) => {
                    let v = v.clone();
                    self.cursor = *after;
                    return Some(v);
                }
                None => i,
            },
            None => {
                self.cache[mark].push((rule, None));
                self.cache[mark].len() - 1
            }
        };
        let def = self.grammar.rule(rule);
        let result = self.run(&def);
        self.cache[mark][index].1 = Some(match &result {
            None => Cached::Negative,
            Some(v) => Cached::Hit(v.clone(), self.cursor),
        });
        result
    }

    fn run(&mut self, rule: &Rule) -> Option<Val> {
        match rule {
            Rule::Wrapped(term, action) => {
                self.scope.push_frame();
                let result = if self.term(term, false, &mut false) {
                    action(self)
                } else {
                    None
                };
                self.scope.pop_frame();
                result
            }
            Rule::NumberRun {
                accept,
                no_value,
                underscore,
            } => {
                self.skip_whitespace();
                let start = self.cursor;
                let mut pos = start;
                while pos < self.input.len() && accept(self.input[pos]) {
                    pos += 1;
                }
                if pos == start {
                    self.store(start, Supply::Empty, Reason::delayed(no_value));
                    None
                } else if self.input[start] != '_' && self.input[pos - 1] != '_' {
                    self.cursor = pos;
                    Some(Val::Str(
                        self.input[start..pos].iter().collect::<String>().into(),
                    ))
                } else {
                    self.store(start, Supply::Empty, Reason::delayed(underscore));
                    None
                }
            }
            Rule::Greedy {
                min,
                max,
                accept,
                error,
            } => {
                let start = self.cursor;
                let mut pos = start;
                while pos < self.input.len() && accept(self.input[pos]) && pos - start < *max {
                    pos += 1;
                }
                if pos - start < *min {
                    self.store(start, Supply::Empty, error.clone());
                    None
                } else {
                    self.cursor = pos;
                    Some(Val::Str(
                        self.input[start..pos].iter().collect::<String>().into(),
                    ))
                }
            }
            Rule::Unquoted { min, error } => {
                self.skip_whitespace();
                let start = self.cursor;
                let value = self.read_unquoted();
                if value.chars().count() < *min {
                    self.store(start, Supply::Empty, Reason::delayed(error));
                    None
                } else {
                    Some(Val::Str(value.into()))
                }
            }
            Rule::Identifier => {
                self.skip_whitespace();
                // `Identifier.readNonEmpty`.
                let start = self.cursor;
                while self.can_read() && super::reader::identifier_char(self.input[self.cursor]) {
                    self.cursor += 1;
                }
                let raw: String = self.input[start..self.cursor].iter().collect();
                if raw.is_empty() {
                    return None;
                }
                match super::reader::identifier(&raw) {
                    Some(id) => Some(Val::Str(id.into())),
                    None => {
                        self.cursor = start;
                        None
                    }
                }
            }
            Rule::Lookup { id, kind } => {
                self.skip_whitespace();
                let mark = self.cursor;
                match self.parse(*id) {
                    Some(found) => match self.lookups.validate(*kind, self.cursor, found.str()) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            self.store(mark, Supply::Resources(*kind), Reason::Error(e));
                            None
                        }
                    },
                    None => {
                        self.store(
                            mark,
                            Supply::Resources(*kind),
                            Reason::delayed("argument.id.invalid"),
                        );
                        None
                    }
                }
            }
            Rule::TagParse => {
                self.skip_whitespace();
                let mark = self.cursor;
                let mut cursor = self.cursor;
                match super::snbt::parse_as_argument(self.input, &mut cursor) {
                    Ok(tag) => {
                        self.cursor = cursor;
                        Some(Val::Tag(Rc::new(tag)))
                    }
                    Err(e) => {
                        self.cursor = cursor;
                        self.store(mark, Supply::Empty, Reason::Error(e));
                        None
                    }
                }
            }
        }
    }

    /// `Term.parse`: `silent` for the terms of a lookahead (`ParseState.silent`, whose
    /// rules are parsed by the state itself), `cut` the control of the alternative
    /// the term is in.
    fn term(&mut self, t: &Term, silent: bool, cut: &mut bool) -> bool {
        match t {
            Term::Seq(terms) => {
                let mark = self.cursor;
                for e in terms {
                    if !self.term(e, silent, cut) {
                        self.cursor = mark;
                        return false;
                    }
                }
                true
            }
            Term::Alt(terms) => {
                let mut control = false;
                let mark = self.cursor;
                self.scope.split_frame();
                for e in terms {
                    if self.term(e, silent, &mut control) {
                        self.scope.merge_frame();
                        return true;
                    }
                    self.scope.clear_frame_values();
                    self.cursor = mark;
                    if control {
                        break;
                    }
                }
                self.scope.pop_frame();
                false
            }
            Term::Opt(e) => {
                let mark = self.cursor;
                if !self.term(e, silent, cut) {
                    self.cursor = mark;
                }
                true
            }
            Term::Repeated { rule, list, min } => {
                let mark = self.cursor;
                let mut elements = Vec::new();
                loop {
                    let entry = self.cursor;
                    match self.parse(*rule) {
                        Some(v) => elements.push(v),
                        None => {
                            self.cursor = entry;
                            if elements.len() < *min {
                                self.cursor = mark;
                                return false;
                            }
                            self.scope.put(*list, Some(Val::List(Rc::new(elements))));
                            return true;
                        }
                    }
                }
            }
            Term::RepeatedSep {
                rule,
                list,
                sep,
                min,
                trailing,
            } => {
                let list_mark = self.cursor;
                let mut elements = Vec::new();
                let mut first = true;
                loop {
                    let before = self.cursor;
                    if !first && !self.term(sep, silent, cut) {
                        self.cursor = before;
                        break;
                    }
                    let after = self.cursor;
                    match self.parse(*rule) {
                        Some(v) => elements.push(v),
                        None => {
                            if !first && !trailing {
                                self.cursor = list_mark;
                                return false;
                            }
                            self.cursor = after;
                            break;
                        }
                    }
                    first = false;
                }
                if elements.len() < *min {
                    self.cursor = list_mark;
                    return false;
                }
                self.scope.put(*list, Some(Val::List(Rc::new(elements))));
                true
            }
            Term::Look(e, positive) => {
                let mark = self.cursor;
                let result = self.term(e, true, cut);
                self.cursor = mark;
                *positive == result
            }
            Term::Marker(atom, v) => {
                self.scope.put(*atom, Some(v.clone()));
                true
            }
            Term::Cut => {
                *cut = true;
                true
            }
            Term::Fail(reason) => {
                if !silent {
                    self.store(self.cursor, Supply::Empty, reason.clone());
                }
                false
            }
            Term::Ref { rule, store } => match self.parse(*rule) {
                Some(v) => {
                    self.scope.put(*store, Some(v));
                    true
                }
                None => false,
            },
            Term::Chars(values, accept) => {
                self.skip_whitespace();
                let at = self.cursor;
                if self.can_read() {
                    let c = self.input[self.cursor];
                    self.cursor += 1;
                    let ok = match accept {
                        Accept::Listed => values.contains(&c),
                        Accept::By(f) => f(c),
                    };
                    if ok {
                        return true;
                    }
                }
                if !silent {
                    let joined = values
                        .iter()
                        .map(char::to_string)
                        .collect::<Vec<_>>()
                        .join("|");
                    self.store(
                        at,
                        Supply::Chars(values),
                        Reason::Delayed(LITERAL_INCORRECT, vec![joined]),
                    );
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merged_frame_keeps_the_alternatives_values() {
        let mut s = Scope::new();
        s.push_frame();
        s.put(1, Some(Val::Int(1)));
        s.split_frame();
        s.put(1, Some(Val::Int(2)));
        s.put(2, Some(Val::Int(3)));
        s.merge_frame();
        assert_eq!(s.get(1).map(Val::int), Some(2));
        assert_eq!(s.get(2).map(Val::int), Some(3));
        s.split_frame();
        s.clear_frame_values();
        s.merge_frame();
        assert_eq!(s.get(1).map(Val::int), Some(2));
        s.pop_frame();
        assert!(s.single_frame() && s.get(1).is_none());
    }

    #[test]
    fn a_whole_parse_drops_the_errors_before_its_end() {
        // An optional `x`, then `y`: "y" leaves the `x` it did not find behind.
        let mut g = Grammar::new();
        let top = g.atom("top");
        g.put_complex(
            top,
            Term::seq([Term::opt(Term::ch(&['x'])), Term::ch(&['y'])]),
            |_| Some(Val::Unit),
        );
        g.top = top;
        let input: Vec<char> = "y".chars().collect();
        let mut state = State::new(&g, &NoLookups, &input, 0);
        assert!(state.parse_top().is_some());
        assert!(state.errors.entries.is_empty());
        assert_eq!(state.errors.cursor(), 1);
        // "z": both are kept where the parse stopped, the first to fail first.
        let input: Vec<char> = "z".chars().collect();
        let mut state = State::new(&g, &NoLookups, &input, 0);
        assert!(state.parse_top().is_none());
        let found: Vec<_> = state
            .errors
            .entries
            .iter()
            .map(|(s, _)| format!("{s:?}"))
            .collect();
        assert_eq!(found, ["Chars(['x'])", "Chars(['y'])"]);
    }
}
