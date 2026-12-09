//! The tooltips against the game's own (`golden.rs`), with the player's game for the
//! items and registries (skipped without `RUTHENIUM_GAME_DIR`), and each rule by
//! itself with made-up items.

use std::path::PathBuf;
use std::sync::Arc;

use ruthenium_protocol::item::ItemStack;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::configuration::{RegistryEntry, RegistryTags};
use ruthenium_protocol::wire::Reader;

use super::golden::{CASES, ENCHANTMENT_TAGS, REGISTRIES};
use super::*;
use crate::environment::LocalRegistries;

/// A style as a line's runs name it.
#[derive(Clone, PartialEq, Default)]
struct Look {
    colour: Option<String>,
    flags: [bool; 5],
}

impl Look {
    fn over(&self, c: &Compound) -> Look {
        let mut look = self.clone();
        if let Some(colour) = c.string("color") {
            // (`TextColor.serialize`: a name, or the value in capitals.)
            look.colour = Some(match colour.strip_prefix('#') {
                Some(hex) => format!("#{:06X}", u32::from_str_radix(hex, 16).unwrap()),
                None => colour.to_owned(),
            });
        }
        let names = [
            "bold",
            "italic",
            "underlined",
            "strikethrough",
            "obfuscated",
        ];
        for (flag, name) in look.flags.iter_mut().zip(names) {
            if let Some(on) = c.boolean(name) {
                *flag = on;
            }
        }
        look
    }

    fn name(&self) -> String {
        let flags: String = self
            .flags
            .iter()
            .zip("bisuo".chars())
            .filter_map(|(on, c)| on.then_some(c))
            .collect();
        format!("<{}:{flags}>", self.colour.as_deref().unwrap_or("-"))
    }
}

#[derive(Default)]
struct Flat {
    line: String,
    last: Option<Look>,
}

impl Flat {
    fn emit(&mut self, text: &str, look: &Look) {
        if text.is_empty() {
            return;
        }
        if self.last.as_ref() != Some(look) {
            self.line.push_str(&look.name());
            self.last = Some(look.clone());
        }
        self.line.push_str(text);
    }

    fn walk(&mut self, t: &Tag, parent: &Look) {
        match t {
            Tag::String(s) => self.emit(s, parent),
            Tag::Compound(c) => {
                let look = parent.over(c);
                if let Some(key) = c.string("translate") {
                    self.emit(&format!("[{key}"), &look);
                    for arg in c.list("with") {
                        self.emit(" (", &look);
                        self.walk(arg, &look);
                        self.emit(")", &look);
                    }
                    self.emit("]", &look);
                } else if let Some(text) = c.string("text") {
                    self.emit(text, &look);
                }
                for child in c.list("extra") {
                    self.walk(child, &look);
                }
            }
            Tag::List(l) => {
                // The first is the parent of the rest.
                let look = match l.first() {
                    Some(Tag::Compound(c)) => parent.over(c),
                    _ => parent.clone(),
                };
                if let Some(first) = l.first() {
                    self.walk(first, parent);
                }
                for child in l.iter().skip(1) {
                    self.walk(child, &look);
                }
            }
            Tag::Int(n) => self.emit(&n.to_string(), parent),
            other => panic!("{other:?} in a line"),
        }
    }
}

