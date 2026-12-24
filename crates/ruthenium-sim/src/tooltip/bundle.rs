//! A bundle's tooltip picture as the game builds it (`BundleItem.getTooltipImage`,
//! `BundleContents`): what the bundle holds, the stack the player has picked out with
//! the wheel, and how full it is (`BundleContents.weight`, in Commons Lang's
//! `Fraction`). `ClientBundleTooltip` lays these out (in `ruthenium-ui`).

use std::cmp::Ordering;
use std::sync::Arc;

use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_protocol::item::{Component, ItemStack};
use ruthenium_protocol::nbt::Tag;

use super::parts::{self, Src};
use crate::item::{Items, Stack};
use crate::item_name::styled_name;

/// `org.apache.commons.lang3.math.Fraction` as bundles use it: always in lowest terms
/// (each of `add` and `multiplyBy` reduces its result), numerator and denominator each
/// an `int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fraction {
    pub numerator: i32,
    pub denominator: i32,
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

impl Fraction {
    pub const ZERO: Fraction = Fraction {
        numerator: 0,
        denominator: 1,
    };
    pub const ONE: Fraction = Fraction {
        numerator: 1,
        denominator: 1,
    };

    /// `a / b` in lowest terms; none where a part leaves an `int`, where `Fraction`'s
    /// arithmetic throws (bundles' weights are never negative, so its checks on the
    /// parts before reducing fail exactly when the reduced result does not fit).
    fn of(a: i128, b: i128) -> Option<Fraction> {
        let g = gcd(a, b).max(1);
        Some(Fraction {
            numerator: i32::try_from(a / g).ok()?,
            denominator: i32::try_from(b / g).ok()?,
        })
    }

    /// `Fraction.getFraction(1, n)`.
    pub fn one_in(n: i32) -> Fraction {
        Fraction {
            numerator: 1,
            denominator: n.max(1),
        }
    }

    /// `add`.
    pub fn plus(self, o: Fraction) -> Option<Fraction> {
        let (a, b) = (i128::from(self.numerator), i128::from(self.denominator));
        let (c, d) = (i128::from(o.numerator), i128::from(o.denominator));
        Fraction::of(a * d + c * b, b * d)
    }

    /// `multiplyBy(Fraction.getFraction(n, 1))`.
    pub fn times(self, n: i32) -> Option<Fraction> {
        if self.numerator == 0 || n == 0 {
            return Some(Fraction::ZERO);
        }
        Fraction::of(
            i128::from(self.numerator) * i128::from(n),
            i128::from(self.denominator),
        )
    }

    /// `compareTo`.
    pub fn compare(self, o: Fraction) -> Ordering {
        let l = i64::from(self.numerator) * i64::from(o.denominator);
        let r = i64::from(o.numerator) * i64::from(self.denominator);
        l.cmp(&r)
    }

    /// `Mth.mulAndTruncate`: `numerator * factor / denominator` in `int`s.
    pub fn mul_and_truncate(self, factor: i32) -> i32 {
        self.numerator.wrapping_mul(factor) / self.denominator
    }

    /// `subtract` (a bundle's room left, or its weight less a stack taken out: either
    /// may go below zero with contents a server made up).
    pub fn minus(self, o: Fraction) -> Option<Fraction> {
        let (a, b) = (i128::from(self.numerator), i128::from(self.denominator));
        let (c, d) = (i128::from(o.numerator), i128::from(o.denominator));
        Fraction::of(a * d - c * b, b * d)
    }

    /// `divideBy` a weight above zero (`multiplyBy(o.invert())`).
    pub fn divided_by(self, o: Fraction) -> Option<Fraction> {
        if o.numerator <= 0 {
            return None;
        }
        Fraction::of(
            i128::from(self.numerator) * i128::from(o.denominator),
            i128::from(self.denominator) * i128::from(o.numerator),
        )
    }

