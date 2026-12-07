//! Styled text in lines no wider than a width, as vanilla's `StringSplitter.splitLines`
//! makes them (StringSplitter.java:190, its `LineBreakFinder` at :303): a line ends at a
//! newline, else at the last space before the text grows too wide (the space is left
//! out), else before the character that made it too wide. One character with width
//! always fits on a line, and characters without width never begin an overflow. Used
//! with vanilla's font by the HUD ([`split_lines`], each character measured alone, as
//! vanilla's font measures), and with the menus' own font by the server list
//! ([`measure_split_lines`], the characters measured together, as that font sets them).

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
    split_by(chars, limit, |rest| {
        line_end(rest, max, |i| width(rest[i].0, &rest[i].1))
    })
}

/// [`split_lines`] for a font that sets characters together (kerning, a word set in one
/// fallback font): `advances(rest, n, out)` puts in `out` the advances of at least the
/// first `n` characters of `rest` (or all of them) as they are set from a line's start,
/// and `drawn(line)` is a line's width as it is drawn. A line is broken where those
/// advances say, as vanilla breaks it; should it still be drawn wider than `max` (the
/// kerning across a break), it is broken as if its last character had overflowed, until
/// it fits or is one character.
pub(crate) fn measure_split_lines(
    chars: &[(char, Style)],
    max: f32,
    limit: usize,
    mut advances: impl FnMut(&[(char, Style)], usize, &mut Vec<f32>),
    mut drawn: impl FnMut(&[(char, Style)]) -> f32,
) -> Vec<SplitLine> {
    let max = max.max(1.0);
    let mut measured = Vec::new();
    split_by(chars, limit, |rest| {
        // Measured a stretch at a time, longer until the line ends inside it.
        let mut n = 32;
        let mut end = loop {
            advances(rest, n, &mut measured);
            let known = measured.len().min(rest.len());
            match line_end(&rest[..known], max, |i| measured[i]) {
                Some(end) => break Some(end),
                None if known == rest.len() => break None,
                None => n = n.max(known) * 2,
            }
        };
        loop {
            let len = end.unwrap_or(rest.len());
            if len <= 1 || drawn(&rest[..len]) <= max {
                break end;
            }
            let over = len - 1;
            end = Some(
                rest[..over]
                    .iter()
                    .rposition(|c| c.0 == ' ')
                    .unwrap_or(over),
            );
        }
    })
}

/// `chars` in at most `limit` lines, `end(rest)` saying where the line at the start of
/// `rest` ends (see [`line_end`]).
fn split_by(
    chars: &[(char, Style)],
    limit: usize,
    mut end: impl FnMut(&[(char, Style)]) -> Option<usize>,
) -> Vec<SplitLine> {
    let mut lines = Vec::new();
    let mut rest = chars;
    let (mut wrapped, mut new_line) = (false, false);
    while lines.len() < limit {
        let Some(end) = end(rest) else {
            if !rest.is_empty() {
                lines.push((rest.to_vec(), wrapped));
            } else if new_line {
                lines.push((Vec::new(), false));
            }
            break;
        };
        let at = rest[end].0;
        new_line = at == '\n';
        let skipped = usize::from(new_line || at == ' ');
        lines.push((rest[..end].to_vec(), wrapped));
        wrapped = !new_line;
        rest = &rest[end + skipped..];
    }
    lines
}

