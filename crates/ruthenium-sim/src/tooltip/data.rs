//! What a tooltip reads besides the stack: the game's code-defined names and numbers
//! (the `tooltip` export), each item's own components (the data generator's reports),
//! and the session's registries.

use std::collections::HashMap;
use std::sync::Arc;

use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_prepare::exporters::TooltipData;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::packets::configuration::{RegistryEntry, RegistryTags};
use serde_json::Value;

use crate::enchantment::LevelValue;
use crate::environment::LocalRegistries;

pub const ENCHANTMENT: &str = "minecraft:enchantment";
pub const TRIM_MATERIAL: &str = "minecraft:trim_material";
pub const TRIM_PATTERN: &str = "minecraft:trim_pattern";
pub const INSTRUMENT: &str = "minecraft:instrument";
pub const JUKEBOX_SONG: &str = "minecraft:jukebox_song";
pub const BANNER_PATTERN: &str = "minecraft:banner_pattern";
pub const PAINTING_VARIANT: &str = "minecraft:painting_variant";

/// The registries of the game's data pack a tooltip reads, with where their files are
/// in the jar: for the entries a server names without sending.
pub const LOCAL: [(&str, &str); 7] = [
    (ENCHANTMENT, "data/minecraft/enchantment/"),
    (TRIM_MATERIAL, "data/minecraft/trim_material/"),
    (TRIM_PATTERN, "data/minecraft/trim_pattern/"),
    (INSTRUMENT, "data/minecraft/instrument/"),
    (JUKEBOX_SONG, "data/minecraft/jukebox_song/"),
    (BANNER_PATTERN, "data/minecraft/banner_pattern/"),
    (PAINTING_VARIANT, "data/minecraft/painting_variant/"),
];

/// An attribute: what it is called, and whether more of it is good
/// (`Attribute.Sentiment`: 0 good, 1 neither, 2 bad).
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeInfo {
    pub key: String,
    pub description: String,
    pub sentiment: u8,
}

/// A mob effect: what it is called, its kind (`MobEffectCategory`: 0 beneficial, 1
/// harmful, 2 neutral) and the attributes it changes: attribute id, amount at
/// amplifier 0, operation id.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectInfo {
    pub description: String,
    pub category: u8,
    pub modifiers: Vec<(u32, f64, u8)>,
}

/// The game's own names and numbers, as the `tooltip` export has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fixed {
    pub attributes: Vec<AttributeInfo>,
    pub effects: Vec<EffectInfo>,
    /// Each potion's effects: effect id, duration in ticks, amplifier.
    pub potions: Vec<Vec<(u32, i32, i32)>>,
    /// The lines each item's class adds to a plain stack of it.
    pub item_lines: Vec<Vec<Tag>>,
    /// The dye colours' names by id, and the colour a firework star of each has.
    pub dyes: Vec<(String, u32)>,
}

impl Fixed {
    pub fn from_export(d: &TooltipData) -> Fixed {
        Fixed {
            attributes: d
                .attributes
                .iter()
                .map(|a| AttributeInfo {
                    key: a.key.clone(),
                    description: a.description.clone(),
                    sentiment: a.sentiment,
                })
                .collect(),
            effects: d
                .effects
                .iter()
                .map(|e| EffectInfo {
                    description: e.description.clone(),
                    category: e.category,
                    modifiers: e.modifiers.iter().map(|m| (m.0, m.2, m.3)).collect(),
                })
                .collect(),
            potions: d.potions.iter().map(|p| p.effects.clone()).collect(),
            item_lines: d
                .item_lines
                .iter()
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(|b| ruthenium_protocol::nbt::read_network(b).ok()?.0)
                        .collect()
                })
                .collect(),
            dyes: d.dyes.clone(),
        }
    }

    pub fn attribute_id(&self, key: &str) -> Option<u32> {
        let full = crate::item::full_identifier(key);
        self.attributes
            .iter()
            .position(|a| a.key == full)
            .map(|i| i as u32)
    }
}

