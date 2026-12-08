//! `BlockStateParser`: a block's id (or, for predicates, `#` and a block tag) with
//! properties in brackets and an SNBT compound, read as vanilla reads them, and what
//! may come next where the reading stopped (`fillSuggestions`).

use ruthenium_data::block::Property;
use ruthenium_data::v26_3::registries::Block;

use super::arguments::read_compound;
use super::error::CommandError;
use super::reader::Reader;
use super::source::Source;
use super::suggestion::{self, Builder, Suggestions};
use super::tables::BLOCK_ENTITY_BLOCKS;

const NO_TAGS_ALLOWED: &str = "argument.block.tag.disallowed";
const UNKNOWN_BLOCK: &str = "argument.block.id.invalid";
const UNKNOWN_PROPERTY: &str = "argument.block.property.unknown";
const DUPLICATE_PROPERTY: &str = "argument.block.property.duplicate";
const INVALID_VALUE: &str = "argument.block.property.invalid";
const EXPECTED_VALUE: &str = "argument.block.property.novalue";
const EXPECTED_END_OF_PROPERTIES: &str = "argument.block.property.unclosed";
const UNKNOWN_TAG: &str = "arguments.block.tag.unknown";

/// What the parser suggests where it stopped.
#[derive(Debug, Clone)]
enum Next {
    Nothing,
    Item,
    BlockIdOrTag,
    Tag,
    OpenPropertiesOrNbt,
    OpenVaguePropertiesOrNbt,
    OpenNbt,
    PropertyNameOrEnd,
    VaguePropertyNameOrEnd,
    PropertyName,
    VaguePropertyName,
    Equals,
    Value(&'static Property),
    VagueValue(String),
    PropertyOrEnd,
}

/// `BlockStateParser`.
struct Parser<'s> {
    source: &'s Source,
    for_testing: bool,
    allow_nbt: bool,
    id: String,
    block: Option<Block>,
    /// The tag's blocks.
    tag: Option<Vec<Block>>,
    properties: Vec<&'static str>,
    vague: Vec<String>,
    next: Next,
}

impl<'s> Parser<'s> {
    fn new(source: &'s Source, for_testing: bool, allow_nbt: bool) -> Parser<'s> {
        Parser {
            source,
            for_testing,
            allow_nbt,
            id: "minecraft:".into(),
            block: None,
            tag: None,
            properties: Vec::new(),
            vague: Vec::new(),
            next: Next::Nothing,
        }
    }

    /// `parse`.
    fn parse(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        self.next = if self.for_testing {
            Next::BlockIdOrTag
        } else {
            Next::Item
        };
        if r.at('#') {
            self.read_tag(r)?;
            self.next = Next::OpenVaguePropertiesOrNbt;
            if r.at('[') {
                self.read_vague_properties(r)?;
                self.next = Next::OpenNbt;
            }
        } else {
            self.read_block(r)?;
            self.next = Next::OpenPropertiesOrNbt;
            if r.at('[') {
                self.read_properties(r)?;
                self.next = Next::OpenNbt;
            }
        }
        if self.allow_nbt && r.at('{') {
            self.next = Next::Nothing;
            read_compound(r)?;
        }
        Ok(())
    }

    fn read_block(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        let start = r.cursor;
        self.id = r.read_identifier()?;
        match Block::from_name(&self.id) {
            Some(b) => self.block = Some(b),
            None => {
                r.cursor = start;
                return Err(r.error(UNKNOWN_BLOCK, &[&self.id.clone()]));
            }
        }
        Ok(())
    }

    fn read_tag(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        if !self.for_testing {
            return Err(r.error(NO_TAGS_ALLOWED, &[]));
        }
        let start = r.cursor;
        r.expect('#')?;
        self.next = Next::Tag;
        let id = r.read_identifier()?;
        match self.source.tag_members("minecraft:block", &id) {
            Some(members) => {
                self.tag = Some(members.iter().filter_map(|&i| Block::from_id(i)).collect());
            }
            None => {
                r.cursor = start;
                return Err(r.error(UNKNOWN_TAG, &[&id]));
            }
        }
        Ok(())
    }

    fn property(&self, name: &str) -> Option<&'static Property> {
        self.block?.info().property(name).map(|(_, p)| p)
    }