    /// `intValue`: the whole part, towards zero.
    pub fn int_value(self) -> i32 {
        self.numerator / self.denominator
    }
}

/// What one stack in a bundle weighs by (`BundleContents.getWeight`): the stacks of a
/// bundle it is (and a sixteenth more), a hive's bees (all of a bundle), or else its
/// share of a full stack.
#[derive(Debug, Clone, Copy)]
pub enum Weighs<'a, T> {
    Bundle(&'a [T]),
    Bees,
    Share(i32),
}

/// `BUNDLE_IN_BUNDLE_WEIGHT`.
const BUNDLE_IN_BUNDLE: Fraction = Fraction {
    numerator: 1,
    denominator: 16,
};

/// `BundleContents.computeContentWeight`: the stacks' weights by their counts, summed;
/// none where the sum leaves an `int` (`"Excessive total bundle weight"`).
pub fn content_weight<T>(
    stacks: &[T],
    count: &impl Fn(&T) -> i32,
    weighs: &impl Fn(&T) -> Weighs<'_, T>,
) -> Option<Fraction> {
    let mut total = Fraction::ZERO;
    for s in stacks {
        let each = match weighs(s) {
            Weighs::Bundle(inner) => {
                content_weight(inner, count, weighs)?.plus(BUNDLE_IN_BUNDLE)?
            }
            Weighs::Bees => Fraction::ONE,
            Weighs::Share(max) => Fraction::one_in(max),
        };
        total = total.plus(each.times(count(s))?)?;
    }
    Some(total)
}

/// `BundleContents.getNumberOfItemsToShow`: up to twelve, eleven past twelve stacks (the
/// first place counts the rest), and no more rows than are full or the last one's.
pub fn items_to_show(size: usize) -> usize {
    let available = if size > 12 { 11 } else { 12 };
    let on_last = size % 4;
    let empty = if on_last == 0 { 0 } else { 4 - on_last };
    size.min(available - empty)
}

/// A bundle's tooltip picture (`BundleTooltip`).
#[derive(Debug, Clone, PartialEq)]
pub struct Bundle {
    /// What it holds, the last put in first.
    pub items: Vec<Stack>,
    /// The stack picked out (`getSelectedItemIndex`), or -1.
    pub selected: i32,
    /// How full it is; none where that can't be worked out (nothing of it is drawn
    /// then, though its room is kept).
    pub weight: Option<Fraction>,
    /// The picked-out stack's name as its tooltip names it (`getStyledHoverName`), and
    /// the sprites that tooltip is drawn with.
    pub selected_name: Option<Arc<Tag>>,
    pub selected_style: Option<String>,
}

/// The stacks of a bundle, as its patch or its item's own say; none if it is no bundle.
/// (Every item of 26.3 that has bundle contents of its own has them empty.)
fn contents<'a>(src: Src<'a>) -> Option<&'a [ItemStack]> {
    if let Some(Component::BundleContents(list)) = src.added(Kind::BundleContents) {
        return Some(list);
    }
    // (Whether the item has them of its own: its report's value isn't kept.)
    src.has(Kind::BundleContents).then_some(&[][..])
}

/// Whether a hive's bees are any (`getOrDefault(BEES, Bees.EMPTY)`).
fn has_bees(src: Src<'_>) -> bool {
    match src.added(Kind::Bees) {
        // (A list: its length first.)
        Some(Component::Other { data, .. }) => data.first().is_some_and(|&n| n != 0),
        Some(_) => false,
        None => src
            .default(Kind::Bees)
            .and_then(|v| v.as_array())
            .is_some_and(|l| !l.is_empty()),
    }
}

