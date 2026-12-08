//! `ItemParser` (an item's id with components in brackets) and the item predicate
//! (`ItemPredicateArgument` on `ComponentPredicateParser`'s grammar): read as vanilla
//! reads them, and what may come next where the reading stopped.
//!
//! The components' values are read as SNBT ([`super::snbt`]) but not decoded: a
//! value that reads is taken as the component's (vanilla's codec may still refuse
//! it, which the server reports, and a predicate then suggests nothing after it).

use ruthenium_data::v26_3::registries::{DataComponentType, Item};

use super::arguments::read_snbt;
use super::error::CommandError;
use super::packrat::{Grammar, Lookups, Rule, Term, Val};
use super::reader::Reader;
use super::source::Source;
use super::suggestion::{self, Builder, Suggestions};
use super::tables::COMPONENTS;

const UNKNOWN_ITEM: &str = "argument.item.id.invalid";
const UNKNOWN_COMPONENT: &str = "arguments.item.component.unknown";
const EXPECTED_COMPONENT: &str = "arguments.item.component.expected";
const REPEATED_COMPONENT: &str = "arguments.item.component.repeated";
const UNKNOWN_TAG: &str = "arguments.item.tag.unknown";

/// What the parser suggests where it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Nothing,
    Item,
    StartComponents,
    ComponentAssignmentOrRemoval,
    Component,
    Assignment,
    MoreOrEnd,
}

/// `ItemParser.State.parse`.
fn read(r: &mut Reader<'_>, next: &mut Next) -> Result<(), CommandError> {
    *next = Next::Item;
    let start = r.cursor;
    let id = r.read_identifier()?;
    if Item::from_name(&id).is_none() {
        r.cursor = start;
        return Err(r.error(UNKNOWN_ITEM, &[&id]));
    }
    *next = Next::StartComponents;
    if r.at('[') {
        *next = Next::Nothing;
        read_components(r, next)?;
    }
    Ok(())
}

fn read_components(r: &mut Reader<'_>, next: &mut Next) -> Result<(), CommandError> {
    r.expect('[')?;
    *next = Next::ComponentAssignmentOrRemoval;
    let mut visited: Vec<String> = Vec::new();
    while r.can_read() && r.peek() != ']' {
        r.skip_whitespace();
        if r.at('!') {
            r.skip();
            *next = Next::Component;
            let c = component_type(r)?;
            if visited.contains(&c) {
                return Err(CommandError::bare(REPEATED_COMPONENT, &[&c]));
            }
            visited.push(c);
            *next = Next::Nothing;
            r.skip_whitespace();
        } else {
            let c = component_type(r)?;
            if visited.contains(&c) {
                return Err(CommandError::bare(REPEATED_COMPONENT, &[&c]));
            }
            visited.push(c);
            *next = Next::Assignment;
            r.skip_whitespace();
            r.expect('=')?;
            *next = Next::Nothing;
            r.skip_whitespace();
            read_snbt(r)?;
            r.skip_whitespace();
        }
        *next = Next::MoreOrEnd;
        if !r.at(',') {
            break;
        }
        r.skip();
        r.skip_whitespace();
        *next = Next::ComponentAssignmentOrRemoval;
        if !r.can_read() {
            return Err(r.error(EXPECTED_COMPONENT, &[]));
        }
    }
    r.expect(']')?;
    *next = Next::Nothing;
    Ok(())
}

/// `readComponentType`: a component that is not transient.
fn component_type(r: &mut Reader<'_>) -> Result<String, CommandError> {
    if !r.can_read() {
        return Err(r.error(EXPECTED_COMPONENT, &[]));
    }
    let start = r.cursor;
    let id = r.read_identifier()?;
    if COMPONENTS
        .iter()
        .any(|&(c, transient)| c == id && !transient)
    {
        return Ok(id);
    }
    r.cursor = start;
    Err(r.error(UNKNOWN_COMPONENT, &[&id]))
}

/// `ItemArgument.parse`.
pub fn parse(r: &mut Reader<'_>) -> Result<(), CommandError> {
    let start = r.cursor;
    read(r, &mut Next::Nothing).inspect_err(|_| r.cursor = start)
}