/// What an item has by itself that a tooltip reads: which components (their type
/// ids, in order), and the values of the few whose tooltip lines an item can have
/// without a patch, as the data generator's report writes them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemDefaults {
    pub kinds: Vec<u32>,
    pub values: Vec<(Kind, Value)>,
}

/// The components whose default values are kept.
const KEPT: [Kind; 10] = [
    Kind::AttributeModifiers,
    Kind::JukeboxPlayable,
    Kind::Fireworks,
    Kind::OminousBottleAmplifier,
    Kind::Instrument,
    Kind::PotionContents,
    Kind::PotionDurationScale,
    Kind::Bees,
    Kind::TooltipDisplay,
    Kind::PotDecorations,
];

impl ItemDefaults {
    /// From an item's report (`{"components": {...}}`'s object).
    pub fn from_report(components: &Value) -> ItemDefaults {
        let Some(o) = components.as_object() else {
            return ItemDefaults::default();
        };
        let mut kinds: Vec<u32> = o
            .keys()
            .filter_map(|k| Kind::from_name(k).map(|k| k.id()))
            .collect();
        kinds.sort_unstable();
        let values = KEPT
            .into_iter()
            .filter_map(|k| Some((k, o.get(k.name())?.clone())))
            .collect();
        ItemDefaults { kinds, values }
    }

    pub fn has(&self, kind: Kind) -> bool {
        self.kinds.binary_search(&kind.id()).is_ok()
    }

    pub fn value(&self, kind: Kind) -> Option<&Value> {
        self.values.iter().find(|(k, _)| *k == kind).map(|(_, v)| v)
    }
}

/// One of an enchantment's `minecraft:attributes` effects.
#[derive(Debug, Clone, PartialEq)]
pub struct EnchantmentAttribute {
    /// The attribute's key.
    pub attribute: String,
    pub amount: LevelValue,
    pub operation: u8,
}

/// What a tooltip reads of an enchantment.
#[derive(Debug, Clone, PartialEq)]
pub struct EnchantmentInfo {
    pub description: Tag,
    pub max_level: i32,
    /// The slot groups it works in, by name.
    pub slots: Vec<String>,
    pub attributes: Vec<EnchantmentAttribute>,
}

/// A painting as its variant describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintingInfo {
    pub title: Option<Tag>,
    pub author: Option<Tag>,
    pub width: i32,
    pub height: i32,
    pub asset_id: String,
}

/// The session's registries, as far as tooltips read them: by network id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Registries {
    pub enchantments: Vec<Option<EnchantmentInfo>>,
    /// `#minecraft:tooltip_order` and `#minecraft:curse`, in the server's order.
    pub tooltip_order: Vec<i32>,
    pub curses: Vec<i32>,
    /// Each trim material's and pattern's description.
    pub trim_materials: Vec<Option<Tag>>,
    pub trim_patterns: Vec<Option<Tag>>,
    pub instruments: Vec<Option<Tag>>,
    pub jukebox_songs: Vec<Option<Tag>>,
    /// Each banner pattern's translation key.
    pub banner_patterns: Vec<Option<String>>,
    pub paintings: Vec<Option<PaintingInfo>>,
    /// The entries' names, for the items that name one by itself.
    names: HashMap<&'static str, Vec<String>>,
}

/// `AttributeModifier.Operation`'s ids by name.
pub fn operation_id(name: &str) -> u8 {
    match name {
        "add_multiplied_base" => 1,
        "add_multiplied_total" => 2,
        _ => 0,
    }
}

/// An entry's definition as a tag: what the server sent, else the player's game's.
fn definition(registry: &str, entry: &RegistryEntry, local: &LocalRegistries) -> Option<Tag> {
    match &entry.data {
        Some(tag) => Some(tag.clone()),
        None => local
            .get(registry)?
            .get(&entry.id)
            .map(crate::item::json_to_tag),
    }
}

fn text_of(def: &Tag, key: &str) -> Option<Tag> {
    def.as_compound()?.get(key).cloned()
}

