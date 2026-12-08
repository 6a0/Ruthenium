//! SNBT as the commands read it (`SnbtGrammar`, `TagParser`, `SnbtOperations`):
//! numbers with their suffixes, quoted strings and their escapes, unquoted strings,
//! `true`/`false` and the operations `bool(..)` and `uuid(..)`, compounds,
//! lists and arrays, read into a [`Tag`] (`NbtOps`) on vanilla's packrat parser,
//! whose errors give the suggestions (`Grammar.parseForSuggestions`).

use std::rc::Rc;

use ruthenium_protocol::nbt::{Compound, Tag};

use super::error::CommandError;
use super::packrat::{Accept, Atom, Grammar, NoLookups, Reason, Rule, State, Supply, Term, Val};

const EXPECTED_STRING_UUID: &str = "snbt.parser.expected_string_uuid";
const EXPECTED_NUMBER_OR_BOOLEAN: &str = "snbt.parser.expected_number_or_boolean";
const NUMBER_PARSE_FAILURE: &str = "snbt.parser.number_parse_failure";
const EXPECTED_HEX_ESCAPE: &str = "snbt.parser.expected_hex_escape";
const INVALID_CODEPOINT: &str = "snbt.parser.invalid_codepoint";
const NO_SUCH_OPERATION: &str = "snbt.parser.no_such_operation";
const EXPECTED_INTEGER_TYPE: &str = "snbt.parser.expected_integer_type";
const EXPECTED_FLOAT_TYPE: &str = "snbt.parser.expected_float_type";
const EXPECTED_NON_NEGATIVE_NUMBER: &str = "snbt.parser.expected_non_negative_number";
const INVALID_CHARACTER_NAME: &str = "snbt.parser.invalid_character_name";
const INVALID_ARRAY_ELEMENT_TYPE: &str = "snbt.parser.invalid_array_element_type";
const INVALID_UNQUOTED_START: &str = "snbt.parser.invalid_unquoted_start";
const EXPECTED_UNQUOTED_STRING: &str = "snbt.parser.expected_unquoted_string";
const INVALID_STRING_CONTENTS: &str = "snbt.parser.invalid_string_contents";
const EXPECTED_BINARY_NUMERAL: &str = "snbt.parser.expected_binary_numeral";
const UNDERSCORE_NOT_ALLOWED: &str = "snbt.parser.underscore_not_allowed";
const EXPECTED_DECIMAL_NUMERAL: &str = "snbt.parser.expected_decimal_numeral";
const EXPECTED_HEX_NUMERAL: &str = "snbt.parser.expected_hex_numeral";
const EMPTY_KEY: &str = "snbt.parser.empty_key";
const LEADING_ZERO_NOT_ALLOWED: &str = "snbt.parser.leading_zero_not_allowed";
const INFINITY_NOT_ALLOWED: &str = "snbt.parser.infinity_not_allowed";
/// `TagParser.ERROR_EXPECTED_COMPOUND`.
pub(super) const EXPECTED_COMPOUND: &str = "argument.nbt.expected.compound";

/// `SnbtOperations.BUILTIN_IDS`: what may start an unquoted string that a number may
/// not.
const BUILTIN_IDS: &[&str] = &["false", "true", "bool", "uuid"];

// `SnbtGrammar.Sign`, `SignedPrefix`, `TypeSuffix` and `Base` as numbers.
const PLUS: i64 = 1;
const MINUS: i64 = -1;
const NONE: i64 = 0;
const SIGNED: i64 = 1;
const UNSIGNED: i64 = 2;
const FLOAT: i64 = 1;
const DOUBLE: i64 = 2;
const BYTE: i64 = 3;
const SHORT: i64 = 4;
const INT: i64 = 5;
const LONG: i64 = 6;
const BINARY: i64 = 2;
const DECIMAL: i64 = 10;
const HEX: i64 = 16;

/// `SnbtGrammar.canStartNumber`.
fn can_start_number(c: char) -> bool {
    matches!(c, '+' | '-' | '.' | '0'..='9')
}

/// `SnbtGrammar.escapeControlCharacters` is the writer's; the reader's rules follow.
fn binary_digit(c: char) -> bool {
    matches!(c, '0' | '1' | '_')
}

fn decimal_digit(c: char) -> bool {
    matches!(c, '0'..='9' | '_')
}

fn hex_digit(c: char) -> bool {
    c.is_ascii_hexdigit() || c == '_'
}

fn plain_string_char(c: char) -> bool {
    !matches!(c, '"' | '\'' | '\\')
}

fn unicode_name_char(c: char) -> bool {
    c == '-' || c == ' ' || c.is_ascii_alphanumeric()
}