/// A line as the golden file writes one: runs of one style, translations by their keys.
pub(super) fn flat(line: &Tag) -> String {
    let mut f = Flat::default();
    f.walk(line, &Look::default());
    f.line
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

/// The player's game: its items, and its own registries with the tags and the order
/// the game's server gives them.
fn game() -> Option<Items> {
    let dir = PathBuf::from(std::env::var_os("RUTHENIUM_GAME_DIR")?);
    let version = dir.join("versions/26.3");
    let mut items = Items::load(&version.join("exports"), &version.join("generated/reports"))
        .expect("the game's items");
    let jar = ruthenium_assets::zip::Zip::open(&version.join("client.jar")).expect("the jar");
    let mut local = LocalRegistries::new();
    for (registry, dir) in LOCAL {
        let entries = local.entry(registry.to_owned()).or_default();
        for i in jar.with_prefix(dir) {
            let Some(name) = jar
                .name(i)
                .strip_prefix(dir)
                .and_then(|n| n.strip_suffix(".json"))
            else {
                continue;
            };
            let v = serde_json::from_slice(&jar.read(i).unwrap()).unwrap();
            entries.insert(format!("minecraft:{name}"), v);
        }
    }
    let registries: Vec<(String, Vec<RegistryEntry>)> = REGISTRIES
        .iter()
        .map(|(name, entries)| {
            let entries = entries
                .iter()
                .map(|id| RegistryEntry {
                    id: (*id).to_owned(),
                    data: None,
                })
                .collect();
            ((*name).to_owned(), entries)
        })
        .collect();
    let tags = [RegistryTags {
        registry: data::ENCHANTMENT.to_owned(),
        tags: ENCHANTMENT_TAGS
            .iter()
            .map(|(tag, ids)| ((*tag).to_owned(), ids.to_vec()))
            .collect(),
    }];
    items.tooltip.registries = Arc::new(Registries::resolve(&registries, &tags, &local));
    assert!(
        !items.tooltip.fixed.attributes.is_empty(),
        "no tooltip export"
    );
    Some(items)
}

#[test]
fn tooltips_are_the_games_own() {
    let Some(items) = game() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let only = std::env::var("RUTHENIUM_TOOLTIP_CASE").ok();
    let mut wrong = 0;
    for case in CASES {
        if only.as_deref().is_some_and(|o| !case.name.contains(o)) {
            continue;
        }
        let bytes = hex(case.stack);
        let mut r = Reader::new(&bytes);
        let stack = ItemStack::read_optional(&mut r).expect(case.name);
        r.finish().expect(case.name);
        let stack = items.stack(&stack);
        let cx = Context {
            advanced: case.advanced,
            creative: case.creative,
            player: case.player.then_some((1.0, 4.0)),
            ..Context::new(&items)
        };
        let got: Vec<String> = lines(&stack, &cx).iter().map(flat).collect();
        if got != case.lines {
            wrong += 1;
            eprintln!("--- {}", case.name);
            for i in 0..got.len().max(case.lines.len()) {
                let (g, w) = (got.get(i).map(String::as_str), case.lines.get(i).copied());
                let mark = if g == w { ' ' } else { '!' };
                eprintln!("{mark} ours    {}", g.unwrap_or("(none)"));
                if g != w {
                    eprintln!("{mark} vanilla {}", w.unwrap_or("(none)"));
                }
            }
        }
    }
    assert_eq!(wrong, 0, "of {} cases", CASES.len());
}

#[test]
fn a_containers_contents_are_its_slots_and_the_lines_that_list_them() {
    let Some(items) = game() else {
        eprintln!("RUTHENIUM_GAME_DIR not set; skipped");
        return;
    };
    let case = |name: &str| {
        let case = CASES.iter().find(|c| c.name == name).unwrap();
        let bytes = hex(case.stack);
        let stack = ItemStack::read_optional(&mut Reader::new(&bytes)).unwrap();
        items.stack(&stack)
    };
    let cx = Context::new(&items);
    // Seven stacks: the five lines that name stacks and the one that counts the rest.
    let seven = case("a shulker box of seven stacks");
    let (lines, contents) = lines_and_contents(&seven, &cx);
    assert_eq!(lines, super::lines(&seven, &cx));
    let c = contents.unwrap();
    assert_eq!((c.lines.clone(), c.columns, c.slots.len()), (1..7, 9, 27));
    assert_eq!(c.more, None);
    let held: Vec<i32> = c
        .slots
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| s.count)
        .collect();
    assert_eq!(held.len(), 7);
    assert_eq!(
        held[..5],
        [64, 3, 1, 16, 2],
        "in the order the lines name them"
    );
    // Advanced: the lines after them are not theirs.
    let advanced = Context {
        advanced: true,
        ..cx
    };
    let (lines, contents) = lines_and_contents(&seven, &advanced);
    assert_eq!((lines.len(), contents.unwrap().lines), (9, 1..7));
    let four = case("a shulker box of four stacks");
    let c = lines_and_contents(&four, &cx).1.unwrap();
    assert_eq!((c.lines, c.slots.len()), (1..5, 27));
    // Nothing held, or no container: nothing to show.
    assert_eq!(lines_and_contents(&Stack::empty(), &cx).1, None);
}

#[test]
fn a_containers_slots_are_as_its_window_has_them() {
    // Its block's slots, however few it holds; more if it holds more.
    assert_eq!(contents_grid("minecraft:shulker_box", 3), (9, 27));
    assert_eq!(contents_grid("minecraft:lime_shulker_box", 27), (9, 27));
    assert_eq!(
        contents_grid("minecraft:waxed_oxidized_copper_chest", 0),
        (9, 27)
    );
    assert_eq!(contents_grid("minecraft:barrel", 40), (9, 45));
    assert_eq!(contents_grid("minecraft:dispenser", 2), (3, 9));
    assert_eq!(contents_grid("minecraft:crafter", 9), (3, 9));
    assert_eq!(contents_grid("minecraft:hopper", 1), (5, 5));
    assert_eq!(contents_grid("minecraft:blast_furnace", 3), (3, 3));
    assert_eq!(contents_grid("minecraft:chiseled_bookshelf", 1), (3, 6));
    assert_eq!(contents_grid("minecraft:oak_shelf", 1), (3, 3));
    assert_eq!(contents_grid("minecraft:decorated_pot", 1), (1, 1));
    // Anything else: rows of nine, as long as it holds.
    assert_eq!(contents_grid("minecraft:stick", 10), (9, 18));
    assert_eq!(contents_grid("other:crate", 9), (9, 9));
}

// --- Each rule by itself, with made-up items, attributes, effects and registries. ---

use ruthenium_data::v26_3::registries::Item;
use ruthenium_prepare::exporters::ItemClassData;
use ruthenium_protocol::item::{Component, ComponentPatch};
use ruthenium_protocol::wire::{write_bool, write_f64, write_i32, write_string, write_varint};

use crate::enchantment::LevelValue;

