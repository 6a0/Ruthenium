//! Container clicks replayed from vanilla's (`tests/golden/26.3/*_clicks.jsonl`, recorded by
//! `cargo xtask trace` from the scenarios in `tools/java/trace/.../InventoryScenarios.java`):
//! the screens' mouse and key events and the packets the client handled go through the
//! session in the trace's order, and every packet a screen sends must be vanilla's, byte for
//! byte and in the same order (Stage 3's exit: "replays of recorded vanilla inventory clicks
//! are byte-identical").
//!
//! What the trace gives besides the events: the GUI's size, whether vanilla counted a press
//! as a double click (by the wall clock), the slots' identity hash codes (the order a drag's
//! slots go out in) and the keys of the synchronised registries stacks are hashed with.

use super::*;
use crate::menu::screen::Binds;
use ruthenium_data::v26_3::packets::play as pl;
use ruthenium_protocol::wire::Reader;
use ruthenium_trace::{Record, Trace};
use std::time::{Duration, Instant};

/// The traces replayed.
const TRACES: [&str; 5] = [
    "inventory_clicks",
    "chest_clicks",
    "furnace_clicks",
    "creative_clicks",
    "bundle_clicks",
];

/// The handled packets the replay gives the client: the menus', the slots' and the held
/// slot's.
const FED: [&str; 12] = [
    "minecraft:player_abilities",
    "minecraft:container_set_slot",
    "minecraft:container_set_content",
    "minecraft:set_cursor_item",
    "minecraft:set_player_inventory",
    "minecraft:open_screen",
    "minecraft:container_close",
    "minecraft:container_set_data",
    "minecraft:mount_screen_open",
    "minecraft:merchant_offers",
    "minecraft:set_held_slot",
    "minecraft:game_event",
];

/// Whether a serverbound packet is one a screen sends.
fn from_a_screen(id: u8) -> bool {
    [
        pl::Serverbound::ContainerClick,
        pl::Serverbound::ContainerClose,
        pl::Serverbound::ContainerButtonClick,
        pl::Serverbound::ContainerSlotStateChanged,
        pl::Serverbound::SetCreativeModeSlot,
        pl::Serverbound::RenameItem,
        pl::Serverbound::SelectTrade,
        pl::Serverbound::SetBeacon,
        pl::Serverbound::PlaceRecipe,
        pl::Serverbound::BundleItemSelected,
    ]
    .map(|p| p.id() as u8)
    .contains(&id)
}

fn trace(name: &str) -> Trace {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/26.3");
    let text = std::fs::read_to_string(root.join(format!("{name}.jsonl"))).expect("the trace");
    Trace::parse(&text).expect("a trace")
}

/// The recipe property sets the server sends in `update_recipes` (`RecipePropertySet`)
/// for the cooking kinds: their recipes' ingredients, from the jar's data pack with item
/// tags expanded. (The traces name that packet only: its contents are game data.)
fn vanilla_recipe_sets() -> crate::item::RecipeSets {
    use ruthenium_assets::zip::Zip;
    use ruthenium_data::v26_3::registries::Item;
    let game = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR").unwrap());
    let jar = Zip::open(&game.join("versions/26.3/client.jar")).expect("the game's jar");
    fn tag(jar: &Zip, name: &str, out: &mut Vec<String>) {
        let Some(i) = jar.find(&format!("data/minecraft/tags/item/{name}.json")) else {
            return;
        };
        let v: serde_json::Value = serde_json::from_slice(&jar.read(i).unwrap()).unwrap();
        for n in v["values"].as_array().unwrap() {
            let n = n.as_str().or_else(|| n["id"].as_str()).unwrap();
            match n.strip_prefix("#minecraft:") {
                Some(nested) => tag(jar, nested, out),
                None => out.push(n.to_owned()),
            }
        }
    }
    let mut sets: HashMap<&str, Vec<i32>> = HashMap::new();
    const DIR: &str = "data/minecraft/recipe/";
    for i in jar.with_prefix(DIR) {
        let v: serde_json::Value = serde_json::from_slice(&jar.read(i).unwrap()).unwrap();
        let set = match v["type"].as_str() {
            Some("minecraft:smelting") => "minecraft:furnace_input",
            Some("minecraft:blasting") => "minecraft:blast_furnace_input",
            Some("minecraft:smoking") => "minecraft:smoker_input",
            Some("minecraft:campfire_cooking") => "minecraft:campfire_input",
            _ => continue,
        };
        let entries = match &v["ingredient"] {
            serde_json::Value::Array(a) => a.clone(),
            one => vec![one.clone()],
        };
        let mut names = Vec::new();
        for e in entries {
            let e = e.as_str().expect("an ingredient's item or tag");
            match e.strip_prefix("#minecraft:") {
                Some(t) => tag(&jar, t, &mut names),
                None => names.push(e.to_owned()),
            }
        }
        let ids = sets.entry(set).or_default();
        ids.extend(
            names
                .iter()
                .filter_map(|n| Some(Item::from_name(n)?.id() as i32)),
        );
    }
    let mut out = crate::item::RecipeSets::new();
    for (set, ids) in sets {
        out.set(set, ids);
    }
    out
}

