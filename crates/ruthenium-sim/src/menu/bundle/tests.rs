//! Bundles' clicks and wheel, with the numbers vanilla's `BundleContents` and
//! `BundleItem` give (`RUTHENIUM_GAME_DIR`: the game's items).

use super::*;
use crate::block::testing::Fixture;
use crate::item::RecipeSets;
use crate::menu::screen::{Clicker, Screen};
use crate::menu::{Input, Kind as MenuKind, Menu};

fn f(numerator: i32, denominator: i32) -> Fraction {
    Fraction {
        numerator,
        denominator,
    }
}

/// The game's items, with the bundles tag as 26.3's data pack has it.
fn items() -> Option<Items> {
    let fixture = Fixture::new()?;
    let mut items = fixture.items().clone();
    let colours = [
        "white",
        "orange",
        "magenta",
        "light_blue",
        "yellow",
        "lime",
        "pink",
        "gray",
        "light_gray",
        "cyan",
        "purple",
        "blue",
        "brown",
        "green",
        "red",
        "black",
    ];
    let mut names = vec!["minecraft:bundle".to_owned()];
    names.extend(colours.iter().map(|c| format!("minecraft:{c}_bundle")));
    Arc::make_mut(&mut items.tags)
        .items
        .set(BUNDLES, names.iter().map(String::as_str));
    Some(items)
}

fn stack(items: &Items, name: &str, count: i32) -> Stack {
    let id = ruthenium_data::v26_3::registries::Item::from_name(name).unwrap();
    items.new_stack(id.id() as i32, count)
}

/// What a bundle holds, as `name*count` from the first.
fn held(stack: &Stack, items: &Items) -> Vec<String> {
    let c = Contents::of(stack, items).expect("a bundle");
    c.items.iter().map(Stack::describe).collect()
}

#[test]
fn contents_fill_by_weight_as_bundle_contents_does() {
    let Some(items) = items() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let items = &items;
    let bundle = stack(items, "minecraft:bundle", 1);
    let mut c = Contents::of(&bundle, items).unwrap();
    assert_eq!(
        (c.items.len(), c.weight, c.selected),
        (0, Fraction::ZERO, -1)
    );
    // 32 stone of 64: half a bundle, all of them taken.
    let mut stone = stack(items, "minecraft:stone", 32);
    assert_eq!(c.try_insert(&mut stone, items), 32);
    assert!(stone.is_empty());
    assert_eq!(c.weight, f(1, 2));
    // 48 more: (1 - 1/2) / (1/64) = 32 fit and join the stone, 16 stay behind.
    let mut more = stack(items, "minecraft:stone", 48);
    assert_eq!(c.max_amount_to_add(f(1, 64)), 32);
    assert_eq!(c.try_insert(&mut more, items), 32);
    assert_eq!(more.count, 16);
    assert_eq!(c.weight, Fraction::ONE);
    assert_eq!(c.items.len(), 1);
    assert_eq!(c.items[0].count, 64);
    // Full: nothing more, not even a sixteenth.
    let mut pearl = stack(items, "minecraft:ender_pearl", 1);
    assert_eq!(c.try_insert(&mut pearl, items), 0);
    assert_eq!(pearl.count, 1);

    // Pearls (16 a stack), a sword (one), a bundle (its contents and a sixteenth).
    let mut c = Contents::of(&bundle, items).unwrap();
    let mut pearls = stack(items, "minecraft:ender_pearl", 4);
    assert_eq!(c.try_insert(&mut pearls, items), 4);
    assert_eq!(c.weight, f(1, 4));
    // A sword weighs a whole bundle: (1 - 1/4) / 1 is under one.
    let mut sword = stack(items, "minecraft:iron_sword", 1);
    assert_eq!(c.max_amount_to_add(Fraction::ONE), 0);
    assert_eq!(c.try_insert(&mut sword, items), 0);
    assert_eq!((sword.count, c.weight), (1, f(1, 4)));
    // 48 more stone: (1 - 1/4) * 64.
    assert_eq!(c.max_amount_to_add(f(1, 64)), 48);

    let mut c = Contents::of(&bundle, items).unwrap();
    let mut inner = stack(items, "minecraft:bundle", 1);
    let mut stones = Contents::of(&inner, items).unwrap();
    stones.try_insert(&mut stack(items, "minecraft:stone", 32), items);
    stones.write(&mut inner, items);
    assert_eq!(weights::stack_weight(&inner, items), Some(f(9, 16)));
    assert_eq!(c.try_insert(&mut inner, items), 1);
    assert_eq!(c.weight, f(9, 16));
    // A shulker box never goes in.
    let mut boxed = stack(items, "minecraft:shulker_box", 1);
    assert_eq!(c.try_insert(&mut boxed, items), 0);
    // One of a kind that stacks to one fills a bundle.
    let mut c = Contents::of(&bundle, items).unwrap();
    let mut a = stack(items, "minecraft:shears", 1);
    let mut b = stack(items, "minecraft:shears", 1);
    assert_eq!(c.try_insert(&mut a, items), 1);
    assert_eq!(c.try_insert(&mut b, items), 0);
    assert_eq!((c.items.len(), c.weight), (1, Fraction::ONE));
    // Stackables do, and the joined stack comes to the front.
    let mut c = Contents::of(&bundle, items).unwrap();
    for (name, n) in [
        ("minecraft:stone", 2),
        ("minecraft:dirt", 3),
        ("minecraft:stone", 1),
    ] {
        c.try_insert(&mut stack(items, name, n), items);
    }
    let names: Vec<String> = c.items.iter().map(Stack::describe).collect();
    assert_eq!(names, ["minecraft:stone*3", "minecraft:dirt*3"]);
}