impl Registries {
    /// From the configuration's registries and tags; `local` has the game's own
    /// entries.
    pub fn resolve(
        registries: &[(String, Vec<RegistryEntry>)],
        tags: &[RegistryTags],
        local: &LocalRegistries,
    ) -> Registries {
        let entries = |name: &str| {
            registries
                .iter()
                .find(|(r, _)| r == name)
                .map_or(&[][..], |(_, e)| e.as_slice())
        };
        let read = |name: &'static str| -> Vec<Option<Tag>> {
            entries(name)
                .iter()
                .map(|e| definition(name, e, local))
                .collect()
        };
        let described = |name: &'static str| -> Vec<Option<Tag>> {
            read(name)
                .iter()
                .map(|d| text_of(d.as_ref()?, "description"))
                .collect()
        };
        let mut out = Registries {
            enchantments: read(ENCHANTMENT)
                .iter()
                .map(|d| enchantment(d.as_ref()?))
                .collect(),
            trim_materials: described(TRIM_MATERIAL),
            trim_patterns: described(TRIM_PATTERN),
            instruments: described(INSTRUMENT),
            jukebox_songs: described(JUKEBOX_SONG),
            banner_patterns: read(BANNER_PATTERN)
                .iter()
                .map(|d| {
                    let key = d.as_ref()?.as_compound()?.string("translation_key")?;
                    Some(key.to_owned())
                })
                .collect(),
            paintings: read(PAINTING_VARIANT)
                .iter()
                .map(|d| {
                    let c = d.as_ref()?.as_compound()?;
                    Some(PaintingInfo {
                        title: c.get("title").cloned(),
                        author: c.get("author").cloned(),
                        width: c.int("width")?,
                        height: c.int("height")?,
                        asset_id: c.string("asset_id").unwrap_or_default().to_owned(),
                    })
                })
                .collect(),
            ..Registries::default()
        };
        for (name, _) in LOCAL {
            let names = entries(name).iter().map(|e| e.id.clone()).collect();
            out.names.insert(name, names);
        }
        out.set_tags(tags);
        out
    }

    /// The enchantments' tags a tooltip reads, as the server sent them.
    pub fn set_tags(&mut self, tags: &[RegistryTags]) {
        let Some(t) = tags.iter().find(|t| t.registry == ENCHANTMENT) else {
            return;
        };
        for (tag, ids) in &t.tags {
            match tag.as_str() {
                "minecraft:tooltip_order" => self.tooltip_order = ids.clone(),
                "minecraft:curse" => self.curses = ids.clone(),
                _ => {}
            }
        }
    }

    /// The id of the entry of `registry` called `name`.
    pub fn id_of(&self, registry: &str, name: &str) -> Option<i32> {
        let full = crate::item::full_identifier(name);
        let at = self.names.get(registry)?.iter().position(|n| *n == full)?;
        i32::try_from(at).ok()
    }
}

fn enchantment(def: &Tag) -> Option<EnchantmentInfo> {
    let c = def.as_compound()?;
    let v = crate::environment::nbt_to_json(def);
    let strings = |v: &Value| -> Vec<String> {
        match v {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a
                .iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    };
    let attributes = v
        .get("effects")
        .and_then(|e| e.get("minecraft:attributes"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    Some(EnchantmentAttribute {
                        attribute: a.get("attribute")?.as_str()?.to_owned(),
                        amount: LevelValue::from_json(a.get("amount")?)?,
                        operation: operation_id(a.get("operation")?.as_str()?),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(EnchantmentInfo {
        description: c.get("description")?.clone(),
        max_level: c.int("max_level").unwrap_or(1),
        slots: v.get("slots").map(strings).unwrap_or_default(),
        attributes,
    })
}

/// Everything of the above an [`crate::item::Items`] carries.
#[derive(Debug, Clone, Default)]
pub struct Data {
    pub fixed: Arc<Fixed>,
    pub defaults: Arc<Vec<ItemDefaults>>,
    pub registries: Arc<Registries>,
}

impl Data {
    pub fn defaults_of(&self, item: i32) -> Option<&ItemDefaults> {
        self.defaults.get(usize::try_from(item).ok()?)
    }
}
