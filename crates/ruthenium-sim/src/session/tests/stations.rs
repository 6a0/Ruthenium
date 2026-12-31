//! The beacon's, the enchanting table's and the lectern's screens in a session: what
//! their buttons and keys send (`super::super::stations`).

use super::*;
use crate::session::stations::ButtonKind;
use ruthenium_data::v26_3::packets::play as pl;
use ruthenium_data::v26_3::registries::{Item, Menu as MenuType};

fn open(r: &mut Rig, id: i32, name: &str) {
    r.packet(play::Clientbound::OpenScreen {
        container_id: id,
        menu_type: MenuType::from_name(name).unwrap().id() as i32,
        title: Tag::String("A screen".into()),
    });
    r.frame_with(
        1,
        FrameInput {
            pointer: Some(Pointer {
                x: 0.0,
                y: 0.0,
                width: 400,
                height: 300,
            }),
            ..FrameInput::default()
        },
    );
    assert!(r.game.container_screen_open());
}

/// The recipe book's search reads the language in use, also when it changed twice since
/// the last search (a new one may take the address of one that went).
#[test]
fn the_recipe_search_follows_the_language() {
    use ruthenium_data::v26_3::registries::DataComponentType;
    use ruthenium_protocol::item::{Component, ComponentPatch, ItemStack};
    use ruthenium_protocol::recipe::{
        RecipeBookAddEntry, RecipeDisplay, RecipeDisplayEntry, SlotDisplay,
    };
    let kind = DataComponentType::CustomName.id() as i32;
    let mut data = Vec::new();
    let name = translation("the.name", Vec::new());
    ruthenium_protocol::nbt::write_network(&mut data, &name).unwrap();
    let named = ItemStack {
        item: Item::Stick.id() as i32,
        count: 1,
        patch: ComponentPatch {
            added: vec![(kind, Component::Other { kind, data })],
            ..ComponentPatch::default()
        },
    };
    let mut r = start(None);
    r.packet(play::Clientbound::RecipeBookAdd {
        entries: vec![RecipeBookAddEntry {
            contents: RecipeDisplayEntry {
                id: 0,
                display: RecipeDisplay::Stonecutter {
                    input: SlotDisplay::Empty,
                    result: SlotDisplay::ItemStack(named),
                    station: SlotDisplay::Empty,
                },
                group: None,
                category: 0,
                crafting_requirements: None,
            },
            flags: 0,
        }],
        replace: true,
    });
    open(&mut r, 1, "minecraft:crafting");
    for i in 0..100 {
        let name = format!("name{i}");
        for name in ["", &name] {
            let language = HashMap::from([("the.name".into(), name.into())]);
            r.game.containers.work.language = Arc::new(language);
        }
        let found = r
            .game
            .with_recipe_book(|_, env| (env.search)(env.book, &name));
        assert_eq!(found.unwrap().len(), 1, "{name}");
    }
}

/// The menus' packets sent.
fn sent(r: &mut Rig) -> Vec<Vec<u8>> {
    let menus = [
        pl::Serverbound::ContainerClick,
        pl::Serverbound::ContainerClose,
        pl::Serverbound::ContainerButtonClick,
        pl::Serverbound::SetBeacon,
    ]
    .map(|p| p.id() as u8);
    r.remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) if menus.contains(&p[0]) => Some(p),
            _ => None,
        })
        .collect()
}

fn press(r: &mut Rig, x: f64, y: f64, button: u8) {
    r.frame_with(
        1,
        FrameInput {
            screen_inputs: vec![
                ScreenInput::Press {
                    button,
                    at: At::Gui(x, y),
                    shift: false,
                    binds: crate::menu::screen::Binds::default(),
                    when: std::time::Instant::now(),
                },
                ScreenInput::Release {
                    button,
                    at: At::Gui(x, y),
                    shift: false,
                    binds: crate::menu::screen::Binds::default(),
                },
            ],
            ..FrameInput::default()
        },
    );
}