fn made_up() -> Items {
    let class = |name: &str, classes: &[&str]| ItemClassData {
        id: Item::from_name(name).unwrap().id(),
        key: name.to_owned(),
        classes: classes.iter().map(|c| (*c).to_owned()).collect(),
        flags: 0,
        block: None,
        fields: Vec::new(),
    };
    let classes = vec![
        class("minecraft:air", &["AirItem", "Item"]),
        class("minecraft:diamond_sword", &["Item"]),
        class("minecraft:stick", &["Item"]),
        class("minecraft:potion", &["PotionItem", "Item"]),
        class("minecraft:firework_rocket", &["FireworkRocketItem", "Item"]),
        class("minecraft:shulker_box", &["BlockItem", "Item"]),
        class("minecraft:red_shulker_box", &["BlockItem", "Item"]),
        class("minecraft:black_shulker_box", &["BlockItem", "Item"]),
        class("minecraft:light_blue_shulker_box", &["BlockItem", "Item"]),
        class("minecraft:chest", &["BlockItem", "Item"]),
    ];
    let mut reports = std::collections::HashMap::new();
    let name = |key: &str| serde_json::json!({"translate": key});
    reports.insert(
        "minecraft:diamond_sword".to_owned(),
        serde_json::json!({"components": {
            "minecraft:attribute_modifiers": [
                {"type": "minecraft:attack_damage", "id": "minecraft:base_attack_damage",
                 "amount": 6.0, "operation": "add_value", "slot": "mainhand"},
                {"type": "minecraft:attack_speed", "id": "minecraft:base_attack_speed",
                 "amount": -2.4000000953674316, "operation": "add_value", "slot": "mainhand"}
            ],
            "minecraft:damage": 0,
            "minecraft:item_name": name("item.sword"),
            "minecraft:lore": [],
            "minecraft:max_damage": 1561,
            "minecraft:max_stack_size": 1,
            "minecraft:tooltip_display": {}
        }}),
    );
    reports.insert(
        "minecraft:stick".to_owned(),
        serde_json::json!({"components": {
            "minecraft:item_name": name("item.stick"),
            "minecraft:max_stack_size": 64
        }}),
    );
    reports.insert(
        "minecraft:potion".to_owned(),
        serde_json::json!({"components": {
            "minecraft:item_name": name("item.potion"),
            "minecraft:potion_contents": {}
        }}),
    );
    reports.insert(
        "minecraft:firework_rocket".to_owned(),
        serde_json::json!({"components": {
            "minecraft:fireworks": {"flight_duration": 1},
            "minecraft:item_name": name("item.rocket")
        }}),
    );
    let mut items = Items::new(&classes, &reports);
    let attribute = |key: &str, sentiment| AttributeInfo {
        key: format!("minecraft:{key}"),
        description: format!("attribute.name.{key}"),
        sentiment,
    };
    let effect = |name: &str, category, modifiers: &[(u32, f64, u8)]| EffectInfo {
        description: format!("effect.minecraft.{name}"),
        category,
        modifiers: modifiers.to_vec(),
    };
    items.tooltip.fixed = Arc::new(Fixed {
        attributes: vec![
            attribute("attack_damage", 0),
            attribute("attack_speed", 0),
            attribute("knockback_resistance", 0),
            attribute("gravity", 1),
            attribute("burning_time", 2),
            attribute("movement_speed", 0),
        ],
        effects: vec![
            effect("speed", 0, &[(5, 0.2, 2)]),
            effect("poison", 1, &[]),
            effect("bad_omen", 2, &[]),
        ],
        potions: vec![Vec::new(), vec![(0, 3600, 0)], vec![(0, 1800, 1)]],
        item_lines: Vec::new(),
        dyes: vec![("white".into(), 0xF0_F0F0), ("red".into(), 0xB3_312C)],
    });
    let enchantment = |key: &str, max_level, attributes: Vec<EnchantmentAttribute>| {
        Some(EnchantmentInfo {
            description: tr(key, Vec::new()),
            max_level,
            slots: vec!["mainhand".to_owned()],
            attributes,
        })
    };
    let sharpens = EnchantmentAttribute {
        attribute: "minecraft:attack_damage".into(),
        amount: LevelValue::Linear {
            base: 1.0,
            per_level_above_first: 0.5,
        },
        operation: 0,
    };
    let mut registries = Registries::default();
    registries.enchantments = vec![
        enchantment("e.sharp", 5, Vec::new()),
        enchantment("e.mending", 1, Vec::new()),
        enchantment("e.curse", 1, Vec::new()),
        enchantment("e.own", 1, vec![sharpens]),
    ];
    registries.tooltip_order = vec![2, 0, 1];
    registries.curses = vec![2];
    items.tooltip.registries = Arc::new(registries);
    items
}

/// A stack as the network sends it: of `name`, with each component's bytes, and the
/// types it removes.
fn sent(items: &Items, name: &str, added: &[(Kind, Vec<u8>)], removed: &[Kind]) -> Stack {
    let mut b = Vec::new();
    write_varint(&mut b, 1);
    write_varint(&mut b, Item::from_name(name).unwrap().id() as i32);
    write_varint(&mut b, added.len() as i32);
    write_varint(&mut b, removed.len() as i32);
    for (kind, bytes) in added {
        write_varint(&mut b, kind.id() as i32);
        b.extend_from_slice(bytes);
    }
    for kind in removed {
        write_varint(&mut b, kind.id() as i32);
    }
    let mut r = Reader::new(&b);
    let stack = ItemStack::read_optional(&mut r).expect("a stack");
    r.finish().expect("all of it");
    items.stack(&stack)
}

/// A stack with components that are read as they are.
fn with(items: &Items, name: &str, added: Vec<(Kind, Component)>) -> Stack {
    items.stack(&ItemStack {
        item: Item::from_name(name).unwrap().id() as i32,
        count: 1,
        patch: ComponentPatch {
            added: added.into_iter().map(|(k, c)| (k.id() as i32, c)).collect(),
            ..Default::default()
        },
    })
}