/// An integer literal's parts (`SnbtGrammar.IntegerLiteral`).
struct IntegerLiteral {
    sign: i64,
    base: i64,
    digits: String,
    signed: i64,
    kind: i64,
}

impl IntegerLiteral {
    fn of(v: &Val) -> IntegerLiteral {
        let l = v.list();
        IntegerLiteral {
            sign: l[0].int(),
            base: l[1].int(),
            digits: l[2].str().to_owned(),
            signed: l[3].int(),
            kind: l[4].int(),
        }
    }

    fn val(sign: i64, base: i64, digits: &str, suffix: &Val) -> Val {
        let (signed, kind) = match suffix {
            Val::Pair(p) => (p.0.int(), p.1.int()),
            _ => (NONE, NONE),
        };
        Val::List(Rc::new(vec![
            Val::Int(sign),
            Val::Int(base),
            Val::Str(digits.into()),
            Val::Int(signed),
            Val::Int(kind),
        ]))
    }

    /// `create(ops, type, state)`: the number as the type, or `None` with the error
    /// stored.
    fn create(&self, kind: i64, state: &mut State<'_>) -> Option<Tag> {
        let signed = match self.signed {
            NONE if self.base == DECIMAL => SIGNED,
            NONE => UNSIGNED,
            s => s,
        } == SIGNED;
        if !signed && self.sign == MINUS {
            store(state, Reason::delayed(EXPECTED_NON_NEGATIVE_NUMBER));
            return None;
        }
        let mut digits: String = self.digits.chars().filter(|&c| c != '_').collect();
        if self.sign == MINUS {
            digits.insert(0, '-');
        }
        let radix = self.base as u32;
        let parsed = if signed {
            match kind {
                BYTE => parse_int(&digits, radix).and_then(|v| {
                    i8::try_from(v)
                        .map(Tag::Byte)
                        .map_err(|_| out_of_range(&digits, radix))
                }),
                SHORT => parse_int(&digits, radix).and_then(|v| {
                    i16::try_from(v)
                        .map(Tag::Short)
                        .map_err(|_| out_of_range(&digits, radix))
                }),
                INT => parse_int(&digits, radix).map(Tag::Int),
                LONG => parse_long(&digits, radix).map(Tag::Long),
                _ => {
                    store(state, Reason::delayed(EXPECTED_INTEGER_TYPE));
                    return None;
                }
            }
        } else {
            match kind {
                // `UnsignedBytes.parseUnsignedByte`, `SnbtGrammar.parseUnsignedShort`.
                BYTE => parse_int(&digits, radix).and_then(|v| {
                    if v >> 8 == 0 {
                        Ok(Tag::Byte(v as u8 as i8))
                    } else {
                        Err(format!("out of range: {v}"))
                    }
                }),
                SHORT => parse_int(&digits, radix).and_then(|v| {
                    if v >> 16 == 0 {
                        Ok(Tag::Short(v as u16 as i16))
                    } else {
                        Err(format!("out of range: {v}"))
                    }
                }),
                INT => u32::from_str_radix(&digits, radix)
                    .map(|v| Tag::Int(v as i32))
                    .map_err(|_| format!("String value {digits} exceeds range of unsigned int.")),
                LONG => u64::from_str_radix(&digits, radix)
                    .map(|v| Tag::Long(v as i64))
                    .map_err(|_| format!("String value {digits} exceeds range of unsigned long.")),
                _ => {
                    store(state, Reason::delayed(EXPECTED_INTEGER_TYPE));
                    return None;
                }
            }
        };
        match parsed {
            Ok(t) => Some(t),
            Err(message) => {
                store(state, Reason::Delayed(NUMBER_PARSE_FAILURE, vec![message]));
                None
            }
        }
    }
}

/// `NumberFormatException.forInputString`.
fn for_input_string(s: &str, radix: u32) -> String {
    if radix == 10 {
        format!("For input string: \"{s}\"")
    } else {
        format!("For input string: \"{s}\" under radix {radix}")
    }
}

/// `Byte.parseByte` / `Short.parseShort` past their range.
fn out_of_range(s: &str, radix: u32) -> String {
    format!("Value out of range. Value:\"{s}\" Radix:{radix}")
}

/// `Integer.parseInt` of digits with an optional minus sign.
fn parse_int(s: &str, radix: u32) -> Result<i32, String> {
    i32::from_str_radix(s, radix).map_err(|_| for_input_string(s, radix))
}

/// `Long.parseLong`.
fn parse_long(s: &str, radix: u32) -> Result<i64, String> {
    i64::from_str_radix(s, radix).map_err(|_| for_input_string(s, radix))
}