fn key(r: &mut Rig, binds: crate::menu::screen::Binds) {
    r.frame_with(
        1,
        FrameInput {
            screen_inputs: vec![ScreenInput::Key {
                binds,
                ctrl: false,
                at: At::Outside,
            }],
            ..FrameInput::default()
        },
    );
}

/// The middle of the first button the view has of `kind`.
fn button(r: &Rig, f: impl Fn(&ButtonKind) -> bool) -> crate::session::Button {
    *r.game
        .station_view()
        .unwrap()
        .buttons
        .iter()
        .find(|b| f(&b.kind))
        .expect("the button")
}

fn middle(b: &crate::session::Button) -> (f64, f64) {
    (f64::from(b.x + b.width / 2), f64::from(b.y + b.height / 2))
}

fn stack(name: &str, count: i32) -> crate::item::Stack {
    let mut s =
        crate::item::Items::default().new_stack(Item::from_name(name).unwrap().id() as i32, 1);
    s.count = count;
    s
}

fn own(r: &mut Rig) -> &mut Vec<crate::item::Stack> {
    &mut r
        .game
        .world
        .as_mut()
        .unwrap()
        .player
        .menus
        .open
        .as_mut()
        .unwrap()
        .own
}

#[test]
fn a_beacons_buttons_choose_and_send_its_effects() {
    let mut r = start(None);
    open(&mut r, 2, "minecraft:beacon");
    let speed = |k: &ButtonKind| {
        matches!(
            k,
            ButtonKind::BeaconEffect {
                effect: 0,
                primary: true,
                ..
            }
        )
    };
    // Until a tick has looked at the levels, no effect can be chosen.
    assert!(!button(&r, speed).active);
    r.packet(play::Clientbound::ContainerSetData {
        container_id: 2,
        id: 0,
        value: 2,
    });
    r.frame(100);
    let b = button(&r, speed);
    assert!(b.active && !b.selected);
    // A third-tier effect needs three levels.
    let strength = |k: &ButtonKind| matches!(k, ButtonKind::BeaconEffect { tier: 2, .. });
    assert!(!button(&r, strength).active);
    let (x, y) = middle(&b);
    press(&mut r, x, y, 1);
    let b = button(&r, speed);
    assert!(b.selected && b.focused);
    let upgrade = |k: &ButtonKind| matches!(k, ButtonKind::BeaconEffect { upgrade: true, .. });
    assert!(button(&r, upgrade).visible);
    // Without a payment Done is off: the press goes to the window, and nothing is sent.
    let done = button(&r, |k| *k == ButtonKind::BeaconConfirm);
    assert!(!done.active);
    let (x, y) = middle(&done);
    press(&mut r, x, y, 1);
    assert!(r.game.container_screen_open());
    assert_eq!(sent(&mut r), Vec::<Vec<u8>>::new());
    own(&mut r)[0] = stack("minecraft:emerald", 1);
    r.frame(100);
    assert!(button(&r, |k| *k == ButtonKind::BeaconConfirm).active);
    // The right button presses nothing.
    press(&mut r, x, y, 3);
    assert!(r.game.container_screen_open());
    press(&mut r, x, y, 1);
    assert!(!r.game.container_screen_open());
    assert_eq!(
        sent(&mut r),
        [play::set_beacon(Some(0), None), play::container_close(2)]
    );
    // The server's data choose them too: haste (2) and regeneration (9), each + 1.
    open(&mut r, 3, "minecraft:beacon");
    for (id, value) in [(0, 4), (1, 3), (2, 10)] {
        r.packet(play::Clientbound::ContainerSetData {
            container_id: 3,
            id,
            value,
        });
    }
    r.frame(100);
    let haste = button(&r, |k| {
        matches!(
            k,
            ButtonKind::BeaconEffect {
                effect: 2,
                primary: true,
                ..
            }
        )
    });
    assert!(haste.selected);
    let regen = button(&r, |k| {
        matches!(
            k,
            ButtonKind::BeaconEffect {
                effect: 9,
                upgrade: false,
                ..
            }
        )
    });
    assert!(regen.selected && regen.active);
    // Another primary takes the secondary away, unless it is that one.
    let speed_button = button(&r, speed);
    let (x, y) = middle(&speed_button);
    press(&mut r, x, y, 1);
    assert!(
        !button(&r, |k| matches!(
            k,
            ButtonKind::BeaconEffect {
                effect: 9,
                upgrade: false,
                ..
            }
        ))
        .selected
    );
    let upgrade_button = button(&r, upgrade);
    let (x, y) = middle(&upgrade_button);
    press(&mut r, x, y, 1);
    assert!(button(&r, upgrade).selected);
    let (x, y) = middle(&speed_button);
    press(&mut r, x, y, 1);
    assert!(button(&r, upgrade).selected);
    let cancel = button(&r, |k| *k == ButtonKind::BeaconCancel);
    let (x, y) = middle(&cancel);
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), [play::container_close(3)]);
}

