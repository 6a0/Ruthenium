//! The components a tooltip reads, from where a stack has them: its patch (as the
//! server's bytes, each type's `STREAM_CODEC`) or its item's own (as the data
//! generator's report writes them, each type's `CODEC`).

use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_protocol::item::{Component, ItemStack};
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::wire::{MAX_STRING, Reader, WireError};
use serde_json::Value;

use super::data::{Fixed, ItemDefaults, Registries, operation_id};
use crate::item::Stack;

type Wire<T> = Result<T, WireError>;

/// `EquipmentSlotGroup`'s names, by id.
pub(super) const SLOT_GROUPS: [&str; 11] = [
    "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body",
    "saddle",
];

/// How deeply an effect's hidden effects may nest before the reader refuses them.
const MAX_DEPTH: u32 = 64;

/// A stack, and what its item has by itself.
#[derive(Clone, Copy)]
pub(super) struct Src<'a> {
    pub stack: &'a Stack,
    pub defaults: Option<&'a ItemDefaults>,
}

impl<'a> Src<'a> {
    pub fn added(&self, kind: Kind) -> Option<&'a Component> {
        self.stack.patch.get(kind)
    }

    fn removed(&self, kind: Kind) -> bool {
        self.stack.patch.removes(kind)
    }

    /// The bytes the patch's value of `kind` came in.
    fn bytes(&self, kind: Kind) -> Option<&'a [u8]> {
        match self.added(kind)? {
            Component::Other { data, .. } => Some(data),
            _ => self.stack.patch.raw.get(kind.id() as i32),
        }
    }

    /// The item's own value of `kind`, where the patch leaves it be.
    pub(super) fn default(&self, kind: Kind) -> Option<&'a Value> {
        if self.added(kind).is_some() || self.removed(kind) {
            return None;
        }
        self.defaults?.value(kind)
    }

    /// `ItemStack.has`.
    pub fn has(&self, kind: Kind) -> bool {
        self.added(kind).is_some()
            || (!self.removed(kind) && self.defaults.is_some_and(|d| d.has(kind)))
    }

    /// `PatchedDataComponentMap.size`: the item's own, less the removed, and the added
    /// ones it has not.
    pub fn count(&self) -> usize {
        let own = |id: i32| {
            u32::try_from(id)
                .ok()
                .and_then(Kind::from_id)
                .is_some_and(|k| self.defaults.is_some_and(|d| d.has(k)))
        };
        let patch = &self.stack.patch;
        let mut seen: Vec<i32> = Vec::new();
        let mut count = self.defaults.map_or(0, |d| d.kinds.len());
        for (id, _) in &patch.added {
            if !seen.contains(id) {
                seen.push(*id);
                count += usize::from(!own(*id));
            }
        }
        for id in &patch.removed {
            if !seen.contains(id) {
                seen.push(*id);
                count -= usize::from(own(*id));
            }
        }
        count
    }

    fn read<T>(&self, kind: Kind, f: impl FnOnce(&mut Reader<'_>) -> Wire<T>) -> Option<T> {
        f(&mut Reader::new(self.bytes(kind)?)).ok()
    }
}

fn list<T>(r: &mut Reader<'_>, mut f: impl FnMut(&mut Reader<'_>) -> Wire<T>) -> Wire<Vec<T>> {
    let n = r.count(usize::MAX)?;
    let mut out = Vec::with_capacity(n.min(64));
    for _ in 0..n {
        out.push(f(r)?);
    }
    Ok(out)
}

fn opt<T>(r: &mut Reader<'_>, f: impl FnOnce(&mut Reader<'_>) -> Wire<T>) -> Wire<Option<T>> {
    if r.bool()? { f(r).map(Some) } else { Ok(None) }
}

fn text(r: &mut Reader<'_>) -> Wire<Tag> {
    r.nbt()?.ok_or(WireError::Invalid("text component"))
}

/// `SoundEvent.STREAM_CODEC`: a registry entry, or one written out.
fn sound(r: &mut Reader<'_>) -> Wire<()> {
    if r.varint()? == 0 {
        r.identifier()?;
        opt(r, |r| r.f32())?;
    }
    Ok(())
}

