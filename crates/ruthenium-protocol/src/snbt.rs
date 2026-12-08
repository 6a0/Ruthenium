//! A tag written out as text: compact (`Tag.toString()`, `StringTagVisitor`) or as
//! the chat shows it (`NbtUtils.toPrettyComponent`'s text, `TextComponentTagVisitor`
//! with no indentation), as the debug key's F3 + I copies a block's or an entity's data.
//!
//! The pretty form lists a compound's keys as a `HashMap` of vanilla's iterates them
//! (`sortKeys` is only on while debug logging is): by the bucket of each key's
//! `String.hashCode` in a table as large as the compound made it, and within a
//! bucket in the order the keys came. A compound read from the network was filled in
//! the order its entries came, so its table is that of a map grown one entry at a time.

use crate::hashed::nbt_form::{java_float, quote, snbt};
use crate::nbt::{Compound, Tag};

/// `TextComponentTagVisitor`: arrays and lists show at most this many elements.
const MAX_ELEMENTS: usize = 128;
/// `TextComponentTagVisitor`: deeper lists and compounds show folded.
const MAX_DEPTH: usize = 64;
/// `TextComponentTagVisitor.INLINE_LIST_THRESHOLD`.
const INLINE_LIST_THRESHOLD: usize = 8;
/// `TextComponentTagVisitor.Token.FOLDED`.
const FOLDED: &str = "<...>";

/// `Tag.toString()` (`StringTagVisitor`): keys sorted, no spaces.
pub fn compact(tag: &Tag) -> String {
    snbt(tag)
}

/// `NbtUtils.toPrettyComponent(tag).getString()`: `{key: value, ...}`, keys in a
/// `HashMap`'s order.
pub fn pretty(tag: &Tag) -> String {
    pretty_without(tag, &[])
}

/// [`pretty`] of a compound with the keys `removed` taken out of it (`CompoundTag.remove`):
/// they leave the map's table as large as it was.
pub fn pretty_without(tag: &Tag, removed: &[&str]) -> String {
    let mut out = String::new();
    write_pretty(tag, removed, 0, &mut out);
    out
}

/// `String.hashCode`: over the UTF-16 units.
fn java_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)))
}

/// The keys of `c` but `removed`, in the order a `HashMap` filled with all of them in
/// order iterates them (`HashMap.hash`, `resize`: a table of 16 doubled whenever it is
/// more than three quarters full; a resize keeps a bucket's keys in their order).
fn hash_map_order<'a>(c: &'a Compound, removed: &[&str]) -> Vec<(&'a str, &'a Tag)> {
    let mut table = 16usize;
    while c.len() > table / 4 * 3 {
        table *= 2;
    }
    let bucket = |k: &str| {
        let h = java_hash(k);
        ((h ^ ((h as u32) >> 16) as i32) as u32 as usize) & (table - 1)
    };
    let mut entries: Vec<(&str, &Tag)> = c.iter().filter(|(k, _)| !removed.contains(k)).collect();
    entries.sort_by_key(|(k, _)| bucket(k));
    entries
}

/// `TextComponentTagVisitor.SIMPLE_VALUE`: `[A-Za-z0-9._+-]+`.
fn simple_key(k: &str) -> bool {
    !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
}

fn number(v: impl std::fmt::Display, suffix: &str, o: &mut String) {
    o.push_str(&v.to_string());
    o.push_str(suffix);
}

/// An array's `[B; 1b, 2b]`: at most [`MAX_ELEMENTS`], then folded.
fn array<T: Copy>(prefix: &str, values: &[T], show: impl Fn(T) -> String, o: &mut String) {
    o.push('[');
    o.push_str(prefix);
    o.push(';');
    for (i, &v) in values.iter().take(MAX_ELEMENTS).enumerate() {
        o.push(' ');
        o.push_str(&show(v));
        if i != values.len() - 1 {
            o.push(',');
        }
    }
    if values.len() > MAX_ELEMENTS {
        o.push_str(FOLDED);
    }
    o.push(']');
}