/// The item tags the server sends in `update_tags` that the clicks read: the bundles
/// (`BundleMouseActions.matches`), from the jar's data pack. (The traces name that
/// packet only.)
fn vanilla_item_tags() -> ruthenium_protocol::packets::configuration::RegistryTags {
    use ruthenium_assets::zip::Zip;
    use ruthenium_data::v26_3::registries::Item;
    let game = std::path::PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR").unwrap());
    let jar = Zip::open(&game.join("versions/26.3/client.jar")).expect("the game's jar");
    let i = (jar.find("data/minecraft/tags/item/bundles.json")).expect("the tag");
    let v: serde_json::Value = serde_json::from_slice(&jar.read(i).unwrap()).unwrap();
    let ids = (v["values"].as_array().unwrap().iter())
        .map(|n| {
            let n = n.as_str().expect("an item, no nested tag");
            Item::from_name(n).unwrap().id() as i32
        })
        .collect();
    let tags = vec![("minecraft:bundles".to_owned(), ids)];
    ruthenium_protocol::packets::configuration::RegistryTags {
        registry: "minecraft:item".into(),
        tags,
    }
}

/// The bindings a recorded event matched, by their names.
fn binds(r: &Record) -> Binds {
    let mut b = Binds {
        escape: r.bool("escape") == Some(true),
        ..Binds::default()
    };
    for name in r.value["binds"].as_array().into_iter().flatten() {
        match name.as_str().unwrap_or("") {
            "key.inventory" => b.inventory = true,
            "key.swapOffhand" => b.swap_offhand = true,
            "key.pickItem" => b.pick = true,
            "key.drop" => b.drop = true,
            n => {
                if let Some(slot) = n
                    .strip_prefix("key.hotbar.")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    b.hotbar[slot - 1] = true;
                }
            }
        }
    }
    b
}

/// The replayed client and what its screens sent.
struct Replay {
    r: Rig,
    gui: (i32, i32),
    /// The presses' clock: a double click comes at once, any other press a second later.
    clock: Instant,
    sent: Vec<(i64, Vec<u8>)>,
    /// One recorded frame's screen events: its frame number, tick and pointer.
    pending: Option<(i64, i64, Vec<ScreenInput>, Pointer)>,
}

impl Replay {
    fn pointer(&self, x: f64, y: f64) -> Pointer {
        Pointer {
            x,
            y,
            width: self.gui.0,
            height: self.gui.1,
        }
    }

    /// A frame of `ms`, then what it sent from the screens.
    fn frame(&mut self, n: i64, ms: i64, input: FrameInput) {
        self.r.frame_with(ms, input);
        for s in self.r.remote.sent() {
            if let Sent::Packet(p) = s
                && from_a_screen(p[0])
            {
                self.sent.push((n, p));
            }
        }
    }