#[test]
fn an_enchanting_tables_offers_are_sent_when_they_may_be_taken() {
    let mut r = start(None);
    open(&mut r, 4, "minecraft:enchantment");
    r.packet(play::Clientbound::SetExperience {
        progress: 0.0,
        level: 10,
        total: 160,
    });
    for (id, value) in [(0, 1), (1, 5), (2, 30)] {
        r.packet(play::Clientbound::ContainerSetData {
            container_id: 4,
            id,
            value,
        });
    }
    r.frame(1);
    own(&mut r)[0] = stack("minecraft:diamond_sword", 1);
    own(&mut r)[1] = stack("minecraft:lapis_lazuli", 2);
    // The window's corner on a 400 by 300 GUI, and each offer's middle.
    let (left, top) = (f64::from((400 - 176) / 2), f64::from((300 - 166) / 2));
    let offer = |i: i32| (left + 60.0 + 54.0, top + 14.0 + 19.0 * f64::from(i) + 9.0);
    let (x, y) = offer(0);
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), [play::container_button_click(4, 0)]);
    // Any button; the third wants 30 levels and three lapis.
    let (x, y) = offer(1);
    press(&mut r, x, y, 3);
    assert_eq!(sent(&mut r), [play::container_button_click(4, 1)]);
    let (x, y) = offer(2);
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), Vec::<Vec<u8>>::new());
    // Levels enough, lapis not.
    r.game.world.as_mut().unwrap().player.experience_level = 30;
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), Vec::<Vec<u8>>::new());
    r.game.world.as_mut().unwrap().player.experience_level = 10;
    // An item taken away takes the offers along (`slotsChanged`).
    own(&mut r)[1] = stack("minecraft:lapis_lazuli", 3);
    r.game.world.as_mut().unwrap().player.experience_level = 30;
    let (x, y) = offer(2);
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), [play::container_button_click(4, 2)]);
}

/// `EnchantmentScreen.tickBook` with the screen's ticks: the book opens while an offer
/// has a cost, and a new stack in the item slot sends its pages on.
#[test]
fn an_enchanting_tables_book_ticks_with_its_screen() {
    let mut r = start(None);
    open(&mut r, 4, "minecraft:enchantment");
    r.frame(150);
    let book = r.game.station_view().unwrap().book;
    assert_eq!((book.open, book.flip, book.flip_t), (0.0, 0.0, 0.0));
    r.packet(play::Clientbound::ContainerSetData {
        container_id: 4,
        id: 1,
        value: 5,
    });
    own(&mut r)[0] = stack("minecraft:diamond_sword", 1);
    // One tick of 50 ms.
    r.frame(50);
    let book = r.game.station_view().unwrap().book;
    assert!((book.open - 0.2).abs() < 1e-6, "{book:?}");
    assert!(book.flip_t.abs() > 1.0 && book.flip != 0.0, "{book:?}");
    // The same stack leaves the pages' place; the offers gone, the book shuts.
    let target = book.flip_t;
    r.packet(play::Clientbound::ContainerSetData {
        container_id: 4,
        id: 1,
        value: 0,
    });
    r.frame(100);
    let book = r.game.station_view().unwrap().book;
    assert_eq!((book.open, book.flip_t), (0.0, target), "{book:?}");
}

