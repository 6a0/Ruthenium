//! A bundle's tooltip picture (`ClientBundleTooltip`): what it holds in a grid of up to
//! twelve, the last put in at the bottom right, a count of what is left out in the first
//! place past twelve stacks, the stack the wheel picked out lit with its name in a
//! tooltip of its own over the picture, and how full it is as a bar under them (`Full`,
//! `Empty`); an empty bundle says what it is for instead of the grid.

use std::sync::{Arc, LazyLock};

use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_sim::tooltip::bundle::{Bundle, Fraction, items_to_show};

/// `SLOT_SIZE`, `SLOT_MARGIN`, `GRID_WIDTH`, the bar's size and the room around it.
const SLOT: i32 = 24;
const MARGIN: i32 = 4;
pub(super) const WIDTH: i32 = 96;
const BAR_HEIGHT: i32 = 13;
const BAR_FILL: i32 = 94;
const BAR_MARGIN: i32 = 4;
/// The empty bundle's words: as wide as the grid, grey (`-5592406`).
const DESCRIPTION: u32 = 0xFFAA_AAAA;
/// A line of the words (`Font.lineHeight`).
const LINE: i32 = 9;

/// The picture's sprites (`container/bundle/...`).
pub(super) const SPRITES: [&str; 6] = [
    "container/bundle/slot_background",
    "container/bundle/slot_highlight_back",
    "container/bundle/slot_highlight_front",
    "container/bundle/bundle_progressbar_fill",
    "container/bundle/bundle_progressbar_full",
    "container/bundle/bundle_progressbar_border",
];

/// Where a sprite of [`SPRITES`] is in it.
pub(super) fn sprite(name: &str) -> usize {
    SPRITES.iter().position(|s| *s == name).unwrap_or(0)
}

/// Whether a sprite goes under the picture's items (the slots' grounds) or over them.
pub(super) fn under_items(name: &str) -> bool {
    matches!(
        name,
        "container/bundle/slot_background" | "container/bundle/slot_highlight_back"
    )
}

/// The texts the picture writes (`item.minecraft.bundle.*`), made once: what lays them
/// out keeps them by where they are.
fn key(key: &str) -> Tag {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    Tag::Compound(c)
}
pub(super) static FULL: LazyLock<Arc<Tag>> =
    LazyLock::new(|| Arc::new(key("item.minecraft.bundle.full")));
pub(super) static EMPTY: LazyLock<Arc<Tag>> =
    LazyLock::new(|| Arc::new(key("item.minecraft.bundle.empty")));
pub(super) static EMPTY_DESCRIPTION: LazyLock<Arc<Tag>> =
    LazyLock::new(|| Arc::new(key("item.minecraft.bundle.empty.description")));

/// What the picture's bar says, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BarText {
    Full,
    Empty,
}

/// One thing the picture draws, in the order `extractImage` draws it. Texts are placed
/// by their middle (`centeredText`); the picked-out stack's tooltip by the middle of
/// its name, above the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Op {
    Sprite(&'static str, i32, i32, i32, i32),
    /// The `n`th stack the bundle holds at `(x, y)`, its `seed`.
    Item(usize, i32, i32, i32),
    Decorations(usize, i32, i32),
    /// `+` how many are left out, white, its middle at `(x, y)`.
    Hidden(i32, i32, i32),
    Bar(BarText, i32, i32),
    /// The empty bundle's words at `(x, y)`, wrapped to the grid's width.
    Words(i32, i32),
    /// The picked-out stack's name in a tooltip, its middle at `x` (`yo` above).
    Name(i32, i32),
}

/// Lines of the empty bundle's words, as they are laid out.
pub(super) const DESCRIPTION_COLOUR: u32 = DESCRIPTION;
/// The words' line height.
pub(super) const WORDS_LINE: i32 = LINE;

/// `gridSizeY`: rows of four for the stacks shown, twelve at most.
fn rows(size: usize) -> i32 {
    size.min(12).div_ceil(4) as i32
}

