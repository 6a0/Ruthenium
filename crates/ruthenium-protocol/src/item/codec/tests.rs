//! The codec-form reader against vanilla's own decoding (`golden`), and its edge cases.

use std::collections::HashMap;

use super::*;
use crate::hashed::{HashedStack, try_hash_stack};
use crate::item::Component;

pub(super) struct Case {
    pub name: &'static str,
    /// The template as network NBT.
    pub nbt: &'static [u8],
    /// Decoded with the client's registries (play).
    pub play: Expect,
    /// Decoded without them (configuration).
    pub config: Expect,
}

pub(super) enum Expect {
    /// The codec refuses it.
    Error,
    /// The template: its item, its count and its patch hashed as a container click
    /// hashes a stack's, and whether `ItemStackTemplate.create` keeps it (that check
    /// needs the items' defaults: it is the simulation's).
    Stack {
        item: i32,
        count: i32,
        added: &'static [(i32, i32)],
        removed: &'static [i32],
        #[allow(dead_code)]
        created: bool,
    },
}

/// Cases read otherwise than vanilla reads them, and why.
const KNOWN: &[(&str, bool, &str)] = &[
    // (case, in play, why)
    (
        "hover item",
        true,
        "a hover event's item components hash as their NBT (crate::hashed)",
    ),
    (
        "hover item",
        false,
        "a hover event's item components hash as their NBT (crate::hashed)",
    ),
    (
        "click dialog",
        false,
        "text is checked for its shape only: a dialog key needs registries",
    ),
    (
        "can break nbt",
        true,
        "an NBT predicate given as SNBT is not parsed here",
    ),
];

/// The registries' keys in id order, and the tags the cases name.
struct Regs {
    keys: HashMap<String, Vec<String>>,
    tags: HashMap<&'static str, &'static [&'static str]>,
}

impl Registries for Regs {
    fn id(&self, registry: &str, key: &str) -> Option<i32> {
        let keys = self.keys.get(registry)?;
        keys.iter().position(|k| k == key).map(|i| i as i32)
    }

