//! Colours in settings: `0xAARRGGBB`, written in a profile as `"#RRGGBB"` (opaque) or
//! `"#AARRGGBB"` (or, read, by a preset's name), and the preset colours a colour
//! setting offers first. Ruthenium Options sets them with its colour picker
//! (`ruthenium_ui::modern::ColourPicker`), whose hex field reads them as files do.

use ruthenium_ui::modern::colour_picker::{format_hex, parse_hex};

/// The preset colours, by name: Ruthenium's own, then the game's sixteen text colours
/// (white and black among them).
pub const PRESETS: &[(&str, u32)] = &[
    ("Crimson", 0xFFCF_2846),
    ("Orange", 0xFFFF_A05A),
    ("White", 0xFFFF_FFFF),
    ("Gray", 0xFFAA_AAAA),
    ("Dark Gray", 0xFF55_5555),
    ("Black", 0xFF00_0000),
    ("Red", 0xFFFF_5555),
    ("Dark Red", 0xFFAA_0000),
    ("Gold", 0xFFFF_AA00),
    ("Yellow", 0xFFFF_FF55),
    ("Green", 0xFF55_FF55),
    ("Dark Green", 0xFF00_AA00),
    ("Aqua", 0xFF55_FFFF),
    ("Dark Aqua", 0xFF00_AAAA),
    ("Blue", 0xFF55_55FF),
    ("Dark Blue", 0xFF00_00AA),
    ("Light Purple", 0xFFFF_55FF),
    ("Dark Purple", 0xFFAA_00AA),
];

/// `"#RRGGBB"` (opaque) or `"#AARRGGBB"`, either case; `None` for anything else.
pub fn parse(s: &str) -> Option<u32> {
    s.starts_with('#').then(|| parse_hex(s)).flatten()
}

/// As [`parse`] reads it: `"#RRGGBB"` when opaque, else `"#AARRGGBB"`.
pub fn format(argb: u32) -> String {
    format_hex(argb)
}

/// A preset by its name in a file: in lower case, `_` for a space (`dark_aqua`), as
/// the game names its text colours (`ChatFormatting`, reference/26.3/src/net/minecraft/
/// ChatFormatting.java:8); and `purple`, which was light purple's name when Text Colour
/// was a choice of eight (`white`, `gray`, `red`, `gold`, `yellow`, `green`, `aqua`,
/// `purple`), so that a profile from then keeps its colour.
pub fn named(name: &str) -> Option<u32> {
    if name == "purple" {
        return named("light_purple");
    }
    PRESETS
        .iter()
        .find(|p| p.0.to_lowercase().replace(' ', "_") == name)
        .map(|p| p.1)
}

/// The preset nearest to `argb` (by its red, green, blue and alpha), by its place in
/// [`PRESETS`].
pub fn nearest_preset(argb: u32) -> usize {
    let channels = |c: u32| [24, 16, 8, 0].map(|s| ((c >> s) & 0xFF) as i32);
    let a = channels(argb);
    (0..PRESETS.len())
        .min_by_key(|&i| {
            let b = channels(PRESETS[i].1);
            (0..4).map(|k| (a[k] - b[k]).pow(2)).sum::<i32>()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_written_as_hex_and_read_back() {
        assert_eq!(format(0xFFCF_2846), "#CF2846");
        assert_eq!(format(0x80FF_FFFF), "#80FFFFFF");
        assert_eq!(parse("#cf2846"), Some(0xFFCF_2846));
        assert_eq!(parse("#80FFFFFF"), Some(0x80FF_FFFF));
        for bad in ["CF2846", "#CF284", "#+F2846", "#GG2846", "#CF28461"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        for &(_, c) in PRESETS {
            assert_eq!(parse(&format(c)), Some(c));
        }
        assert_eq!(PRESETS[nearest_preset(0xFFFE_FEFE)].0, "White");
        assert_eq!(PRESETS[nearest_preset(0xFFCF_2846)].0, "Crimson");
    }

    #[test]
    fn the_old_text_colours_and_the_presets_are_read_by_name() {
        // The eight names Text Colour had, each its colour then.
        let old = [
            ("white", 0xFFFF_FFFF),
            ("gray", 0xFFAA_AAAA),
            ("red", 0xFFFF_5555),
            ("gold", 0xFFFF_AA00),
            ("yellow", 0xFFFF_FF55),
            ("green", 0xFF55_FF55),
            ("aqua", 0xFF55_FFFF),
            ("purple", 0xFFFF_55FF),
        ];
        for (name, colour) in old {
            assert_eq!(named(name), Some(colour), "{name}");
        }
        assert_eq!(named("dark_aqua"), Some(0xFF00_AAAA));
        assert_eq!(named("crimson"), Some(0xFFCF_2846));
        for bad in ["Gold", "dark aqua", "plaid", ""] {
            assert_eq!(named(bad), None, "{bad}");
        }
    }
}
