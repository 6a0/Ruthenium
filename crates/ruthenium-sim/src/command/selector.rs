//! `EntitySelectorParser` with `EntitySelectorOptions`: a player's name, a UUID, or
//! `@` and a selector type with options in brackets, read as vanilla reads them,
//! and what may come next where the reading stopped (`fillSuggestions`).
//!
//! The `nbt` option's compound is read by its brackets and quotes
//! ([`super::arguments::skip_snbt`]), not by the SNBT grammar.

use ruthenium_data::v26_3::registries::EntityType;

use super::arguments::skip_snbt;
use super::error::{CommandError, translatable};
use super::reader::Reader;
use super::source::Source;
use super::suggestion::{self, Builder};

const INVALID_NAME_OR_UUID: &str = "argument.entity.invalid";
const UNKNOWN_SELECTOR_TYPE: &str = "argument.entity.selector.unknown";
const SELECTORS_NOT_ALLOWED: &str = "argument.entity.selector.not_allowed";
pub(super) const MISSING_SELECTOR_TYPE: &str = "argument.entity.selector.missing";
const EXPECTED_END_OF_OPTIONS: &str = "argument.entity.options.unterminated";
const EXPECTED_OPTION_VALUE: &str = "argument.entity.options.valueless";
const UNKNOWN_OPTION: &str = "argument.entity.options.unknown";
const INAPPLICABLE_OPTION: &str = "argument.entity.options.inapplicable";
const RANGE_NEGATIVE: &str = "argument.entity.options.distance.negative";
const LEVEL_NEGATIVE: &str = "argument.entity.options.level.negative";
const LIMIT_TOO_SMALL: &str = "argument.entity.options.limit.toosmall";
const SORT_UNKNOWN: &str = "argument.entity.options.sort.irreversible";
const GAME_MODE_INVALID: &str = "argument.entity.options.mode.invalid";
const ENTITY_TYPE_INVALID: &str = "argument.entity.options.type.invalid";

/// The options, as `EntitySelectorOptions.bootStrap` registers them.
const OPTIONS: [&str; 21] = [
    "name",
    "distance",
    "level",
    "x",
    "y",
    "z",
    "dx",
    "dy",
    "dz",
    "x_rotation",
    "y_rotation",
    "limit",
    "sort",
    "gamemode",
    "team",
    "type",
    "tag",
    "nbt",
    "scores",
    "advancements",
    "predicate",
];

/// `GameType`'s names.
pub(super) const GAME_TYPES: [&str; 4] = ["survival", "creative", "adventure", "spectator"];

/// `InvertableSetOptionState`.
#[derive(Debug, Clone, Default)]
struct Invertable {
    /// `None`: nothing yet; `Some(true)`: a single value; `Some(false)`: several.
    state: Option<bool>,
    tags: Vec<String>,
}

impl Invertable {
    fn positive(&self) -> bool {
        self.state.is_none()
    }
    fn negative(&self) -> bool {
        self.state != Some(true)
    }
    fn any_tag(&self) -> bool {
        self.negative()
    }
    fn tag(&self, id: &str) -> bool {
        self.any_tag() && !self.tags.iter().any(|t| t == id)
    }
    fn any(&self) -> bool {
        self.state != Some(true)
    }
    fn element(&self, inverted: bool) -> bool {
        if inverted {
            self.negative()
        } else {
            self.positive()
        }
    }
    fn mark(&mut self, inverted: bool) {
        self.state = Some(!inverted);
    }
    fn mark_tag(&mut self, id: String) {
        self.state = Some(false);
        self.tags.push(id);
    }
}

/// What the parser suggests where it stopped (its `suggestions` function).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Nothing,
    NameOrSelector,
    Name,
    Selector,
    OpenOptions,
    OptionsKeyOrClose,
    OptionsKey,
    OptionsNextOrClose,
    Sort,
    GameMode,
    Type,
}

/// What a selector picks, as the argument types check it (`EntitySelector`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selector {
    pub max_results: i32,
    pub includes_entities: bool,
    /// `@s` (`isSelfSelector`).
    pub current_entity: bool,
}