fn said(stack: &Stack, cx: &Context<'_>) -> Vec<String> {
    lines(stack, cx).iter().map(flat).collect()
}

fn varints(values: &[i32]) -> Vec<u8> {
    let mut b = Vec::new();
    for v in values {
        write_varint(&mut b, *v);
    }
    b
}

#[test]
fn a_containers_contents_beyond_six_rows_are_counted_and_an_empty_one_has_none() {
    let items = made_up();
    let cx = Context::new(&items);
    let stick = |count| ItemStack {
        item: Item::from_name("minecraft:stick").unwrap().id() as i32,
        count,
        patch: ComponentPatch::default(),
    };
    let holding = |slots| {
        with(
            &items,
            "minecraft:stick",
            vec![(Kind::Container, Component::Container(slots))],
        )
    };
    // Sixty slots in rows of nine: six rows shown, the two stacks past them counted.
    let mut slots = vec![ItemStack::EMPTY; 60];
    (slots[0], slots[53], slots[54], slots[59]) = (stick(5), stick(2), stick(1), stick(9));
    let (lines, contents) = lines_and_contents(&holding(slots), &cx);
    let c = contents.unwrap();
    assert_eq!(lines.len(), 5, "the name and four stacks");
    assert_eq!((c.lines, c.columns, c.slots.len()), (1..5, 9, 54));
    assert_eq!((c.slots[0].count, c.slots[53].count), (5, 2));
    assert!(c.slots[1..53].iter().all(Stack::is_empty));
    let more = c.more.as_deref().map(flat);
    assert_eq!(
        more.as_deref(),
        Some("<-:i>[item.container.more_items (2)]")
    );
    // All of it shown: nothing more to say.
    let c = lines_and_contents(&holding(vec![stick(1); 54]), &cx)
        .1
        .unwrap();
    assert_eq!((c.slots.len(), c.more), (54, None));
    // Slots with nothing in them: no lines, nothing to show.
    let (lines, contents) = lines_and_contents(&holding(vec![ItemStack::EMPTY; 3]), &cx);
    assert_eq!((lines.len(), contents), (1, None));
}

#[test]
fn a_containers_equal_stacks_merge_and_a_dyed_shulker_box_has_its_dye() {
    let items = made_up();
    let cx = Context::new(&items);
    let of = |name: &str, count| ItemStack {
        item: Item::from_name(name).unwrap().id() as i32,
        count,
        patch: ComponentPatch::default(),
    };
    // A stick without its rarity: another stack's components, not merged with sticks.
    let odd_stick = ItemStack {
        patch: ComponentPatch {
            removed: vec![Kind::Rarity.id() as i32],
            ..Default::default()
        },
        ..of("minecraft:stick", 2)
    };
    let holding = |name: &str, slots| {
        with(
            &items,
            name,
            vec![(Kind::Container, Component::Container(slots))],
        )
    };
    let mut slots = vec![ItemStack::EMPTY; 27];
    (slots[3], slots[5], slots[8], slots[20], slots[26]) = (
        of("minecraft:stick", 64),
        of("minecraft:diamond_sword", 1),
        of("minecraft:stick", 7),
        odd_stick.clone(),
        of("minecraft:stick", 64),
    );
    let c = lines_and_contents(&holding("minecraft:red_shulker_box", slots), &cx)
        .1
        .unwrap();
    // In the order they first come, a whole row, the rest of it empty.
    assert_eq!(c.merged.len(), 9);
    let merged: Vec<(i32, i32)> = (c.merged.iter())
        .take_while(|s| !s.is_empty())
        .map(|s| (s.item, s.count))
        .collect();
    let id = |name| Item::from_name(name).unwrap().id() as i32;
    assert_eq!(
        merged,
        [
            (id("minecraft:stick"), 135),
            (id("minecraft:diamond_sword"), 1),
            (id("minecraft:stick"), 2)
        ]
    );
    assert!(c.merged[3..].iter().all(Stack::is_empty));
    assert_eq!(*c.merged[2].patch, odd_stick.patch);
    assert_eq!(c.merged_more, None);
    // The red dye's `textureDiffuseColor`; none for the plain box or a chest.
    assert_eq!(c.dye, Some(0xB02E26));
    let one = || vec![of("minecraft:stick", 1)];
    for (name, dye) in [
        ("minecraft:black_shulker_box", Some(0x1D1D21)),
        ("minecraft:light_blue_shulker_box", Some(0x3AB3DA)),
        ("minecraft:shulker_box", None),
        ("minecraft:chest", None),
    ] {
        let c = lines_and_contents(&holding(name, one()), &cx).1.unwrap();
        assert_eq!(c.dye, dye, "{name}");
    }
    // More kinds than six rows hold: the kinds past them counted (three of 57; the
    // game's list, six stacks).
    let kinds: Vec<ItemStack> = (0..60)
        .map(|i| ItemStack {
            patch: ComponentPatch {
                added: vec![(
                    Kind::MaxStackSize.id() as i32,
                    Component::MaxStackSize(i % 57 + 1),
                )],
                ..Default::default()
            },
            ..of("minecraft:stick", 1)
        })
        .collect();
    let c = lines_and_contents(&holding("minecraft:stick", kinds), &cx)
        .1
        .unwrap();
    assert_eq!(c.merged.len(), 54);
    let more = c.merged_more.as_deref().map(flat);
    assert_eq!(
        more.as_deref(),
        Some("<-:i>[item.container.more_items (3)]")
    );
    assert_eq!(
        c.more.as_deref().map(flat).as_deref(),
        Some("<-:i>[item.container.more_items (6)]")
    );
}

