//! A bundle in use throwing its stacks out, with the game's items (`RUTHENIUM_GAME_DIR`).

use ruthenium_data::v26_3::registries::{DataComponentType as K, Item};
use ruthenium_protocol::item::{Component, ComponentPatch, ItemStack};
use ruthenium_protocol::packets::play;

use super::super::tests::{NONE, standing, world};
use super::super::{Env, Others};
use super::*;
use crate::block::testing::Fixture;
use crate::entity::{Entities, PlayerInfos};
use crate::item::Stack;

/// The ticks left (before the count goes down) on which a use throws, from its start to
/// 4 ticks past the end.
#[test]
fn a_bundle_throws_first_then_every_second_tick_after_ten() {
    let ticks: Vec<i32> = (-4..=BUNDLE_USE_DURATION)
        .rev()
        .filter(|&t| bundle_drops_on(t))
        .collect();
    let mut want = vec![200];
    want.extend((-4..=188).rev().filter(|t| t % 2 == 0));
    assert_eq!(ticks, want);
    // Not on 199 to 189, nor on odd ticks (negative ones included: Java's `%`).
    for t in [199, 190, 189, 187, 1, -1, -3] {
        assert!(!bundle_drops_on(t), "{t}");
    }
}

fn template(name: &str, count: i32) -> ItemStack {
    ItemStack {
        item: Item::from_name(name).unwrap().id() as i32,
        count,
        patch: ComponentPatch::default(),
    }
}

/// A bundle holding `list` (the first comes out first).
fn bundle(items: &crate::item::Items, list: Vec<ItemStack>) -> Stack {
    items.stack(&ItemStack {
        item: Item::Bundle.id() as i32,
        count: 1,
        patch: ComponentPatch {
            added: vec![(
                K::BundleContents.id() as i32,
                Component::BundleContents(list),
            )],
            ..Default::default()
        },
    })
}

fn held(stack: &Stack, items: &crate::item::Items) -> Vec<String> {
    let c = Contents::of(stack, items).expect("a bundle");
    c.items.iter().map(Stack::describe).collect()
}

/// What each tick of a use from `hand` threw: (tick, the bundle's stacks after it,
/// its sounds, the swing going on after it).
type Thrown = Vec<(
    i32,
    Vec<String>,
    Vec<PlayerSound>,
    Option<crate::avatar::Swing>,
)>;

fn use_for(
    ticks: i32,
    hand: Hand,
    stack: Stack,
    with_items: bool,
) -> Option<(Thrown, LocalPlayer)> {
    let items = Fixture::new()?.items().clone();
    let (level, blocks, tags) = world();
    let (entities, players) = (Entities::default(), PlayerInfos::default());
    let env = Env {
        level: &level,
        blocks: &blocks,
        tags: &tags,
        colliders: &[],
        others: Some(Others {
            entities: &entities,
            players: &players,
            items: with_items.then_some(&items),
        }),
    };
    let mut p = standing(&env, play::SURVIVAL);
    p.inventory.set_hand(hand, stack);
    p.start_using_item(hand);
    assert_eq!(p.use_remaining, BUNDLE_USE_DURATION);
    let mut out = Vec::new();
    for n in 0..ticks {
        p.sounds.clear();
        p.tick(&env, NONE);
        let swing = p.first_person.swing_state().0;
        if !p.sounds.is_empty() {
            out.push((n, held(p.hand(hand), &items), p.sounds.clone(), swing));
        }
    }
    Some((out, p))
}

fn three(items: &crate::item::Items) -> Stack {
    bundle(
        items,
        vec![
            template("minecraft:stone", 16),
            template("minecraft:dirt", 8),
            template("minecraft:apple", 2),
        ],
    )
}

/// A full bundle held in use throws its first stack on the use's first tick, the next
/// two on ticks 12 and 14, then nothing: each throw with the remove sound where the
/// player is, the drop sound's draw and a swing of the main hand; the hand's stack stays
/// the one in use.
#[test]
fn a_full_bundle_empties_one_stack_at_a_time() {
    let Some(items) = Fixture::new().map(|f| f.items().clone()) else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let (thrown, p) = use_for(40, Hand::Main, three(&items), true).unwrap();
    let at = p.position;
    let swing = Some(crate::avatar::Swing {
        off_hand: false,
        kind: 1,
        duration: 6,
    });
    let sounds = vec![
        PlayerSound::BundleRemoveOne { at },
        PlayerSound::BundleDropContents,
    ];
    let s = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let ticks: Vec<_> = thrown
        .iter()
        .map(|t| (t.0, t.1.clone(), t.2.clone()))
        .collect();
    assert_eq!(
        ticks,
        [
            (
                0,
                s(&["minecraft:dirt*8", "minecraft:apple*2"]),
                sounds.clone()
            ),
            (12, s(&["minecraft:apple*2"]), sounds.clone()),
            (14, s(&[]), sounds.clone()),
        ]
    );
    // Each throw swings the main hand (the one on 14 goes on from 12's).
    assert!(thrown.iter().all(|t| t.3 == swing), "{thrown:?}");
    assert!(p.is_using_item());
    assert_eq!(p.use_remaining(), BUNDLE_USE_DURATION - 40);
    assert!(p.use_item().same_object(p.hand(Hand::Main)));
    // Emptied, the item's own (empty) contents are back: no patch entry is left.
    assert!(p.hand(Hand::Main).patch.added.is_empty());
}

/// From the off hand the main hand still swings (`drop` swings it); a stack picked
/// out with the wheel comes out first, and the next from the front.
#[test]
fn the_off_hand_swings_the_main_hand_and_the_pick_goes_first() {
    let Some(items) = Fixture::new().map(|f| f.items().clone()) else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let mut stack = three(&items);
    let mut c = Contents::of(&stack, &items).unwrap();
    c.toggle_selected(1);
    c.write(&mut stack, &items);
    let (thrown, _) = use_for(13, Hand::Off, stack, true).unwrap();
    let got: Vec<_> = thrown.iter().map(|t| (t.0, t.1.clone(), t.3)).collect();
    let swing = Some(crate::avatar::Swing {
        off_hand: false,
        kind: 1,
        duration: 6,
    });
    assert_eq!(
        got,
        [
            (
                0,
                vec![
                    "minecraft:stone*16".to_owned(),
                    "minecraft:apple*2".to_owned()
                ],
                swing
            ),
            (12, vec!["minecraft:apple*2".to_owned()], swing),
        ]
    );
}

/// An empty bundle, or a tick given no items, throws nothing and sounds nothing.
#[test]
fn nothing_to_throw_is_silent() {
    let Some(items) = Fixture::new().map(|f| f.items().clone()) else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let (thrown, _) = use_for(20, Hand::Main, bundle(&items, Vec::new()), true).unwrap();
    assert!(thrown.is_empty(), "{thrown:?}");
    let (thrown, p) = use_for(20, Hand::Main, three(&items), false).unwrap();
    assert!(thrown.is_empty(), "{thrown:?}");
    assert_eq!(held(p.hand(Hand::Main), &items).len(), 3);
}