#[test]
fn removing_takes_the_picked_stack_and_forgets_the_pick() {
    let Some(items) = items() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let items = &items;
    let mut bundle = stack(items, "minecraft:bundle", 1);
    let mut c = Contents::of(&bundle, items).unwrap();
    for (name, n) in [
        ("minecraft:stone", 8),
        ("minecraft:dirt", 16),
        ("minecraft:ender_pearl", 2),
    ] {
        c.try_insert(&mut stack(items, name, n), items);
    }
    // pearl*2, dirt*16, stone*8: 1/8 + 1/4 + 1/8.
    assert_eq!(c.weight, f(1, 2));
    // Picking: one there, again (none), one past the end (none).
    c.toggle_selected(1);
    assert_eq!(c.selected, 1);
    c.toggle_selected(1);
    assert_eq!(c.selected, -1);
    c.toggle_selected(3);
    assert_eq!(c.selected, -1);
    c.toggle_selected(1);
    // The pick travels with the stack and its copies, not with what the server sends.
    c.clone().write(&mut bundle, items);
    assert_eq!(bundle.bundle_selected(), 1);
    assert_eq!(bundle.copy().bundle_selected(), 1);
    // Its item definition draws the pick, and goes by how full it is.
    let drawn = |s: &Stack| s.c.bundle_item.as_ref().map(|s| s.describe());
    assert_eq!(drawn(&bundle).as_deref(), Some("minecraft:dirt*16"));
    assert_eq!(bundle.c.bundle_fullness, 0.5);
    let sent = ItemStack {
        item: bundle.item,
        count: 1,
        patch: (*bundle.patch).clone(),
    };
    assert_eq!(items.stack(&sent).bundle_selected(), -1);
    assert_eq!(drawn(&items.stack(&sent)), None);
    assert_eq!(items.stack(&sent).c.bundle_fullness, 0.5);
    assert_eq!(held(&items.stack(&sent), items).len(), 3);
    // The pick comes out first, then the front.
    let out = c.remove_one(items).unwrap();
    assert_eq!(out.describe(), "minecraft:dirt*16");
    assert_eq!((c.selected, c.weight), (-1, f(1, 4)));
    let out = c.remove_one(items).unwrap();
    assert_eq!(out.describe(), "minecraft:ender_pearl*2");
    c.remove_one(items).unwrap();
    assert!(c.remove_one(items).is_none());
    assert_eq!(c.weight, Fraction::ZERO);
    // Emptied, the bundle is as it came: its patch drops the contents.
    c.write(&mut bundle, items);
    assert!(bundle.patch.get(Kind::BundleContents).is_none());
    assert_eq!(bundle.bundle_selected(), -1);
    assert_eq!((drawn(&bundle), bundle.c.bundle_fullness), (None, 0.0));
    // Something that isn't a bundle has no contents.
    assert!(Contents::of(&stack(items, "minecraft:stone", 1), items).is_none());
}