    fn screen_event(&mut self, n: i64, e: &Record) {
        let (x, y) = (e.f64("x").unwrap_or(0.0), e.f64("y").unwrap_or(0.0));
        let mods = e.value["mods"].as_i64().unwrap_or(0);
        let button = e.value["button"].as_u64().unwrap_or(0) as u8;
        let at = At::Gui(x, y);
        let input = match e.str("ev").unwrap_or("") {
            "press" => {
                let gap = if e.bool("double") == Some(true) {
                    Duration::from_millis(1)
                } else {
                    Duration::from_secs(1)
                };
                self.clock += gap;
                Some(ScreenInput::Press {
                    button,
                    at,
                    shift: mods & 3 != 0,
                    binds: binds(e),
                    when: self.clock,
                })
            }
            "release" => Some(ScreenInput::Release {
                button,
                at,
                shift: mods & 3 != 0,
                binds: binds(e),
            }),
            // The creative screen reads keys with its search box.
            "key" if e.str("screen") == Some("CreativeModeInventoryScreen") => {
                Some(ScreenInput::CreativeKey {
                    key: crate::menu::creative::CreativeKey {
                        binds: binds(e),
                        chat: (e.value["binds"].as_array().into_iter().flatten())
                            .any(|b| b == "key.chat"),
                        key: crate::menu::creative::edit_box::KeyPress {
                            scancode: e.value["key"].as_u64().unwrap_or(0) as u32,
                            shift: mods & 3 != 0,
                            shortcut: mods & 192 != 0,
                            clipboard: None,
                        },
                        ctrl: mods & 192 != 0,
                    },
                    at,
                })
            }
            "key" => Some(ScreenInput::Key {
                binds: binds(e),
                ctrl: mods & 192 != 0,
                at,
            }),
            "keyUp" => Some(ScreenInput::KeyReleased),
            "scroll" => Some(ScreenInput::Scroll {
                y: e.f64("sy").unwrap_or(0.0),
                at,
            }),
            "char" => {
                let c = e.value["codepoint"]
                    .as_u64()
                    .and_then(|c| char::from_u32(c as u32));
                Some(ScreenInput::Text(c.map(String::from).unwrap_or_default()))
            }
            // A drag is the frame's pointer moved with a button held.
            "drag" => None,
            other => panic!("a screen event {other:?}"),
        };
        let pointer = self.pointer(x, y);
        let Some(input) = input else {
            self.flush();
            self.frame(
                n,
                0,
                FrameInput {
                    pointer: Some(pointer),
                    drag: true,
                    ..FrameInput::default()
                },
            );
            return;
        };
        // A frame's events go in one frame, as the window handed them over: what its
        // drawing does (a bundle's stop-hovering) comes after all of them.
        let f = e.value["f"].as_i64().unwrap_or(-1);
        if self.pending.as_ref().is_some_and(|p| p.0 != f) {
            self.flush();
        }
        // The pointer moved over the slot vanilla had drawn as hovered in a frame with no
        // event (the trace keeps no moves): that frame first.
        let drawn = e.value["hovered"]
            .as_i64()
            .and_then(|h| usize::try_from(h).ok());
        let hovered = (self.r.game.containers.screen.as_ref()).map(|s| s.hovered);
        if self.pending.is_none()
            && e.str("screen") != Some("CreativeModeInventoryScreen")
            && hovered.is_some_and(|h| h != drawn)
        {
            self.frame(
                n,
                0,
                FrameInput {
                    pointer: Some(pointer),
                    ..FrameInput::default()
                },
            );
        }
        let p = (self.pending).get_or_insert_with(|| (f, n, Vec::new(), pointer));
        p.1 = n;
        p.2.push(input);
        p.3 = pointer;
    }

    /// The frame of the screen events waiting.
    fn flush(&mut self) {
        if let Some((_, n, screen_inputs, pointer)) = self.pending.take() {
            self.frame(
                n,
                0,
                FrameInput {
                    screen_inputs,
                    pointer: Some(pointer),
                    ..FrameInput::default()
                },
            );
        }
    }
}

