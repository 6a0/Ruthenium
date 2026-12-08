//! The argument types of 26.3's `command_argument_type` registry: how each reads
//! (`ArgumentType.parse`, with the exceptions it throws) and what each suggests on
//! the client (`listSuggestions` with `ClientSuggestionProvider`'s data), or the
//! node's suggestion provider (`SuggestionProviders`) in its place.
//!
//! SNBT is read by vanilla's grammar ([`super::snbt`]): the NBT arguments, text
//! components and styles, the compounds of NBT paths, particles, block states,
//! selectors and items, and the values written out in place of an id
//! (`ResourceOrIdArgument`). What the codecs then make of a value (a text
//! component's, a particle's, an item component's) is not checked here, so a value
//! that reads but does not decode shows no error (the server still reports it).

use ruthenium_data::v26_3::registries::{CommandArgumentType as T, EntityType};
use ruthenium_protocol::commands::{ArgumentType, StringKind};

use super::block;
use super::error::{CommandError, translatable};
use super::item;
use super::packrat::{Grammar, NoLookups, Rule, Term, Val};
use super::reader::{Reader, java_float_string};
use super::selector::{GAME_TYPES, MISSING_SELECTOR_TYPE, SelectorParser};
use super::source::{Source, Target};
use super::suggestion::{self, Builder, Suggestions};
use super::tables;

/// What an argument read.
#[derive(Debug, Clone, Copy, Default)]
pub struct Value {
    /// It is a `MessageArgument.Message`.
    pub message: bool,
}

/// What a node suggests: its suggestions, or a question to the server
/// (`customSuggestion`).
#[derive(Debug, Clone, PartialEq)]
pub enum Listed {
    Ready(Suggestions),
    Ask,
}

const ONLY_PLAYERS_ALLOWED: &str = "argument.player.entities";
const NOT_SINGLE_ENTITY: &str = "argument.entity.toomany";
const NOT_SINGLE_PLAYER: &str = "argument.player.toomany";

/// `ArgumentType.parse(reader, source)`.
pub fn parse(kind: &ArgumentType, r: &mut Reader<'_>, src: &Source) -> Result<Value, CommandError> {
    let plain = Value::default();
    match kind {
        ArgumentType::Bool => {
            r.read_boolean()?;
        }
        ArgumentType::Float { min, max } => {
            let start = r.cursor;
            let v = r.read_float()?;
            let f = |x: f32| java_float_string(f64::from(x), true);
            bounded(
                r,
                start,
                v < *min,
                v > *max,
                "float",
                f(*min),
                f(*max),
                f(v),
            )?;
        }
        ArgumentType::Double { min, max } => {
            let start = r.cursor;
            let v = r.read_double()?;
            let f = |x: f64| java_float_string(x, false);
            bounded(
                r,
                start,
                v < *min,
                v > *max,
                "double",
                f(*min),
                f(*max),
                f(v),
            )?;
        }
        ArgumentType::Integer { min, max } => {
            let start = r.cursor;
            let v = r.read_int()?;
            let f = |x: i32| x.to_string();
            bounded(
                r,
                start,
                v < *min,
                v > *max,
                "integer",
                f(*min),
                f(*max),
                f(v),
            )?;
        }
        ArgumentType::Long { min, max } => {
            let start = r.cursor;
            let v = r.read_long()?;
            let f = |x: i64| x.to_string();
            bounded(r, start, v < *min, v > *max, "long", f(*min), f(*max), f(v))?;
        }
        ArgumentType::String(StringKind::Word) => {
            r.read_unquoted();
        }
        ArgumentType::String(StringKind::Phrase) => {
            r.read_string()?;
        }
        ArgumentType::String(StringKind::Greedy) => r.cursor = r.chars.len(),
        ArgumentType::Entity {
            single,
            players_only,
        } => {
            let s = SelectorParser::new(src.selectors, src).parse(r)?;
            if s.max_results > 1 && *single {
                r.cursor = 0;
                let key = if *players_only {
                    NOT_SINGLE_PLAYER
                } else {
                    NOT_SINGLE_ENTITY
                };
                return Err(r.error(key, &[]));
            }
            if s.includes_entities && *players_only && !s.current_entity {
                r.cursor = 0;
                return Err(r.error(ONLY_PLAYERS_ALLOWED, &[]));
            }
        }
        ArgumentType::ScoreHolder { multiple } => {
            if r.at('@') {
                let s = SelectorParser::new(src.selectors, src).parse(r)?;
                if !multiple && s.max_results > 1 {
                    return Err(r.error(NOT_SINGLE_ENTITY, &[]));
                }
            } else {
                until_space(r);
            }
        }
        ArgumentType::Time { min } => {
            let v = r.read_float()?;
            let unit = r.read_unquoted();
            let factor = match unit.as_str() {
                "d" => 24000.0,
                "s" => 20.0,
                "t" | "" => 1.0,
                _ => return Err(r.error("argument.time.invalid_unit", &[])),
            };
            let ticks = java_round(v * factor);
            if ticks < *min {
                return Err(r.error(
                    "argument.time.tick_count_too_low",
                    &[&min.to_string(), &ticks.to_string()],
                ));
            }
        }
        ArgumentType::Resource { kind, registry } => resource(*kind, registry, r, src)?,
        ArgumentType::Plain(t) => return plain_type(*t, r, src),
    }
    Ok(plain)
}