/// `state.errorCollector().store(state.mark(), reason)`.
fn store(state: &mut State<'_>, reason: Reason) {
    let at = state.cursor;
    state.store(at, Supply::Empty, reason);
}

/// `SnbtGrammar.createFloat`.
fn create_float(
    sign: i64,
    whole: Option<&str>,
    fraction: Option<&str>,
    exponent: Option<&Val>,
    kind: Option<i64>,
    state: &mut State<'_>,
) -> Option<Tag> {
    let mut text = String::new();
    if sign == MINUS {
        text.push('-');
    }
    let clean = |s: &str| s.chars().filter(|&c| c != '_').collect::<String>();
    if let Some(w) = whole {
        text.push_str(&clean(w));
    }
    if let Some(f) = fraction {
        text.push('.');
        text.push_str(&clean(f));
    }
    if let Some(Val::Pair(e)) = exponent {
        text.push('e');
        if e.0.int() == MINUS {
            text.push('-');
        }
        text.push_str(&clean(e.1.str()));
    }
    // (Java reads "1." and ".5"; Rust's parser needs a digit on each side.)
    let mut rust = text.replace(".e", ".0e");
    if rust.ends_with('.') {
        rust.push('0');
    }
    if rust.starts_with('.') || rust.starts_with("-.") {
        rust = rust.replacen('.', "0.", 1);
    }
    match kind {
        Some(FLOAT) => {
            let v: f32 = rust.parse().unwrap_or(f32::NAN);
            if !v.is_finite() {
                store(state, Reason::delayed(INFINITY_NOT_ALLOWED));
                return None;
            }
            Some(Tag::Float(v))
        }
        None | Some(DOUBLE) => {
            let v: f64 = rust.parse().unwrap_or(f64::NAN);
            if !v.is_finite() {
                store(state, Reason::delayed(INFINITY_NOT_ALLOWED));
                return None;
            }
            Some(Tag::Double(v))
        }
        _ => {
            store(state, Reason::delayed(EXPECTED_FLOAT_TYPE));
            None
        }
    }
}

/// `SnbtGrammar.ArrayPrefix`: the type its elements default to, and the others
/// allowed.
fn array_types(prefix: i64) -> (i64, &'static [i64]) {
    match prefix {
        BYTE => (BYTE, &[]),
        INT => (INT, &[BYTE, SHORT]),
        _ => (LONG, &[BYTE, SHORT, INT]),
    }
}

/// `ArrayPrefix.create(ops, entries, state)`.
fn create_array(prefix: i64, entries: &[Val], state: &mut State<'_>) -> Option<Tag> {
    let (default, others) = array_types(prefix);
    let mut numbers = Vec::new();
    for e in entries {
        let lit = IntegerLiteral::of(e);
        let kind = if lit.kind == NONE {
            default
        } else if lit.kind == default || others.contains(&lit.kind) {
            lit.kind
        } else {
            store(state, Reason::delayed(INVALID_ARRAY_ELEMENT_TYPE));
            return None;
        };
        let n = match lit.create(kind, state)? {
            Tag::Byte(v) => i64::from(v),
            Tag::Short(v) => i64::from(v),
            Tag::Int(v) => i64::from(v),
            Tag::Long(v) => v,
            _ => 0,
        };
        numbers.push(n);
    }
    Some(match prefix {
        BYTE => Tag::ByteArray(numbers.iter().map(|&n| n as i8).collect()),
        INT => Tag::IntArray(numbers.iter().map(|&n| n as i32).collect()),
        _ => Tag::LongArray(numbers),
    })
}

fn tag(t: Tag) -> Val {
    Val::Tag(Rc::new(t))
}

fn chars(c: &'static [char]) -> Term {
    Term::ch(c)
}