/// Replays one trace; the screens' packets, or where they first differ from vanilla's.
fn replay(name: &str, physics: Physics) -> Result<usize, String> {
    let t = trace(name);
    let mut r = rig(Some(physics));
    // The synchronised registries stacks are hashed with, in the server's order.
    for (registry, keys) in t.header["registries"].as_object().expect("registries") {
        let entries = (keys.as_array().unwrap().iter())
            .map(|k| entry(k.as_str().unwrap(), None))
            .collect();
        r.game
            .configured
            .registries
            .push((registry.clone(), entries));
    }
    // (Taken at the configuration's end, which the rig skips.)
    r.game.containers.registries = r.game.configured.keys();
    r.game.recipe_sets = vanilla_recipe_sets();
    r.game.apply_tags(&[vanilla_item_tags()]);
    r.game.configured.features = (t.header["features"].as_array().expect("features").iter())
        .map(|f| f.as_str().unwrap().to_owned())
        .collect();
    let mut login = login();
    if let play::Clientbound::Login(l) = &mut login {
        l.player_id = t.header["entityId"].as_i64().unwrap() as i32;
        l.spawn.game_type = play::SURVIVAL;
    }
    r.packet(login);
    r.frame(10);
    // In the level once the server says chunks are coming and the player's is there (keys
    // aren't read before).
    r.packet(play::Clientbound::GameEvent {
        event: GAME_EVENT_LEVEL_CHUNKS_LOAD_START,
        param: 0.0,
    });
    r.packet(chunk(0, 0));
    for _ in 0..200 {
        if r.game.world.as_ref().is_some_and(|w| w.loaded) {
            break;
        }
        r.frame(50);
    }
    assert!(
        r.game.world.as_ref().is_some_and(|w| w.loaded),
        "{name}: never loaded"
    );
    r.remote.sent();
    let mut p = Replay {
        r,
        gui: (0, 0),
        clock: Instant::now(),
        sent: Vec::new(),
        pending: None,
    };
    let mut want: Vec<(i64, Vec<u8>)> = Vec::new();
    for rec in &t.records {
        let n = rec.tick().unwrap_or(-1);
        match rec.kind.as_str() {
            "out" => {
                let bytes = rec.bytes().expect("an outbound packet's bytes");
                if from_a_screen(bytes[0]) {
                    want.push((n, bytes));
                }
            }
            "handle" if FED.contains(&rec.str("name").unwrap_or("")) => {
                p.flush();
                let bytes = rec.bytes().expect("a fed packet's bytes");
                let mut reader = Reader::new(&bytes);
                let id = reader.varint().unwrap() as u32;
                let packet = play::Clientbound::decode(id, reader.rest())
                    .unwrap_or_else(|e| panic!("{name}: tick {n}: decoding {id}: {e:?}"));
                p.r.packet(packet);
                p.frame(n, 0, FrameInput::default());
            }
            "tick" => {
                p.flush();
                let clicks = rec.value["clicks"]["key.inventory"].as_u64().unwrap_or(0);
                p.frame(
                    n,
                    50,
                    FrameInput {
                        inventory_clicks: clicks as u32,
                        ..FrameInput::default()
                    },
                );
            }
            "menu" => {
                p.flush();
                p.gui = (
                    rec.value["gw"].as_i64().unwrap() as i32,
                    rec.value["gh"].as_i64().unwrap() as i32,
                );
                let pointer = p.pointer(0.0, 0.0);
                p.frame(
                    n,
                    0,
                    FrameInput {
                        pointer: Some(pointer),
                        ..FrameInput::default()
                    },
                );
                // (The creative screen sends no drag in its slots' order: its changes go
                // out slot by slot from the inventory menu's listener.)
                let creative = rec.str("screen") == Some("CreativeModeInventoryScreen");
                if let Some(hashes) = rec.value["hashes"].as_array().filter(|_| !creative) {
                    let w = p.r.game.world.as_mut().expect("a level");
                    let menu = w.player.menus.container_mut();
                    assert_eq!(
                        menu.slots.len(),
                        hashes.len(),
                        "{name}: tick {n}: the open menu's slots"
                    );
                    menu.slot_hashes = hashes.iter().map(|h| h.as_u64().unwrap() as u32).collect();
                }
            }
            "screen" => p.screen_event(n, rec),
            _ => {}
        }
    }
    p.flush();
    let show = |s: &[(i64, Vec<u8>)], i: usize| {
        s.get(i).map_or("nothing".to_string(), |(n, b)| {
            format!(
                "tick {n}: {}",
                b.iter().map(|x| format!("{x:02x}")).collect::<String>()
            )
        })
    };
    for i in 0..want.len().max(p.sent.len()) {
        if want.get(i).map(|w| &w.1) != p.sent.get(i).map(|s| &s.1) {
            return Err(format!(
                "packet {i} of {}: vanilla sent {}, the replay {}",
                want.len(),
                show(&want, i),
                show(&p.sent, i)
            ));
        }
    }
    Ok(want.len())
}

#[test]
fn container_clicks_replay_byte_for_byte() {
    let Some(physics) = physics() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let mut failed = Vec::new();
    for name in TRACES {
        match replay(name, physics.clone()) {
            Ok(n) => eprintln!("{name}: all {n} packets match"),
            Err(e) => {
                eprintln!("{name}: {e}");
                failed.push(name);
            }
        }
    }
    assert!(failed.is_empty(), "differ from vanilla: {failed:?}");
}