/// A written book's component: its title, author, generation, these pages (string
/// tags) and resolved.
fn written_book(pages: &[&str]) -> crate::item::Stack {
    use ruthenium_data::v26_3::registries::DataComponentType as K;
    use ruthenium_protocol::wire::{write_string, write_varint};
    let mut d = Vec::new();
    write_string(&mut d, "Title");
    d.push(0);
    write_string(&mut d, "Author");
    write_varint(&mut d, 0);
    write_varint(&mut d, pages.len() as i32);
    for p in pages {
        d.push(8);
        d.extend_from_slice(&(p.len() as u16).to_be_bytes());
        d.extend_from_slice(p.as_bytes());
        d.push(0);
    }
    d.push(1);
    crate::item::Items::default().stack(&ruthenium_protocol::item::ItemStack {
        item: Item::WrittenBook.id() as i32,
        count: 1,
        patch: ruthenium_protocol::item::ComponentPatch {
            added: vec![(
                K::WrittenBookContent.id() as i32,
                ruthenium_protocol::item::Component::Other {
                    kind: K::WrittenBookContent.id() as i32,
                    data: d,
                },
            )],
            ..Default::default()
        },
    })
}

#[test]
fn a_lecterns_book_turns_its_pages_on_the_server() {
    use crate::menu::screen::Binds;
    let mut r = start(None);
    r.game.world.as_mut().unwrap().player.abilities.may_build = true;
    open(&mut r, 6, "minecraft:lectern");
    own(&mut r)[0] = written_book(&["one", "two", "three"]);
    r.packet(play::Clientbound::ContainerSetData {
        container_id: 6,
        id: 0,
        value: 1,
    });
    r.frame(1);
    let v = r.game.station_view().unwrap();
    assert_eq!((v.pages.len(), v.page), (3, 1));
    assert_eq!(*v.pages[2], Tag::String("three".into()));
    let back = button(&r, |k| *k == ButtonKind::PageBack);
    assert!(back.visible && button(&r, |k| *k == ButtonKind::PageForward).visible);
    let (x, y) = middle(&back);
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), [play::container_button_click(6, 1)]);
    // The page shown is the server's: at the last, there is no next page.
    r.packet(play::Clientbound::ContainerSetData {
        container_id: 6,
        id: 0,
        value: 7,
    });
    r.frame(1);
    assert_eq!(r.game.station_view().unwrap().page, 2);
    assert!(!button(&r, |k| *k == ButtonKind::PageForward).visible);
    key(
        &mut r,
        Binds {
            page_up: true,
            ..Binds::default()
        },
    );
    assert_eq!(sent(&mut r), [play::container_button_click(6, 1)]);
    // Page Down presses it all the same; the inventory key does nothing here.
    key(
        &mut r,
        Binds {
            page_down: true,
            ..Binds::default()
        },
    );
    key(
        &mut r,
        Binds {
            inventory: true,
            ..Binds::default()
        },
    );
    assert!(r.game.container_screen_open());
    assert_eq!(sent(&mut r), [play::container_button_click(6, 2)]);
    let take = button(&r, |k| *k == ButtonKind::TakeBook);
    let (x, y) = middle(&take);
    press(&mut r, x, y, 1);
    assert_eq!(sent(&mut r), [play::container_button_click(6, 3)]);
    key(
        &mut r,
        Binds {
            escape: true,
            ..Binds::default()
        },
    );
    assert!(!r.game.container_screen_open());
    assert_eq!(sent(&mut r), [play::container_close(6)]);
    // A player that may not build has Done alone, as wide as two.
    r.game.world.as_mut().unwrap().player.abilities.may_build = false;
    open(&mut r, 7, "minecraft:lectern");
    let v = r.game.station_view().unwrap();
    assert!(!v.buttons.iter().any(|b| b.kind == ButtonKind::TakeBook));
    assert_eq!(button(&r, |k| *k == ButtonKind::Done).width, 200);
}