/// Where the line at the start of `rest` ends, `width(i)` measuring its `i`-th
/// character: at a newline, at the last space before the character that makes it wider
/// than `max`, or else at that character; none if all of `rest` fits (`LineBreakFinder`).
fn line_end(
    rest: &[(char, Style)],
    max: f32,
    mut width: impl FnMut(usize) -> f32,
) -> Option<usize> {
    let (mut taken, mut wide) = (0.0f32, false);
    let mut space = None;
    for (i, (c, _)) in rest.iter().enumerate() {
        if *c == '\n' {
            return Some(i);
        }
        if *c == ' ' {
            space = Some(i);
        }
        let advance = width(i);
        taken += advance;
        // What has no width never begins an overflow, and one character always fits.
        let over = wide && taken > max;
        wide |= advance != 0.0;
        if over {
            return Some(space.unwrap_or(i));
        }
    }
    None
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
    /// Advances that don't depend on their neighbours, a stretch at a time (exactly as
    /// many as asked for).
    fn units(rest: &[(char, Style)], n: usize, out: &mut Vec<f32>) {
        out.clear();
        out.extend(rest.iter().take(n).map(|c| unit(c.0, &c.1)));
    }

    fn units_drawn(line: &[(char, Style)]) -> f32 {
        line.iter().map(|c| unit(c.0, &c.1)).sum()
    }

    /// Measured together with advances that don't depend on their neighbours, lines
    /// break as they do measured a character at a time.
    #[test]
    fn measured_together_without_context_lines_break_as_alone() {
        let long = "word ".repeat(100);
        let cases = [
            ("aaa bbb\ncc dddddd", 4.0),
            ("a\n", 4.0),
            ("aaaa ", 4.0),
            ("abcde\u{301}f", 5.0),
            ("abc", 0.0),
            ("ab  cd   ef", 3.0),
            (" lead", 2.0),
            (long.as_str(), 9.0),
            ("", 3.0),
        ];
        for (text, max) in cases {
            let chars = plain(text);
            for limit in [1, 2, usize::MAX] {
                let alone = split_lines(&chars, max, limit, unit);
                let together = measure_split_lines(&chars, max, limit, units, units_drawn);
                assert_eq!(together, alone, "{text:?} {limit}");
            }
        }
    }

    /// A word with a 'W' is set in a font twice as wide (each of its letters two
    /// units), as a menu font sets a word Nunito lacks a letter of in a fallback font.
    fn in_words(rest: &[(char, Style)], n: usize, out: &mut Vec<f32>) {
        out.clear();
        let mut end = n.min(rest.len());
        while end < rest.len() && !rest[end].0.is_whitespace() {
            end += 1;
        }
        for word in rest[..end].chunk_by(|a, b| a.0.is_whitespace() == b.0.is_whitespace()) {
            let wide = word.iter().any(|c| c.0 == 'W');
            out.extend(word.iter().map(|_| if wide { 2.0 } else { 1.0 }));
        }
    }

    fn in_words_drawn(line: &[(char, Style)]) -> f32 {
        let mut v = Vec::new();
        in_words(line, line.len(), &mut v);
        v.iter().sum()
    }

    /// A word's letters are measured in the font the word is set in, not each in its
    /// own; the rest of a broken word, on its own line, as it is set there.
    #[test]
    fn words_are_measured_as_they_are_set() {
        let chars = plain("aa Wbb");
        let together = measure_split_lines(&chars, 7.0, usize::MAX, in_words, in_words_drawn);
        assert_eq!(shown(&together), ["aa", "Wbb"]);
        // Each letter alone, only the W is wide: the line fits by that measure, and is
        // drawn wider than the column.
        let alone = split_lines(
            &chars,
            7.0,
            usize::MAX,
            |c, _| if c == 'W' { 2.0 } else { 1.0 },
        );
        assert_eq!(shown(&alone), ["aa Wbb"]);
        assert_eq!(in_words_drawn(&alone[0].0), 9.0);
        // Broken inside the wide word, the rest of it is narrow on its own line.
        let broken = measure_split_lines(
            &plain("Wbbbbbb x"),
            6.0,
            usize::MAX,
            in_words,
            in_words_drawn,
        );
        assert_eq!(shown(&broken), ["Wbb", "bbbb x"]);
        for (line, _) in together.iter().chain(&broken) {
            assert!(in_words_drawn(line) <= 7.0);
        }
    }

    /// A line still drawn wider than the column than its advances said (the kerning
    /// across the break) is broken again, at the space before its last character.
    #[test]
    fn a_line_drawn_too_wide_is_broken_sooner() {
        // A line ending in 'x' is drawn half a unit wider.
        let drawn = |line: &[(char, Style)]| {
            units_drawn(line)
                + if line.last().is_some_and(|c| c.0 == 'x') {
                    0.5
                } else {
                    0.0
                }
        };
        let lines = measure_split_lines(&plain("ab x cd"), 4.0, usize::MAX, units, drawn);
        assert_eq!(shown(&lines), ["ab", "x cd"]);
        assert_eq!(lines.iter().map(|l| l.1).collect::<Vec<_>>(), [false, true]);
        // Without a space: a character sooner; one character always stays.
        let lines = measure_split_lines(&plain("abcx"), 4.0, usize::MAX, units, drawn);
        assert_eq!(shown(&lines), ["abc", "x"]);
        let lines = measure_split_lines(&plain("x"), 0.5, usize::MAX, units, drawn);
        assert_eq!(shown(&lines), ["x"]);
    }

    /// Text is measured a stretch at a time: nothing much past the last line.
    #[test]
    fn text_is_measured_only_as_far_as_the_lines_go() {
        let chars = plain(&"word ".repeat(1000));
        let mut asked = 0;
        let lines = measure_split_lines(
            &chars,
            9.0,
            2,
            |rest, n, out| {
                asked += n.min(rest.len());
                units(rest, n, out);
            },
            units_drawn,
        );
        assert_eq!(shown(&lines), ["word word", "word word"]);
        assert!(asked < 100, "{asked}");
        // Lines longer than the first stretch: longer stretches, each line drawn once.
        let (mut asked, mut drawn) = (0, 0);
        let lines = measure_split_lines(
            &chars,
            99.0,
            2,
            |rest, n, out| {
                asked += n.min(rest.len());
                units(rest, n, out);
            },
            |line| {
                drawn += 1;
                units_drawn(line)
            },
        );
        assert_eq!(shown(&lines), ["word ".repeat(20).trim_end(); 2]);
        assert_eq!(drawn, 2);
        assert!(asked < 600, "{asked}");
    }
}