fn who(items: &Items) -> Who<'_> {
    static RECIPES: std::sync::LazyLock<RecipeSets> = std::sync::LazyLock::new(RecipeSets::new);
    Who {
        items,
        recipes: &RECIPES,
        creative: false,
    }
}

/// The inventory menu with `stacks` in its slots from 9 on.
fn inventory(items: &Items, stacks: &[(&str, i32)]) -> (Menu, Inventory) {
    let mut m = Menu::inventory();
    let mut inv = Inventory::default();
    for (k, &(name, n)) in stacks.iter().enumerate() {
        let s = if name.is_empty() {
            Stack::empty()
        } else {
            stack(items, name, n)
        };
        m.set_item(&mut inv, 9 + k as i32, 0, s);
    }
    (m, inv)
}

fn click(m: &mut Menu, inv: &mut Inventory, items: &Items, slot: i32, button: i32) -> Outcome {
    m.clicked(inv, &who(items), slot, button, Input::Pickup)
}

#[test]
fn a_carried_bundle_takes_from_and_gives_to_slots() {
    let Some(items) = items() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let items = &items;
    let (mut m, mut inv) = inventory(
        items,
        &[
            ("minecraft:bundle", 1),
            ("minecraft:stone", 40),
            ("minecraft:dirt", 64),
            ("", 0),
            ("minecraft:shulker_box", 1),
        ],
    );
    // Pick the bundle up (a plain click: it overrides nothing with nothing carried).
    let out = click(&mut m, &mut inv, items, 9, 0);
    assert!(out.sounds.is_empty());
    assert_eq!(m.carried.describe(), "minecraft:bundle*1");
    // Left on stone: all 40 go in.
    let out = click(&mut m, &mut inv, items, 10, 0);
    assert_eq!(out.sounds, [Sound::Insert]);
    assert!(m.item(&inv, 10).is_empty());
    assert_eq!(held(&m.carried, items), ["minecraft:stone*40"]);
    // Left on dirt: 24 fit (64 - 40), 40 stay.
    let out = click(&mut m, &mut inv, items, 11, 0);
    assert_eq!(out.sounds, [Sound::Insert]);
    assert_eq!(m.item(&inv, 11).count, 40);
    assert_eq!(
        held(&m.carried, items),
        ["minecraft:dirt*24", "minecraft:stone*40"]
    );
    // Full: the dirt stays, the insert fails.
    let out = click(&mut m, &mut inv, items, 11, 0);
    assert_eq!(out.sounds, [Sound::InsertFail]);
    assert_eq!(m.item(&inv, 11).count, 40);
    // The shulker box never goes in.
    let out = click(&mut m, &mut inv, items, 13, 0);
    assert_eq!(out.sounds, [Sound::InsertFail]);
    assert_eq!(m.item(&inv, 13).count, 1);
    // Right on the empty slot: the front stack comes out into it.
    let out = click(&mut m, &mut inv, items, 12, 1);
    assert_eq!(out.sounds, [Sound::RemoveOne]);
    assert_eq!(m.item(&inv, 12).describe(), "minecraft:dirt*24");
    assert_eq!(held(&m.carried, items), ["minecraft:stone*40"]);
    // Right on a full slot: a plain right click (the bundle can't go there: swapped).
    let out = click(&mut m, &mut inv, items, 11, 1);
    assert!(out.sounds.is_empty());
    assert_eq!(m.carried.describe(), "minecraft:dirt*40");
    assert_eq!(m.item(&inv, 11).describe(), "minecraft:bundle*1");
}