#[test]
fn a_mounts_inventory_opens_with_its_slots() {
    use ruthenium_data::v26_3::registries::EntityType;
    // (With the prepared game: entities need its types.)
    let Some(physics) = physics() else {
        return;
    };
    let mut r = rig(Some(physics));
    r.packet(login());
    r.frame(50);
    for (entity_id, name) in [
        (900, "minecraft:llama"),
        (901, "minecraft:donkey"),
        (902, "minecraft:pig"),
    ] {
        r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
            entity_id,
            uuid: entity_id as u128,
            entity_type: EntityType::from_name(name).unwrap().id() as i32,
            position: [0.0, 10.0, 0.0],
            movement: [0.0; 3],
            x_rot: 0,
            y_rot: 0,
            y_head_rot: 0,
            data: 0,
        })));
    }
    r.frame(1);
    r.packet(play::Clientbound::MountScreenOpen {
        container_id: 8,
        inventory_columns: 3,
        entity_id: 900,
    });
    r.frame(1);
    let menu = r.game.world.as_ref().unwrap().player.menus.container();
    let crate::menu::Kind::Mount(m) = menu.kind else {
        panic!("{:?}", menu.kind);
    };
    assert_eq!((menu.id, menu.slots.len(), m.columns), (8, 2 + 9 + 36, 3));
    // Its screen draws the llama it was opened for.
    assert_eq!(m.entity_id, Some(900));
    // A llama wears a carpet, and has no saddle.
    assert!(!m.saddle_shown && m.body_shown && m.llama);
    // An untamed donkey shows neither.
    r.packet(play::Clientbound::MountScreenOpen {
        container_id: 9,
        inventory_columns: 0,
        entity_id: 901,
    });
    r.frame(1);
    let menu = r.game.world.as_ref().unwrap().player.menus.container();
    let crate::menu::Kind::Mount(m) = menu.kind else {
        panic!();
    };
    assert_eq!(menu.slots.len(), 2 + 36);
    assert!(!m.saddle && !m.saddle_shown && !m.body_shown);
    // A horse wears a saddle and armour by the server's entity type tags.
    let horse = EntityType::from_name("minecraft:horse").unwrap().id() as i32;
    r.packet(play::Clientbound::UpdateTags(vec![
        ruthenium_protocol::packets::configuration::RegistryTags {
            registry: "minecraft:entity_type".into(),
            tags: vec![
                ("minecraft:can_equip_saddle".into(), vec![horse]),
                ("minecraft:can_wear_horse_armor".into(), vec![horse]),
            ],
        },
    ]));
    r.packet(play::Clientbound::AddEntity(Box::new(play::AddEntity {
        entity_id: 903,
        uuid: 903,
        entity_type: horse,
        position: [0.0, 10.0, 0.0],
        movement: [0.0; 3],
        x_rot: 0,
        y_rot: 0,
        y_head_rot: 0,
        data: 0,
    })));
    r.frame(1);
    r.packet(play::Clientbound::MountScreenOpen {
        container_id: 11,
        inventory_columns: 0,
        entity_id: 903,
    });
    r.frame(1);
    let menu = r.game.world.as_ref().unwrap().player.menus.container();
    let crate::menu::Kind::Mount(m) = menu.kind else {
        panic!();
    };
    assert!(m.saddle_shown && m.body_shown, "{m:?}");
    assert_eq!(m.entity_id, Some(903));
    // A pig has no inventory screen: nothing opens.
    r.packet(play::Clientbound::MountScreenOpen {
        container_id: 10,
        inventory_columns: 0,
        entity_id: 902,
    });
    r.frame(1);
    assert_eq!(
        r.game.world.as_ref().unwrap().player.menus.container().id,
        11
    );
}