    fn has_tag(&self, registry: &str, tag: &str) -> bool {
        self.tags.get(registry).is_some_and(|t| t.contains(&tag))
    }
}

fn regs() -> Regs {
    Regs {
        keys: crate::hashed::golden::REGISTRIES
            .iter()
            .map(|(r, keys)| (r.to_string(), keys.iter().map(|k| k.to_string()).collect()))
            .collect(),
        tags: golden::TAGS.iter().copied().collect(),
    }
}

fn tag_of(case: &Case) -> Tag {
    let (tag, used) = crate::nbt::read_network(case.nbt).expect("golden NBT");
    assert_eq!(used, case.nbt.len(), "{}", case.name);
    tag.expect("golden NBT")
}

/// What is wrong with `got` for `want`, if anything.
fn mismatch(got: &R<ItemStack>, want: &Expect, regs: &Regs) -> Option<String> {
    match (want, got) {
        (Expect::Error, Ok(s)) => Some(format!("read {s:?}, vanilla refuses it")),
        (Expect::Error, Err(_)) => None,
        (Expect::Stack { .. }, Err(e)) => Some(format!("refused: {e}")),
        (
            Expect::Stack {
                item,
                count,
                added,
                removed,
                ..
            },
            Ok(s),
        ) => {
            let mut h = match try_hash_stack(s, &regs.keys) {
                Ok(Some(h)) => h,
                other => return Some(format!("can't hash {s:?}: {other:?}")),
            };
            h.added.sort_unstable();
            h.removed.sort_unstable();
            let want = HashedStack {
                item: *item,
                count: *count,
                added: added.to_vec(),
                removed: removed.to_vec(),
            };
            (h != want).then(|| format!("hashed {h:?}, vanilla {want:?}"))
        }
    }
}

fn golden(play: bool) {
    let regs = regs();
    let mut wrong = Vec::new();
    for case in golden::CASES {
        let tag = tag_of(case);
        let (got, want) = if play {
            (read_template(&tag, Some(&regs)), &case.play)
        } else {
            (read_template(&tag, None), &case.config)
        };
        let known = KNOWN
            .iter()
            .any(|(name, in_play, _)| *name == case.name && *in_play == play);
        match (mismatch(&got, want, &regs), known) {
            (Some(m), false) => wrong.push(format!("{}: {m}", case.name)),
            (None, true) => wrong.push(format!(
                "{}: listed as known but read as vanilla",
                case.name
            )),
            _ => {}
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases:\n{}",
        wrong.len(),
        golden::CASES.len(),
        wrong.join("\n")
    );
}

#[test]
fn reads_templates_as_vanilla_does_in_play() {
    golden(true);
}

#[test]
fn reads_templates_as_vanilla_does_in_configuration() {
    golden(false);
}

fn compound(entries: Vec<(&str, Tag)>) -> Compound {
    let mut c = Compound::new();
    for (k, v) in entries {
        c.put(k, v);
    }
    c
}

fn s(v: &str) -> Tag {
    Tag::String(v.to_owned())
}

#[test]
fn a_type_both_set_and_removed_keeps_the_later_in_hash_order() {
    // "!damage" comes after "damage" in a 16-bucket Java HashMap, whatever the NBT order.
    for entries in [
        vec![
            ("damage", Tag::Int(1)),
            ("!damage", Tag::Compound(Compound::new())),
        ],
        vec![
            ("!damage", Tag::Compound(Compound::new())),
            ("damage", Tag::Int(1)),
        ],
    ] {
        let patch = read_patch(&compound(entries), None).unwrap();
        assert!(patch.added.is_empty());
        assert!(patch.removes(Kind::Damage));
    }
    // Both must still read.
    let p = compound(vec![
        ("damage", Tag::Int(-1)),
        ("!damage", Tag::Compound(Compound::new())),
    ]);
    assert!(read_patch(&p, None).is_err());
}

#[test]
fn java_map_order_follows_buckets_then_insertion() {
    let t = Tag::Int(0);
    // "a" is bucket 1, "b" bucket 2, "q" (113) bucket 1 of 16: after "a", before "b".
    let entries = [("b", &t), ("q", &t), ("a", &t)];
    assert_eq!(java_map_order(&entries), vec![1, 2, 0]);
}

#[test]
fn removals_name_the_type() {
    let p = compound(vec![("!max_damage", Tag::Compound(Compound::new()))]);
    let patch = read_patch(&p, None).unwrap();
    assert!(patch.added.is_empty());
    assert!(patch.removes(Kind::MaxDamage));
}

/// `NbtOps.getBooleanValue`: any number, true unless it is zero.
#[test]
fn booleans_are_numbers_not_zero() {
    for (value, want) in [
        (Tag::Byte(-1), true),
        (Tag::Float(0.5), true),
        (Tag::Long(0), false),
        (Tag::Double(-0.0), false),
    ] {
        let p = compound(vec![("enchantment_glint_override", value.clone())]);
        let patch = read_patch(&p, None).unwrap();
        assert_eq!(
            patch.get(Kind::EnchantmentGlintOverride),
            Some(&Component::EnchantmentGlintOverride(want)),
            "{value:?}"
        );
    }
    let p = compound(vec![("enchantment_glint_override", s("true"))]);
    assert!(read_patch(&p, None).is_err());
}

#[test]
fn enchantments_resolve_through_the_session_registries() {
    let regs = regs();
    let p = compound(vec![(
        "enchantments",
        Tag::Compound(compound(vec![("minecraft:sharpness", Tag::Int(5))])),
    )]);
    let patch = read_patch(&p, Some(&regs)).unwrap();
    let sharpness = regs
        .id("minecraft:enchantment", "minecraft:sharpness")
        .unwrap();
    assert_eq!(
        patch.get(Kind::Enchantments),
        Some(&Component::Enchantments(vec![(sharpness, 5)]))
    );
    // Without registries (configuration) a key can't be looked up.
    assert!(read_patch(&p, None).is_err());
}

#[test]
fn a_sound_written_out_reads_without_registries() {
    let inline = compound(vec![("sound_id", s("minecraft:block.note_block.bell"))]);
    let p = compound(vec![("break_sound", Tag::Compound(inline))]);
    assert!(read_patch(&p, None).is_ok());
    let p = compound(vec![("break_sound", s("minecraft:block.note_block.bell"))]);
    assert!(read_patch(&p, None).is_err());
    assert!(read_patch(&p, Some(&regs())).is_ok());
}

#[test]
fn template_parts_check_the_item_and_the_count() {
    let regs = regs();
    let t = template("minecraft:diamond_sword", 1, None, Some(&regs)).unwrap();
    assert_eq!(t.item, builtin::Item::DiamondSword.id() as i32);
    assert!(t.patch.is_empty());
    assert!(template("minecraft:nope", 1, None, Some(&regs)).is_err());
    assert!(template("minecraft:air", 1, None, Some(&regs)).is_err());
    assert!(template("minecraft:stone", 0, None, Some(&regs)).is_err());
    assert!(template("minecraft:stone", 100, None, Some(&regs)).is_err());
}

#[test]
fn deep_nesting_is_refused_not_overflowed() {
    let mut item = Tag::String("minecraft:stone".into());
    for _ in 0..200 {
        item = Tag::Compound(compound(vec![
            ("id", s("minecraft:bundle")),
            (
                "components",
                Tag::Compound(compound(vec![("bundle_contents", Tag::List(vec![item]))])),
            ),
        ]));
    }
    let e = read_template(&item, None).unwrap_err();
    assert!(e.0.contains("nested"), "{e}");
}

#[test]
fn hidden_effects_nest_and_end() {
    let mut details = compound(vec![("id", s("speed"))]);
    for _ in 0..200 {
        details = compound(vec![
            ("id", s("speed")),
            ("hidden_effect", Tag::Compound(details)),
        ]);
    }
    let potion = compound(vec![(
        "custom_effects",
        Tag::List(vec![Tag::Compound(details)]),
    )]);
    let p = compound(vec![("potion_contents", Tag::Compound(potion))]);
    assert!(read_patch(&p, None).is_err());
}