/// `ItemParser.fillSuggestions`.
pub fn suggest(b: Builder) -> Suggestions {
    let input = b.input().to_vec();
    let mut r = Reader::new(&input, b.start());
    let mut next = Next::Nothing;
    let _ = read(&mut r, &mut next);
    let mut b = b.offset(r.cursor);
    let empty = b.remaining().is_empty();
    match next {
        Next::Nothing => {}
        Next::Item => suggestion::suggest_resource(Item::NAMES.iter().copied(), &mut b),
        Next::StartComponents => {
            if empty {
                b.suggest("[");
            }
        }
        Next::MoreOrEnd => {
            if empty {
                b.suggest(",");
                b.suggest("]");
            }
        }
        Next::Assignment => {
            if empty {
                b.suggest("=");
            }
        }
        Next::ComponentAssignmentOrRemoval => {
            b.suggest("!");
            components(&mut b, "=");
        }
        Next::Component => components(&mut b, ""),
    }
    b.build()
}

/// `suggestComponent`: the components (with a codec) the input matches.
fn components(b: &mut Builder, suffix: &str) {
    let contents = suggestion::lowercase(&b.remaining());
    let mut found = Vec::new();
    suggestion::filter_resources(COMPONENTS.iter().map(|&(id, _)| id), &contents, |id| {
        found.push(format!("{id}{suffix}"));
    });
    for n in found {
        b.suggest(&n);
    }
}

/// `ItemPredicateArgument`'s pseudo component and predicate (`COUNT_ID`).
const COUNT: &str = "minecraft:count";

// The lookups of the predicate's grammar (`ComponentPredicateParser`'s rules).
const ELEMENT: u8 = 0;
const TAG: u8 = 1;
const COMPONENT: u8 = 2;
const PREDICATE: u8 = 3;

/// `ItemPredicateArgument.Context`: the items, the item tags, the components and
/// the predicate types the client has.
struct PredicateLookups<'a> {
    src: &'a Source,
}

impl Lookups for PredicateLookups<'_> {
    fn validate(&self, kind: u8, cursor: usize, id: &str) -> Result<Val, CommandError> {
        let found = match kind {
            ELEMENT => Item::from_name(id).is_some(),
            TAG => self.src.tag_members("minecraft:item", id).is_some(),
            // `lookupComponentType`: the pseudo one, or one with a codec.
            COMPONENT => id == COUNT || COMPONENTS.iter().any(|&(c, t)| c == id && !t),
            // `lookupPredicateType`: the pseudo one, a predicate type, or any component
            // (whether the stack has it).
            _ => {
                id == COUNT
                    || predicate_types().contains(&id)
                    || DataComponentType::from_name(id).is_some()
            }
        };
        if found {
            return Ok(Val::Str(id.into()));
        }
        let key = match kind {
            ELEMENT => UNKNOWN_ITEM,
            TAG => UNKNOWN_TAG,
            COMPONENT => UNKNOWN_COMPONENT,
            _ => "arguments.item.predicate.unknown",
        };
        Err(CommandError::at(key, &[id], cursor))
    }

    fn resources(&self, kind: u8) -> Vec<String> {
        let own = |s: &str| s.to_owned();
        match kind {
            ELEMENT => Item::NAMES.iter().copied().map(own).collect(),
            TAG => self
                .src
                .tag_names("minecraft:item")
                .into_iter()
                .map(own)
                .collect(),
            COMPONENT => std::iter::once(COUNT)
                .chain(COMPONENTS.iter().filter(|&&(_, t)| !t).map(|&(c, _)| c))
                .map(own)
                .collect(),
            _ => std::iter::once(COUNT)
                .chain(predicate_types().iter().copied())
                .map(own)
                .collect(),
        }
    }
}

/// The `data_component_predicate_type` registry's elements.
fn predicate_types() -> &'static [&'static str] {
    ruthenium_data::v26_3::registries::registry("minecraft:data_component_predicate_type")
        .map_or(&[], |r| r.entries)
}