/// `SnbtGrammar.createParser`'s rules, put into `g`; the name of its top rule
/// (`literal`).
pub(super) fn build(g: &mut Grammar) -> Atom {
    let sign = g.atom("sign");
    g.put_complex(
        sign,
        Term::alt([
            Term::seq([chars(&['+']), Term::Marker(sign, Val::Int(PLUS))]),
            Term::seq([chars(&['-']), Term::Marker(sign, Val::Int(MINUS))]),
        ]),
        move |s| Some(s.scope.must(sign)),
    );
    let integer_suffix = g.atom("integer_suffix");
    let suffix = |signed: i64, kind: i64| {
        Term::Marker(
            integer_suffix,
            Val::Pair(Rc::new((Val::Int(signed), Val::Int(kind)))),
        )
    };
    let types = |signed: i64| {
        Term::alt([
            Term::seq([chars(&['b', 'B']), suffix(signed, BYTE)]),
            Term::seq([chars(&['s', 'S']), suffix(signed, SHORT)]),
            Term::seq([chars(&['i', 'I']), suffix(signed, INT)]),
            Term::seq([chars(&['l', 'L']), suffix(signed, LONG)]),
        ])
    };
    g.put_complex(
        integer_suffix,
        Term::alt([
            Term::seq([chars(&['u', 'U']), types(UNSIGNED)]),
            Term::seq([chars(&['s', 'S']), types(SIGNED)]),
            Term::seq([chars(&['b', 'B']), suffix(NONE, BYTE)]),
            Term::seq([chars(&['s', 'S']), suffix(NONE, SHORT)]),
            Term::seq([chars(&['i', 'I']), suffix(NONE, INT)]),
            Term::seq([chars(&['l', 'L']), suffix(NONE, LONG)]),
        ]),
        move |s| Some(s.scope.must(integer_suffix)),
    );
    let binary_numeral = g.atom("binary_numeral");
    g.put(
        binary_numeral,
        Rule::NumberRun {
            accept: binary_digit,
            no_value: EXPECTED_BINARY_NUMERAL,
            underscore: UNDERSCORE_NOT_ALLOWED,
        },
    );
    let decimal_numeral = g.atom("decimal_numeral");
    g.put(
        decimal_numeral,
        Rule::NumberRun {
            accept: decimal_digit,
            no_value: EXPECTED_DECIMAL_NUMERAL,
            underscore: UNDERSCORE_NOT_ALLOWED,
        },
    );
    let hex_numeral = g.atom("hex_numeral");
    g.put(
        hex_numeral,
        Rule::NumberRun {
            accept: hex_digit,
            no_value: EXPECTED_HEX_NUMERAL,
            underscore: UNDERSCORE_NOT_ALLOWED,
        },
    );
    let integer_literal = g.atom("integer_literal");
    g.put_complex(
        integer_literal,
        Term::seq([
            Term::opt(Term::named(sign)),
            Term::alt([
                Term::seq([
                    chars(&['0']),
                    Term::Cut,
                    Term::alt([
                        Term::seq([chars(&['x', 'X']), Term::Cut, Term::named(hex_numeral)]),
                        Term::seq([chars(&['b', 'B']), Term::named(binary_numeral)]),
                        Term::seq([
                            Term::named(decimal_numeral),
                            Term::Cut,
                            Term::Fail(Reason::delayed(LEADING_ZERO_NOT_ALLOWED)),
                        ]),
                        Term::Marker(decimal_numeral, Val::Str("0".into())),
                    ]),
                ]),
                Term::named(decimal_numeral),
            ]),
            Term::opt(Term::named(integer_suffix)),
        ]),
        move |s| {
            let suffix = s.scope.get(integer_suffix).cloned().unwrap_or(Val::Unit);
            let sign = s.scope.get(sign).map_or(PLUS, Val::int);
            if let Some(d) = s.scope.get(decimal_numeral) {
                return Some(IntegerLiteral::val(sign, DECIMAL, d.str(), &suffix));
            }
            if let Some(d) = s.scope.get(hex_numeral) {
                return Some(IntegerLiteral::val(sign, HEX, d.str(), &suffix));
            }
            let d = s.scope.must(binary_numeral);
            Some(IntegerLiteral::val(sign, BINARY, d.str(), &suffix))
        },
    );
    let float_type_suffix = g.atom("float_type_suffix");
    g.put_complex(
        float_type_suffix,
        Term::alt([
            Term::seq([
                chars(&['f', 'F']),
                Term::Marker(float_type_suffix, Val::Int(FLOAT)),
            ]),
            Term::seq([
                chars(&['d', 'D']),
                Term::Marker(float_type_suffix, Val::Int(DOUBLE)),
            ]),
        ]),
        move |s| Some(s.scope.must(float_type_suffix)),
    );
    let float_exponent_part = g.atom("float_exponent_part");
    g.put_complex(
        float_exponent_part,
        Term::seq([
            chars(&['e', 'E']),
            Term::opt(Term::named(sign)),
            Term::named(decimal_numeral),
        ]),
        move |s| {
            let sign = s.scope.get(sign).map_or(PLUS, Val::int);
            Some(Val::Pair(Rc::new((
                Val::Int(sign),
                s.scope.must(decimal_numeral),
            ))))
        },
    );
    let float_whole_part = g.atom("float_whole_part");
    let float_fraction_part = g.atom("float_fraction_part");
    let float_literal = g.atom("float_literal");
    g.put_complex(
        float_literal,
        Term::seq([
            Term::opt(Term::named(sign)),
            Term::alt([
                Term::seq([
                    Term::alias(decimal_numeral, float_whole_part),
                    chars(&['.']),
                    Term::Cut,
                    Term::opt(Term::alias(decimal_numeral, float_fraction_part)),
                    Term::opt(Term::named(float_exponent_part)),
                    Term::opt(Term::named(float_type_suffix)),
                ]),
                Term::seq([
                    chars(&['.']),
                    Term::Cut,
                    Term::alias(decimal_numeral, float_fraction_part),
                    Term::opt(Term::named(float_exponent_part)),
                    Term::opt(Term::named(float_type_suffix)),
                ]),
                Term::seq([
                    Term::alias(decimal_numeral, float_whole_part),
                    Term::named(float_exponent_part),
                    Term::Cut,
                    Term::opt(Term::named(float_type_suffix)),
                ]),
                Term::seq([
                    Term::alias(decimal_numeral, float_whole_part),
                    Term::opt(Term::named(float_exponent_part)),
                    Term::named(float_type_suffix),
                ]),
            ]),
        ]),
        move |s| {
            let sign = s.scope.get(sign).map_or(PLUS, Val::int);
            let whole = s.scope.get(float_whole_part).map(|v| v.str().to_owned());
            let fraction = s.scope.get(float_fraction_part).map(|v| v.str().to_owned());
            let exponent = s.scope.get(float_exponent_part).cloned();
            let kind = s.scope.get(float_type_suffix).map(Val::int);
            create_float(
                sign,
                whole.as_deref(),
                fraction.as_deref(),
                exponent.as_ref(),
                kind,
                s,
            )
            .map(tag)
        },
    );
    let hex = |g: &mut Grammar, name: &'static str, size: usize| {
        let a = g.atom(name);
        g.put(
            a,
            Rule::Greedy {
                min: size,
                max: size,
                accept: |c| c.is_ascii_hexdigit(),
                error: Reason::Delayed(EXPECTED_HEX_ESCAPE, vec![size.to_string()]),
            },
        );
        a
    };
    let string_hex_2 = hex(g, "string_hex_2", 2);
    let string_hex_4 = hex(g, "string_hex_4", 4);
    let string_hex_8 = hex(g, "string_hex_8", 8);
    let string_unicode_name = g.atom("string_unicode_name");
    g.put(
        string_unicode_name,
        Rule::Greedy {
            min: 1,
            max: usize::MAX,
            accept: unicode_name_char,
            error: Reason::delayed(INVALID_CHARACTER_NAME),
        },
    );
    let string_escape_sequence = g.atom("string_escape_sequence");
    let plain = |c: &'static [char], v: &str| {
        Term::seq([
            chars(c),
            Term::Marker(string_escape_sequence, Val::Str(v.into())),
        ])
    };
    g.put_complex(
        string_escape_sequence,
        Term::alt([
            plain(&['b'], "\u{8}"),
            plain(&['s'], " "),
            plain(&['t'], "\t"),
            plain(&['n'], "\n"),
            plain(&['f'], "\u{c}"),
            plain(&['r'], "\r"),
            plain(&['\\'], "\\"),
            plain(&['\''], "'"),
            plain(&['"'], "\""),
            Term::seq([chars(&['x']), Term::named(string_hex_2)]),
            Term::seq([chars(&['u']), Term::named(string_hex_4)]),
            Term::seq([chars(&['U']), Term::named(string_hex_8)]),
            Term::seq([
                chars(&['N']),
                chars(&['{']),
                Term::named(string_unicode_name),
                chars(&['}']),
            ]),
        ]),
        move |s| {
            if let Some(v) = s.scope.get_any(&[string_escape_sequence]) {
                return Some(v.clone());
            }
            if let Some(h) = s.scope.get_any(&[string_hex_2, string_hex_4, string_hex_8]) {
                let code = u32::from_str_radix(h.str(), 16).unwrap_or(u32::MAX);
                if code > 0x10_FFFF {
                    let arg = format!("U+{code:08X}");
                    store(s, Reason::Delayed(INVALID_CODEPOINT, vec![arg]));
                    return None;
                }
                // (A lone surrogate, which Java keeps, is a replacement character here.)
                let c = char::from_u32(code).unwrap_or('\u{FFFD}');
                return Some(Val::Str(c.to_string().into()));
            }
            // `Character.codePointOf`: the names are not kept here, so any name reads,
            // as a replacement character.
            Some(Val::Str("\u{FFFD}".into()))
        },
    );
    let string_plain_contents = g.atom("string_plain_contents");
    g.put(
        string_plain_contents,
        Rule::Greedy {
            min: 1,
            max: usize::MAX,
            accept: plain_string_char,
            error: Reason::delayed(INVALID_STRING_CONTENTS),
        },
    );
    let string_chunks = g.atom("string_chunks");
    let string_contents = g.atom("string_contents");
    let join = move |s: &mut State<'_>| {
        let parts = s.scope.must(string_chunks);
        let text: String = parts.list().iter().map(Val::str).collect();
        Some(Val::Str(text.into()))
    };
    let chunk = |g: &mut Grammar, name: &'static str, other: &'static [char], v: &'static str| {
        let a = g.atom(name);
        g.put_complex(
            a,
            Term::alt([
                Term::alias(string_plain_contents, string_contents),
                Term::seq([
                    chars(&['\\']),
                    Term::alias(string_escape_sequence, string_contents),
                ]),
                Term::seq([
                    chars(other),
                    Term::Marker(string_contents, Val::Str(v.into())),
                ]),
            ]),
            move |s| Some(s.scope.must(string_contents)),
        );
        a
    };
    let single_chunk = chunk(g, "single_quoted_string_chunk", &['"'], "\"");
    let single_contents = g.atom("single_quoted_string_contents");
    g.put_complex(
        single_contents,
        Term::Repeated {
            rule: single_chunk,
            list: string_chunks,
            min: 0,
        },
        join,
    );
    let double_chunk = chunk(g, "double_quoted_string_chunk", &['\''], "'");
    let double_contents = g.atom("double_quoted_string_contents");
    g.put_complex(
        double_contents,
        Term::Repeated {
            rule: double_chunk,
            list: string_chunks,
            min: 0,
        },
        join,
    );
    let quoted_string_literal = g.atom("quoted_string_literal");
    g.put_complex(
        quoted_string_literal,
        Term::alt([
            Term::seq([
                chars(&['"']),
                Term::Cut,
                Term::opt(Term::alias(double_contents, string_contents)),
                chars(&['"']),
            ]),
            Term::seq([
                chars(&['\'']),
                Term::opt(Term::alias(single_contents, string_contents)),
                chars(&['\'']),
            ]),
        ]),
        // (`getOrThrow`: an empty string leaves no value, and vanilla throws; the rule
        // is only read where the input has the quotes, so "" gives "".)
        move |s| {
            Some(
                s.scope
                    .get(string_contents)
                    .cloned()
                    .unwrap_or(Val::Str("".into())),
            )
        },
    );
    let unquoted_string = g.atom("unquoted_string");
    g.put(
        unquoted_string,
        Rule::Unquoted {
            min: 1,
            error: EXPECTED_UNQUOTED_STRING,
        },
    );
    let literal = g.atom("literal");
    let argument_list = g.atom("arguments");
    g.put_complex(
        argument_list,
        Term::RepeatedSep {
            rule: literal,
            list: argument_list,
            sep: Box::new(chars(&[','])),
            min: 0,
            trailing: true,
        },
        move |s| Some(s.scope.must(argument_list)),
    );
    let unquoted_string_or_builtin = g.atom("unquoted_string_or_builtin");
    g.put_complex(
        unquoted_string_or_builtin,
        Term::seq([
            Term::named(unquoted_string),
            Term::opt(Term::seq([
                chars(&['(']),
                Term::named(argument_list),
                chars(&[')']),
            ])),
        ]),
        move |s| {
            let contents = s.scope.must(unquoted_string).str().to_owned();
            let first = contents.chars().next();
            if first.is_none_or(can_start_number) {
                let at = s.cursor;
                s.store(
                    at,
                    Supply::Values(BUILTIN_IDS),
                    Reason::delayed(INVALID_UNQUOTED_START),
                );
                return None;
            }
            if let Some(arguments) = s.scope.get(argument_list).cloned() {
                let arguments = arguments.list();
                return match (contents.as_str(), arguments.len()) {
                    ("bool", 1) => builtin_bool(&arguments[0], s),
                    ("uuid", 1) => builtin_uuid(&arguments[0], s),
                    (name, n) => {
                        store(
                            s,
                            Reason::Delayed(NO_SUCH_OPERATION, vec![format!("{name}/{n}")]),
                        );
                        None
                    }
                };
            }
            if contents.eq_ignore_ascii_case("true") {
                Some(tag(Tag::Byte(1)))
            } else if contents.eq_ignore_ascii_case("false") {
                Some(tag(Tag::Byte(0)))
            } else {
                Some(tag(Tag::String(contents)))
            }
        },
    );
    let map_key = g.atom("map_key");
    g.put_complex(
        map_key,
        Term::alt([
            Term::named(quoted_string_literal),
            Term::named(unquoted_string),
        ]),
        move |s| {
            s.scope
                .get_any(&[quoted_string_literal, unquoted_string])
                .cloned()
        },
    );
    let map_entry = g.atom("map_entry");
    g.put_complex(
        map_entry,
        Term::seq([Term::named(map_key), chars(&[':']), Term::named(literal)]),
        move |s| {
            let key = s.scope.must(map_key);
            if key.str().is_empty() {
                store(s, Reason::delayed(EMPTY_KEY));
                return None;
            }
            Some(Val::Pair(Rc::new((key, s.scope.must(literal)))))
        },
    );
    let map_entries = g.atom("map_entries");
    g.put_complex(
        map_entries,
        Term::RepeatedSep {
            rule: map_entry,
            list: map_entries,
            sep: Box::new(chars(&[','])),
            min: 0,
            trailing: true,
        },
        move |s| Some(s.scope.must(map_entries)),
    );
    let map_literal = g.atom("map_literal");
    g.put_complex(
        map_literal,
        Term::seq([chars(&['{']), Term::named(map_entries), chars(&['}'])]),
        move |s| {
            let mut c = Compound::new();
            for e in s.scope.must(map_entries).list() {
                if let Val::Pair(p) = e
                    && let Some(t) = p.1.tag()
                {
                    c.put(p.0.str(), t.clone());
                }
            }
            Some(tag(Tag::Compound(c)))
        },
    );
    let list_entries = g.atom("list_entries");
    g.put_complex(
        list_entries,
        Term::RepeatedSep {
            rule: literal,
            list: list_entries,
            sep: Box::new(chars(&[','])),
            min: 0,
            trailing: true,
        },
        move |s| Some(s.scope.must(list_entries)),
    );
    let array_prefix = g.atom("array_prefix");
    g.put_complex(
        array_prefix,
        Term::alt([
            Term::seq([chars(&['B']), Term::Marker(array_prefix, Val::Int(BYTE))]),
            Term::seq([chars(&['L']), Term::Marker(array_prefix, Val::Int(LONG))]),
            Term::seq([chars(&['I']), Term::Marker(array_prefix, Val::Int(INT))]),
        ]),
        move |s| Some(s.scope.must(array_prefix)),
    );
    let int_array_entries = g.atom("int_array_entries");
    g.put_complex(
        int_array_entries,
        Term::RepeatedSep {
            rule: integer_literal,
            list: int_array_entries,
            sep: Box::new(chars(&[','])),
            min: 0,
            trailing: true,
        },
        move |s| Some(s.scope.must(int_array_entries)),
    );
    let list_literal = g.atom("list_literal");
    g.put_complex(
        list_literal,
        Term::seq([
            chars(&['[']),
            Term::alt([
                Term::seq([
                    Term::named(array_prefix),
                    chars(&[';']),
                    Term::named(int_array_entries),
                ]),
                Term::named(list_entries),
            ]),
            chars(&[']']),
        ]),
        move |s| {
            if let Some(prefix) = s.scope.get(array_prefix).map(Val::int) {
                let entries = s.scope.must(int_array_entries);
                return create_array(prefix, entries.list(), s).map(tag);
            }
            let entries = s.scope.must(list_entries);
            let list: Vec<Tag> = entries
                .list()
                .iter()
                .filter_map(|v| v.tag().cloned())
                .collect();
            Some(tag(Tag::List(list)))
        },
    );
    const NUMBER_LOOKAHEAD: Term = Term::Chars(&[], Accept::By(can_start_number));
    g.put_complex(
        literal,
        Term::alt([
            Term::seq([
                Term::ahead(NUMBER_LOOKAHEAD),
                Term::alt([
                    Term::alias(float_literal, literal),
                    Term::named(integer_literal),
                ]),
            ]),
            Term::seq([
                Term::ahead(chars(&['"', '\''])),
                Term::Cut,
                Term::named(quoted_string_literal),
            ]),
            Term::seq([
                Term::ahead(chars(&['{'])),
                Term::Cut,
                Term::alias(map_literal, literal),
            ]),
            Term::seq([
                Term::ahead(chars(&['['])),
                Term::Cut,
                Term::alias(list_literal, literal),
            ]),
            Term::alias(unquoted_string_or_builtin, literal),
        ]),
        move |s| {
            if let Some(q) = s.scope.get(quoted_string_literal) {
                return Some(tag(Tag::String(q.str().to_owned())));
            }
            if let Some(i) = s.scope.get(integer_literal).cloned() {
                let lit = IntegerLiteral::of(&i);
                let kind = if lit.kind == NONE { INT } else { lit.kind };
                return lit.create(kind, s).map(tag);
            }
            Some(s.scope.must(literal))
        },
    );
    literal
}