/// A registry entry by id, or one written out (`ByteBufCodecs.holder`).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Held<T> {
    Id(i32),
    Inline(T),
}

fn held<T>(r: &mut Reader<'_>, inline: impl FnOnce(&mut Reader<'_>) -> Wire<T>) -> Wire<Held<T>> {
    match r.varint()? {
        0 => inline(r).map(Held::Inline),
        n => Ok(Held::Id(n - 1)),
    }
}

/// `TooltipDisplay`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Display {
    pub hide: bool,
    hidden: Vec<u32>,
}

impl Display {
    /// `shows`.
    pub fn shows(&self, kind: Kind) -> bool {
        !self.hide && !self.hidden.contains(&kind.id())
    }
}

pub(super) fn display(src: Src<'_>) -> Display {
    if let Some(d) = src.read(Kind::TooltipDisplay, |r| {
        Ok(Display {
            hide: r.bool()?,
            hidden: list(r, |r| Ok(r.varint()? as u32))?,
        })
    }) {
        return d;
    }
    let Some(v) = src.default(Kind::TooltipDisplay) else {
        return Display::default();
    };
    Display {
        hide: v.get("hide_tooltip").and_then(Value::as_bool) == Some(true),
        hidden: v
            .get("hidden_components")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|n| Kind::from_name(n.as_str()?).map(|k| k.id()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// `ItemAttributeModifiers.Display`.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Shown {
    Default,
    Hidden,
    Override(Tag),
}

/// `ItemAttributeModifiers.Entry`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Modifier {
    /// The attribute's registry id.
    pub attribute: u32,
    pub id: String,
    pub amount: f64,
    /// `AttributeModifier.Operation`'s id.
    pub operation: u8,
    /// `EquipmentSlotGroup`'s id.
    pub slot: u8,
    pub shown: Shown,
}

pub(super) fn modifiers(src: Src<'_>, fixed: &Fixed) -> Vec<Modifier> {
    if let Some(m) = src.read(Kind::AttributeModifiers, |r| {
        list(r, |r| {
            Ok(Modifier {
                attribute: r.varint()? as u32,
                id: r.identifier()?,
                amount: r.f64()?,
                // (Ids out of range read as the first: `OutOfBoundsStrategy.ZERO`.)
                operation: u8::try_from(r.varint()?)
                    .ok()
                    .filter(|o| *o < 3)
                    .unwrap_or(0),
                slot: u8::try_from(r.varint()?)
                    .ok()
                    .filter(|s| usize::from(*s) < SLOT_GROUPS.len())
                    .unwrap_or(0),
                shown: match r.varint()? {
                    1 => Shown::Hidden,
                    2 => Shown::Override(text(r)?),
                    _ => Shown::Default,
                },
            })
        })
    }) {
        return m;
    }
    let Some(Value::Array(entries)) = src.default(Kind::AttributeModifiers) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|e| {
            let s = |k: &str| e.get(k).and_then(Value::as_str);
            let shown = match e.get("display") {
                None => Shown::Default,
                Some(d) => match d.get("type").and_then(Value::as_str) {
                    Some("hidden") => Shown::Hidden,
                    Some("override") => Shown::Override(crate::item::json_to_tag(d.get("value")?)),
                    _ => Shown::Default,
                },
            };
            Some(Modifier {
                attribute: fixed.attribute_id(s("type")?)?,
                id: crate::item::full_identifier(s("id")?),
                amount: e.get("amount")?.as_f64()?,
                operation: operation_id(s("operation")?),
                slot: s("slot")
                    .and_then(|n| SLOT_GROUPS.iter().position(|g| *g == n))
                    .unwrap_or(0) as u8,
                shown,
            })
        })
        .collect()
}

/// A `MobEffectInstance`, as far as a tooltip reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Effect {
    pub id: u32,
    pub amplifier: i32,
    /// In ticks; -1 lasts for ever.
    pub duration: i32,
}