    fn read_properties(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        r.skip();
        self.next = Next::PropertyNameOrEnd;
        r.skip_whitespace();
        while r.can_read() && r.peek() != ']' {
            r.skip_whitespace();
            let key_start = r.cursor;
            let key = r.read_string()?;
            let Some(property) = self.property(&key) else {
                r.cursor = key_start;
                return Err(r.error(UNKNOWN_PROPERTY, &[&self.id.clone(), &key]));
            };
            if self.properties.contains(&property.name) {
                r.cursor = key_start;
                return Err(r.error(DUPLICATE_PROPERTY, &[&key, &self.id.clone()]));
            }
            r.skip_whitespace();
            self.next = Next::Equals;
            if !r.at('=') {
                return Err(r.error(EXPECTED_VALUE, &[&key, &self.id.clone()]));
            }
            r.skip();
            r.skip_whitespace();
            self.next = Next::Value(property);
            let start = r.cursor;
            let raw = r.read_string()?;
            if !value_matches(property, &raw) {
                r.cursor = start;
                return Err(r.error(INVALID_VALUE, &[&self.id.clone(), &raw, property.name]));
            }
            self.properties.push(property.name);
            self.next = Next::PropertyOrEnd;
            r.skip_whitespace();
            if r.can_read() {
                if r.peek() != ',' {
                    if r.peek() != ']' {
                        return Err(r.error(EXPECTED_END_OF_PROPERTIES, &[]));
                    }
                    break;
                }
                r.skip();
                self.next = Next::PropertyName;
            }
        }
        if !r.can_read() {
            return Err(r.error(EXPECTED_END_OF_PROPERTIES, &[]));
        }
        r.skip();
        Ok(())
    }

    fn read_vague_properties(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        r.skip();
        self.next = Next::VaguePropertyNameOrEnd;
        let mut value_start = None;
        r.skip_whitespace();
        while r.can_read() && r.peek() != ']' {
            r.skip_whitespace();
            let key_start = r.cursor;
            let key = r.read_string()?;
            if self.vague.contains(&key) {
                r.cursor = key_start;
                return Err(r.error(DUPLICATE_PROPERTY, &[&key, &self.id.clone()]));
            }
            r.skip_whitespace();
            if !r.at('=') {
                r.cursor = key_start;
                return Err(r.error(EXPECTED_VALUE, &[&key, &self.id.clone()]));
            }
            r.skip();
            r.skip_whitespace();
            self.next = Next::VagueValue(key.clone());
            value_start = Some(r.cursor);
            r.read_string()?;
            self.vague.push(key);
            r.skip_whitespace();
            if r.can_read() {
                value_start = None;
                if r.peek() != ',' {
                    if r.peek() != ']' {
                        return Err(r.error(EXPECTED_END_OF_PROPERTIES, &[]));
                    }
                    break;
                }
                r.skip();
                self.next = Next::VaguePropertyName;
            }
        }
        if !r.can_read() {
            if let Some(s) = value_start {
                r.cursor = s;
            }
            return Err(r.error(EXPECTED_END_OF_PROPERTIES, &[]));
        }
        r.skip();
        Ok(())
    }

    fn has_block_entity(&self) -> bool {
        if let Some(b) = self.block {
            return BLOCK_ENTITY_BLOCKS.contains(&b.name());
        }
        self.tag
            .as_ref()
            .is_some_and(|t| t.iter().any(|b| BLOCK_ENTITY_BLOCKS.contains(&b.name())))
    }

