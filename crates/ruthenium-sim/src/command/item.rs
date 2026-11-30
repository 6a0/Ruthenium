//! `ItemParser` (an item's id with components in brackets) and the item predicate's
//! first part (`ComponentPredicateParser`'s grammar): read as vanilla reads them, and
//! what may come next where the reading stopped.
//!
//! The components' values are read by their brackets and quotes, not decoded. Of the
//! predicate's grammar, the type (an id, `#` and a tag, or `*`) and the brackets
//! around its tests are read, the tests by their brackets and quotes; it suggests
//! ids, tags and `*` for the type and the component names inside the brackets.

use ruthenium_data::v26_3::registries::Item;

use super::arguments::skip_snbt;
use super::error::CommandError;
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
            skip_snbt(r, false)?;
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

/// The predicate's type: an item, `#` and an item tag, or `*`.
fn predicate_type(r: &mut Reader<'_>, src: &Source) -> Result<(), CommandError> {
    if r.at('*') {
        r.skip();
        return Ok(());
    }
    if r.at('#') {
        r.skip();
        let id = r.read_identifier()?;
        if src.tag_members("minecraft:item", &id).is_none() {
            return Err(r.error(UNKNOWN_TAG, &[&id]));
        }
        return Ok(());
    }
    let id = r.read_identifier()?;
    if Item::from_name(&id).is_none() {
        return Err(r.error(UNKNOWN_ITEM, &[&id]));
    }
    Ok(())
}

/// `ItemPredicateArgument.parse`: the type, then its tests in brackets.
pub fn parse_predicate(r: &mut Reader<'_>, src: &Source) -> Result<(), CommandError> {
    let start = r.cursor;
    let result = (|| {
        predicate_type(r, src)?;
        if r.at('[') {
            let mut depth = 0u32;
            while r.can_read() {
                let c = r.peek();
                match c {
                    '"' | '\'' => {
                        r.skip();
                        r.read_until(c)?;
                        continue;
                    }
                    '[' | '{' => depth += 1,
                    ']' | '}' => {
                        depth -= 1;
                        if depth == 0 {
                            r.skip();
                            return Ok(());
                        }
                    }
                    _ => {}
                }
                r.skip();
            }
            return Err(r.error("parsing.expected", &["]"]));
        }
        Ok(())
    })();
    result.inspect_err(|_| r.cursor = start)
}

/// The predicate's suggestions: the type's (items, tags, `*`), then `[`, then inside
/// the brackets the component names after `[`, `,`, `|` or `!`.
pub fn suggest_predicate(b: Builder, src: &Source) -> Suggestions {
    let input = b.input().to_vec();
    let rest: String = input[b.start()..].iter().collect();
    if let Some(open) = rest.find('[') {
        let inside = &rest[open + 1..];
        let last = inside.rfind([',', '|', '!', '[']).map_or(0, |i| i + 1);
        if inside[last..].contains(['=', '~', '{', '"', '\'']) {
            return Suggestions::default();
        }
        let at = b.start() + rest[..open + 1].chars().count() + inside[..last].chars().count();
        let mut sub = b.offset(at);
        components(&mut sub, "");
        return sub.build();
    }
    let mut b = b;
    let mut r = Reader::new(&input, b.start());
    if predicate_type(&mut r, src).is_ok()
        && !r.can_read()
        && !rest.is_empty()
        && !rest.starts_with('*')
    {
        let mut after = b.offset(r.cursor);
        after.suggest("[");
        let mut whole = b.restart();
        suggestion::suggest_resource(Item::NAMES.iter().copied(), &mut whole);
        whole.add(after);
        return whole.build();
    }
    let tags = src.tag_names("minecraft:item");
    suggestion::suggest_resource_prefixed(tags.iter().copied(), &mut b, "#");
    suggestion::suggest_resource(Item::NAMES.iter().copied(), &mut b);
    if rest.is_empty() {
        b.suggest("*");
    }
    b.build()
}