/// `SnbtOperations`' `bool`: a number (not zero) or a boolean.
fn builtin_bool(arg: &Val, s: &mut State<'_>) -> Option<Val> {
    let value = match arg.tag() {
        Some(Tag::Byte(v)) => f64::from(*v),
        Some(Tag::Short(v)) => f64::from(*v),
        Some(Tag::Int(v)) => f64::from(*v),
        Some(Tag::Long(v)) => *v as f64,
        Some(Tag::Float(v)) => f64::from(*v),
        Some(Tag::Double(v)) => *v,
        _ => {
            store(s, Reason::delayed(EXPECTED_NUMBER_OR_BOOLEAN));
            return None;
        }
    };
    Some(tag(Tag::Byte(i8::from(value != 0.0))))
}

/// `SnbtOperations`' `uuid`: a string `UUID.fromString` reads, as four ints.
fn builtin_uuid(arg: &Val, s: &mut State<'_>) -> Option<Val> {
    let uuid = match arg.tag() {
        Some(Tag::String(text)) => super::selector::java_uuid(text),
        _ => None,
    };
    let Some(uuid) = uuid else {
        store(s, Reason::delayed(EXPECTED_STRING_UUID));
        return None;
    };
    let ints = (0..4)
        .rev()
        .map(|i| (uuid >> (32 * i)) as u32 as i32)
        .collect();
    Some(tag(Tag::IntArray(ints)))
}