#[test]
fn a_bundle_in_a_slot_takes_the_carried_stack_and_gives_its_pick() {
    let Some(items) = items() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let items = &items;
    let (mut m, mut inv) = inventory(
        items,
        &[
            ("minecraft:bundle", 1),
            ("minecraft:stone", 16),
            ("minecraft:ender_pearl", 3),
            ("minecraft:iron_sword", 1),
        ],
    );
    for slot in [10, 11] {
        click(&mut m, &mut inv, items, slot, 0);
        let out = click(&mut m, &mut inv, items, 9, 0);
        assert_eq!(out.sounds, [Sound::Insert]);
        assert!(m.carried.is_empty());
    }
    assert_eq!(
        held(m.item(&inv, 9), items),
        ["minecraft:ender_pearl*3", "minecraft:stone*16"]
    );
    // A sword weighs a whole bundle: 7/16 is too much.
    click(&mut m, &mut inv, items, 12, 0);
    let out = click(&mut m, &mut inv, items, 9, 0);
    assert_eq!(out.sounds, [Sound::InsertFail]);
    assert_eq!(m.carried.describe(), "minecraft:iron_sword*1");
    click(&mut m, &mut inv, items, 12, 0);
    // Pick the stone, then right-click with nothing carried: the stone comes out.
    m.bundle_toggle_selected(&mut inv, 9, 1, items);
    assert_eq!(m.item(&inv, 9).bundle_selected(), 1);
    let out = click(&mut m, &mut inv, items, 9, 1);
    assert_eq!(out.sounds, [Sound::RemoveOne]);
    assert_eq!(m.carried.describe(), "minecraft:stone*16");
    assert_eq!(m.item(&inv, 9).bundle_selected(), -1);
    // A right click with something carried lets go of the pick and swaps.
    click(&mut m, &mut inv, items, 10, 0);
    m.bundle_toggle_selected(&mut inv, 9, 0, items);
    click(&mut m, &mut inv, items, 12, 0);
    let out = click(&mut m, &mut inv, items, 9, 1);
    assert!(out.sounds.is_empty());
    assert_eq!(m.carried.describe(), "minecraft:bundle*1");
    assert_eq!(m.carried.bundle_selected(), -1);
    // A carried bundle on the sword can't take it; on an empty slot it is put down.
    let out = click(&mut m, &mut inv, items, 9, 0);
    assert_eq!(out.sounds, [Sound::InsertFail]);
    let out = click(&mut m, &mut inv, items, 12, 0);
    assert!(out.sounds.is_empty() && m.carried.is_empty());
    // A left click with nothing carried lets go of the pick and picks the bundle up.
    m.bundle_toggle_selected(&mut inv, 12, 0, items);
    assert_eq!(m.item(&inv, 12).bundle_selected(), 0);
    let out = click(&mut m, &mut inv, items, 12, 0);
    assert!(out.sounds.is_empty());
    assert_eq!(m.carried.describe(), "minecraft:bundle*1");
    assert_eq!(m.carried.bundle_selected(), -1);
}

#[test]
fn a_bundle_click_sends_the_bundles_new_hash() {
    let Some(items) = items() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let items = &items;
    let (mut m, mut inv) = inventory(items, &[("minecraft:bundle", 1), ("minecraft:stone", 5)]);
    click(&mut m, &mut inv, items, 9, 0);
    let regs: std::collections::HashMap<String, Vec<String>> = Default::default();
    let (packet, out) = m
        .handle_container_input(&mut inv, &who(items), 0, 10, 0, Input::Pickup, &regs)
        .unwrap();
    assert_eq!(out.sounds, [Sound::Insert]);
    // Slot 10 emptied; the carried bundle holds the stone, hashed as its component.
    let bundle = ruthenium_protocol::hashed::hash_stack(
        &ItemStack {
            item: m.carried.item,
            count: 1,
            patch: (*m.carried.patch).clone(),
        },
        &regs,
    )
    .unwrap();
    let kind = Kind::BundleContents.id() as i32;
    assert_eq!(bundle.added.len(), 1);
    assert_eq!(bundle.added[0].0, kind);
    let want = ruthenium_protocol::packets::play::container_click(
        0,
        0,
        10,
        0,
        0,
        &[(10, None)],
        Some(&bundle),
    );
    assert_eq!(packet, want);
}

/// A screen's clicker over a menu, keeping what it would send.
struct Fake<'a> {
    menu: Menu,
    inv: Inventory,
    items: &'a Items,
    picks: Vec<(usize, i32)>,
}

impl Clicker for Fake<'_> {
    fn menu(&self) -> &Menu {
        &self.menu
    }
    fn inventory(&self) -> &Inventory {
        &self.inv
    }
    fn who(&self) -> Who<'_> {
        who(self.items)
    }
    fn click(&mut self, slot: i32, button: i32, input: Input) {
        let w = who(self.items);
        self.menu.clicked(&mut self.inv, &w, slot, button, input);
    }
    fn work(&mut self, f: &mut dyn FnMut(&mut Menu, &mut Inventory, &Who)) {
        let w = who(self.items);
        f(&mut self.menu, &mut self.inv, &w);
    }
    fn select_bundle_item(&mut self, slot: usize, selected: i32) {
        let items = self.items;
        self.menu
            .bundle_toggle_selected(&mut self.inv, slot, selected, items);
        self.picks.push((slot, selected));
    }
}