#[test]
fn numbers_are_written_as_the_game_writes_them() {
    // `#.##`: two decimals at most, half to even, none that are zero.
    let written = [
        7.0,
        1.6,
        0.125,
        12345.678,
        40.000_000_000_000_01,
        0.5,
        100.0,
    ];
    assert_eq!(
        written.map(decimal),
        ["7", "1.6", "0.12", "12345.68", "40", "0.5", "100"]
    );
    // Minutes and seconds, hours when there are any, at the level's rate.
    assert_eq!(tick_duration(1800, 20.0), "01:30");
    assert_eq!(tick_duration(21, 20.0), "00:01");
    assert_eq!(tick_duration(19, 20.0), "00:00");
    assert_eq!(tick_duration(72_000, 20.0), "01:00:00");
    assert_eq!(tick_duration(100, 10.0), "00:10");
    // More of what is good is blue and less red; of what is bad, the other way; of
    // what is neither, gray.
    let colours = [0, 1, 2].map(|s| (sentiment_colour(s, true), sentiment_colour(s, false)));
    assert_eq!(
        colours,
        [("blue", "red"), ("gray", "gray"), ("red", "blue")]
    );
}

#[test]
fn styles_are_put_on_as_the_game_puts_them() {
    let green = coloured(literal("x"), "green");
    // A merged style gives way to the text's own; a set one does not.
    assert_eq!(flat(&merged(literal("x"), "gray", true)), "<gray:i>x");
    assert_eq!(flat(&merged(green.clone(), "gray", false)), "<green:>x");
    assert_eq!(flat(&coloured(green.clone(), "red")), "<red:>x");
    let upright = Tag::Compound({
        let mut c = object(literal("x"));
        c.put("italic", Tag::Byte(0));
        c
    });
    assert_eq!(
        flat(&merged(upright, "dark_purple", true)),
        "<dark_purple:>x"
    );
    // Another's style is taken whole; a plain copy has none, nor what was appended.
    let bold = flagged(green.clone(), "bold");
    assert_eq!(flat(&restyled(literal("y"), &bold)), "<green:b>y");
    assert_eq!(flat(&plain(&appended(bold, literal("z")))), "<-:>x");
    assert_eq!(flat(&appended(literal(" "), green)), "<-:> <green:>x");
    assert_eq!(flat(&empty()), "");
}

#[test]
fn a_weapon_says_what_it_does_in_the_hand() {
    let items = made_up();
    let sword = with(&items, "minecraft:diamond_sword", Vec::new());
    // Its own attack damage and speed are written with the player's, in green.
    let cx = Context::new(&items);
    assert_eq!(
        said(&sword, &cx),
        [
            "<white:>[item.sword]",
            "",
            "<gray:>[item.modifiers.mainhand]",
            "<dark_green:> [attribute.modifier.equals.0 (7) ([attribute.name.attack_damage])]",
            "<dark_green:> [attribute.modifier.equals.0 (1.6) ([attribute.name.attack_speed])]",
        ]
    );
    // Another player's bases.
    let strong = Context {
        player: Some((2.5, 4.5)),
        ..cx
    };
    assert_eq!(
        said(&sword, &strong)[3..],
        [
            "<dark_green:> [attribute.modifier.equals.0 (8.5) ([attribute.name.attack_damage])]",
            "<dark_green:> [attribute.modifier.equals.0 (2.1) ([attribute.name.attack_speed])]",
        ]
    );
    // Nobody's: as any other modifier, more in blue and less in red.
    let nobody = Context { player: None, ..cx };
    assert_eq!(
        said(&sword, &nobody)[3..],
        [
            "<blue:>[attribute.modifier.plus.0 (6) ([attribute.name.attack_damage])]",
            "<red:>[attribute.modifier.take.0 (2.4) ([attribute.name.attack_speed])]",
        ]
    );
}

/// `ItemAttributeModifiers`' bytes: (attribute, id, amount, operation, slot group,
/// display, an override's text).
fn modifiers(list: &[(i32, &str, f64, i32, i32, i32)]) -> Vec<u8> {
    let mut b = varints(&[list.len() as i32]);
    for &(attribute, id, amount, operation, slot, display) in list {
        write_varint(&mut b, attribute);
        write_string(&mut b, id);
        write_f64(&mut b, amount);
        b.extend(varints(&[operation, slot, display]));
        if display == 2 {
            let text = coloured(literal("Lucky!"), "gold");
            ruthenium_protocol::nbt::write_network(&mut b, &text).unwrap();
        }
    }
    b
}