/// `getHeight`: the grid (or the empty bundle's `lines` of words), the bar and the
/// room around it.
pub(super) fn height(size: usize, lines: i32) -> i32 {
    let above = if size == 0 {
        lines * LINE
    } else {
        rows(size) * SLOT
    };
    above + BAR_HEIGHT + 8
}

/// `getProgressBarFill`: the bar's width for a weight.
pub(super) fn bar_fill(weight: Fraction) -> i32 {
    weight.mul_and_truncate(BAR_FILL).clamp(0, BAR_FILL)
}

/// `extractProgressbar` at `(x, y)`.
fn bar(out: &mut Vec<Op>, x: i32, y: i32, weight: Fraction) {
    let full = weight.compare(Fraction::ONE).is_ge();
    let fill = if full {
        "container/bundle/bundle_progressbar_full"
    } else {
        "container/bundle/bundle_progressbar_fill"
    };
    out.push(Op::Sprite(fill, x + 1, y, bar_fill(weight), BAR_HEIGHT));
    out.push(Op::Sprite(
        "container/bundle/bundle_progressbar_border",
        x,
        y,
        WIDTH,
        BAR_HEIGHT,
    ));
    let text = if weight.numerator == 0 {
        Some(BarText::Empty)
    } else if full {
        Some(BarText::Full)
    } else {
        None
    };
    if let Some(t) = text {
        out.push(Op::Bar(t, x + WIDTH / 2, y + 3));
    }
}

/// `extractImage` of a bundle holding stacks of `counts` in a tooltip `w` wide whose
/// picture begins at `(x, y)`; the empty bundle's words take `lines` lines.
pub(super) fn ops(
    counts: &[i32],
    selected: i32,
    weight: Option<Fraction>,
    (x, y, w): (i32, i32, i32),
    lines: i32,
) -> Vec<Op> {
    let mut out = Vec::new();
    // (A weight the game can't work out: nothing is drawn.)
    let Some(weight) = weight else {
        return out;
    };
    let left = x + (w - WIDTH) / 2;
    if counts.is_empty() {
        out.push(Op::Words(left, y));
        bar(&mut out, left, y + lines * LINE + BAR_MARGIN, weight);
        return out;
    }
    let overflowing = counts.len() > 12;
    let shown = items_to_show(counts.len());
    let (x0, y0) = (left + WIDTH, y + rows(counts.len()) * SLOT);
    let mut slot = 1;
    for row in 1..=rows(counts.len()) {
        for column in 1..=4 {
            let (dx, dy) = (x0 - column * SLOT, y0 - row * SLOT);
            if overflowing && column * row == 1 {
                let hidden: i32 = counts[shown..].iter().sum();
                out.push(Op::Hidden(hidden, dx + 12, dy + 10));
            } else if shown >= slot {
                // `extractSlot`: the first shown at the top left, the last put in last.
                let index = shown - slot;
                let lit = i32::try_from(index).is_ok_and(|i| i == selected);
                let ground = if lit {
                    "container/bundle/slot_highlight_back"
                } else {
                    "container/bundle/slot_background"
                };
                out.push(Op::Sprite(ground, dx, dy, SLOT, SLOT));
                out.push(Op::Item(index, dx + MARGIN, dy + MARGIN, slot as i32));
                out.push(Op::Decorations(index, dx + MARGIN, dy + MARGIN));
                if lit {
                    out.push(Op::Sprite(
                        "container/bundle/slot_highlight_front",
                        dx,
                        dy,
                        SLOT,
                        SLOT,
                    ));
                }
                slot += 1;
            }
        }
    }
    // `extractSelectedItemTooltip`.
    if selected >= 0 && (selected as usize) < counts.len() {
        out.push(Op::Name(x + w / 2 - 12, y - 15));
    }
    bar(
        &mut out,
        left,
        y + rows(counts.len()) * SLOT + BAR_MARGIN,
        weight,
    );
    out
}