/// `ComponentPredicateParser.createGrammar`: a type (an item, `#` and a tag, or `*`),
/// then in brackets tests (a component, with `=` and its value, or a predicate with
/// `~` and its value) or'd by `|`, negated by `!`, and'd by `,`.
fn predicate_grammar() -> Grammar {
    let mut g = Grammar::new();
    let top = g.atom("top");
    let kind = g.atom("type");
    let any_type = g.atom("any_type");
    let element_type = g.atom("element_type");
    let tag_type = g.atom("tag_type");
    let conditions = g.atom("conditions");
    let alternatives = g.atom("alternatives");
    let term = g.atom("term");
    let negation = g.atom("negation");
    let test = g.atom("test");
    let component_type = g.atom("component_type");
    let predicate_type = g.atom("predicate_type");
    let id = g.atom("id");
    let tag = g.atom("tag");
    let unit = |_: &mut super::packrat::State<'_>| Some(Val::Unit);
    g.put(id, Rule::Identifier);
    g.put_complex(
        top,
        Term::alt([
            Term::seq([
                Term::named(kind),
                Term::ch(&['[']),
                Term::Cut,
                Term::opt(Term::named(conditions)),
                Term::ch(&[']']),
            ]),
            Term::named(kind),
        ]),
        unit,
    );
    g.put_complex(
        kind,
        Term::alt([
            Term::named(element_type),
            Term::seq([Term::ch(&['#']), Term::Cut, Term::named(tag_type)]),
            Term::named(any_type),
        ]),
        unit,
    );
    g.put_complex(any_type, Term::ch(&['*']), unit);
    g.put(element_type, Rule::Lookup { id, kind: ELEMENT });
    g.put(tag_type, Rule::Lookup { id, kind: TAG });
    g.put_complex(
        conditions,
        Term::seq([
            Term::named(alternatives),
            Term::opt(Term::seq([Term::ch(&[',']), Term::named(conditions)])),
        ]),
        unit,
    );
    g.put_complex(
        alternatives,
        Term::seq([
            Term::named(term),
            Term::opt(Term::seq([Term::ch(&['|']), Term::named(alternatives)])),
        ]),
        unit,
    );
    g.put_complex(
        term,
        Term::alt([
            Term::named(test),
            Term::seq([Term::ch(&['!']), Term::named(negation)]),
        ]),
        unit,
    );
    g.put_complex(negation, Term::named(test), unit);
    // (`createComponentTest` / `createPredicateTest` decode the value with the
    // component's or predicate's codec; it is taken as decoding here.)
    g.put_complex(
        test,
        Term::alt([
            Term::seq([
                Term::named(component_type),
                Term::ch(&['=']),
                Term::Cut,
                Term::named(tag),
            ]),
            Term::seq([
                Term::named(predicate_type),
                Term::ch(&['~']),
                Term::Cut,
                Term::named(tag),
            ]),
            Term::named(component_type),
        ]),
        unit,
    );
    g.put(
        component_type,
        Rule::Lookup {
            id,
            kind: COMPONENT,
        },
    );
    g.put(
        predicate_type,
        Rule::Lookup {
            id,
            kind: PREDICATE,
        },
    );
    g.put(tag, Rule::TagParse);
    g.top = top;
    g
}

thread_local! {
    static PREDICATE_GRAMMAR: std::rc::Rc<Grammar> = std::rc::Rc::new(predicate_grammar());
}

/// `ItemPredicateArgument.parse` (`Grammar.parseForCommands`).
pub fn parse_predicate(r: &mut Reader<'_>, src: &Source) -> Result<(), CommandError> {
    let grammar = PREDICATE_GRAMMAR.with(std::rc::Rc::clone);
    let start = r.cursor;
    grammar
        .parse_for_commands(r.chars, &mut r.cursor, &PredicateLookups { src })
        .map(drop)
        .inspect_err(|_| r.cursor = start)
}

/// `ItemPredicateArgument.listSuggestions` (`Grammar.parseForSuggestions`).
pub fn suggest_predicate(b: Builder, src: &Source) -> Suggestions {
    let grammar = PREDICATE_GRAMMAR.with(std::rc::Rc::clone);
    grammar.parse_for_suggestions(&b, &PredicateLookups { src })
}