/// `EntitySelectorParser`.
pub struct SelectorParser<'s> {
    allow_selectors: bool,
    source: &'s Source,
    max_results: i32,
    includes_entities: bool,
    current_entity: bool,
    start_position: usize,
    next: Next,
    /// Options set once: distance, level, x, y, z, dx, dy, dz, x and y rotation.
    set: [bool; 10],
    name: Invertable,
    limited: bool,
    sorted: bool,
    gamemode: Invertable,
    team: Invertable,
    kind: Invertable,
    scores: bool,
    advancements: bool,
}

impl<'s> SelectorParser<'s> {
    pub fn new(allow_selectors: bool, source: &'s Source) -> SelectorParser<'s> {
        SelectorParser {
            allow_selectors,
            source,
            max_results: 0,
            includes_entities: false,
            current_entity: false,
            start_position: 0,
            next: Next::Nothing,
            set: [false; 10],
            name: Invertable::default(),
            limited: false,
            sorted: false,
            gamemode: Invertable::default(),
            team: Invertable::default(),
            kind: Invertable::default(),
            scores: false,
            advancements: false,
        }
    }

    /// `parse`.
    pub fn parse(&mut self, r: &mut Reader<'_>) -> Result<Selector, CommandError> {
        self.start_position = r.cursor;
        self.next = Next::NameOrSelector;
        if r.at('@') {
            if !self.allow_selectors {
                return Err(r.error(SELECTORS_NOT_ALLOWED, &[]));
            }
            r.skip();
            self.parse_selector(r)?;
        } else {
            self.parse_name_or_uuid(r)?;
        }
        Ok(Selector {
            max_results: self.max_results,
            includes_entities: self.includes_entities,
            current_entity: self.current_entity,
        })
    }

    /// `parseSelector`.
    fn parse_selector(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        self.next = Next::Selector;
        if !r.can_read() {
            return Err(r.error(MISSING_SELECTOR_TYPE, &[]));
        }
        let start = r.cursor;
        let (max, entities) = match r.read() {
            'a' => (i32::MAX, false),
            'e' => (i32::MAX, true),
            'n' => (1, true),
            'p' | 'r' => (1, false),
            's' => {
                self.current_entity = true;
                (1, true)
            }
            c => {
                r.cursor = start;
                return Err(r.error(UNKNOWN_SELECTOR_TYPE, &[&format!("@{c}")]));
            }
        };
        self.max_results = max;
        self.includes_entities = entities;
        self.next = Next::OpenOptions;
        if r.at('[') {
            r.skip();
            self.next = Next::OptionsKeyOrClose;
            self.parse_options(r)?;
        }
        Ok(())
    }

    /// `parseNameOrUUID`.
    fn parse_name_or_uuid(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        if r.can_read() {
            self.next = Next::Name;
        }
        let start = r.cursor;
        let name = r.read_string()?;
        if java_uuid(&name).is_some() {
            self.includes_entities = true;
        } else {
            if name.is_empty() || name.encode_utf16().count() > 16 {
                r.cursor = start;
                return Err(r.error(INVALID_NAME_OR_UUID, &[]));
            }
            self.includes_entities = false;
        }
        self.max_results = 1;
        Ok(())
    }

    /// `parseOptions`.
    fn parse_options(&mut self, r: &mut Reader<'_>) -> Result<(), CommandError> {
        self.next = Next::OptionsKey;
        r.skip_whitespace();
        while r.can_read() && r.peek() != ']' {
            r.skip_whitespace();
            let start = r.cursor;
            let key = r.read_string()?;
            if !OPTIONS.contains(&key.as_str()) {
                r.cursor = start;
                return Err(r.error(UNKNOWN_OPTION, &[&key]));
            }
            if !self.can_use(&key) {
                r.cursor = start;
                return Err(r.error(INAPPLICABLE_OPTION, &[&key]));
            }
            r.skip_whitespace();
            if !r.at('=') {
                r.cursor = start;
                return Err(r.error(EXPECTED_OPTION_VALUE, &[&key]));
            }
            r.skip();
            r.skip_whitespace();
            self.next = Next::Nothing;
            self.option(&key, r)?;
            r.skip_whitespace();
            self.next = Next::OptionsNextOrClose;
            if r.can_read() {
                if r.peek() != ',' {
                    if r.peek() != ']' {
                        return Err(r.error(EXPECTED_END_OF_OPTIONS, &[]));
                    }
                    break;
                }
                r.skip();
                self.next = Next::OptionsKey;
            }
        }
        if !r.can_read() {
            return Err(r.error(EXPECTED_END_OF_OPTIONS, &[]));
        }
        r.skip();
        self.next = Next::Nothing;
        Ok(())
    }

    /// The option's `canUse`.
    fn can_use(&self, key: &str) -> bool {
        let set = |i: usize| !self.set[i];
        match key {
            "name" => self.name.any(),
            "distance" => set(0),
            "level" => set(1),
            "x" => set(2),
            "y" => set(3),
            "z" => set(4),
            "dx" => set(5),
            "dy" => set(6),
            "dz" => set(7),
            "x_rotation" => set(8),
            "y_rotation" => set(9),
            "limit" => !self.current_entity && !self.limited,
            "sort" => !self.current_entity && !self.sorted,
            "gamemode" => self.gamemode.any(),
            "team" => self.team.any(),
            "type" => self.kind.any(),
            "scores" => !self.scores,
            "advancements" => !self.advancements,
            _ => true,
        }
    }

    /// `shouldInvertValue`.
    fn invert(r: &mut Reader<'_>) -> bool {
        Self::marked(r, '!')
    }

    fn marked(r: &mut Reader<'_>, c: char) -> bool {
        r.skip_whitespace();
        if r.at(c) {
            r.skip();
            r.skip_whitespace();
            true
        } else {
            false
        }
    }

    /// The option's `Modifier`.
    fn option(&mut self, key: &str, r: &mut Reader<'_>) -> Result<(), CommandError> {
        let rollback = |r: &mut Reader<'_>, start: usize, key: &'static str, args: &[&str]| {
            r.cursor = start;
            r.error(key, args)
        };
        let index = |k: &str| match k {
            "distance" => 0,
            "level" => 1,
            "x" => 2,
            "y" => 3,
            "z" => 4,
            "dx" => 5,
            "dy" => 6,
            "dz" => 7,
            "x_rotation" => 8,
            _ => 9,
        };
        match key {
            "name" => {
                let start = r.cursor;
                let inverted = Self::invert(r);
                r.read_string()?;
                if !self.name.element(inverted) {
                    return Err(rollback(r, start, INAPPLICABLE_OPTION, &["name"]));
                }
                self.name.mark(inverted);
            }
            "distance" | "level" => {
                let start = r.cursor;
                let (min, max) = if key == "distance" {
                    super::arguments::double_range(r)?
                } else {
                    let (min, max) = super::arguments::int_range(r)?;
                    (min.map(f64::from), max.map(f64::from))
                };
                if min.is_some_and(|v| v < 0.0) || max.is_some_and(|v| v < 0.0) {
                    let k = if key == "distance" {
                        RANGE_NEGATIVE
                    } else {
                        LEVEL_NEGATIVE
                    };
                    return Err(rollback(r, start, k, &[]));
                }
                if key == "level" {
                    self.includes_entities = false;
                }
                self.set[index(key)] = true;
            }
            "x" | "y" | "z" | "dx" | "dy" | "dz" => {
                r.read_double()?;
                self.set[index(key)] = true;
            }
            "x_rotation" | "y_rotation" => {
                super::arguments::float_range(r)?;
                self.set[index(key)] = true;
            }
            "limit" => {
                let start = r.cursor;
                let count = r.read_int()?;
                if count < 1 {
                    return Err(rollback(r, start, LIMIT_TOO_SMALL, &[]));
                }
                self.max_results = count;
                self.limited = true;
            }
            "sort" => {
                let start = r.cursor;
                let name = r.read_unquoted();
                self.next = Next::Sort;
                if !matches!(
                    name.as_str(),
                    "nearest" | "furthest" | "random" | "arbitrary"
                ) {
                    return Err(rollback(r, start, SORT_UNKNOWN, &[&name]));
                }
                self.sorted = true;
            }
            "gamemode" => {
                self.next = Next::GameMode;
                let start = r.cursor;
                let inverted = Self::invert(r);
                if !self.gamemode.element(inverted) {
                    return Err(rollback(r, start, INAPPLICABLE_OPTION, &["gamemode"]));
                }
                let name = r.read_unquoted();
                if !GAME_TYPES.contains(&name.as_str()) {
                    return Err(rollback(r, start, GAME_MODE_INVALID, &[&name]));
                }
                self.includes_entities = false;
                self.gamemode.mark(inverted);
            }
            "team" => {
                let start = r.cursor;
                let inverted = Self::invert(r);
                r.read_unquoted();
                if !self.team.element(inverted) {
                    return Err(rollback(r, start, INAPPLICABLE_OPTION, &["team"]));
                }
                self.team.mark(inverted);
            }
            "type" => {
                self.next = Next::Type;
                let start = r.cursor;
                let inverted = Self::invert(r);
                if Self::marked(r, '#') {
                    if !self.kind.any_tag() {
                        return Err(rollback(r, start, INAPPLICABLE_OPTION, &["type"]));
                    }
                    let id = r.read_identifier()?;
                    if !self.kind.tag(&id) {
                        return Err(rollback(r, start, INAPPLICABLE_OPTION, &["type"]));
                    }
                    self.kind.mark_tag(id);
                } else {
                    if !self.kind.element(inverted) {
                        return Err(rollback(r, start, INAPPLICABLE_OPTION, &["type"]));
                    }
                    let id = r.read_identifier()?;
                    if EntityType::from_name(&id).is_none() {
                        return Err(rollback(r, start, ENTITY_TYPE_INVALID, &[&id]));
                    }
                    if id == "minecraft:player" && !inverted {
                        self.includes_entities = false;
                    }
                    self.kind.mark(inverted);
                }
            }
            "tag" => {
                Self::invert(r);
                r.read_unquoted();
            }
            "nbt" => {
                Self::invert(r);
                skip_snbt(r, true)?;
            }
            "scores" => {
                r.expect('{')?;
                r.skip_whitespace();
                while r.can_read() && r.peek() != '}' {
                    r.skip_whitespace();
                    r.read_unquoted();
                    r.skip_whitespace();
                    r.expect('=')?;
                    r.skip_whitespace();
                    super::arguments::int_range(r)?;
                    r.skip_whitespace();
                    if r.at(',') {
                        r.skip();
                    }
                }
                r.expect('}')?;
                self.scores = true;
            }
            "advancements" => {
                r.expect('{')?;
                r.skip_whitespace();
                while r.can_read() && r.peek() != '}' {
                    r.skip_whitespace();
                    r.read_identifier()?;
                    r.skip_whitespace();
                    r.expect('=')?;
                    r.skip_whitespace();
                    if r.at('{') {
                        r.skip_whitespace();
                        r.expect('{')?;
                        r.skip_whitespace();
                        while r.can_read() && r.peek() != '}' {
                            r.skip_whitespace();
                            r.read_unquoted();
                            r.skip_whitespace();
                            r.expect('=')?;
                            r.skip_whitespace();
                            r.read_boolean()?;
                            r.skip_whitespace();
                            if r.at(',') {
                                r.skip();
                            }
                        }
                        r.skip_whitespace();
                        r.expect('}')?;
                        r.skip_whitespace();
                    } else {
                        r.read_boolean()?;
                    }
                    r.skip_whitespace();
                    if r.at(',') {
                        r.skip();
                    }
                }
                r.expect('}')?;
                self.advancements = true;
            }
            _ => {
                // predicate
                Self::invert(r);
                r.read_identifier()?;
            }
        }
        Ok(())
    }

    /// `fillSuggestions`: from where the reader stopped, with `names` giving the
    /// names that may go in place of a selector.
    pub fn fill_suggestions(
        &self,
        builder: &Builder,
        cursor: usize,
        names: &dyn Fn(&mut Builder),
    ) -> Builder {
        let mut b = builder.offset(cursor);
        match self.next {
            Next::Nothing => {}
            Next::NameOrSelector => {
                names(&mut b);
                if self.allow_selectors {
                    selector_suggestions(&mut b);
                }
            }
            Next::Name => {
                let mut sub = b.offset(self.start_position);
                names(&mut sub);
                b.add(sub);
            }
            Next::Selector => {
                let mut sub = b.offset(b.start().saturating_sub(1));
                selector_suggestions(&mut sub);
                b.add(sub);
            }
            Next::OpenOptions => b.suggest("["),
            Next::OptionsKeyOrClose => {
                b.suggest("]");
                self.option_names(&mut b);
            }
            Next::OptionsKey => self.option_names(&mut b),
            Next::OptionsNextOrClose => {
                b.suggest(",");
                b.suggest("]");
            }
            Next::Sort => {
                suggestion::suggest(["nearest", "furthest", "random", "arbitrary"], &mut b)
            }
            Next::GameMode => {
                let mut prefix = b.remaining_lower();
                let (mut normal, mut inverted) =
                    (self.gamemode.positive(), self.gamemode.negative());
                if let Some(rest) = prefix.strip_prefix('!') {
                    normal = false;
                    prefix = rest.to_owned();
                } else if !prefix.is_empty() {
                    inverted = false;
                }
                for name in GAME_TYPES {
                    if name.starts_with(&prefix) {
                        if inverted {
                            b.suggest(&format!("!{name}"));
                        }
                        if normal {
                            b.suggest(name);
                        }
                    }
                }
            }
            Next::Type => {
                let types = EntityType::NAMES;
                if self.kind.negative() {
                    suggestion::suggest_resource_prefixed(types.iter().copied(), &mut b, "!");
                }
                if self.kind.positive() {
                    suggestion::suggest_resource(types.iter().copied(), &mut b);
                }
                if self.kind.any_tag() {
                    let tags: Vec<&str> = self
                        .source
                        .tag_names("minecraft:entity_type")
                        .into_iter()
                        .filter(|t| self.kind.tag(t))
                        .collect();
                    if !tags.is_empty() {
                        suggestion::suggest_resource_prefixed(tags.iter().copied(), &mut b, "#");
                        suggestion::suggest_resource_prefixed(tags.iter().copied(), &mut b, "!#");
                    }
                }
            }
        }
        b
    }

    /// `EntitySelectorOptions.suggestNames`.
    fn option_names(&self, b: &mut Builder) {
        let prefix = b.remaining_lower();
        for name in OPTIONS {
            if self.can_use(name) && name.starts_with(&prefix) {
                let tooltip = translatable(
                    &format!("argument.entity.options.{name}.description"),
                    Vec::new(),
                );
                b.suggest_with(&format!("{name}="), Some(tooltip));
            }
        }
    }
}

/// `fillSelectorSuggestions`.
fn selector_suggestions(b: &mut Builder) {
    for (s, key) in [
        ("@p", "nearestPlayer"),
        ("@a", "allPlayers"),
        ("@r", "randomPlayer"),
        ("@s", "self"),
        ("@e", "allEntities"),
        ("@n", "nearestEntity"),
    ] {
        let tooltip = translatable(&format!("argument.entity.selector.{key}"), Vec::new());
        b.suggest_with(s, Some(tooltip));
    }
}

/// `UUID.fromString`: at most 36 characters, five groups of hexadecimal (each as
/// `Long.parseLong(.., 16)` reads it) between four dashes.
pub fn java_uuid(s: &str) -> Option<u128> {
    if s.encode_utf16().count() > 36 {
        return None;
    }
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5 {
        return None;
    }
    let mut values = [0i64; 5];
    for (v, p) in values.iter_mut().zip(&parts) {
        let digits = p.strip_prefix(['+', '-']).unwrap_or(p);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        *v = i64::from_str_radix(p, 16).ok()?;
    }
    let most = (values[0] << 32) | ((values[1] & 0xFFFF) << 16) | (values[2] & 0xFFFF);
    let least = ((values[3] & 0xFFFF) << 48) | (values[4] & 0xFFFF_FFFF_FFFF);
    Some(((most as u64 as u128) << 64) | least as u64 as u128)
}