    /// The suggestions where it stopped.
    fn suggestions(&self, mut b: Builder) -> Suggestions {
        let empty = b.remaining().is_empty();
        let tags = |b: &mut Builder| {
            let names = self.source.tag_names("minecraft:block");
            suggestion::suggest_resource_prefixed(names.iter().copied(), b, "#");
        };
        match &self.next {
            Next::Nothing => {}
            Next::Item => suggestion::suggest_resource(Block::NAMES.iter().copied(), &mut b),
            Next::BlockIdOrTag => {
                tags(&mut b);
                suggestion::suggest_resource(Block::NAMES.iter().copied(), &mut b);
            }
            Next::Tag => tags(&mut b),
            Next::OpenPropertiesOrNbt => {
                if empty {
                    if self.block.is_some_and(|b| !b.info().properties.is_empty()) {
                        b.suggest("[");
                    }
                    if self.has_block_entity() {
                        b.suggest("{");
                    }
                }
            }
            Next::OpenVaguePropertiesOrNbt => {
                if empty && let Some(tag) = &self.tag {
                    if tag.iter().any(|b| !b.info().properties.is_empty()) {
                        b.suggest("[");
                    }
                    if tag.iter().any(|b| BLOCK_ENTITY_BLOCKS.contains(&b.name())) {
                        b.suggest("{");
                    }
                }
            }
            Next::OpenNbt => {
                if empty && self.has_block_entity() {
                    b.suggest("{");
                }
            }
            Next::PropertyNameOrEnd | Next::PropertyName => {
                if empty && matches!(self.next, Next::PropertyNameOrEnd) {
                    b.suggest("]");
                }
                let prefix = b.remaining_lower();
                if let Some(block) = self.block {
                    for p in block.info().properties {
                        if !self.properties.contains(&p.name) && p.name.starts_with(&prefix) {
                            b.suggest(&format!("{}=", p.name));
                        }
                    }
                }
            }
            Next::VaguePropertyNameOrEnd | Next::VaguePropertyName => {
                if empty && matches!(self.next, Next::VaguePropertyNameOrEnd) {
                    b.suggest("]");
                }
                let prefix = b.remaining_lower();
                for block in self.tag.iter().flatten() {
                    for p in block.info().properties {
                        if !self.vague.iter().any(|v| v == p.name) && p.name.starts_with(&prefix) {
                            b.suggest(&format!("{}=", p.name));
                        }
                    }
                }
            }
            Next::Equals => {
                if empty {
                    b.suggest("=");
                }
            }
            Next::Value(p) => values(&mut b, p),
            Next::VagueValue(key) => {
                let mut more = false;
                for block in self.tag.iter().flatten() {
                    if let Some((_, p)) = block.info().property(key) {
                        values(&mut b, p);
                    }
                    if !more {
                        more = block
                            .info()
                            .properties
                            .iter()
                            .any(|p| !self.vague.iter().any(|v| v == p.name));
                    }
                }
                if more {
                    b.suggest(",");
                }
                b.suggest("]");
            }
            Next::PropertyOrEnd => {
                if empty {
                    b.suggest("]");
                    let all = self.block.map_or(0, |b| b.info().properties.len());
                    if self.properties.len() < all {
                        b.suggest(",");
                    }
                }
            }
        }
        b.build()
    }
}

/// `addSuggestions`: a property's values, integers as integer suggestions.
fn values(b: &mut Builder, p: &Property) {
    for v in p.values {
        match v.parse::<i32>() {
            Ok(i) if v.chars().all(|c| c.is_ascii_digit()) => b.suggest_int(i),
            _ => b.suggest(v),
        }
    }
}

/// `Property.getValue`: an integer property reads the number as `Integer.parseInt`.
fn value_matches(p: &Property, raw: &str) -> bool {
    let numeric = p
        .values
        .iter()
        .all(|v| v.chars().all(|c| c.is_ascii_digit()));
    if numeric && let Ok(n) = raw.strip_prefix('+').unwrap_or(raw).parse::<i32>() {
        return !raw.starts_with("+-") && p.values.iter().any(|v| v.parse::<i32>() == Ok(n));
    }
    p.values.contains(&raw)
}

/// `BlockStateArgument` (`for_testing` off) and `BlockPredicateArgument` (on).
pub fn parse(
    r: &mut Reader<'_>,
    src: &Source,
    for_testing: bool,
    allow_nbt: bool,
) -> Result<(), CommandError> {
    let start = r.cursor;
    Parser::new(src, for_testing, allow_nbt)
        .parse(r)
        .inspect_err(|_| r.cursor = start)
}

/// `BlockStateParser.fillSuggestions`.
pub fn suggest(b: Builder, src: &Source, for_testing: bool) -> Suggestions {
    let input = b.input().to_vec();
    let mut r = Reader::new(&input, b.start());
    let mut parser = Parser::new(src, for_testing, true);
    let _ = parser.parse(&mut r);
    parser.suggestions(b.offset(r.cursor))
}