/// `MobEffectInstance.Details`: the amplifier and the duration, the rest skipped.
fn effect_details(r: &mut Reader<'_>, depth: u32) -> Wire<(i32, i32)> {
    if depth > MAX_DEPTH {
        return Err(WireError::Invalid("effects nested too deeply"));
    }
    let (amplifier, duration) = (r.varint()?, r.varint()?);
    for _ in 0..3 {
        r.bool()?;
    }
    opt(r, |r| effect_details(r, depth + 1))?;
    Ok((amplifier, duration))
}

/// `PotionContents`: the potion's id and the effects of its own.
pub(super) fn potion(src: Src<'_>) -> Option<(Option<i32>, Vec<Effect>)> {
    if let Some(p) = src.read(Kind::PotionContents, |r| {
        let potion = opt(r, |r| r.varint())?;
        opt(r, |r| r.i32())?;
        let effects = list(r, |r| {
            let id = r.varint()? as u32;
            let (amplifier, duration) = effect_details(r, 0)?;
            Ok(Effect {
                id,
                amplifier,
                duration,
            })
        })?;
        Ok((potion, effects))
    }) {
        return Some(p);
    }
    // (A patch whose bytes are gone: the potion alone.)
    if let Some(Component::PotionContents { potion, .. }) = src.added(Kind::PotionContents) {
        return Some((*potion, Vec::new()));
    }
    // (No item has a potion or effects by itself.)
    src.default(Kind::PotionContents)
        .map(|_| (None, Vec::new()))
}

pub(super) fn potion_duration_scale(src: Src<'_>) -> f32 {
    src.read(Kind::PotionDurationScale, |r| r.f32())
        .or_else(|| Some(src.default(Kind::PotionDurationScale)?.as_f64()? as f32))
        .unwrap_or(1.0)
}

/// `SuspiciousStewEffects`: each effect and its duration, amplified by nothing.
pub(super) fn stew(src: Src<'_>) -> Option<Vec<Effect>> {
    src.read(Kind::SuspiciousStewEffects, |r| {
        list(r, |r| {
            Ok(Effect {
                id: r.varint()? as u32,
                duration: r.varint()?,
                amplifier: 0,
            })
        })
    })
}

/// `FireworkExplosion`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Explosion {
    pub shape: i32,
    pub colors: Vec<i32>,
    pub fade: Vec<i32>,
    pub trail: bool,
    pub twinkle: bool,
}

fn explosion_wire(r: &mut Reader<'_>) -> Wire<Explosion> {
    Ok(Explosion {
        shape: r.varint()?,
        colors: list(r, |r| r.i32())?,
        fade: list(r, |r| r.i32())?,
        trail: r.bool()?,
        twinkle: r.bool()?,
    })
}

pub(super) fn explosion(src: Src<'_>) -> Option<Explosion> {
    src.read(Kind::FireworkExplosion, explosion_wire)
}

/// `Fireworks`: the flight's duration and the explosions.
pub(super) fn fireworks(src: Src<'_>) -> Option<(i32, Vec<Explosion>)> {
    src.read(Kind::Fireworks, |r| {
        Ok((r.varint()?, list(r, explosion_wire)?))
    })
    .or_else(|| {
        let v = src.default(Kind::Fireworks)?;
        let flight = v
            .get("flight_duration")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        // (No item has explosions by itself.)
        Some((flight as i32, Vec::new()))
    })
}

/// `WrittenBookContent`: the author and the generation.
pub(super) fn written_book(src: Src<'_>) -> Option<(String, i32)> {
    src.read(Kind::WrittenBookContent, |r| {
        r.string(MAX_STRING)?;
        opt(r, |r| r.string(MAX_STRING).map(|_| ()))?;
        Ok((r.string(MAX_STRING)?.to_owned(), r.varint()?))
    })
}

/// `ArmorTrim`: the material's description and the pattern's, where they are written
/// out.
pub(super) fn trim(src: Src<'_>) -> Option<(Held<Tag>, Held<Tag>)> {
    src.read(Kind::Trim, |r| {
        let material = held(r, |r| {
            r.identifier()?;
            text(r)
        })?;
        let pattern = held(r, |r| {
            r.identifier()?;
            let description = text(r)?;
            r.bool()?;
            Ok(description)
        })?;
        Ok((material, pattern))
    })
}