fn write_pretty(tag: &Tag, removed: &[&str], depth: usize, o: &mut String) {
    match tag {
        Tag::Byte(v) => number(v, "b", o),
        Tag::Short(v) => number(v, "s", o),
        Tag::Int(v) => number(v, "", o),
        Tag::Long(v) => number(v, "L", o),
        Tag::Float(v) => {
            o.push_str(&java_float(f64::from(*v), v.is_nan(), &format!("{v:e}")));
            o.push('f');
        }
        Tag::Double(v) => {
            o.push_str(&java_float(*v, v.is_nan(), &format!("{v:e}")));
            o.push('d');
        }
        Tag::String(s) => quote(s, o),
        Tag::ByteArray(v) => array("B", v, |b| format!("{b}b"), o),
        Tag::IntArray(v) => array("I", v, |n| n.to_string(), o),
        Tag::LongArray(v) => array("L", v, |n| format!("{n}L"), o),
        Tag::List(items) if items.is_empty() => o.push_str("[]"),
        Tag::List(_) if depth >= MAX_DEPTH => {
            o.push('[');
            o.push_str(FOLDED);
            o.push(']');
        }
        Tag::List(items) => {
            // `shouldWrapListElements`: a short list of numbers stays on one line, all
            // of it; any other list shows at most [`MAX_ELEMENTS`].
            let numeric = |t: &Tag| {
                matches!(
                    t,
                    Tag::Byte(_)
                        | Tag::Short(_)
                        | Tag::Int(_)
                        | Tag::Long(_)
                        | Tag::Float(_)
                        | Tag::Double(_)
                )
            };
            let wrap = items.len() < INLINE_LIST_THRESHOLD && !items.iter().all(numeric);
            o.push('[');
            let shown = if wrap {
                items.len().min(MAX_ELEMENTS)
            } else {
                items.len()
            };
            for (i, item) in items.iter().take(shown).enumerate() {
                if i != 0 {
                    o.push_str(", ");
                }
                write_pretty(item, &[], depth + 1, o);
            }
            if wrap && items.len() > MAX_ELEMENTS {
                o.push_str(FOLDED);
            }
            o.push(']');
        }
        Tag::Compound(c) if c.iter().all(|(k, _)| removed.contains(&k)) => o.push_str("{}"),
        Tag::Compound(_) if depth >= MAX_DEPTH => {
            o.push('{');
            o.push_str(FOLDED);
            o.push('}');
        }
        Tag::Compound(c) => {
            o.push('{');
            for (i, (k, v)) in hash_map_order(c, removed).into_iter().enumerate() {
                if i != 0 {
                    o.push_str(", ");
                }
                if simple_key(k) {
                    o.push_str(k);
                } else {
                    quote(k, o);
                }
                o.push_str(": ");
                write_pretty(v, &[], depth + 1, o);
            }
            o.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compound(entries: &[(&str, Tag)]) -> Compound {
        let mut c = Compound::new();
        for (k, v) in entries {
            c.put(k, v.clone());
        }
        c
    }

    #[test]
    fn string_hash_codes_are_javas() {
        // `"Pos".hashCode()`, `"UUID".hashCode()`, `"".hashCode()`.
        assert_eq!(java_hash("Pos"), 80_436);
        assert_eq!(java_hash("UUID"), 2_616_251);
        assert_eq!(java_hash(""), 0);
        assert_eq!(java_hash("polygenelubricants"), i32::MIN);
    }

    #[test]
    fn keys_come_in_a_hash_maps_order() {
        // In a table of 16, by the buckets of their spread hashes, whatever order they
        // came in.
        let c = compound(&[
            ("Pos", Tag::Int(1)),
            ("id", Tag::Int(2)),
            ("Air", Tag::Short(300)),
        ]);
        let keys: Vec<&str> = hash_map_order(&c, &[]).iter().map(|e| e.0).collect();
        let mut by_bucket = ["Pos", "id", "Air"];
        by_bucket.sort_by_key(|k| {
            let h = java_hash(k);
            ((h ^ ((h as u32) >> 16) as i32) & 15) as usize
        });
        assert_eq!(keys, by_bucket);
        // Taking keys out leaves the rest where they were.
        let kept: Vec<&str> = hash_map_order(&c, &["id"]).iter().map(|e| e.0).collect();
        assert_eq!(
            kept,
            by_bucket
                .iter()
                .copied()
                .filter(|k| *k != "id")
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_full_table_doubles() {
        // "q" (113) and "a" (97) share bucket 1 of 16, so they stay in the order they
        // came...
        let c = compound(&[("q", Tag::Int(0)), ("a", Tag::Int(0))]);
        let order: Vec<&str> = hash_map_order(&c, &[]).iter().map(|e| e.0).collect();
        assert_eq!(order, ["q", "a"]);
        // ...until a thirteenth key doubles the table: "q" goes to bucket 17, after "a"
        // to "l" (1 to 12).
        let mut keys = vec!["q".to_owned()];
        keys.extend(('a'..='l').map(String::from));
        let c = compound(
            &keys
                .iter()
                .map(|k| (k.as_str(), Tag::Int(0)))
                .collect::<Vec<_>>(),
        );
        let order: Vec<&str> = hash_map_order(&c, &[]).iter().map(|e| e.0).collect();
        assert_eq!(
            order,
            [
                "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "q"
            ]
        );
        // The table is as large as it grew, whatever was taken out since.
        let order: Vec<&str> = hash_map_order(&c, &["b", "c"])
            .iter()
            .map(|e| e.0)
            .collect();
        assert_eq!(order.last(), Some(&"q"));
    }

    #[test]
    fn values_are_written_as_the_chat_shows_them() {
        let tag = Tag::Compound(compound(&[
            ("b", Tag::Byte(1)),
            ("s", Tag::Short(-2)),
            ("l", Tag::Long(3)),
            ("f", Tag::Float(0.5)),
            ("d", Tag::Double(1e-5)),
            ("q", Tag::String("it's \"x\"".into())),
            ("weird key", Tag::Int(0)),
            ("nums", Tag::List(vec![Tag::Int(1), Tag::Int(2)])),
            ("strs", Tag::List(vec![Tag::String("a".into())])),
            ("ia", Tag::IntArray(vec![1, -1])),
            ("e", Tag::List(Vec::new())),
            ("c", Tag::Compound(Compound::new())),
        ]));
        let s = pretty(&tag);
        for part in [
            "b: 1b",
            "s: -2s",
            "l: 3L",
            "f: 0.5f",
            "d: 1.0E-5d",
            "q: \"it's \\\"x\\\"\"",
            "\"weird key\": 0",
            "nums: [1, 2]",
            "strs: [\"a\"]",
            "ia: [I; 1, -1]",
            "e: []",
            "c: {}",
        ] {
            assert!(s.contains(part), "{part} in {s}");
        }
        assert!(s.starts_with('{') && s.ends_with('}'));
        // The compact form sorts its keys and leaves out the spaces.
        let small = Tag::Compound(compound(&[
            ("z", Tag::Byte(1)),
            ("a", Tag::String("x".into())),
        ]));
        assert_eq!(compact(&small), "{a:\"x\",z:1b}");
        // `remove`d keys are gone.
        let without = pretty_without(&tag, &["b", "s"]);
        assert!(!without.contains("b: 1b") && !without.contains("s: -2s"));
        assert_eq!(
            pretty_without(
                &Tag::Compound(compound(&[("UUID", Tag::Int(1))])),
                &["UUID"]
            ),
            "{}"
        );
    }
}