/// `BundleContents.weight` of the stacks `list` holds.
fn weight(list: &[ItemStack], items: &Items) -> Option<Fraction> {
    // (Each nested bundle's stacks are made once, kept beside it while it is weighed.)
    struct Made {
        count: i32,
        inner: Option<Vec<Made>>,
        bees: bool,
        max: i32,
    }
    fn made(s: &ItemStack, items: &Items, depth: u32) -> Made {
        let stack = items.stack_unweighed(s);
        let src = Src {
            stack: &stack,
            defaults: items.tooltip.defaults_of(stack.item),
        };
        let inner = (depth < 64)
            .then(|| contents(src))
            .flatten()
            .map(|l| l.iter().map(|s| made(s, items, depth + 1)).collect());
        Made {
            count: s.count,
            inner,
            bees: has_bees(src),
            max: stack.max_stack_size(),
        }
    }
    let list: Vec<Made> = list.iter().map(|s| made(s, items, 0)).collect();
    content_weight(&list, &|m: &Made| m.count, &|m: &Made| match &m.inner {
        Some(inner) => Weighs::Bundle(inner),
        None if m.bees => Weighs::Bees,
        None => Weighs::Share(m.max),
    })
}

/// A stack's `bundle_contents` (`get(BUNDLE_CONTENTS)`), as its patch or its item's own
/// say; none if it has none.
pub(crate) fn stack_contents<'a>(stack: &'a Stack, items: &'a Items) -> Option<&'a [ItemStack]> {
    contents(Src {
        stack,
        defaults: items.tooltip.defaults_of(stack.item),
    })
}

/// `BundleContents.weight` of a stack's contents: none where it leaves an `int`.
pub(crate) fn contents_weight(list: &[ItemStack], items: &Items) -> Option<Fraction> {
    weight(list, items)
}

/// Works out how full a bundle is ([`crate::item::Components::bundle_fullness`]) from the
/// contents its patch gives it (`BundleItem.getFullnessDisplay`; what can't be weighed
/// counts as full, `getWeightSafe`).
pub(crate) fn weigh(stack: &mut Stack, items: &Items) {
    let list = stack.patch.added.iter().find_map(|(_, c)| match c {
        Component::BundleContents(list) => Some(list),
        _ => None,
    });
    let full = list.filter(|l| !l.is_empty()).map_or(0.0, |list| {
        weight(list, items).map_or(1.0, |w| w.numerator as f32 / w.denominator as f32)
    });
    if stack.c.bundle_fullness != full {
        Arc::make_mut(&mut stack.c).bundle_fullness = full;
    }
}

/// `BundleContents.getWeight` of a stack: what one of it weighs in a bundle (a bundle its
/// contents and a sixteenth, a hive with bees all of a bundle, anything else its share
/// of a full stack); none where that leaves an `int`.
pub(crate) fn stack_weight(stack: &Stack, items: &Items) -> Option<Fraction> {
    let src = Src {
        stack,
        defaults: items.tooltip.defaults_of(stack.item),
    };
    if let Some(list) = contents(src) {
        return weight(list, items)?.plus(BUNDLE_IN_BUNDLE);
    }
    if has_bees(src) {
        return Some(Fraction::ONE);
    }
    Some(Fraction::one_in(stack.max_stack_size()))
}

/// `BundleItem.getTooltipImage`: the picture of a bundle's tooltip, unless its
/// `tooltip_display` hides the bundle's contents; `selected` is the stack the player
/// picked out, or -1.
pub fn bundle(stack: &Stack, items: &Items, selected: i32) -> Option<Bundle> {
    let src = Src {
        stack,
        defaults: items.tooltip.defaults_of(stack.item),
    };
    if !parts::display(src).shows(Kind::BundleContents) {
        return None;
    }
    let list = contents(src)?;
    let selected = if selected >= 0 && (selected as usize) < list.len() {
        selected
    } else {
        -1
    };
    let stacks: Vec<Stack> = list.iter().map(|s| items.stack(s)).collect();
    let picked = usize::try_from(selected).ok().and_then(|i| stacks.get(i));
    Some(Bundle {
        weight: weight(list, items),
        selected,
        selected_name: picked.map(|s| Arc::new(styled_name(s))),
        selected_style: picked.and_then(super::style),
        items: stacks,
    })
}