#[test]
fn modifiers_are_listed_by_where_they_work() {
    let items = made_up();
    let list = [
        // Armour (8), then the feet (4), any slot (0) and the hand (3): shown in the
        // groups' order, each group in the list's.
        (2, "test:a", 0.25, 0, 8, 0),
        (5, "test:b", 0.125, 1, 4, 0),
        (5, "test:c", -0.5, 2, 4, 0),
        (4, "test:d", 2.0, 0, 0, 0),
        (4, "test:e", -2.0, 0, 0, 0),
        (3, "test:f", -0.5, 0, 3, 0),
        (3, "test:g", 0.5, 0, 3, 0),
        // Nothing of it: the heading alone. Hidden: not even that. Another text.
        (0, "test:h", 0.0, 0, 7, 0),
        (0, "test:i", 3.0, 0, 6, 1),
        (0, "test:j", 3.0, 0, 5, 2),
        // The base's name on another attribute's modifier still adds the player's.
        (0, "minecraft:base_attack_damage", 1.0, 1, 1, 0),
    ];
    let stick = sent(
        &items,
        "minecraft:stick",
        &[(Kind::AttributeModifiers, modifiers(&list))],
        &[],
    );
    let name = |key: &str| format!("([attribute.name.{key}])");
    let speed = name("movement_speed");
    let (burning, gravity) = (name("burning_time"), name("gravity"));
    let want = [
        "<white:>[item.stick]".to_owned(),
        String::new(),
        "<gray:>[item.modifiers.any]".into(),
        // More of what is bad is red, less of it blue.
        format!("<red:>[attribute.modifier.plus.0 (2) {burning}]"),
        format!("<blue:>[attribute.modifier.take.0 (2) {burning}]"),
        String::new(),
        "<gray:>[item.modifiers.mainhand]".into(),
        // (1 + 1) times a hundred, for a multiplied one.
        format!(
            "<dark_green:> [attribute.modifier.equals.1 (200) {}]",
            name("attack_damage")
        ),
        String::new(),
        "<gray:>[item.modifiers.hand]".into(),
        format!("<gray:>[attribute.modifier.take.0 (0.5) {gravity}]"),
        format!("<gray:>[attribute.modifier.plus.0 (0.5) {gravity}]"),
        String::new(),
        "<gray:>[item.modifiers.feet]".into(),
        format!("<blue:>[attribute.modifier.plus.1 (12.5) {speed}]"),
        format!("<red:>[attribute.modifier.take.2 (50) {speed}]"),
        String::new(),
        "<gray:>[item.modifiers.legs]".into(),
        "<gold:>Lucky!".into(),
        String::new(),
        "<gray:>[item.modifiers.head]".into(),
        String::new(),
        "<gray:>[item.modifiers.armor]".into(),
        // Knockback resistance is written ten times as large.
        format!(
            "<blue:>[attribute.modifier.plus.0 (2.5) {}]",
            name("knockback_resistance")
        ),
    ];
    assert_eq!(said(&stick, &Context::new(&items)), want);
    // A patch's modifiers are instead of the item's; none at all with them removed.
    let patched = [(0, "test:k", 1.0, 0, 1, 0)];
    let sword = sent(
        &items,
        "minecraft:diamond_sword",
        &[(Kind::AttributeModifiers, modifiers(&patched))],
        &[],
    );
    assert_eq!(said(&sword, &Context::new(&items)).len(), 4);
    let bare = sent(
        &items,
        "minecraft:diamond_sword",
        &[],
        &[Kind::AttributeModifiers],
    );
    assert_eq!(said(&bare, &Context::new(&items)), ["<white:>[item.sword]"]);
}

#[test]
fn enchantments_come_in_the_tags_order_and_curses_in_red() {
    let items = made_up();
    let enchanted = |list: Vec<(i32, i32)>| {
        let added = vec![(Kind::Enchantments, Component::Enchantments(list))];
        with(&items, "minecraft:stick", added)
    };
    let cx = Context::new(&items);
    assert_eq!(
        said(&enchanted(vec![(1, 1), (0, 5), (2, 1)]), &cx),
        [
            // (An enchanted item's name is of the next rarity.)
            "<aqua:>[item.stick]",
            "<red:>[e.curse]",
            "<gray:>[e.sharp] [enchantment.level.5]",
            "<gray:>[e.mending]",
        ]
    );
    // A level past the first is written even where there is one level only; the
    // first of several is too.
    assert_eq!(
        said(&enchanted(vec![(1, 2), (0, 1), (2, 3)]), &cx)[1..],
        [
            "<red:>[e.curse] [enchantment.level.3]",
            "<gray:>[e.sharp] [enchantment.level.1]",
            "<gray:>[e.mending] [enchantment.level.2]",
        ]
    );
    // One the tag does not have comes last; what it does to attributes is listed
    // for the slots it works in, at its level; one the registry lacks says nothing.
    assert_eq!(
        said(&enchanted(vec![(3, 3), (9, 1), (0, 2)]), &cx)[1..],
        [
            "<gray:>[e.sharp] [enchantment.level.2]",
            "<gray:>[e.own] [enchantment.level.3]",
            "",
            "<gray:>[item.modifiers.mainhand]",
            "<blue:>[attribute.modifier.plus.0 (2) ([attribute.name.attack_damage])]",
        ]
    );
    // Stored ones are listed the same, and do not make the name rarer or do anything.
    let book = with(
        &items,
        "minecraft:stick",
        vec![(
            Kind::StoredEnchantments,
            Component::StoredEnchantments(vec![(3, 1), (2, 1)]),
        )],
    );
    assert_eq!(
        said(&book, &cx),
        ["<white:>[item.stick]", "<red:>[e.curse]", "<gray:>[e.own]"]
    );
}

