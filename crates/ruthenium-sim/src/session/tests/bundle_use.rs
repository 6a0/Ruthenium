//! A bundle held in use in the session: the use key starts it (`use_item`), and the
//! player's tick, given the items, throws its stacks (`BundleItem.onUseTick`).

use super::*;
use crate::inventory::Hand;
use ruthenium_data::v26_3::registries::{DataComponentType as K, Item};
use ruthenium_protocol::item::{Component, ComponentPatch, ItemStack};

fn template(name: &str, count: i32) -> ItemStack {
    ItemStack {
        item: Item::from_name(name).unwrap().id() as i32,
        count,
        patch: ComponentPatch::default(),
    }
}

/// The bundle in the main hand as `id*count`s, the first to come out first.
fn held(r: &Rig) -> Vec<String> {
    let physics = r.game.physics.as_ref().unwrap();
    let p = &r.game.world.as_ref().unwrap().player;
    let c = crate::menu::bundle::Contents::of(p.hand(Hand::Main), &physics.items).unwrap();
    c.items.iter().map(crate::item::Stack::describe).collect()
}

/// Held from the first tick, two stacks: the first goes on the click's tick, the second
/// twelve ticks later; let go, the release goes out and nothing more is thrown.
#[test]
fn a_bundle_held_in_use_throws_on_the_sessions_ticks() {
    let Some(physics) = physics() else {
        return;
    };
    let mut r = start(Some(physics));
    r.packet(play::Clientbound::SetPlayerInventory {
        slot: 0,
        item: ItemStack {
            item: Item::Bundle.id() as i32,
            count: 1,
            patch: ComponentPatch {
                added: vec![(
                    K::BundleContents.id() as i32,
                    Component::BundleContents(vec![
                        template("minecraft:stone", 16),
                        template("minecraft:dirt", 8),
                    ]),
                )],
                ..Default::default()
            },
        },
    });
    r.frame(50);
    assert_eq!(held(&r), ["minecraft:stone*16", "minecraft:dirt*8"]);
    let hold = |use_clicks| FrameInput {
        use_down: true,
        use_clicks,
        ..FrameInput::default()
    };
    let mut thrown = Vec::new();
    for n in 0..16 {
        let before = held(&r);
        r.frame_with(50, hold(u32::from(n == 0)));
        if held(&r) != before {
            thrown.push((n, held(&r)));
        }
    }
    assert_eq!(
        thrown,
        [(0, vec!["minecraft:dirt*8".to_owned()]), (12, Vec::new()),]
    );
    let p = &r.game.world.as_ref().unwrap().player;
    assert!(p.is_using_item());
    r.frame(50);
    assert!(!r.game.world.as_ref().unwrap().player.is_using_item());
}