fn writable_book_stack(pages: Option<&[&str]>) -> crate::item::Stack {
    use ruthenium_data::v26_3::registries::DataComponentType as K;
    use ruthenium_protocol::wire::{write_string, write_varint};
    let mut patch = ruthenium_protocol::item::ComponentPatch::default();
    if let Some(pages) = pages {
        let mut d = Vec::new();
        write_varint(&mut d, pages.len() as i32);
        for p in pages {
            write_string(&mut d, p);
            d.push(0);
        }
        patch.added.push((
            K::WritableBookContent.id() as i32,
            ruthenium_protocol::item::Component::Other {
                kind: K::WritableBookContent.id() as i32,
                data: d,
            },
        ));
    }
    let mut stack = crate::item::Items::default().stack(&ruthenium_protocol::item::ItemStack {
        item: Item::WritableBook.id() as i32,
        count: 1,
        patch,
    });
    let c = Arc::make_mut(&mut stack.c);
    c.class = crate::item::Class::Book;
    c.writable_book = true;
    stack
}

#[test]
fn handheld_open_book_packet_opens_written_and_writable_books_only() {
    let mut r = start(None);
    let _ = r.events.try_iter().count();

    // Main hand holds a written book -> OpenBook(0) emits OpenBookView.
    let w = r.game.world.as_mut().unwrap();
    w.player.inventory.selected = 0;
    w.player.inventory.items[0] = written_book(&["First page", "Second page"]);
    r.packet(play::Clientbound::OpenBook { hand: 0 });
    r.frame(1);
    let evs: Vec<_> = r.events.try_iter().collect();
    assert_eq!(
        evs,
        vec![SessionEvent::OpenBookView {
            pages: vec![
                Arc::new(Tag::String("First page".into())),
                Arc::new(Tag::String("Second page".into())),
            ]
            .into(),
        }]
    );

    // Off hand holds a fresh writable book (default component, no patch) -> OpenBook(1)
    // emits OpenBookView with empty pages.
    r.game
        .world
        .as_mut()
        .unwrap()
        .player
        .inventory
        .set_hand(crate::inventory::Hand::Off, writable_book_stack(None));
    r.packet(play::Clientbound::OpenBook { hand: 1 });
    r.frame(1);
    let evs: Vec<_> = r.events.try_iter().collect();
    assert_eq!(
        evs,
        vec![SessionEvent::OpenBookView {
            pages: Vec::new().into(),
        }]
    );

    // Off hand holds a patched writable book -> pages decoded as literal Tag::String.
    r.game.world.as_mut().unwrap().player.inventory.set_hand(
        crate::inventory::Hand::Off,
        writable_book_stack(Some(&["Draft 1", "Draft 2"])),
    );
    r.packet(play::Clientbound::OpenBook { hand: 1 });
    r.frame(1);
    let evs: Vec<_> = r.events.try_iter().collect();
    assert_eq!(
        evs,
        vec![SessionEvent::OpenBookView {
            pages: vec![
                Arc::new(Tag::String("Draft 1".into())),
                Arc::new(Tag::String("Draft 2".into())),
            ]
            .into(),
        }]
    );

    // Non-book item in main hand -> OpenBook(0) emits nothing.
    r.game.world.as_mut().unwrap().player.inventory.items[0] = crate::item::Stack::empty();
    r.packet(play::Clientbound::OpenBook { hand: 0 });
    r.frame(1);
    assert!(r.events.try_iter().next().is_none());
}