/// The picture of `b`'s stacks, as [`ops`] lays it out.
pub(super) fn bundle_ops(b: &Bundle, at: (i32, i32, i32), lines: i32) -> Vec<Op> {
    let counts: Vec<i32> = b.items.iter().map(|s| s.count).collect();
    ops(&counts, b.selected, b.weight, at, lines)
}

#[cfg(test)]
mod golden;

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up bundle of the golden file: each stack its item's path and count.
    pub(super) struct Case {
        pub items: &'static [(&'static str, i32)],
        pub selected: i32,
        pub weight: (i32, i32),
        pub width: i32,
        pub height: i32,
        pub fill: i32,
        pub hash: u64,
        pub ops: &'static [(&'static str, i32, i32, i32, i32)],
    }

    fn fnv(s: &str) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in s.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// An op as the golden tool writes one, its font 50 wide for every text.
    fn written(op: &Op, items: &[(&str, i32)]) -> (String, i32, i32, i32, i32) {
        let named = |i: usize| format!("{}x{}", items[i].0, items[i].1);
        match op {
            Op::Sprite(s, x, y, w, h) => (format!("sprite:{s}"), *x, *y, *w, *h),
            Op::Item(i, x, y, seed) => (format!("item:{}", named(*i)), *x, *y, *seed, 0),
            Op::Decorations(i, x, y) => (format!("deco:{}", named(*i)), *x, *y, 0, 0),
            Op::Hidden(n, x, y) => (format!("text:+{n}"), *x, *y, -1, 0),
            Op::Bar(BarText::Full, x, y) => {
                ("text:item.minecraft.bundle.full".into(), *x, *y, -1, 0)
            }
            Op::Bar(BarText::Empty, x, y) => {
                ("text:item.minecraft.bundle.empty".into(), *x, *y, -1, 0)
            }
            Op::Words(x, y) => (
                "wrap:item.minecraft.bundle.empty.description".into(),
                *x,
                *y,
                WIDTH,
                DESCRIPTION as i32,
            ),
            Op::Name(x, y) => ("tooltip:1".into(), x - 50 / 2, *y, 0, 0),
        }
    }

    #[test]
    fn a_bundles_picture_is_laid_out_as_the_games() {
        for (n, c) in golden::CASES.iter().enumerate() {
            let counts: Vec<i32> = c.items.iter().map(|i| i.1).collect();
            let weight = (c.weight.1 != 0).then_some(Fraction {
                numerator: c.weight.0,
                denominator: c.weight.1,
            });
            // (The golden tool's font wraps the empty bundle's words to two lines.)
            let ops = ops(&counts, c.selected, weight, (100, 50, c.width), 2);
            let ours: Vec<_> = ops.iter().map(|o| written(o, c.items)).collect();
            if !c.ops.is_empty() {
                let theirs: Vec<_> = (c.ops.iter())
                    .map(|o| (o.0.to_owned(), o.1, o.2, o.3, o.4))
                    .collect();
                assert_eq!(ours, theirs, "case {n}");
            }
            let canon: String = (ours.iter())
                .map(|o| format!("{},{},{},{},{};", o.0, o.1, o.2, o.3, o.4))
                .collect();
            assert_eq!(fnv(&canon), c.hash, "case {n}: {canon}");
            assert_eq!(height(counts.len(), 2), c.height, "case {n}");
            if let Some(w) = weight {
                assert_eq!(bar_fill(w), c.fill, "case {n}");
            }
        }
    }

    #[test]
    fn a_bundle_whose_weight_cant_be_worked_out_draws_nothing_but_keeps_its_room() {
        assert!(ops(&[64; 3], -1, None, (0, 0, 96), 2).is_empty());
        assert_eq!(height(3, 2), 24 + 13 + 8);
        assert_eq!(height(0, 3), 27 + 13 + 8);
        assert_eq!(height(13, 0), 3 * 24 + 13 + 8);
    }
}