/// `PotionContents`' bytes: the potion, and effects of its own (effect, amplifier,
/// duration).
fn potion(of: Option<i32>, effects: &[(i32, i32, i32)]) -> Vec<u8> {
    let mut b = Vec::new();
    write_bool(&mut b, of.is_some());
    if let Some(id) = of {
        write_varint(&mut b, id);
    }
    write_bool(&mut b, false);
    write_varint(&mut b, effects.len() as i32);
    for &(effect, amplifier, duration) in effects {
        b.extend(varints(&[effect, amplifier, duration]));
        // Ambient, particles, icon; no hidden effect.
        b.extend_from_slice(&[0, 1, 1, 0]);
    }
    write_bool(&mut b, false);
    b
}

#[test]
fn a_potion_lists_its_effects_and_what_they_do() {
    let items = made_up();
    let cx = Context::new(&items);
    let brew = potion(Some(2), &[(1, 0, 20), (1, 3, -1), (0, 0, 21)]);
    let stack = sent(
        &items,
        "minecraft:potion",
        &[(Kind::PotionContents, brew.clone())],
        &[],
    );
    let speed = "([attribute.name.movement_speed])";
    assert_eq!(
        said(&stack, &cx)[1..],
        [
            // The potion's own first: stronger, and for a minute and a half.
            "<blue:>[potion.withDuration ([potion.withAmplifier ([effect.minecraft.speed]) ([potion.potency.1])]) (01:30)]".to_owned(),
            // A second or less has no time; harm is red; -1 lasts for ever.
            "<red:>[effect.minecraft.poison]".into(),
            "<red:>[potion.withDuration ([potion.withAmplifier ([effect.minecraft.poison]) ([potion.potency.3])]) ([effect.duration.infinite])]".into(),
            "<blue:>[potion.withDuration ([effect.minecraft.speed]) (00:01)]".into(),
            String::new(),
            "<dark_purple:>[potion.whenDrank]".into(),
            // A fifth for each level, as a percentage.
            format!("<blue:>[attribute.modifier.plus.2 (40) {speed}]"),
            format!("<blue:>[attribute.modifier.plus.2 (20) {speed}]"),
        ]
    );
    // `potion_duration_scale` shortens what is written (not what counts as short).
    let half = 0.5f32.to_be_bytes().to_vec();
    let scaled = sent(
        &items,
        "minecraft:potion",
        &[
            (Kind::PotionContents, brew),
            (Kind::PotionDurationScale, half),
        ],
        &[],
    );
    let scaled = said(&scaled, &cx);
    assert!(scaled[1].ends_with("(00:45)]"), "{scaled:?}");
    assert!(scaled[4].ends_with("(00:00)]"), "{scaled:?}");
    // A slower world's seconds are longer.
    let slow = Context {
        tick_rate: 10.0,
        ..cx
    };
    let plain = sent(
        &items,
        "minecraft:potion",
        &[(Kind::PotionContents, potion(Some(1), &[]))],
        &[],
    );
    assert_eq!(
        said(&plain, &slow)[1],
        "<blue:>[potion.withDuration ([effect.minecraft.speed]) (06:00)]"
    );
    // Without effects it says so: a potion of none, and the item as it comes.
    let none = sent(
        &items,
        "minecraft:potion",
        &[(Kind::PotionContents, potion(Some(0), &[]))],
        &[],
    );
    assert_eq!(said(&none, &cx)[1..], ["<gray:>[effect.none]"]);
    let bare = with(&items, "minecraft:potion", Vec::new());
    assert_eq!(said(&bare, &cx)[1..], ["<gray:>[effect.none]"]);
    // An ominous bottle: bad omen of its strength for a hundred minutes.
    let bottle = sent(
        &items,
        "minecraft:stick",
        &[(Kind::OminousBottleAmplifier, varints(&[2]))],
        &[],
    );
    assert_eq!(
        said(&bottle, &cx)[1..],
        [
            "<blue:>[potion.withDuration ([potion.withAmplifier ([effect.minecraft.bad_omen]) ([potion.potency.2])]) (01:40:00)]"
        ]
    );
}

