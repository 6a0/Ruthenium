//! Brigadier's `StringReader` over a command's characters, with the exceptions it
//! throws as `BrigadierExceptions` words them.

use super::error::CommandError;

/// `Character.isWhitespace`.
pub fn java_whitespace(c: char) -> bool {
    crate::chat::java_whitespace(c)
}

/// `StringReader`: the characters and where it is in them.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
    pub chars: &'a [char],
    pub cursor: usize,
}

impl<'a> Reader<'a> {
    pub fn new(chars: &'a [char], cursor: usize) -> Reader<'a> {
        Reader { chars, cursor }
    }

    /// `canRead(n)`.
    pub fn can_read_n(&self, n: usize) -> bool {
        self.cursor + n <= self.chars.len()
    }

    /// `canRead()`.
    pub fn can_read(&self) -> bool {
        self.can_read_n(1)
    }

    pub fn peek(&self) -> char {
        self.chars[self.cursor]
    }

    /// `peek(offset)`.
    pub fn peek_at(&self, offset: usize) -> char {
        self.chars[self.cursor + offset]
    }

    /// Whether the next character is `c`.
    pub fn at(&self, c: char) -> bool {
        self.can_read() && self.peek() == c
    }

    pub fn read(&mut self) -> char {
        let c = self.chars[self.cursor];
        self.cursor += 1;
        c
    }

    pub fn skip(&mut self) {
        self.cursor += 1;
    }

    /// `getRemainingLength`.
    pub fn remaining_len(&self) -> usize {
        self.chars.len().saturating_sub(self.cursor)
    }

    /// `getRemaining`.
    pub fn remaining(&self) -> String {
        self.chars[self.cursor.min(self.chars.len())..]
            .iter()
            .collect()
    }

    /// The characters from `start` to the cursor.
    pub fn since(&self, start: usize) -> String {
        self.chars[start..self.cursor].iter().collect()
    }

    /// An exception with the message `key` at the cursor (`createWithContext(reader, ...)`).
    pub fn error(&self, key: &'static str, args: &[&str]) -> CommandError {
        CommandError::at(key, args, self.cursor)
    }

    pub fn skip_whitespace(&mut self) {
        while self.can_read() && java_whitespace(self.peek()) {
            self.skip();
        }
    }

    /// The characters a number may have (`isAllowedNumber`).
    fn number_chars(&mut self) -> (usize, String) {
        let start = self.cursor;
        while self.can_read() && matches!(self.peek(), '0'..='9' | '.' | '-') {
            self.skip();
        }
        (start, self.since(start))
    }

    /// `readInt`.
    pub fn read_int(&mut self) -> Result<i32, CommandError> {
        let (start, s) = self.number_chars();
        if s.is_empty() {
            return Err(self.error("parsing.int.expected", &[]));
        }
        java_int(&s).ok_or_else(|| {
            self.cursor = start;
            self.error("parsing.int.invalid", &[&s])
        })
    }

    /// `readLong`.
    pub fn read_long(&mut self) -> Result<i64, CommandError> {
        let (start, s) = self.number_chars();
        if s.is_empty() {
            return Err(self.error("parsing.long.expected", &[]));
        }
        java_long(&s).ok_or_else(|| {
            self.cursor = start;
            self.error("parsing.long.invalid", &[&s])
        })
    }

    /// `readDouble`.
    pub fn read_double(&mut self) -> Result<f64, CommandError> {
        let (start, s) = self.number_chars();
        if s.is_empty() {
            return Err(self.error("parsing.double.expected", &[]));
        }
        java_double(&s).ok_or_else(|| {
            self.cursor = start;
            self.error("parsing.double.invalid", &[&s])
        })
    }

    /// `readFloat`.
    pub fn read_float(&mut self) -> Result<f32, CommandError> {
        let (start, s) = self.number_chars();
        if s.is_empty() {
            return Err(self.error("parsing.float.expected", &[]));
        }
        java_double(&s).map(|v| v as f32).ok_or_else(|| {
            self.cursor = start;
            self.error("parsing.float.invalid", &[&s])
        })
    }

    /// `readUnquotedString`.
    pub fn read_unquoted(&mut self) -> String {
        let start = self.cursor;
        while self.can_read() && unquoted_char(self.peek()) {
            self.skip();
        }
        self.since(start)
    }

    /// `readQuotedString`.
    pub fn read_quoted(&mut self) -> Result<String, CommandError> {
        if !self.can_read() {
            return Ok(String::new());
        }
        let next = self.peek();
        if next != '"' && next != '\'' {
            return Err(self.error("parsing.quote.expected.start", &[]));
        }
        self.skip();
        self.read_until(next)
    }

    /// `readStringUntil`: to the closing quote, a backslash escaping it or itself.
    pub fn read_until(&mut self, terminator: char) -> Result<String, CommandError> {
        let mut out = String::new();
        let mut escaped = false;
        while self.can_read() {
            let c = self.read();
            if escaped {
                if c != terminator && c != '\\' {
                    self.cursor -= 1;
                    return Err(self.error("parsing.quote.escape", &[&c.to_string()]));
                }
                out.push(c);
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == terminator {
                return Ok(out);
            } else {
                out.push(c);
            }
        }
        Err(self.error("parsing.quote.expected.end", &[]))
    }

    /// `readString`: quoted, or a word.
    pub fn read_string(&mut self) -> Result<String, CommandError> {
        if !self.can_read() {
            return Ok(String::new());
        }
        let next = self.peek();
        if next == '"' || next == '\'' {
            self.skip();
            return self.read_until(next);
        }
        Ok(self.read_unquoted())
    }

    /// `readBoolean`.
    pub fn read_boolean(&mut self) -> Result<bool, CommandError> {
        let start = self.cursor;
        let value = self.read_string()?;
        match value.as_str() {
            "" => Err(self.error("parsing.bool.expected", &[])),
            "true" => Ok(true),
            "false" => Ok(false),
            _ => {
                self.cursor = start;
                Err(self.error("parsing.bool.invalid", &[&value]))
            }
        }
    }

    /// `expect(c)`.
    pub fn expect(&mut self, c: char) -> Result<(), CommandError> {
        if self.at(c) {
            self.skip();
            Ok(())
        } else {
            Err(self.error("parsing.expected", &[&c.to_string()]))
        }
    }

    /// `Identifier.read`: the characters an identifier may have, which must make
    /// one; its text, `minecraft:` added when it names no namespace.
    pub fn read_identifier(&mut self) -> Result<String, CommandError> {
        let start = self.cursor;
        while self.can_read() && identifier_char(self.peek()) {
            self.skip();
        }
        let raw = self.since(start);
        identifier(&raw).ok_or_else(|| {
            self.cursor = start;
            self.error("argument.id.invalid", &[])
        })
    }
}

/// `isAllowedInUnquotedString`.
pub fn unquoted_char(c: char) -> bool {
    matches!(c, '0'..='9' | 'A'..='Z' | 'a'..='z' | '_' | '-' | '.' | '+')
}

/// `Identifier.isAllowedInIdentifier`.
pub fn identifier_char(c: char) -> bool {
    matches!(c, '0'..='9' | 'a'..='z' | '_' | ':' | '/' | '.' | '-')
}

/// `Identifier.parse` (`bySeparator(':')`): the identifier's full text, or `None` where
/// it throws.
pub fn identifier(raw: &str) -> Option<String> {
    let path_ok = |p: &str| {
        p.chars()
            .all(|c| matches!(c, '_' | '-' | 'a'..='z' | '0'..='9' | '/' | '.'))
    };
    let namespace_ok = |n: &str| {
        n != ".."
            && n.chars()
                .all(|c| matches!(c, '_' | '-' | 'a'..='z' | '0'..='9' | '.'))
    };
    match raw.split_once(':') {
        Some(("", path)) => path_ok(path).then(|| format!("minecraft:{path}")),
        Some((namespace, path)) => {
            (namespace_ok(namespace) && path_ok(path)).then(|| raw.to_owned())
        }
        None => path_ok(raw).then(|| format!("minecraft:{raw}")),
    }
}

/// `Integer.parseInt` of the characters a number may have.
pub fn java_int(s: &str) -> Option<i32> {
    if s.starts_with('+') {
        return None;
    }
    s.parse().ok()
}

/// `Long.parseLong`.
pub fn java_long(s: &str) -> Option<i64> {
    if s.starts_with('+') {
        return None;
    }
    s.parse().ok()
}

/// `Double.parseDouble` of digits, dots and minus signs: an optional sign, digits with
/// at most one dot and at least one digit.
pub fn java_double(s: &str) -> Option<f64> {
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.is_empty()
        || body.starts_with('-')
        || !body.chars().any(|c| c.is_ascii_digit())
        || body.chars().filter(|&c| c == '.').count() > 1
        || body.contains('-')
    {
        return None;
    }
    s.parse().ok()
}

/// `Float.toString` / `Double.toString`: plain from 10^-3 up to 10^7, else
/// `d.dddE±n`, with the fewest digits that read back as the same value.
pub fn java_float_string(v: f64, single: bool) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let sci = if single {
        format!("{:e}", v as f32)
    } else {
        format!("{v:e}")
    };
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (neg, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mantissa),
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if (-3..7).contains(&exp) {
        if exp < 0 {
            out.push_str("0.");
            for _ in 0..(-exp - 1) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                out.push_str(&digits);
                for _ in digits.len()..int_len {
                    out.push('0');
                }
                out.push_str(".0");
            } else {
                out.push_str(&digits[..int_len]);
                out.push('.');
                out.push_str(&digits[int_len..]);
            }
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        out.push_str(if digits.len() > 1 { &digits[1..] } else { "0" });
        out.push('E');
        out.push_str(&exp.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_javas_parsers_read_them() {
        for (s, ok) in [
            ("1", true),
            ("-1", true),
            ("1.", true),
            (".5", true),
            ("-.5", true),
            ("1.2.3", false),
            ("-", false),
            (".", false),
            ("--1", false),
            ("1-2", false),
            ("-0.0", true),
        ] {
            assert_eq!(java_double(s).is_some(), ok, "{s}");
        }
        assert_eq!(java_int("2147483648"), None);
        assert_eq!(java_int("-2147483648"), Some(i32::MIN));
        assert_eq!(java_int("1.0"), None);
    }

    #[test]
    fn floats_print_as_java_prints_them() {
        for (v, single, s) in [
            (1.0, false, "1.0"),
            (0.001, false, "0.001"),
            (0.0001, false, "1.0E-4"),
            (1e7, false, "1.0E7"),
            (1234567.0, false, "1234567.0"),
            (-2.5, true, "-2.5"),
            (0.1, true, "0.1"),
            (f64::from(f32::MAX), true, "3.4028235E38"),
            (f64::MAX, false, "1.7976931348623157E308"),
        ] {
            assert_eq!(java_float_string(v, single), s);
        }
    }

    #[test]
    fn identifiers_take_the_default_namespace() {
        assert_eq!(identifier("stone").as_deref(), Some("minecraft:stone"));
        assert_eq!(identifier(":stone").as_deref(), Some("minecraft:stone"));
        assert_eq!(identifier("").as_deref(), Some("minecraft:"));
        assert_eq!(identifier("a:b/c").as_deref(), Some("a:b/c"));
        assert_eq!(identifier("a:b:c"), None);
        assert_eq!(identifier("a/b:c"), None);
        assert_eq!(identifier("..:x"), None);
    }
}