/// A number's bounds (`integerTooLow`/`integerTooHigh` and the like): `min` and what
/// was found, or `max` and what was found.
#[allow(clippy::too_many_arguments)]
fn bounded(
    r: &mut Reader<'_>,
    start: usize,
    low: bool,
    high: bool,
    kind: &str,
    min: String,
    max: String,
    found: String,
) -> Result<(), CommandError> {
    let key = match (kind, low, high) {
        (_, false, false) => return Ok(()),
        ("float", true, _) => "argument.float.low",
        ("float", _, _) => "argument.float.big",
        ("double", true, _) => "argument.double.low",
        ("double", _, _) => "argument.double.big",
        ("integer", true, _) => "argument.integer.low",
        ("integer", _, _) => "argument.integer.big",
        (_, true, _) => "argument.long.low",
        _ => "argument.long.big",
    };
    r.cursor = start;
    let limit = if low { min } else { max };
    Err(r.error(key, &[&limit, &found]))
}

/// `Math.round(float)`.
fn java_round(v: f32) -> i32 {
    if v.is_nan() {
        return 0;
    }
    (f64::from(v) + 0.5)
        .floor()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

/// Reads up to the next space (`ParserUtils.readWhile(c -> c != ' ')`).
fn until_space(r: &mut Reader<'_>) -> String {
    let start = r.cursor;
    while r.can_read() && r.peek() != ' ' {
        r.skip();
    }
    r.since(start)
}

/// The resource arguments, which find the element or tag in the registry where
/// they must (`resource`, `resource_or_tag`, `resource_selector`) and the client
/// has it.
fn resource(kind: T, registry: &str, r: &mut Reader<'_>, src: &Source) -> Result<(), CommandError> {
    match kind {
        T::ResourceOrTag | T::ResourceOrTagKey if r.at('#') => {
            let start = r.cursor;
            r.skip();
            let id = r.read_identifier().inspect_err(|_| r.cursor = start)?;
            if kind == T::ResourceOrTag && src.has_registry(registry) && !src.has_tag(registry, &id)
            {
                r.cursor = start;
                return Err(r.error("argument.resource_tag.not_found", &[&id, registry]));
            }
        }
        T::ResourceSelector => {
            let start = r.cursor;
            while r.can_read()
                && (super::reader::identifier_char(r.peek()) || matches!(r.peek(), '*' | '?'))
            {
                r.skip();
            }
            let pattern = r.since(start);
            let pattern = if pattern.contains(':') {
                pattern
            } else {
                format!("minecraft:{pattern}")
            };
            if let Some(elements) = src.elements(registry)
                && !elements.iter().any(|e| wildcard_match(e, &pattern))
            {
                return Err(r.error(
                    "argument.resource_selector.not_found",
                    &[&pattern, registry],
                ));
            }
        }
        _ => {
            let id = r.read_identifier()?;
            if matches!(kind, T::Resource | T::ResourceOrTag)
                && let Some(elements) = src.elements(registry)
                && !elements.contains(&id.as_str())
            {
                return Err(r.error("argument.resource.not_found", &[&id, registry]));
            }
        }
    }
    Ok(())
}

/// `FilenameUtils.wildcardMatch` (case-sensitive): `*` any run, `?` one character.
fn wildcard_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn plain_type(t: T, r: &mut Reader<'_>, src: &Source) -> Result<Value, CommandError> {
    let plain = Value::default();
    match t {
        T::Message => {
            message(r, src)?;
            return Ok(Value { message: true });
        }
        T::GameProfile => {
            if r.at('@') {
                let s = SelectorParser::new(src.selectors, src).parse(r)?;
                if s.includes_entities {
                    return Err(r.error(ONLY_PLAYERS_ALLOWED, &[]));
                }
            } else {
                until_space(r);
            }
        }
        T::BlockPos => {
            if r.at('^') {
                local_coordinates(r)?;
            } else {
                world_coordinates(r, 3, true)?;
            }
        }
        T::Vec3 => {
            if r.at('^') {
                local_coordinates(r)?;
            } else {
                world_coordinates(r, 3, false)?;
            }
        }
        T::ColumnPos => two_coordinates(r, true, "argument.pos2d.incomplete")?,
        T::Vec2 => two_coordinates(r, false, "argument.pos2d.incomplete")?,
        T::Rotation => two_coordinates(r, false, "argument.rotation.incomplete")?,
        T::Angle => {
            if !r.can_read() {
                return Err(r.error("argument.angle.incomplete", &[]));
            }
            if r.peek() == '~' {
                r.skip();
            }
            let v = if r.can_read() && r.peek() != ' ' {
                r.read_float()?
            } else {
                0.0
            };
            if !v.is_finite() {
                return Err(r.error("argument.angle.invalid", &[]));
            }
        }
        T::Swizzle => {
            let mut seen = [false; 3];
            while r.can_read() && r.peek() != ' ' {
                let axis = match r.read() {
                    'x' => 0,
                    'y' => 1,
                    'z' => 2,
                    _ => return Err(r.error("arguments.swizzle.invalid", &[])),
                };
                if std::mem::replace(&mut seen[axis], true) {
                    return Err(r.error("arguments.swizzle.invalid", &[]));
                }
            }
        }
        T::BlockState => block::parse(r, src, false, true)?,
        T::BlockPredicate => block::parse(r, src, true, true)?,
        T::ItemStack => item::parse(r)?,
        T::ItemPredicate => item::parse_predicate(r, src)?,
        T::TeamColor => named(r, tables::TEAM_COLORS, "argument.color.invalid", false)?,
        T::HexColor => {
            let s = r.read_unquoted();
            let hex = s.chars().all(|c| c.is_ascii_hexdigit());
            match s.chars().count() {
                3 | 6 if hex => {}
                3 | 6 => {
                    return Err(r.error(
                        "command.exception",
                        &[&format!("For input string: \"{s}\"")],
                    ));
                }
                _ => return Err(r.error("argument.hexcolor.invalid", &[&s])),
            }
        }
        // `ParserBasedArgument` over `SnbtGrammar` (`ComponentArgument`,
        // `StyleArgument`, `NbtTagArgument`).
        T::Component | T::Style | T::NbtTag => {
            super::snbt::grammar().parse_for_commands(r.chars, &mut r.cursor, &NoLookups)?;
        }
        T::NbtPath => nbt_path(r)?,
        // `CompoundTagArgument`.
        T::NbtCompoundTag => read_compound(r)?,
        T::Objective | T::Team => {
            r.read_unquoted();
        }
        T::ObjectiveCriteria => {
            let start = r.cursor;
            let id = until_space(r);
            if !tables::criteria_exists(&id) {
                r.cursor = start;
                return Err(r.error("argument.criteria.invalid", &[&id]));
            }
        }
        T::Operation => {
            if !r.can_read() {
                return Err(r.error("arguments.operation.invalid", &[]));
            }
            let id = until_space(r);
            if !tables::OPERATIONS.contains(&id.as_str()) {
                return Err(r.error("arguments.operation.invalid", &[]));
            }
        }
        T::Particle => {
            let id = r.read_identifier()?;
            if ruthenium_data::v26_3::registries::ParticleType::from_name(&id).is_none() {
                return Err(r.error("particle.notFound", &[&id]));
            }
            // (`readParticle`: the options, if any, are any value the codec then reads.)
            if r.at('{') {
                read_snbt(r)?;
            }
        }
        T::ScoreboardSlot => named(
            r,
            tables::DISPLAY_SLOTS,
            "argument.scoreboardDisplaySlot.invalid",
            false,
        )?,
        T::ItemSlot | T::ItemSlots => {
            let name = until_space(r);
            let Some(size) = tables::slot_range(&name) else {
                return Err(r.error("slot.unknown", &[&name]));
            };
            if t == T::ItemSlot && size != 1 {
                return Err(r.error("slot.only_single_allowed", &[&name]));
            }
        }
        T::SlotSource => {
            let start = r.cursor;
            let name = until_space(r);
            if tables::slot_range(&name).is_none() {
                r.cursor = start;
                resource_or_id(r, src, "minecraft:slot_source")?;
            }
        }
        T::ResourceLocation | T::Dimension => {
            r.read_identifier()?;
        }
        T::Function => {
            if r.at('#') {
                r.skip();
            }
            r.read_identifier()?;
        }
        T::EntityAnchor => {
            let start = r.cursor;
            let name = r.read_unquoted();
            if !tables::ANCHORS.contains(&name.as_str()) {
                r.cursor = start;
                return Err(r.error("argument.anchor.invalid", &[&name]));
            }
        }
        T::IntRange => {
            int_range(r)?;
        }
        T::FloatRange => {
            double_range(r)?;
        }
        T::Gamemode => {
            let name = r.read_unquoted();
            if !GAME_TYPES.contains(&name.as_str()) {
                return Err(r.error("argument.gamemode.invalid", &[&name]));
            }
        }
        T::TemplateMirror => named(r, tables::MIRRORS, "argument.enum.invalid", false)?,
        T::TemplateRotation => named(r, tables::ROTATIONS, "argument.enum.invalid", false)?,
        T::Heightmap => named(r, tables::HEIGHTMAPS, "argument.enum.invalid", false)?,
        T::SwingAnimation => named(
            r,
            tables::SWING_ANIMATIONS,
            "argument.swing_animation.invalid",
            false,
        )?,
        T::Uuid => {
            let start = r.cursor;
            while r.can_read() && (r.peek().is_ascii_hexdigit() || r.peek() == '-') {
                r.skip();
            }
            let text = r.since(start);
            r.cursor = start;
            if text.is_empty() || super::selector::java_uuid(&text).is_none() {
                return Err(r.error("argument.uuid.invalid", &[]));
            }
            r.cursor = start + text.chars().count();
        }
        _ if inline_registry(t).is_some() => {
            resource_or_id(r, src, inline_registry(t).unwrap_or_default())?;
        }
        // Anything else: a token.
        _ => token(r)?,
    }
    Ok(plain)
}

/// One of `names`, read as an unquoted word (`StringRepresentableArgument` and the
/// like): the error names what was read, at the end of it.
fn named(
    r: &mut Reader<'_>,
    names: &[&str],
    key: &'static str,
    rollback: bool,
) -> Result<(), CommandError> {
    let start = r.cursor;
    let name = r.read_unquoted();
    if !names.contains(&name.as_str()) {
        if rollback {
            r.cursor = start;
        }
        return Err(r.error(key, &[&name]));
    }
    Ok(())
}

/// `MessageArgument.Message.parseText`: everything left, at most 256 characters; with
/// selectors allowed, those in it must read (an `@` without a known type after it is
/// text).
fn message(r: &mut Reader<'_>, src: &Source) -> Result<(), CommandError> {
    let units: usize = r.chars[r.cursor..].iter().map(|c| c.len_utf16()).sum();
    if units > crate::chat::MAX_MESSAGE {
        return Err(CommandError::bare(
            "argument.message.too_long",
            &[&units.to_string(), &crate::chat::MAX_MESSAGE.to_string()],
        ));
    }
    if !src.selectors {
        r.cursor = r.chars.len();
        return Ok(());
    }
    while r.can_read() {
        if r.peek() != '@' {
            r.skip();
            continue;
        }
        let start = r.cursor;
        match SelectorParser::new(true, src).parse(r) {
            Ok(_) => {}
            Err(e)
                if e.key == MISSING_SELECTOR_TYPE
                    || e.key == "argument.entity.selector.unknown" =>
            {
                r.cursor = start + 1;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// `LocalCoordinates.parse`: three `^`, each with a number or none.
fn local_coordinates(r: &mut Reader<'_>) -> Result<(), CommandError> {
    let start = r.cursor;
    for i in 0..3 {
        if i > 0 {
            if !r.at(' ') {
                r.cursor = start;
                return Err(r.error("argument.pos3d.incomplete", &[]));
            }
            r.skip();
        }
        if !r.can_read() {
            return Err(r.error("argument.pos.missing.double", &[]));
        }
        if r.peek() != '^' {
            r.cursor = start;
            return Err(r.error("argument.pos.mixed", &[]));
        }
        r.skip();
        if r.can_read() && r.peek() != ' ' {
            r.read_double()?;
        }
    }
    Ok(())
}

/// `WorldCoordinate.parseInt` / `parseDouble`.
fn world_coordinate(r: &mut Reader<'_>, ints: bool) -> Result<(), CommandError> {
    if r.at('^') {
        return Err(r.error("argument.pos.mixed", &[]));
    }
    if !r.can_read() {
        let key = if ints {
            "argument.pos.missing.int"
        } else {
            "argument.pos.missing.double"
        };
        return Err(r.error(key, &[]));
    }
    let relative = r.peek() == '~';
    if relative {
        r.skip();
    }
    if r.can_read() && r.peek() != ' ' {
        if ints && !relative {
            r.read_int()?;
        } else {
            r.read_double()?;
        }
    }
    Ok(())
}

/// `WorldCoordinates.parseInt` / `parseDouble`: three, a space between.
fn world_coordinates(r: &mut Reader<'_>, n: usize, ints: bool) -> Result<(), CommandError> {
    let start = r.cursor;
    for i in 0..n {
        if i > 0 {
            if !r.at(' ') {
                r.cursor = start;
                return Err(r.error("argument.pos3d.incomplete", &[]));
            }
            r.skip();
        }
        world_coordinate(r, ints)?;
    }
    Ok(())
}

/// `ColumnPosArgument`, `Vec2Argument`, `RotationArgument`: two, a space between.
fn two_coordinates(
    r: &mut Reader<'_>,
    ints: bool,
    incomplete: &'static str,
) -> Result<(), CommandError> {
    let start = r.cursor;
    if !r.can_read() {
        return Err(r.error(incomplete, &[]));
    }
    world_coordinate(r, ints)?;
    if !r.at(' ') {
        r.cursor = start;
        return Err(r.error(incomplete, &[]));
    }
    r.skip();
    world_coordinate(r, ints)
}

/// `MinMaxBounds.Bounds.fromReader`: `min`, `min..`, `..max` or `min..max`, each
/// number read with `parse`; an error is placed at the start.
fn bounds<N>(
    r: &mut Reader<'_>,
    parse: impl Fn(&str) -> Option<N>,
    invalid: &'static str,
) -> Result<(Option<N>, Option<N>), CommandError>
where
    N: Copy,
{
    if !r.can_read() {
        return Err(r.error("argument.range.empty", &[]));
    }
    let start = r.cursor;
    let read = |r: &mut Reader<'_>| -> Result<Option<N>, CommandError> {
        let s = r.cursor;
        while r.can_read() && {
            let c = r.peek();
            c.is_ascii_digit()
                || c == '-'
                || (c == '.' && !(r.can_read_n(2) && r.peek_at(1) == '.'))
        } {
            r.skip();
        }
        let number = r.since(s);
        if number.is_empty() {
            return Ok(None);
        }
        parse(&number)
            .map(Some)
            .ok_or_else(|| r.error(invalid, &[&number]))
    };
    let result = (|| {
        let min = read(r)?;
        let max = if r.can_read_n(2) && r.peek() == '.' && r.peek_at(1) == '.' {
            r.skip();
            r.skip();
            read(r)?
        } else {
            min
        };
        if min.is_none() && max.is_none() {
            return Err(r.error("argument.range.empty", &[]));
        }
        Ok((min, max))
    })();
    result.map_err(|mut e| {
        r.cursor = start;
        e.cursor = Some(start);
        e
    })
}

/// `MinMaxBounds.Ints.fromReader`.
pub(super) fn int_range(r: &mut Reader<'_>) -> Result<(Option<i32>, Option<i32>), CommandError> {
    let start = r.cursor;
    let b = bounds(r, super::reader::java_int, "parsing.int.invalid")?;
    if let (Some(min), Some(max)) = b
        && min > max
    {
        r.cursor = start;
        return Err(r.error("argument.range.swapped", &[]));
    }
    Ok(b)
}

/// `MinMaxBounds.Doubles.fromReader`.
pub(super) fn double_range(r: &mut Reader<'_>) -> Result<(Option<f64>, Option<f64>), CommandError> {
    let start = r.cursor;
    let b = bounds(r, super::reader::java_double, "parsing.double.invalid")?;
    if let (Some(min), Some(max)) = b
        && min > max
    {
        r.cursor = start;
        return Err(r.error("argument.range.swapped", &[]));
    }
    Ok(b)
}

/// `MinMaxBounds.FloatDegrees.fromReader` (no order between them).
pub(super) fn float_range(r: &mut Reader<'_>) -> Result<(), CommandError> {
    bounds(
        r,
        |s| super::reader::java_double(s).map(|v| v as f32),
        "parsing.float.invalid",
    )
    .map(drop)
}

/// An argument read as a token: up to a space outside quotes and brackets, not
/// empty.
pub(super) fn token(r: &mut Reader<'_>) -> Result<(), CommandError> {
    let start = r.cursor;
    balanced(r, |c| c == ' ')?;
    if r.cursor == start {
        return Err(r.error("argument.nbt.expected.value", &[]));
    }
    Ok(())
}

/// An SNBT value (`TagParser.parseAsArgument`): the reader is left after it.
pub(crate) fn read_snbt(r: &mut Reader<'_>) -> Result<(), CommandError> {
    super::snbt::parse_as_argument(r.chars, &mut r.cursor).map(drop)
}

/// An SNBT compound (`TagParser.parseCompoundAsArgument`): any value, which must
/// then be a compound (the error after it).
pub(crate) fn read_compound(r: &mut Reader<'_>) -> Result<(), CommandError> {
    super::snbt::parse_compound_as_argument(r.chars, &mut r.cursor).map(drop)
}

thread_local! {
    /// `ResourceOrIdArgument.createGrammar`: an id, or else an SNBT value.
    static RESOURCE_OR_ID: std::rc::Rc<Grammar> = {
        let mut g = Grammar::new();
        let literal = super::snbt::build(&mut g);
        let result = g.atom("result");
        let id = g.atom("id");
        let value = g.atom("value");
        g.put(id, Rule::Identifier);
        g.put_shared(value, g.rule(literal));
        g.put_complex(result, Term::alt([Term::named(id), Term::named(value)]), move |s| {
            s.scope.get(id).cloned().or_else(|| s.scope.get(value).cloned())
        });
        g.top = result;
        std::rc::Rc::new(g)
    };
}

/// `ResourceOrIdArgument.parse`: an id, which must be in the registry when the
/// client has it (`ReferenceResult`), or the element written out (`InlineResult`).
fn resource_or_id(r: &mut Reader<'_>, src: &Source, registry: &str) -> Result<(), CommandError> {
    let grammar = RESOURCE_OR_ID.with(std::rc::Rc::clone);
    let found = grammar.parse_for_commands(r.chars, &mut r.cursor, &NoLookups)?;
    if let Val::Str(id) = found
        && let Some(elements) = src.elements(registry)
        && !elements.contains(&&*id)
    {
        return Err(r.error("argument.resource_or_id.no_such_element", &[&id, registry]));
    }
    Ok(())
}

/// `NbtPathArgument.parse`: nodes up to a space, a `.` between names.
fn nbt_path(r: &mut Reader<'_>) -> Result<(), CommandError> {
    const INVALID_NODE: &str = "arguments.nbtpath.node.invalid";
    let mut first = true;
    while r.can_read() && r.peek() != ' ' {
        // `parseNode`.
        let name = match r.peek() {
            '"' | '\'' => Some(r.read_string()?),
            '[' => {
                r.skip();
                // (`reader.peek()` past the end throws, which brigadier reports.)
                if !r.can_read() {
                    let n = r.chars.len();
                    return Err(r.error(
                        "command.exception",
                        &[&format!("Index {n} out of bounds for length {n}")],
                    ));
                }
                match r.peek() {
                    '{' => {
                        read_compound(r)?;
                        r.expect(']')?;
                    }
                    ']' => r.skip(),
                    _ => {
                        r.read_int()?;
                        r.expect(']')?;
                    }
                }
                None
            }
            '{' => {
                if !first {
                    return Err(r.error(INVALID_NODE, &[]));
                }
                read_compound(r)?;
                None
            }
            _ => {
                // `readUnquotedName`.
                let start = r.cursor;
                while r.can_read()
                    && !matches!(r.peek(), ' ' | '"' | '\'' | '[' | ']' | '.' | '{' | '}')
                {
                    r.skip();
                }
                if r.cursor == start {
                    return Err(r.error(INVALID_NODE, &[]));
                }
                Some(r.since(start))
            }
        };
        // `readObjectNode`.
        if let Some(name) = name {
            if name.is_empty() {
                return Err(r.error(INVALID_NODE, &[]));
            }
            if r.at('{') {
                read_compound(r)?;
            }
        }
        first = false;
        if r.can_read() && !matches!(r.peek(), ' ' | '[' | '{') {
            r.expect('.')?;
        }
    }
    Ok(())
}

/// Reads up to a character `stop` says ends it, outside quotes and brackets (a
/// closing bracket with none open ends it too).
fn balanced(r: &mut Reader<'_>, stop: impl Fn(char) -> bool) -> Result<(), CommandError> {
    let mut depth = 0u32;
    while r.can_read() {
        let c = r.peek();
        if depth == 0 && stop(c) {
            break;
        }
        match c {
            '"' | '\'' => {
                r.skip();
                r.read_until(c)?;
                continue;
            }
            '[' | '{' | '(' => depth += 1,
            ']' | '}' | ')' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
        r.skip();
    }
    if depth > 0 {
        return Err(r.error("argument.nbt.expected.value", &[]));
    }
    Ok(())
}

/// `ArgumentCommandNode.listSuggestions`: the node's provider's, or its type's.
pub fn suggest(
    kind: &ArgumentType,
    provider: Option<&str>,
    mut b: Builder,
    src: &Source,
) -> Listed {
    if let Some(p) = provider {
        match p {
            "minecraft:available_sounds" => {
                suggestion::suggest_resource(src.sounds.iter().map(String::as_str), &mut b);
            }
            "minecraft:summonable_entities" => {
                let summonable = EntityType::NAMES
                    .iter()
                    .copied()
                    .filter(|t| !tables::NOT_SUMMONABLE.contains(t));
                suggestion::suggest_resource_with(summonable, &mut b, |id| {
                    let path = id.split_once(':').map_or(id, |(_, p)| p);
                    translatable(&format!("entity.minecraft.{path}"), Vec::new())
                });
            }
            "minecraft:post_effects" => {
                suggestion::suggest_resource(src.post_effects.iter().map(String::as_str), &mut b);
            }
            // `ask_server`, and any the client doesn't know (`getOrDefault(.., ASK_SERVER)`).
            _ => return Listed::Ask,
        }
        return Listed::Ready(b.build());
    }
    match kind {
        ArgumentType::Bool => {
            let rest = b.remaining_lower();
            for v in ["true", "false"] {
                if v.starts_with(&rest) {
                    b.suggest(v);
                }
            }
        }
        ArgumentType::Entity { players_only, .. } => {
            let players_only = *players_only;
            b = selector_suggestions(b, src, &|n: &mut Builder| {
                let mut names: Vec<String> = src.players.clone();
                if !players_only && let Target::Entity(uuid) = src.target {
                    names.push(crate::entity::uuid_string(uuid));
                }
                suggestion::suggest(names.iter().map(String::as_str), n);
            });
        }
        ArgumentType::Time { .. } => {
            let rest: Vec<char> = b.remaining().chars().collect();
            let mut r = Reader::new(&rest, 0);
            if r.read_float().is_err() {
                return Listed::Ready(b.build());
            }
            let mut sub = b.offset(b.start() + r.cursor);
            suggestion::suggest(["d", "s", "t", ""], &mut sub);
            return Listed::Ready(sub.build());
        }
        ArgumentType::Resource { kind, registry } => {
            let tags = matches!(kind, T::ResourceOrTag | T::ResourceOrTagKey);
            if !registry_suggestions(registry, tags, &mut b, src) {
                return Listed::Ask;
            }
        }
        ArgumentType::Plain(t) => return plain_suggestions(*t, b, src),
        _ => {}
    }
    Listed::Ready(b.build())
}

/// `ClientSuggestionProvider.suggestRegistryElements`: the registry's tags (with `#`)
/// and elements, if the client has the registry; false if it must ask the server.
fn registry_suggestions(registry: &str, tags: bool, b: &mut Builder, src: &Source) -> bool {
    let Some(elements) = src.elements(registry) else {
        return false;
    };
    if tags {
        let names = src.tag_names(registry);
        suggestion::suggest_resource_prefixed(names.iter().copied(), b, "#");
    }
    suggestion::suggest_resource(elements.iter().copied(), b);
    true
}

/// The registry an inline-or-id argument (`ResourceOrIdArgument`) names.
fn inline_registry(t: T) -> Option<&'static str> {
    Some(match t {
        T::LootTable => "minecraft:loot_table",
        T::LootPredicate => "minecraft:predicate",
        T::LootModifier => "minecraft:item_modifier",
        T::ContextFloatProvider => "minecraft:context_float_provider",
        T::ContextIntProvider => "minecraft:context_int_provider",
        T::Dialog => "minecraft:dialog",
        T::Feature => "minecraft:worldgen/configured_feature",
        T::SlotSource => "minecraft:slot_source",
        _ => return None,
    })
}

/// The selector arguments' suggestions (`EntityArgument`, `GameProfileArgument`):
/// what the selector parser says may come where it stopped.
fn selector_suggestions(b: Builder, src: &Source, names: &dyn Fn(&mut Builder)) -> Builder {
    let input = b.input().to_vec();
    let mut r = Reader::new(&input, b.start());
    let mut parser = SelectorParser::new(src.selectors, src);
    let _ = parser.parse(&mut r);
    let mut out = b.restart();
    out.add(parser.fill_suggestions(&b, r.cursor, names));
    out
}

fn plain_suggestions(t: T, mut b: Builder, src: &Source) -> Listed {
    let target = src.target;
    match t {
        T::GameProfile => {
            b = selector_suggestions(b, src, &|n: &mut Builder| {
                suggestion::suggest(src.players.iter().map(String::as_str), n);
            });
        }
        T::BlockPos | T::ColumnPos | T::Vec3 | T::Vec2 => {
            let rest = b.remaining();
            let local = rest.starts_with('^');
            let coords: [String; 3] = if local {
                ["^".into(), "^".into(), "^".into()]
            } else {
                match (t, target) {
                    (T::BlockPos | T::ColumnPos, Target::Block { pos, .. }) => {
                        pos.map(|v| v.to_string())
                    }
                    (T::Vec3 | T::Vec2, Target::Block { location, .. }) => location.map(fixed2),
                    _ => ["~".into(), "~".into(), "~".into()],
                }
            };
            let valid = |text: &str| {
                let chars: Vec<char> = text.chars().collect();
                let mut r = Reader::new(&chars, 0);
                plain_type(t, &mut r, src).is_ok()
            };
            let two = matches!(t, T::ColumnPos | T::Vec2);
            let mut out: Vec<String> = Vec::new();
            let [x, y, z] = &coords;
            if rest.is_empty() {
                if two {
                    let full = format!("{x} {z}");
                    if valid(&full) {
                        out.extend([x.clone(), full]);
                    }
                } else {
                    let full = format!("{x} {y} {z}");
                    if valid(&full) {
                        out.extend([x.clone(), format!("{x} {y}"), full]);
                    }
                }
            } else {
                let fields = java_split_space(&rest);
                match (two, fields.len()) {
                    (true, 1) => {
                        let full = format!("{} {z}", fields[0]);
                        if valid(&full) {
                            out.push(full);
                        }
                    }
                    (false, 1) => {
                        let full = format!("{} {y} {z}", fields[0]);
                        if valid(&full) {
                            out.extend([format!("{} {y}", fields[0]), full]);
                        }
                    }
                    (false, 2) => {
                        let full = format!("{} {} {z}", fields[0], fields[1]);
                        if valid(&full) {
                            out.push(full);
                        }
                    }
                    _ => {}
                }
            }
            suggestion::suggest(out.iter().map(String::as_str), &mut b);
        }
        T::BlockState => return Listed::Ready(block::suggest(b, src, false)),
        T::BlockPredicate => return Listed::Ready(block::suggest(b, src, true)),
        T::ItemStack => return Listed::Ready(item::suggest(b)),
        // `ParserBasedArgument.listSuggestions`: `Grammar.parseForSuggestions`.
        T::Component | T::Style | T::NbtTag => {
            return Listed::Ready(super::snbt::grammar().parse_for_suggestions(&b, &NoLookups));
        }
        T::ItemPredicate => return Listed::Ready(item::suggest_predicate(b, src)),
        T::TeamColor => suggestion::suggest(tables::TEAM_COLORS.iter().copied(), &mut b),
        T::HexColor => suggestion::suggest(["F00", "FF0000"], &mut b),
        // `ObjectiveArgument`: the client asks the server.
        T::Objective => return Listed::Ask,
        T::ObjectiveCriteria => {
            let names = tables::criteria_names();
            suggestion::suggest(names.iter().map(String::as_str), &mut b);
        }
        T::Operation => suggestion::suggest(tables::OPERATIONS.iter().copied(), &mut b),
        T::Particle => suggestion::suggest_resource(
            ruthenium_data::v26_3::registries::ParticleType::NAMES
                .iter()
                .copied(),
            &mut b,
        ),
        T::ScoreboardSlot => suggestion::suggest(tables::DISPLAY_SLOTS.iter().copied(), &mut b),
        T::Team => suggestion::suggest(src.teams.iter().map(String::as_str), &mut b),
        T::ItemSlot => {
            let names = tables::slot_names();
            let single: Vec<&str> = names
                .iter()
                .filter(|(_, n)| *n == 1)
                .map(|(s, _)| s.as_str())
                .collect();
            suggestion::suggest(single, &mut b);
        }
        T::ItemSlots => {
            let names = tables::slot_names();
            suggestion::suggest(names.iter().map(|(s, _)| s.as_str()), &mut b);
        }
        T::SlotSource => {
            // (The slots first, then the holder's; asking the server drops the slots.)
            let mut sub = b.restart();
            let names = tables::slot_names();
            suggestion::suggest(names.iter().map(|(s, _)| s.as_str()), &mut sub);
            b.add(sub);
            if !registry_suggestions("minecraft:slot_source", false, &mut b, src) {
                return Listed::Ask;
            }
        }
        T::EntityAnchor => suggestion::suggest(tables::ANCHORS.iter().copied(), &mut b),
        T::Dimension => suggestion::suggest_resource(src.levels.iter().map(String::as_str), &mut b),
        T::Gamemode => suggestion::suggest(GAME_TYPES, &mut b),
        T::TemplateMirror => suggestion::suggest(tables::MIRRORS.iter().copied(), &mut b),
        T::TemplateRotation => suggestion::suggest(tables::ROTATIONS.iter().copied(), &mut b),
        T::Heightmap => suggestion::suggest(tables::HEIGHTMAPS.iter().copied(), &mut b),
        T::SwingAnimation => suggestion::suggest(tables::SWING_ANIMATIONS.iter().copied(), &mut b),
        _ => {
            if let Some(registry) = inline_registry(t)
                && !registry_suggestions(registry, false, &mut b, src)
            {
                return Listed::Ask;
            }
        }
    }
    Listed::Ready(b.build())
}

/// `String.format(Locale.ROOT, "%.2f", v)`: rounded half up (away from zero), as Java's
/// formatter rounds the exact value.
pub(crate) fn fixed2(v: f64) -> String {
    // (A tie in two decimals is exact only for eighths: x.125, x.375, x.625, x.875.)
    let scaled = v * 100.0;
    if (v * 8.0).fract() == 0.0 && (scaled.fract().abs() - 0.5).abs() < 1e-9 {
        let rounded = scaled.trunc() + scaled.signum();
        return format!("{:.2}", rounded / 100.0);
    }
    format!("{v:.2}")
}

/// `String.split(" ")`: trailing empty fields dropped.
fn java_split_space(s: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(' ').collect();
    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts == [""] && !s.is_empty() {
        parts.clear();
    }
    parts
}