#[test]
fn using_writable_book_opens_edit_screen_and_saving_updates_local_copy_and_sends_packet() {
    use crate::inventory::Hand;
    let mut r = start(Some(empty_physics()));
    r.game.phase = Phase::Play;
    r.game.name = "Developer".into();
    // Advance one tick so the player enters the world (`Loaded`) and keybinds run.
    r.frame(50);
    let _ = r.events.try_iter().count();

    // Hold a writable book in hotbar slot 3 and right-click.
    {
        let w = r.game.world.as_mut().unwrap();
        w.player.inventory.selected = 3;
        w.player.inventory.items[3] = writable_book_stack(Some(&["Old page"]));
    }
    let _ = r.remote.sent();
    r.frame_with(
        50,
        FrameInput {
            use_clicks: 1,
            use_down: true,
            ..FrameInput::default()
        },
    );
    let evs: Vec<_> = r.events.try_iter().collect();
    assert!(
        evs.contains(&SessionEvent::OpenBookEdit {
            hand: Hand::Main,
            pages: vec!["Old page".into()],
            owner: "Developer".into(),
        }),
        "expected OpenBookEdit event, got {evs:?}"
    );
    let sent_packets: Vec<Vec<u8>> = r
        .remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(
        sent_packets
            .iter()
            .any(|p| p[0] == pl::Serverbound::UseItem.id() as u8),
        "using a writable book should still send UseItem"
    );

    // Save unsigned edits: sends ServerboundEditBookPacket(slot=3, pages, None) and
    // updates local item copy.
    r.game.control(Command::EditBook {
        hand: Hand::Main,
        pages: vec!["New page 1".into(), "By Developer".into()],
        title: None,
    });
    let edit_packets: Vec<Vec<u8>> = r
        .remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) if p[0] == pl::Serverbound::EditBook.id() as u8 => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(
        edit_packets,
        vec![play::edit_book(
            3,
            &["New page 1".into(), "By Developer".into()],
            None
        )]
    );
    let updated = &r.game.world.as_ref().unwrap().player.inventory.items[3];
    assert_eq!(
        crate::session::writable_book_pages(updated),
        Some(vec!["New page 1".into(), "By Developer".into()])
    );

    // Using a written book does NOT emit OpenBookEdit locally, only sends UseItem.
    {
        let mut book = written_book(&["Signed"]);
        Arc::make_mut(&mut book.c).class = crate::item::Class::Book;
        let w = r.game.world.as_mut().unwrap();
        w.player.inventory.items[3] = book;
        w.game_mode.right_click_delay = 0;
    }
    let _ = r.events.try_iter().count();
    let _ = r.remote.sent();
    r.frame_with(
        50,
        FrameInput {
            use_clicks: 1,
            use_down: true,
            ..FrameInput::default()
        },
    );
    let evs: Vec<_> = r.events.try_iter().collect();
    assert!(
        !evs.iter()
            .any(|e| matches!(e, SessionEvent::OpenBookEdit { .. })),
        "written book should not open BookEditScreen locally: {evs:?}"
    );
    assert!(r.remote.sent().into_iter().any(|s| matches!(
        s,
        Sent::Packet(p) if p[0] == pl::Serverbound::UseItem.id() as u8
    )));
}

#[test]
fn signing_writable_book_in_offhand_sends_slot_40_without_mutating_text() {
    use crate::inventory::Hand;
    let mut r = start(None);
    r.game.phase = Phase::Play;
    r.game
        .world
        .as_mut()
        .unwrap()
        .player
        .inventory
        .set_hand(Hand::Off, writable_book_stack(Some(&["Hello Developer"])));
    let _ = r.remote.sent();
    r.game.control(Command::EditBook {
        hand: Hand::Off,
        pages: vec!["Hello Developer".into()],
        title: Some("Developer Log".into()),
    });
    let edit_packets: Vec<Vec<u8>> = r
        .remote
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Packet(p) if p[0] == pl::Serverbound::EditBook.id() as u8 => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(
        edit_packets,
        vec![play::edit_book(
            40,
            &["Hello Developer".into()],
            Some("Developer Log"),
        )]
    );
}
