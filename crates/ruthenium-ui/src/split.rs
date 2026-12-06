//! Styled text in lines no wider than a width, as vanilla's `StringSplitter.splitLines`
//! makes them (StringSplitter.java:190, its `LineBreakFinder` at :303): a line ends at a
//! newline, else at the last space before the text grows too wide (the space is left
//! out), else before the character that made it too wide. One character with width
//! always fits on a line, and characters without width never begin an overflow. Used
//! with vanilla's font by the HUD and with the menus' own font by the server list.

use ruthenium_protocol::text::Style;

/// A line's characters, and whether it goes on from the one before it (broken for its
/// width, not at a newline).
pub(crate) type SplitLine = (Vec<(char, Style)>, bool);

/// `chars` in lines at most `max` wide (at least 1, as vanilla's `LineBreakFinder`
/// takes it), `width` measuring a character in its style; no more than `limit` lines
/// are made, and nothing is measured past the last of them.
pub(crate) fn split_lines(
    chars: &[(char, Style)],
    max: f32,
    limit: usize,
    mut width: impl FnMut(char, &Style) -> f32,
) -> Vec<SplitLine> {
    let max = max.max(1.0);
    let mut lines = Vec::new();
    let mut rest = chars;
    let (mut wrapped, mut new_line) = (false, false);
    'lines: while lines.len() < limit {
        let (mut taken, mut wide) = (0.0f32, false);
        let mut space = None;
        for (i, (c, style)) in rest.iter().enumerate() {
            let end = if *c == '\n' {
                Some(i)
            } else {
                if *c == ' ' {
                    space = Some(i);
                }
                let advance = width(*c, style);
                taken += advance;
                // What has no width never begins an overflow, and one character
                // always fits.
                let over = wide && taken > max;
                wide |= advance != 0.0;
                over.then(|| space.unwrap_or(i))
            };
            if let Some(end) = end {
                let at = rest[end].0;
                new_line = at == '\n';
                let skipped = usize::from(new_line || at == ' ');
                lines.push((rest[..end].to_vec(), wrapped));
                wrapped = !new_line;
                rest = &rest[end + skipped..];
                continue 'lines;
            }
        }
        if !rest.is_empty() {
            lines.push((rest.to_vec(), wrapped));
        } else if new_line {
            lines.push((Vec::new(), false));
        }
        break;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> Vec<(char, Style)> {
        s.chars().map(|c| (c, Style::default())).collect()
    }

    fn shown(lines: &[SplitLine]) -> Vec<String> {
        lines
            .iter()
            .map(|(l, _)| l.iter().map(|c| c.0).collect())
            .collect()
    }

    /// Every character one unit wide, a combining mark none.
    fn unit(c: char, _: &Style) -> f32 {
        if c == '\u{301}' { 0.0 } else { 1.0 }
    }

    #[test]
    fn lines_break_at_newlines_spaces_and_where_a_word_overflows() {
        let lines = split_lines(&plain("aaa bbb\ncc dddddd"), 4.0, usize::MAX, unit);
        assert_eq!(shown(&lines), ["aaa", "bbb", "cc", "dddd", "dd"]);
        let wrapped: Vec<bool> = lines.iter().map(|l| l.1).collect();
        assert_eq!(wrapped, [false, true, false, true, true]);
        // A newline at the end begins an empty line; a space there doesn't.
        assert_eq!(
            shown(&split_lines(&plain("a\n"), 4.0, usize::MAX, unit)),
            ["a", ""]
        );
        assert_eq!(
            shown(&split_lines(&plain("aaaa "), 4.0, usize::MAX, unit)),
            ["aaaa"]
        );
        // A mark without width stays with its letter, past the width.
        let lines = split_lines(&plain("abcde\u{301}f"), 5.0, usize::MAX, unit);
        assert_eq!(shown(&lines), ["abcde\u{301}", "f"]);
        // Less than one unit wide is one unit wide: a character a line.
        assert_eq!(split_lines(&plain("abc"), 0.0, usize::MAX, unit).len(), 3);
    }

    #[test]
    fn styles_carry_across_a_break_and_the_limit_stops_measuring() {
        let gold = Style {
            color: Some(0xFFAA00),
            bold: true,
            ..Style::default()
        };
        let mut chars = plain("ab ");
        chars.extend("cdefgh".chars().map(|c| (c, gold)));
        let lines = split_lines(&chars, 4.0, usize::MAX, unit);
        assert_eq!(shown(&lines), ["ab", "cdef", "gh"]);
        assert!(lines[1].0.iter().chain(&lines[2].0).all(|c| c.1 == gold));
        let mut measured = 0;
        let two = split_lines(&plain(&"word ".repeat(1000)), 9.0, 2, |c, s| {
            measured += 1;
            unit(c, s)
        });
        assert_eq!(shown(&two), ["word word", "word word"]);
        assert!(measured < 30, "{measured}");
    }
}