/// `InstrumentComponent`: the instrument, its description where it is written out.
pub(super) fn instrument(src: Src<'_>, registries: &Registries) -> Option<Held<Tag>> {
    src.read(Kind::Instrument, |r| {
        held(r, |r| {
            sound(r)?;
            r.f32()?;
            r.f32()?;
            r.varint()?;
            text(r)
        })
    })
    .or_else(|| named(src, Kind::Instrument, super::data::INSTRUMENT, registries))
}

/// `JukeboxPlayable`: the song, its description where it is written out.
pub(super) fn jukebox(src: Src<'_>, registries: &Registries) -> Option<Held<Tag>> {
    src.read(Kind::JukeboxPlayable, |r| {
        held(r, |r| {
            sound(r)?;
            let description = text(r)?;
            r.f32()?;
            r.varint()?;
            Ok(description)
        })
    })
    .or_else(|| {
        named(
            src,
            Kind::JukeboxPlayable,
            super::data::JUKEBOX_SONG,
            registries,
        )
    })
}

/// An item's own entry of a registry, which its report names.
fn named<T>(src: Src<'_>, kind: Kind, registry: &str, registries: &Registries) -> Option<Held<T>> {
    let name = src.default(kind)?.as_str()?;
    registries.id_of(registry, name).map(Held::Id)
}

/// `BannerPatternLayers`: each layer's pattern (its translation key where it is
/// written out) and its dye.
pub(super) fn banner_patterns(src: Src<'_>) -> Option<Vec<(Held<String>, i32)>> {
    src.read(Kind::BannerPatterns, |r| {
        list(r, |r| {
            let pattern = held(r, |r| {
                r.identifier()?;
                Ok(r.string(MAX_STRING)?.to_owned())
            })?;
            Ok((pattern, r.varint()?))
        })
    })
}

/// `PotDecorations`: back, left, right and front.
pub(super) fn pot_decorations(src: Src<'_>) -> Option<[Option<ItemStack>; 4]> {
    src.read(Kind::PotDecorations, |r| {
        let mut side = || opt(r, ItemStack::read_template);
        Ok([side()?, side()?, side()?, side()?])
    })
    .or_else(|| {
        // An item's own: plain stacks of one, by name.
        let v = src.default(Kind::PotDecorations)?;
        Some(["back", "left", "right", "front"].map(|side| {
            let name = v.get(side)?.get("id")?.as_str()?;
            let item = ruthenium_data::v26_3::registries::Item::from_name(
                &crate::item::full_identifier(name),
            )?;
            Some(ItemStack {
                item: item.id() as i32,
                count: 1,
                ..ItemStack::EMPTY
            })
        }))
    })
}

/// `Bees`: how many.
pub(super) fn bees(src: Src<'_>) -> Option<usize> {
    src.read(Kind::Bees, |r| r.count(usize::MAX)).or_else(|| {
        src.default(Kind::Bees)
            .map(|v| v.as_array().map_or(0, Vec::len))
    })
}

pub(super) fn varint(src: Src<'_>, kind: Kind) -> Option<i32> {
    src.read(kind, |r| r.varint())
        .or_else(|| i32::try_from(src.default(kind)?.as_i64()?).ok())
}

/// `tooltip_style`: the sprites a stack's tooltip is drawn with.
pub(super) fn style(src: Src<'_>) -> Option<String> {
    src.read(Kind::TooltipStyle, |r| r.identifier())
}

/// `painting/variant`: the variant, or its title, author, width and height where it
/// is written out.
pub(super) fn painting(src: Src<'_>) -> Option<Held<super::data::PaintingInfo>> {
    src.read(Kind::PaintingVariant, |r| {
        held(r, |r| {
            let (width, height) = (r.varint()?, r.varint()?);
            let asset_id = r.identifier()?;
            Ok(super::data::PaintingInfo {
                title: opt(r, text)?,
                author: opt(r, text)?,
                width,
                height,
                asset_id,
            })
        })
    })
}

/// `sulfur_cube_content`: the stack it took in.
pub(super) fn template(src: Src<'_>, kind: Kind) -> Option<ItemStack> {
    src.read(kind, ItemStack::read_template)
}