#[test]
fn a_tooltip_hides_what_it_is_told_to() {
    let items = made_up();
    let cx = Context::new(&items);
    let advanced = Context {
        advanced: true,
        ..cx
    };
    let worn = (Kind::Damage, varints(&[100]));
    let display = |hide: bool, hidden: &[Kind]| {
        let mut b = vec![u8::from(hide)];
        b.extend(varints(&[hidden.len() as i32]));
        for kind in hidden {
            b.extend(varints(&[kind.id() as i32]));
        }
        (Kind::TooltipDisplay, b)
    };
    // Advanced: how much use is left, what it is, and how many components it has
    // (the item's seven here).
    let sword = sent(
        &items,
        "minecraft:diamond_sword",
        std::slice::from_ref(&worn),
        &[],
    );
    assert_eq!(said(&sword, &cx).len(), 5);
    assert_eq!(
        said(&sword, &advanced)[5..],
        [
            "<-:>[item.durability (1461) (1561)]",
            "<dark_gray:>minecraft:diamond_sword",
            "<dark_gray:>[item.components (7)]",
        ]
    );
    // Not worn, it does not say how worn.
    let new = with(&items, "minecraft:diamond_sword", Vec::new());
    assert_eq!(said(&new, &advanced).len(), 7);
    // One added that the item lacks counts, one removed that it has does not, and
    // neither does one removed that it never had.
    let unbreakable = (Kind::Unbreakable, Vec::new());
    let changed = sent(
        &items,
        "minecraft:diamond_sword",
        &[worn.clone(), unbreakable],
        &[Kind::Lore, Kind::Food],
    );
    let lines = said(&changed, &advanced);
    assert_eq!(
        lines[5..],
        [
            "<blue:>[item.unbreakable]",
            "<dark_gray:>minecraft:diamond_sword",
            "<dark_gray:>[item.components (7)]"
        ]
    );
    // Single components hidden: their lines are gone, the rest stays.
    let partly = sent(
        &items,
        "minecraft:diamond_sword",
        &[
            worn.clone(),
            display(false, &[Kind::AttributeModifiers, Kind::Damage]),
        ],
        &[],
    );
    assert_eq!(
        said(&partly, &advanced),
        [
            "<white:>[item.sword]",
            "<dark_gray:>minecraft:diamond_sword",
            "<dark_gray:>[item.components (7)]",
        ]
    );
    // The whole tooltip hidden: nothing, but in the creative inventory, where the
    // name and what asks no component still show.
    let hidden = sent(
        &items,
        "minecraft:diamond_sword",
        &[worn, display(true, &[])],
        &[],
    );
    assert!(said(&hidden, &cx).is_empty() && said(&hidden, &advanced).is_empty());
    let creative = Context {
        creative: true,
        ..advanced
    };
    assert_eq!(
        said(&hidden, &creative),
        [
            "<white:>[item.sword]",
            "<dark_gray:>minecraft:diamond_sword",
            "<dark_gray:>[item.components (7)]",
        ]
    );
}

#[test]
fn rockets_lore_and_dye_say_what_they_are() {
    let items = made_up();
    let cx = Context::new(&items);
    // The item's own flight.
    let rocket = with(&items, "minecraft:firework_rocket", Vec::new());
    assert_eq!(
        said(&rocket, &cx)[1..],
        ["<gray:>[item.minecraft.firework_rocket.flight_duration (1)]"]
    );
    // Explosions: shape, colours, fades, trail, twinkle.
    let explosion = |shape: i32, colours: &[i32], fade: &[i32], trail: bool, twinkle: bool| {
        let mut b = varints(&[shape, colours.len() as i32]);
        colours.iter().for_each(|c| write_i32(&mut b, *c));
        b.extend(varints(&[fade.len() as i32]));
        fade.iter().for_each(|c| write_i32(&mut b, *c));
        b.extend_from_slice(&[u8::from(trail), u8::from(twinkle)]);
        b
    };
    let star = explosion(2, &[0xB3_312C], &[], false, false);
    let ball = explosion(0, &[0x12_3456, 0xF0_F0F0], &[0xF0_F0F0], true, true);
    let mut fireworks = varints(&[0, 4]);
    for e in [&star, &star, &ball, &star] {
        fireworks.extend_from_slice(e);
    }
    let rocket = sent(
        &items,
        "minecraft:firework_rocket",
        &[(Kind::Fireworks, fireworks)],
        &[],
    );
    let key = |name: &str| format!("[item.minecraft.firework_star.{name}]");
    let red = format!("<-:>  <gray:>{}", key("red"));
    assert_eq!(
        said(&rocket, &cx)[1..],
        [
            // Alike and following each other they are counted; apart they are not.
            format!(
                "<gray:>[item.minecraft.firework_rocket.multiple_stars (2) ({})]",
                key("shape.star")
            ),
            red.clone(),
            format!(
                "<gray:>[item.minecraft.firework_rocket.single_star ({})]",
                key("shape.small_ball")
            ),
            // A colour no dye has is a custom one.
            format!("<-:>  <gray:>{}, {}", key("custom_color"), key("white")),
            format!("<-:>  <gray:>{} {}", key("fade_to"), key("white")),
            format!("<-:>  <gray:>{}", key("trail")),
            format!("<-:>  <gray:>{}", key("flicker")),
            format!(
                "<gray:>[item.minecraft.firework_rocket.single_star ({})]",
                key("shape.star")
            ),
            red,
        ]
    );
    // Lore in dark purple and slanted, unless a line says otherwise; then that it
    // can't break. A dye is named only by advanced tooltips.
    let mut lore = varints(&[2]);
    let upright = Tag::Compound({
        let mut c = object(coloured(literal("up"), "green"));
        c.put("italic", Tag::Byte(0));
        c
    });
    for line in [literal("plain"), upright] {
        ruthenium_protocol::nbt::write_network(&mut lore, &line).unwrap();
    }
    let dyed = 0x0A_1B2Ci32.to_be_bytes().to_vec();
    let stick = sent(
        &items,
        "minecraft:stick",
        &[
            (Kind::Unbreakable, Vec::new()),
            (Kind::Lore, lore),
            (Kind::DyedColor, dyed),
        ],
        &[],
    );
    assert_eq!(
        said(&stick, &cx)[1..],
        [
            "<gray:i>[item.dyed]",
            "<dark_purple:i>plain",
            "<green:>up",
            "<blue:>[item.unbreakable]",
        ]
    );
    let advanced = Context {
        advanced: true,
        ..cx
    };
    assert_eq!(said(&stick, &advanced)[1], "<gray:>[item.color (#0A1B2C)]");
}