/// `AbstractContainerScreen.extractTooltip`: a slot's `stack` has its tooltip drawn while
/// nothing is `carried`, or while something is if its picture asks
/// (`showTooltipWithItemInHand`: only a bundle's does).
pub fn tooltip_shown(carried: &Stack, stack: &Stack, items: &Items) -> bool {
    carried.is_empty() || bundle(stack, items, -1).is_some()
}

#[cfg(test)]
mod golden;

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up stack of the golden file.
    enum Made {
        Share(i32, i32),
        Bees(i32),
        Hive(i32),
        Bundle(i32, Vec<Made>),
    }

    /// Reads `S(64,3),N(2,[B(1)])` from `s`, up to a `]` or its end.
    fn read(s: &mut &str) -> Vec<Made> {
        let mut out = Vec::new();
        let number = |s: &mut &str| -> i32 {
            let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            let n = s[..end].parse().unwrap();
            *s = &s[end..];
            n
        };
        while let Some(kind) = s.chars().next().filter(|c| *c != ']') {
            *s = &s[2..];
            let first = number(s);
            out.push(match kind {
                'S' => {
                    *s = &s[1..];
                    Made::Share(first, number(s))
                }
                'B' => Made::Bees(first),
                'H' => Made::Hive(first),
                _ => {
                    *s = &s[2..];
                    let inner = read(s);
                    *s = &s[1..];
                    Made::Bundle(first, inner)
                }
            });
            *s = &s[1..];
            *s = s.strip_prefix(',').unwrap_or(s);
        }
        out
    }

    #[test]
    fn a_bundle_weighs_what_the_games_does() {
        fn count(m: &Made) -> i32 {
            match m {
                Made::Share(_, n) | Made::Bees(n) | Made::Hive(n) | Made::Bundle(n, _) => *n,
            }
        }
        fn weighs(m: &Made) -> Weighs<'_, Made> {
            match m {
                Made::Share(max, _) => Weighs::Share(*max),
                Made::Bees(_) => Weighs::Bees,
                // (A hive without bees: a share of 64.)
                Made::Hive(_) => Weighs::Share(64),
                Made::Bundle(_, inner) => Weighs::Bundle(inner),
            }
        }
        let mut errors = 0;
        for (desc, num, den, shown) in &golden::WEIGHTS {
            let mut s = *desc;
            let made = read(&mut s);
            assert!(s.is_empty(), "{desc}");
            let ours = content_weight(&made, &count, &weighs);
            let theirs = (*den != 0).then_some(f(*num, *den));
            assert_eq!(ours, theirs, "{desc}");
            assert_eq!(items_to_show(made.len()), *shown, "{desc}");
            errors += usize::from(theirs.is_none());
        }
        // (Some of the made-up stacks are too many sizes to add up in an int.)
        assert!(errors > 0);
    }

    fn f(n: i32, d: i32) -> Fraction {
        Fraction {
            numerator: n,
            denominator: d,
        }
    }

    #[test]
    fn fractions_stay_in_lowest_terms_and_within_an_int() {
        assert_eq!(Fraction::one_in(64).times(32), Some(f(1, 2)));
        assert_eq!(f(1, 2).plus(f(1, 16)), Some(f(9, 16)));
        assert_eq!(f(1, 3).plus(f(2, 3)), Some(Fraction::ONE));
        assert_eq!(Fraction::ZERO.plus(f(3, 7)), Some(f(3, 7)));
        // Denominators that share nothing multiply out of an int's room.
        let big = f(1, 46_339).plus(f(1, 46_341));
        assert!(big.is_some());
        assert_eq!(big.and_then(|b| b.plus(f(1, 97))), None);
        assert_eq!(f(1, 2).compare(f(2, 4)), Ordering::Equal);
        assert_eq!(f(63, 64).compare(Fraction::ONE), Ordering::Less);
        assert_eq!(f(65, 64).mul_and_truncate(94), 95);
        assert_eq!(f(1, 3).mul_and_truncate(94), 31);
    }

    /// With the prepared game (`RUTHENIUM_GAME_DIR`): a bundle's stacks read from its
    /// patch and weighed by what their items are.
    #[test]
    fn a_bundle_is_read_from_its_stack_and_weighed_by_its_items() {
        use ruthenium_data::v26_3::registries::Item;
        use ruthenium_protocol::item::ComponentPatch;
        let Some(fixture) = crate::block::testing::Fixture::new() else {
            eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
            return;
        };
        let items = fixture.items();
        let with = |name: &str, count, added: Vec<(i32, Component)>| ItemStack {
            item: Item::from_name(name).unwrap().id() as i32,
            count,
            patch: ComponentPatch {
                added,
                ..ComponentPatch::EMPTY
            },
        };
        let holding = |list: Vec<ItemStack>| {
            let contents = Component::BundleContents(list);
            with(
                "minecraft:bundle",
                1,
                vec![(Kind::BundleContents.id() as i32, contents)],
            )
        };
        // A hive's bees: a list, its length first (one bee: no data, no ticks).
        let bees = |data: Vec<u8>| {
            let kind = Kind::Bees.id() as i32;
            vec![(kind, Component::Other { kind, data })]
        };
        let weight = |s: ItemStack| bundle(&items.stack(&s), items, -1).unwrap().weight;
        // A bundle as it comes: its item's own contents, none.
        let plain = items.stack(&with("minecraft:bundle", 1, Vec::new()));
        let b = bundle(&plain, items, -1).unwrap();
        assert!(b.items.is_empty());
        assert_eq!(b.weight, Some(Fraction::ZERO));
        let stone = items.stack(&with("minecraft:stone", 1, Vec::new()));
        assert!(bundle(&stone, items, -1).is_none());
        // Eight pearls of sixteen and sixteen stone of 64.
        let mixed = holding(vec![
            with("minecraft:ender_pearl", 8, Vec::new()),
            with("minecraft:stone", 16, Vec::new()),
        ]);
        assert_eq!(weight(mixed.clone()), Some(f(3, 4)));
        // The second picked out: its name for its own tooltip; one past the end is none.
        let b = bundle(&items.stack(&mixed), items, 1).unwrap();
        assert_eq!((b.selected, b.items.len()), (1, 2));
        assert!(b.selected_name.is_some());
        let b = bundle(&items.stack(&mixed), items, 2).unwrap();
        assert_eq!((b.selected, b.selected_name), (-1, None));
        // A hive with a bee fills a bundle; an empty one is a 64th.
        let hive = |data| holding(vec![with("minecraft:beehive", 1, bees(data))]);
        assert_eq!(weight(hive(vec![1, 0x0A, 0x00, 0, 0])), Some(Fraction::ONE));
        assert_eq!(weight(hive(vec![0])), Some(f(1, 64)));
        // A bundle in a bundle: what it holds and a sixteenth.
        let inner = holding(vec![with("minecraft:stone", 32, Vec::new())]);
        assert_eq!(weight(holding(vec![inner])), Some(f(9, 16)));
        // Its tooltip shows over a carried stack; others' only with nothing carried.
        assert!(tooltip_shown(&Stack::empty(), &stone, items));
        assert!(!tooltip_shown(&stone, &stone, items));
        assert!(tooltip_shown(&stone, &plain, items));
    }

    #[test]
    fn a_bundle_shows_up_to_twelve_stacks_in_whole_rows() {
        let shown: Vec<usize> = (0..=17).map(items_to_show).collect();
        assert_eq!(
            shown,
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 8, 9, 10, 11, 8]
        );
    }
}