thread_local! {
    static GRAMMAR: Rc<Grammar> = {
        let mut g = Grammar::new();
        g.top = build(&mut g);
        Rc::new(g)
    };
}

/// The SNBT grammar (`SnbtGrammar.createParser(NbtOps.INSTANCE)`).
pub(super) fn grammar() -> Rc<Grammar> {
    GRAMMAR.with(Rc::clone)
}

/// `TagParser.parseAsArgument`: a value, the cursor left after it.
pub(super) fn parse_as_argument(input: &[char], cursor: &mut usize) -> Result<Tag, CommandError> {
    let v = grammar().parse_for_commands(input, cursor, &NoLookups)?;
    Ok(v.tag().cloned().unwrap_or(Tag::Byte(0)))
}

/// `TagParser.parseCompoundAsArgument`: a value that must be a compound (the error
/// after it if it is not).
pub(super) fn parse_compound_as_argument(
    input: &[char],
    cursor: &mut usize,
) -> Result<Compound, CommandError> {
    match parse_as_argument(input, cursor)? {
        Tag::Compound(c) => Ok(c),
        _ => Err(CommandError::at(EXPECTED_COMPOUND, &[], *cursor)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> (Result<Tag, CommandError>, usize) {
        let chars: Vec<char> = text.chars().collect();
        let mut cursor = 0;
        (parse_as_argument(&chars, &mut cursor), cursor)
    }

    #[test]
    fn values_read_as_nbt_ops_makes_them() {
        let (tag, end) = read(
            "{a:1b,b:[I;1,2s],c:'x\\ty',d:bool(2),e:uuid(\"0123abcd-0000-4000-8000-00000000beef\"),f:0xFFub,g:-1.5e1f,h:[],i:TRUE} rest",
        );
        assert_eq!(end, 114);
        let Ok(Tag::Compound(c)) = tag else {
            panic!("{tag:?}")
        };
        assert_eq!(c.get("a"), Some(&Tag::Byte(1)));
        assert_eq!(c.get("b"), Some(&Tag::IntArray(vec![1, 2])));
        assert_eq!(c.get("c"), Some(&Tag::String("x\ty".into())));
        assert_eq!(c.get("d"), Some(&Tag::Byte(1)));
        assert_eq!(
            c.get("e"),
            Some(&Tag::IntArray(vec![
                0x0123_abcd,
                0x4000,
                -0x8000_0000,
                0xbeef
            ]))
        );
        assert_eq!(c.get("f"), Some(&Tag::Byte(-1)));
        assert_eq!(c.get("g"), Some(&Tag::Float(-15.0)));
        assert_eq!(c.get("h"), Some(&Tag::List(Vec::new())));
        assert_eq!(c.get("i"), Some(&Tag::Byte(1)));
    }

    #[test]
    fn a_compound_argument_must_be_one_after_it_reads() {
        let chars: Vec<char> = "12 x".chars().collect();
        let mut cursor = 0;
        let e = parse_compound_as_argument(&chars, &mut cursor).unwrap_err();
        assert_eq!((e.key, e.cursor), (EXPECTED_COMPOUND, Some(2)));
        let (e, _) = read("[B;1,2L]");
        let e = e.unwrap_err();
        assert_eq!(
            (e.key, e.cursor),
            ("snbt.parser.invalid_array_element_type", Some(8))
        );
    }
}