#[test]
fn the_wheel_picks_through_the_stacks_shown() {
    let Some(items) = items() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let items = &items;
    let (mut menu, mut inv) = inventory(
        items,
        &[
            ("minecraft:bundle", 1),
            ("minecraft:stone", 1),
            ("minecraft:dirt", 1),
            ("minecraft:sand", 1),
            ("minecraft:red_bundle", 1),
        ],
    );
    for slot in [10, 11, 12] {
        click(&mut menu, &mut inv, items, slot, 0);
        click(&mut menu, &mut inv, items, 9, 0);
    }
    let mut c = Fake {
        menu,
        inv,
        items,
        picks: Vec::new(),
    };
    let mut s = Screen::new(MenuKind::Inventory, 400, 300);
    // Over nothing, the wheel goes on; over an empty bundle too (nothing shown).
    assert!(!s.bundle_scrolled(&mut c, 0.0, 1.0));
    s.hovered = Some(13);
    assert!(!s.bundle_scrolled(&mut c, 0.0, 1.0));
    s.hovered = Some(9);
    // Up from none: the last of the three; up again: the one before.
    assert!(s.bundle_scrolled(&mut c, 0.0, 1.0));
    assert!(s.bundle_scrolled(&mut c, 0.0, 1.0));
    // Half notches add up to one; down twice wraps round to the first.
    assert!(s.bundle_scrolled(&mut c, 0.0, 0.5));
    assert!(s.bundle_scrolled(&mut c, 0.0, 0.5));
    assert!(s.bundle_scrolled(&mut c, 0.0, -1.0));
    assert!(s.bundle_scrolled(&mut c, 0.0, -1.0));
    // Sideways without vertical motion turns as `-wheelX`: right is down.
    assert!(s.bundle_scrolled(&mut c, 1.0, 0.0));
    assert_eq!(c.picks, [(9, 2), (9, 1), (9, 0), (9, 1), (9, 2), (9, 0)]);
    assert_eq!(c.menu.item(&c.inv, 9).bundle_selected(), 0);
    // The pick (the sand, put in last) comes out first with a right click.
    s.bundle_scrolled(&mut c, 0.0, -1.0);
    c.click(9, 1, Input::Pickup);
    assert_eq!(c.menu.carried.describe(), "minecraft:dirt*1");
    assert_eq!(c.menu.item(&c.inv, 9).bundle_selected(), -1);
    c.click(10, 0, Input::Pickup);
    // Leaving the slot lets go (and says so even with nothing picked).
    c.picks.clear();
    s.bundle_stop_hovering(&mut c, 9);
    s.bundle_stop_hovering(&mut c, 10);
    assert_eq!(c.picks, [(9, -1)]);
    // A shift-click or a swap on it lets go first; a pickup doesn't.
    c.picks.clear();
    Screen::bundle_clicked(&mut c, Some(9), Input::QuickMove);
    Screen::bundle_clicked(&mut c, Some(9), Input::Swap);
    Screen::bundle_clicked(&mut c, Some(9), Input::Pickup);
    Screen::bundle_clicked(&mut c, Some(10), Input::QuickMove);
    assert_eq!(c.picks, [(9, -1), (9, -1)]);
    // Closing over it lets go of its pick.
    s.bundle_scrolled(&mut c, 0.0, 1.0);
    assert_eq!(c.menu.item(&c.inv, 9).bundle_selected(), 1);
    assert_eq!(s.bundle_closing(&mut c), Some(9));
    assert_eq!(c.menu.item(&c.inv, 9).bundle_selected(), -1);
    s.hovered = Some(10);
    assert_eq!(s.bundle_closing(&mut c), None);
    // One stack: the first notch picks it, the next has nowhere else to go (no packet).
    c.click(13, 0, Input::Pickup);
    c.click(10, 0, Input::Pickup);
    c.click(13, 0, Input::Pickup);
    c.picks.clear();
    s.hovered = Some(13);
    assert!(s.bundle_scrolled(&mut c, 0.0, 1.0));
    assert!(s.bundle_scrolled(&mut c, 0.0, 1.0));
    assert!(s.bundle_scrolled(&mut c, 0.0, -1.0));
    assert_eq!(c.picks, [(13, 0)]);
}
