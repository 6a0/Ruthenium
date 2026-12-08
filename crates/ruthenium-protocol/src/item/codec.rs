//! Data component patches read from their codec form (`DataComponentPatch.CODEC` over
//! NBT): the `components` of a `show_item` hover event's item or of a dialog's item body.
//!
//! Each value is decoded as its type's persistent codec decodes it (`DataComponents`, each
//! type's `CODEC`) and written out as its stream codec sends it; the network reader then reads
//! those bytes ([`super::ComponentPatch`]), so the stack is held, drawn and hashed exactly as
//! one the server sent in a slot.
//!
//! In play vanilla decodes with its registries (`RegistryOps`): entries of the registries the
//! server sent resolve by key ([`Registries`]), tags must exist. In configuration a dialog
//! is decoded without them (`Dialog.CONTEXT_FREE_STREAM_CODEC` is `fromCodecTrusted` over
//! plain `NbtOps`): built-in registries named through `holderByNameCodec` (items, effects,
//! potions, attributes...) still resolve, values written inline (a trim's material, a sound)
//! still decode, and anything naming a registry entry by key through a `RegistryFixedCodec` or
//! `RegistryFileCodec`, a holder set or a tag fails.
//!
//! Not as vanilla:
//! - a text component is checked only for its shape (a string, a non-empty list of text
//!   components, a compound) and sent on as it was given; a written book page's flat size
//!   isn't checked;
//! - values vanilla also takes as an SNBT string (`custom_data`, typed entity data, a block
//!   predicate's `nbt`) are refused in that form;
//! - the values with no stream codec (`lock`, `map_decorations`, `debug_stick_state`) and the
//!   partial predicates of a block or item predicate are passed on as NBT as they were
//!   given, without (all) their codec's checks;
//! - a bundle's total weight overflowing is not checked (that is the caller's
//!   `ItemStack.validateStrict`, which also needs the items' default components).

use std::borrow::Cow;
use std::cmp::Ordering;

use ruthenium_data::v26_3::registries as builtin;
use ruthenium_data::v26_3::registries::DataComponentType as Kind;

use super::{ComponentPatch, ItemStack, MAX_DEPTH};
use crate::hashed::IdEnum;
use crate::hashed::enums;
use crate::nbt::{Compound, Tag};
use crate::wire::{self, Reader, full_identifier, valid_identifier};

/// The registries the server sent, for values that name their entries by key.
pub trait Registries {
    /// The network id of entry `key` (a full identifier) of the synchronised registry
    /// `registry` (`minecraft:enchantment`, ...).
    fn id(&self, registry: &str, key: &str) -> Option<i32>;
    /// Whether the server sent tag `tag` (a full identifier, without `#`) of `registry`,
    /// a built-in registry (`minecraft:block`) or a synchronised one.
    fn has_tag(&self, registry: &str, tag: &str) -> bool;
}

/// Why vanilla's codec refuses a value (its message, roughly).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError(pub String);

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

type R<T> = Result<T, CodecError>;

fn err<T>(m: impl Into<String>) -> R<T> {
    Err(CodecError(m.into()))
}

/// An `ItemStackTemplate` in its codec form (`ItemStackTemplate.CODEC`: `{id, count,
/// components}` or the item's id alone), as the stack it makes. `registries` is `None` where
/// vanilla decodes without them (configuration). `ItemStackTemplate.create`'s checks against
/// the item's default components are the caller's.
pub fn read_template(tag: &Tag, registries: Option<&dyn Registries>) -> R<ItemStack> {
    let cx = Cx {
        regs: registries,
        depth: 0,
    };
    let mut o = Vec::new();
    cx.template(tag, &mut o)?;
    read_back(&o, |r| super::read_template(r, 0))
}

/// A template given as its parts (a hover event's or a dialog body's already read `id`,
/// `count` and `components`): `id` must be an item, `count` in 1..=99.
pub fn template(
    id: &str,
    count: i32,
    components: Option<&Compound>,
    registries: Option<&dyn Registries>,
) -> R<ItemStack> {
    let cx = Cx {
        regs: registries,
        depth: 0,
    };
    let mut o = Vec::new();
    wire::write_varint(&mut o, cx.item(&Tag::String(id.to_owned()))?);
    if !(1..=99).contains(&count) {
        return err(format!("Value {count} outside of range [1:99]"));
    }
    wire::write_varint(&mut o, count);
    match components {
        Some(c) => cx.deeper()?.patch(c, &mut o)?,
        None => o.extend_from_slice(&[0, 0]),
    }
    read_back(&o, |r| super::read_template(r, 0))
}

/// A patch in its codec form (`DataComponentPatch.CODEC`): `type: value` adds or replaces a
/// component, `"!type": {}` removes one.
pub fn read_patch(c: &Compound, registries: Option<&dyn Registries>) -> R<ComponentPatch> {
    let cx = Cx {
        regs: registries,
        depth: 0,
    };
    let mut o = Vec::new();
    cx.patch(c, &mut o)?;
    read_back(&o, |r| ComponentPatch::read(r, 0))
}

/// Reads the bytes written here with the network reader, which must take all of them.
fn read_back<T>(
    bytes: &[u8],
    f: impl FnOnce(&mut Reader<'_>) -> Result<T, wire::WireError>,
) -> R<T> {
    let mut r = Reader::new(bytes);
    let v = f(&mut r).map_err(|e| CodecError(format!("written back unreadable: {e:?}")))?;
    r.finish()
        .map_err(|e| CodecError(format!("written back with bytes left: {e:?}")))?;
    Ok(v)
}

// --- What NbtOps reads. ---

/// A number as Java boxes it (`NumericTag.box`): read by each codec with Java's narrowing.
#[derive(Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

impl Num {
    /// `Number.intValue`: a long wraps, a float saturates (NaN is 0).
    fn int(self) -> i32 {
        match self {
            Num::I(v) => v as i32,
            Num::F(v) => v as i32,
        }
    }

    fn long(self) -> i64 {
        match self {
            Num::I(v) => v,
            Num::F(v) => v as i64,
        }
    }

    /// `Number.byteValue` (a float goes through `int` first).
    fn byte(self) -> i8 {
        match self {
            Num::I(v) => v as i8,
            Num::F(v) => (v as i32) as i8,
        }
    }

    fn float(self) -> f32 {
        match self {
            Num::I(v) => v as f32,
            Num::F(v) => v as f32,
        }
    }

    fn double(self) -> f64 {
        match self {
            Num::I(v) => v as f64,
            Num::F(v) => v,
        }
    }

    /// `NbtOps.getBooleanValue`: `doubleValue() != 0`.
    fn boolean(self) -> bool {
        self.double() != 0.0
    }
}

/// `NbtOps.getNumberValue`.
fn num(t: &Tag) -> R<Num> {
    Ok(match *t {
        Tag::Byte(v) => Num::I(v.into()),
        Tag::Short(v) => Num::I(v.into()),
        Tag::Int(v) => Num::I(v.into()),
        Tag::Long(v) => Num::I(v),
        Tag::Float(v) => Num::F(v.into()),
        Tag::Double(v) => Num::F(v),
        _ => return err("Not a number"),
    })
}

fn int(t: &Tag) -> R<i32> {
    Ok(num(t)?.int())
}

fn float(t: &Tag) -> R<f32> {
    Ok(num(t)?.float())
}

fn boolean(t: &Tag) -> R<bool> {
    Ok(num(t)?.boolean())
}

/// `NbtOps.getStringValue`: a string tag only.
fn string(t: &Tag) -> R<&str> {
    match t {
        Tag::String(s) => Ok(s),
        _ => err("Not a string"),
    }
}

/// `NbtOps.getMap`: a compound only.
fn map(t: &Tag) -> R<&Compound> {
    match t {
        Tag::Compound(c) => Ok(c),
        _ => err("Not a map"),
    }
}

/// `NbtOps.getStream`: any collection tag, an array's numbers as tags.
fn elements(t: &Tag) -> R<Cow<'_, [Tag]>> {
    Ok(match t {
        Tag::List(l) => Cow::Borrowed(l),
        Tag::ByteArray(a) => Cow::Owned(a.iter().map(|&v| Tag::Byte(v)).collect()),
        Tag::IntArray(a) => Cow::Owned(a.iter().map(|&v| Tag::Int(v)).collect()),
        Tag::LongArray(a) => Cow::Owned(a.iter().map(|&v| Tag::Long(v)).collect()),
        _ => return err("Not a list"),
    })
}

/// `fieldOf(name)`.
fn field<'a>(c: &'a Compound, name: &str) -> R<&'a Tag> {
    c.get(name)
        .ok_or_else(|| CodecError(format!("No key {name}")))
}

/// `optionalFieldOf(name, default)`: a value that is there must decode.
fn or<T>(c: &Compound, name: &str, default: T, f: impl FnOnce(&Tag) -> R<T>) -> R<T> {
    c.get(name).map_or(Ok(default), f)
}

/// `optionalFieldOf(name)`.
fn opt<'a, T>(c: &'a Compound, name: &str, f: impl FnOnce(&'a Tag) -> R<T>) -> R<Option<T>> {
    c.get(name).map(f).transpose()
}

/// `Float.compare`: -0.0 below 0.0, NaN above everything.
fn jcmp(a: f32, b: f32) -> Ordering {
    let bits = |f: f32| {
        if f.is_nan() {
            0x7fc0_0000
        } else {
            f.to_bits() as i32
        }
    };
    match a.partial_cmp(&b) {
        Some(Ordering::Equal) | None => bits(a).cmp(&bits(b)),
        Some(o) => o,
    }
}

/// `intRange(lo, hi)`, `NON_NEGATIVE_INT`, `POSITIVE_INT`.
fn int_in(t: &Tag, lo: i32, hi: i32) -> R<i32> {
    let v = int(t)?;
    if v < lo || v > hi {
        return err(format!("Value {v} outside of range [{lo}:{hi}]"));
    }
    Ok(v)
}

fn non_neg(t: &Tag) -> R<i32> {
    int_in(t, 0, i32::MAX)
}

fn positive(t: &Tag) -> R<i32> {
    int_in(t, 1, i32::MAX)
}

/// `floatRange(lo, hi)`, compared as `Float.compareTo` does.
fn float_in(t: &Tag, lo: f32, hi: f32) -> R<f32> {
    let v = float(t)?;
    if jcmp(v, lo) == Ordering::Less || jcmp(v, hi) == Ordering::Greater {
        return err(format!("Value {v} outside of range [{lo}:{hi}]"));
    }
    Ok(v)
}

fn non_neg_f(t: &Tag) -> R<f32> {
    float_in(t, 0.0, f32::MAX)
}

/// `POSITIVE_FLOAT`: above zero, at most `Float.MAX_VALUE`.
fn positive_f(t: &Tag) -> R<f32> {
    let v = float(t)?;
    if jcmp(v, 0.0) != Ordering::Greater || jcmp(v, f32::MAX) == Ordering::Greater {
        return err(format!("Value {v} outside of range (0:{}]", f32::MAX));
    }
    Ok(v)
}

/// `UNSIGNED_BYTE`: `Codec.BYTE` read as unsigned.
fn unsigned_byte(t: &Tag) -> R<i32> {
    Ok(i32::from(num(t)?.byte() as u8))
}

/// `Codec.string(lo, hi)`: a length in UTF-16 units.
fn string_in(t: &Tag, lo: usize, hi: usize) -> R<&str> {
    let s = string(t)?;
    let n = s.encode_utf16().count();
    if n < lo || n > hi {
        return err(format!(
            "String {s:?} is too long: {n}, expected range [{lo}-{hi}]"
        ));
    }
    Ok(s)
}

/// `Identifier.CODEC`: the identifier with its namespace spelled out.
fn ident(t: &Tag) -> R<String> {
    let s = string(t)?;
    if !valid_identifier(s) {
        return err(format!("Not a valid resource location: {s}"));
    }
    Ok(full_identifier(s))
}

/// `StringRepresentable.fromEnum`: by name, written by the stream codec's id.
fn enum_id(e: &IdEnum, t: &Tag) -> R<i32> {
    let s = string(t)?;
    e.id(s)
        .ok_or_else(|| CodecError(format!("Unknown element name:{s}")))
}

/// `ItemAttributeModifiers.Display.Type`'s names, by id.
const DISPLAY: IdEnum =
    IdEnum::Continuous(&["default", "hidden", "override"], crate::hashed::Out::Zero);

/// `PlayerModelType`'s names, by its stream codec's boolean.
const MODEL: IdEnum = IdEnum::Continuous(&["wide", "slim"], crate::hashed::Out::Zero);

/// A list with at most `max` elements (`sizeLimitedListOf`).
fn limited(t: &Tag, max: usize) -> R<Cow<'_, [Tag]>> {
    let l = elements(t)?;
    if l.len() > max {
        return err(format!(
            "List is too long: {}, expected range [0-{max}]",
            l.len()
        ));
    }
    Ok(l)
}

/// The network's `ByteBufCodecs.list`: the count, then each element as `f` writes it.
fn write_list<T>(
    o: &mut Vec<u8>,
    items: &[T],
    mut f: impl FnMut(&T, &mut Vec<u8>) -> R<()>,
) -> R<()> {
    wire::write_varint(o, items.len() as i32);
    for i in items {
        f(i, o)?;
    }
    Ok(())
}

fn write_opt<T>(o: &mut Vec<u8>, v: Option<T>, f: impl FnOnce(T, &mut Vec<u8>)) {
    wire::write_bool(o, v.is_some());
    if let Some(v) = v {
        f(v, o);
    }
}

fn write_nbt(o: &mut Vec<u8>, t: &Tag) -> R<()> {
    crate::nbt::write_network(o, t).map_err(|e| CodecError(format!("NBT: {e:?}")))
}

/// `ExtraCodecs.PLAYER_NAME`: at most 16 units, printable ASCII without spaces.
fn player_name(t: &Tag) -> R<&str> {
    let s = string_in(t, 0, 16)?;
    if !s.chars().all(|c| c > ' ' && c < '\u{7f}') {
        return err(format!(
            "Player name contained disallowed characters: '{s}'"
        ));
    }
    Ok(s)
}

/// `UUIDUtil.CODEC`: four ints, most significant first.
fn uuid(t: &Tag) -> R<u128> {
    let l = elements(t)?;
    if l.len() != 4 {
        return err(format!("Input is not a list of 4 ints: {}", l.len()));
    }
    let mut u = 0u128;
    for e in l.iter() {
        u = (u << 32) | u128::from(int(e)? as u32);
    }
    Ok(u)
}

/// `ExtraCodecs.RGB_COLOR_CODEC`: an int, or three floats (`ARGB.colorFromFloat(1, r, g, b)`).
fn rgb(t: &Tag) -> R<i32> {
    if let Ok(v) = int(t) {
        return Ok(v);
    }
    let l = elements(t)?;
    if l.len() != 3 {
        return err("Input is not a list of 3 elements");
    }
    // `ARGB.as8BitChannel`: `Mth.floor(value * 255)`.
    let channel = |e: &Tag| -> R<i32> { Ok(((float(e)? * 255.0).floor() as i32) & 0xff) };
    let (r, g, b) = (channel(&l[0])?, channel(&l[1])?, channel(&l[2])?);
    Ok((0xff << 24) | (r << 16) | (g << 8) | b)
}

/// `BlockPos.CODEC` (three ints) packed as `BlockPos.asLong` does.
fn block_pos(t: &Tag) -> R<i64> {
    let l = elements(t)?;
    if l.len() != 3 {
        return err(format!("Input is not a list of 3 ints: {}", l.len()));
    }
    let (x, y, z) = (int(&l[0])? as i64, int(&l[1])? as i64, int(&l[2])? as i64);
    Ok(((x & 0x3ff_ffff) << 38) | ((z & 0x3ff_ffff) << 12) | (y & 0xfff))
}

/// A text component (`ComponentSerialization.CODEC`), checked for its shape only: a string,
/// a non-empty list of text components, or a compound.
fn text_shape(t: &Tag, depth: u32) -> R<()> {
    if depth > MAX_DEPTH {
        return err("text nested too deeply");
    }
    match t {
        Tag::String(_) | Tag::Compound(_) => Ok(()),
        Tag::List(_) | Tag::ByteArray(_) | Tag::IntArray(_) | Tag::LongArray(_) => {
            let l = elements(t)?;
            if l.is_empty() {
                return err("List must have contents");
            }
            l.iter().try_for_each(|e| text_shape(e, depth + 1))
        }
        _ => err("Not a string, a list or a map"),
    }
}

/// A text component, sent as network NBT.
fn text(t: &Tag, o: &mut Vec<u8>) -> R<()> {
    text_shape(t, 0)?;
    write_nbt(o, t)
}

/// A built-in registry (its entries named by ruthenium-data).
#[derive(Clone, Copy, Debug)]
enum B {
    Item,
    Sound,
    MobEffect,
    Potion,
    Attribute,
    EntityType,
    Block,
    BlockEntityType,
    VillagerType,
    ConsumeEffectType,
    DataComponentType,
}

impl B {
    fn name(self) -> &'static str {
        match self {
            B::Item => "minecraft:item",
            B::Sound => "minecraft:sound_event",
            B::MobEffect => "minecraft:mob_effect",
            B::Potion => "minecraft:potion",
            B::Attribute => "minecraft:attribute",
            B::EntityType => "minecraft:entity_type",
            B::Block => "minecraft:block",
            B::BlockEntityType => "minecraft:block_entity_type",
            B::VillagerType => "minecraft:villager_type",
            B::ConsumeEffectType => "minecraft:consume_effect_type",
            B::DataComponentType => "minecraft:data_component_type",
        }
    }

    fn id(self, key: &str) -> Option<i32> {
        let id = match self {
            B::Item => builtin::Item::from_name(key)?.id(),
            B::Sound => builtin::SoundEvent::from_name(key)?.id(),
            B::MobEffect => builtin::MobEffect::from_name(key)?.id(),
            B::Potion => builtin::Potion::from_name(key)?.id(),
            B::Attribute => builtin::Attribute::from_name(key)?.id(),
            B::EntityType => builtin::EntityType::from_name(key)?.id(),
            B::Block => builtin::Block::from_name(key)?.id(),
            B::BlockEntityType => builtin::BlockEntityType::from_name(key)?.id(),
            B::VillagerType => builtin::VillagerType::from_name(key)?.id(),
            B::ConsumeEffectType => builtin::ConsumeEffectType::from_name(key)?.id(),
            B::DataComponentType => Kind::from_name(key)?.id(),
        };
        Some(id as i32)
    }
}

/// A registry values refer to.
#[derive(Clone, Copy, Debug)]
enum Reg {
    Builtin(B),
    /// One the server sends in configuration (`minecraft:enchantment`, ...).
    Synced(&'static str),
}

impl Reg {
    fn name(self) -> &'static str {
        match self {
            Reg::Builtin(b) => b.name(),
            Reg::Synced(n) => n,
        }
    }
}

const ENCHANTMENT: Reg = Reg::Synced("minecraft:enchantment");
const DAMAGE_TYPE: Reg = Reg::Synced("minecraft:damage_type");
const TRIM_MATERIAL: Reg = Reg::Synced("minecraft:trim_material");
const TRIM_PATTERN: Reg = Reg::Synced("minecraft:trim_pattern");
const BANNER_PATTERN: Reg = Reg::Synced("minecraft:banner_pattern");
const INSTRUMENT: Reg = Reg::Synced("minecraft:instrument");
const SOUND: Reg = Reg::Builtin(B::Sound);

/// What decoding needs as it goes: the registries (none in configuration) and how deeply
/// stacks nest.
#[derive(Clone, Copy)]
struct Cx<'a> {
    regs: Option<&'a dyn Registries>,
    depth: u32,
}

impl Cx<'_> {
    fn deeper(self) -> R<Self> {
        if self.depth >= MAX_DEPTH {
            return err("item data nested too deeply");
        }
        Ok(Cx {
            regs: self.regs,
            depth: self.depth + 1,
        })
    }

    /// `Registry.byNameCodec` / `holderByNameCodec` of a built-in registry: works without
    /// registry context.
    fn by_name(self, b: B, t: &Tag) -> R<i32> {
        let key = ident(t)?;
        b.id(&key)
            .ok_or_else(|| CodecError(format!("Unknown registry key in {}: {key}", b.name())))
    }

    /// The id of `key` in `reg`, looked up as the registry ops' getter does.
    fn lookup(self, reg: Reg, key: &str) -> R<i32> {
        let id = match reg {
            Reg::Builtin(b) => b.id(key),
            Reg::Synced(name) => self.regs.and_then(|r| r.id(name, key)),
        };
        id.ok_or_else(|| {
            CodecError(format!(
                "Failed to get element {key} from registry {}",
                reg.name()
            ))
        })
    }

    /// `RegistryFixedCodec` (`RegistryCodecs.holder(registry)`): a key, only with registries.
    fn fixed(self, reg: Reg, t: &Tag) -> R<i32> {
        if self.regs.is_none() {
            return err(format!("Can't access registry {}", reg.name()));
        }
        let key = ident(t)?;
        self.lookup(reg, &key)
    }

    /// `RegistryFileCodec` (`RegistryCodecs.holder(registry, direct)`) written as
    /// `ByteBufCodecs.holder`: with registries a key (its id plus one) or else the value
    /// inline (0 and `inline`); without them inline only.
    fn file(
        self,
        reg: Reg,
        t: &Tag,
        o: &mut Vec<u8>,
        inline: impl FnOnce(&Compound, &mut Vec<u8>) -> R<()>,
    ) -> R<()> {
        if self.regs.is_some()
            && let Ok(key) = ident(t)
        {
            wire::write_varint(o, self.lookup(reg, &key)? + 1);
            return Ok(());
        }
        let c = map(t)?;
        wire::write_varint(o, 0);
        inline(c, o)
    }

    /// `HolderSetCodec` written as `ByteBufCodecs.holderSet`: `#tag` (0 and the tag; it must
    /// exist), or one key or a list of them (their count plus one, then the ids).
    fn holder_set(self, reg: Reg, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        if let Tag::String(s) = t
            && let Some(tag) = s.strip_prefix('#')
            && valid_identifier(tag)
        {
            let Some(regs) = self.regs else {
                return err("Registries are not available in this context");
            };
            let tag = full_identifier(tag);
            if !regs.has_tag(reg.name(), &tag) {
                return err(format!("Missing tag: '{tag}' in '{}'", reg.name()));
            }
            wire::write_varint(o, 0);
            wire::write_string(o, &tag);
            return Ok(());
        }
        // `compactListCodec`: a list, else one element.
        let ids = match elements(t) {
            Ok(l) => l
                .iter()
                .map(|e| self.fixed(reg, e))
                .collect::<R<Vec<_>>>()?,
            Err(_) => vec![self.fixed(reg, t)?],
        };
        wire::write_varint(o, ids.len() as i32 + 1);
        for id in ids {
            wire::write_varint(o, id);
        }
        Ok(())
    }

    /// `SoundEvent.CODEC` as `SoundEvent.STREAM_CODEC`: a key, or `{sound_id, range}` inline
    /// (the range read leniently).
    fn sound(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        self.file(SOUND, t, o, |c, o| {
            wire::write_string(o, &ident(field(c, "sound_id")?)?);
            let range = c.get("range").and_then(|t| float(t).ok());
            write_opt(o, range, |r, o| wire::write_f32(o, r));
            Ok(())
        })
    }

    /// A sound field with a default entry.
    fn sound_or(self, c: &Compound, name: &str, default: &str, o: &mut Vec<u8>) -> R<()> {
        match c.get(name) {
            Some(t) => self.sound(t, o),
            None => {
                wire::write_varint(o, self.lookup(SOUND, default)? + 1);
                Ok(())
            }
        }
    }

    fn opt_sound(self, c: &Compound, name: &str, o: &mut Vec<u8>) -> R<()> {
        match c.get(name) {
            Some(t) => {
                wire::write_bool(o, true);
                self.sound(t, o)
            }
            None => {
                wire::write_bool(o, false);
                Ok(())
            }
        }
    }

    /// `Item.CODEC`: an item's key, not air.
    fn item(self, t: &Tag) -> R<i32> {
        let id = self.by_name(B::Item, t)?;
        if id == 0 {
            return err("Item must not be minecraft:air");
        }
        Ok(id)
    }

    /// `ItemStackTemplate.CODEC` as its stream codec: `{id, count, components}` or the id
    /// alone; the item, the count, the patch.
    fn template(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        let cx = self.deeper()?;
        match t {
            Tag::Compound(c) => {
                wire::write_varint(o, cx.item(field(c, "id")?)?);
                wire::write_varint(o, or(c, "count", 1, |t| int_in(t, 1, 99))?);
                match c.get("components") {
                    Some(p) => cx.patch(map(p)?, o),
                    None => {
                        o.extend_from_slice(&[0, 0]);
                        Ok(())
                    }
                }
            }
            _ => {
                wire::write_varint(o, cx.item(t)?);
                o.extend_from_slice(&[1, 0, 0]);
                Ok(())
            }
        }
    }

    /// `DataComponentPatch.CODEC` as its stream codec: how many added and removed, each added
    /// type and value, each removed type.
    fn patch(self, c: &Compound, o: &mut Vec<u8>) -> R<()> {
        let mut added: Vec<(Kind, Vec<u8>)> = Vec::new();
        let mut removed: Vec<Kind> = Vec::new();
        let entries: Vec<(&str, &Tag)> = c.iter().collect();
        for i in java_map_order(&entries) {
            let (key, value) = entries[i];
            // `DataComponentPatch.PatchKey.CODEC`.
            let (remove, name) = match key.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, key),
            };
            if !valid_identifier(name) {
                return err("No component with type: 'null'");
            }
            let name = full_identifier(name);
            let Some(kind) = Kind::from_name(&name) else {
                return err(format!("No component with type: '{name}'"));
            };
            if is_transient(kind) {
                return err(format!("'{name}' is not a persistent component"));
            }
            // A type both set and removed (`x` and `!x` are different keys): the patch
            // keeps whichever the compound's map gives last.
            added.retain(|(k, _)| *k != kind);
            removed.retain(|k| *k != kind);
            if remove {
                // `Removed.CODEC`: a unit, any map.
                map(value)?;
                removed.push(kind);
            } else {
                let mut v = Vec::new();
                self.value(kind, value, &mut v)?;
                added.push((kind, v));
            }
        }
        wire::write_varint(o, added.len() as i32);
        wire::write_varint(o, removed.len() as i32);
        for (kind, v) in added {
            wire::write_varint(o, kind.id() as i32);
            o.extend_from_slice(&v);
        }
        for kind in removed {
            wire::write_varint(o, kind.id() as i32);
        }
        Ok(())
    }

    /// `MobEffectInstance.CODEC`: the effect, then its details.
    fn mob_effect(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        let c = map(t)?;
        wire::write_varint(o, self.by_name(B::MobEffect, field(c, "id")?)?);
        effect_details(c, o, 0)
    }

    /// `ConsumeEffect.CODEC`: dispatched by `type`; the type's id, then its fields.
    fn consume_effect(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        let c = map(t)?;
        let ty = field(c, "type")?;
        let id = self.by_name(B::ConsumeEffectType, ty)?;
        wire::write_varint(o, id);
        match builtin::ConsumeEffectType::NAMES[id as usize] {
            "minecraft:apply_effects" => {
                let effects = elements(field(c, "effects")?)?;
                write_list(o, &effects, |e, o| self.mob_effect(e, o))?;
                wire::write_f32(o, or(c, "probability", 1.0, |t| float_in(t, 0.0, 1.0))?);
            }
            "minecraft:remove_effects" => {
                self.holder_set(Reg::Builtin(B::MobEffect), field(c, "effects")?, o)?
            }
            "minecraft:clear_all_effects" => {}
            "minecraft:teleport_randomly" => {
                wire::write_f32(o, or(c, "diameter", 16.0, positive_f)?);
                wire::write_bool(o, or(c, "directional_particles", true, boolean)?);
            }
            "minecraft:play_sound" => self.sound(field(c, "sound")?, o)?,
            other => return err(format!("Unknown consume effect type {other}")),
        }
        Ok(())
    }

    /// `BlockPredicate.CODEC` as its stream codec.
    fn block_predicate(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        let c = map(t)?;
        match c.get("blocks") {
            Some(b) => {
                wire::write_bool(o, true);
                self.holder_set(Reg::Builtin(B::Block), b, o)?;
            }
            None => wire::write_bool(o, false),
        }
        // `StatePropertiesPredicate`: a name to an exact value or a range.
        match c.get("state") {
            Some(s) => {
                let s = map(s)?;
                wire::write_bool(o, true);
                wire::write_varint(o, s.len() as i32);
                for (name, v) in s.iter() {
                    wire::write_string(o, name);
                    match v {
                        Tag::String(exact) => {
                            wire::write_bool(o, true);
                            wire::write_string(o, exact);
                        }
                        _ => {
                            let r = map(v)?;
                            wire::write_bool(o, false);
                            write_opt(o, opt(r, "min", string)?, |s, o| wire::write_string(o, s));
                            write_opt(o, opt(r, "max", string)?, |s, o| wire::write_string(o, s));
                        }
                    }
                }
            }
            None => wire::write_bool(o, false),
        }
        // `NbtPredicate.CODEC` (an SNBT string or a compound; the string isn't read here).
        match c.get("nbt") {
            Some(Tag::Compound(n)) => {
                wire::write_bool(o, true);
                write_nbt(o, &Tag::Compound(n.clone()))?;
            }
            Some(_) => return err("an NBT predicate given as SNBT is not read here"),
            None => wire::write_bool(o, false),
        }
        self.component_matchers(c, o)
    }

    /// `DataComponentMatchers.CODEC`: the exact components (each by its type's codec,
    /// written as a typed component) and the partial predicates (a predicate type or "any
    /// value" of a component type, written with the predicate as NBT).
    fn component_matchers(self, c: &Compound, o: &mut Vec<u8>) -> R<()> {
        let cx = self.deeper()?;
        match c.get("components") {
            Some(exact) => {
                let exact = map(exact)?;
                wire::write_varint(o, exact.len() as i32);
                for (name, v) in exact.iter() {
                    let kind = component_type(name)?;
                    if is_transient(kind) {
                        return err(format!("Encountered transient component {name}"));
                    }
                    wire::write_varint(o, kind.id() as i32);
                    cx.value(kind, v, o)?;
                }
            }
            None => wire::write_varint(o, 0),
        }
        match c.get("predicates") {
            Some(p) => {
                let p = map(p)?;
                if p.len() > 64 {
                    return err("too many component predicates");
                }
                wire::write_varint(o, p.len() as i32);
                for (name, v) in p.iter() {
                    if !valid_identifier(name) {
                        return err(format!("Not a valid resource location: {name}"));
                    }
                    let full = full_identifier(name);
                    if let Some(id) = enums::DATA_COMPONENT_PREDICATE_TYPE
                        .iter()
                        .position(|n| *n == full)
                    {
                        wire::write_bool(o, true);
                        wire::write_varint(o, id as i32);
                        write_nbt(o, v)?;
                    } else {
                        let kind = component_type(name)?;
                        // "Any value": a unit, written as an empty compound.
                        map(v)?;
                        wire::write_bool(o, false);
                        wire::write_varint(o, kind.id() as i32);
                        write_nbt(o, &Tag::Compound(Compound::new()))?;
                    }
                }
            }
            None => wire::write_varint(o, 0),
        }
        Ok(())
    }

    /// `ResolvableProfile.CODEC` as its stream codec: a name alone, or a whole profile
    /// (`STORED_GAME_PROFILE`) or a partial one, then the skin patch.
    fn profile(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        let c = match t {
            Tag::Compound(c) => c,
            _ => {
                let name = player_name(t)?;
                // Partial: a name, no id, no properties; no skin patch.
                wire::write_bool(o, false);
                write_opt(o, Some(name), |n, o| wire::write_string(o, n));
                wire::write_bool(o, false);
                wire::write_varint(o, 0);
                o.extend_from_slice(&[0, 0, 0, 0]);
                return Ok(());
            }
        };
        let full = (|| -> R<(u128, &str)> {
            Ok((uuid(field(c, "id")?)?, player_name(field(c, "name")?)?))
        })();
        let properties = c.get("properties").map(properties).transpose();
        match (full, properties) {
            (Ok((id, name)), Ok(props)) => {
                wire::write_bool(o, true);
                wire::write_uuid(o, id);
                wire::write_string(o, name);
                write_properties(o, &props.unwrap_or_default());
            }
            (_, props) => {
                let name = opt(c, "name", player_name)?;
                let id = opt(c, "id", uuid)?;
                let props = props?;
                wire::write_bool(o, false);
                write_opt(o, name, |n, o| wire::write_string(o, n));
                write_opt(o, id, |u, o| wire::write_uuid(o, u));
                write_properties(o, &props.unwrap_or_default());
            }
        }
        // `PlayerSkin.Patch.MAP_CODEC`.
        for name in ["texture", "cape", "elytra"] {
            write_opt(o, opt(c, name, ident)?, |s, o| wire::write_string(o, &s));
        }
        let model = opt(c, "model", |t| enum_id(&MODEL, t))?;
        write_opt(o, model, |m, o| wire::write_bool(o, m == 1));
        Ok(())
    }

    /// `TypedEntityData.codec(type)`: a compound whose `id` is the type; the type's id,
    /// then the compound without it.
    fn typed_entity_data(self, b: B, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        let Tag::Compound(c) = t else {
            return err("typed entity data that isn't a compound is not read here");
        };
        let mut c = c.clone();
        let Some(ty) = c.remove("id") else {
            return err("Expected 'id' field");
        };
        wire::write_varint(o, self.by_name(b, &ty)?);
        write_nbt(o, &Tag::Compound(c))
    }

    /// `TrimMaterial.CODEC` as its stream codec: a key, or `{palette_id, description}`.
    fn trim_material(self, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        self.file(TRIM_MATERIAL, t, o, |c, o| {
            wire::write_string(o, &ident(field(c, "palette_id")?)?);
            text(field(c, "description")?, o)
        })
    }

    /// The value of a component of type `k`: decoded by its persistent codec, written by its
    /// stream codec. The types that hold stacks are read apart from the rest, so that a
    /// deep nesting doesn't stack the big frame of the others.
    fn value(self, k: Kind, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        match k {
            Kind::UseRemainder
            | Kind::SulfurCubeContent
            | Kind::ChargedProjectiles
            | Kind::BundleContents
            | Kind::Container
            | Kind::PotDecorations
            | Kind::CanPlaceOn
            | Kind::CanBreak => self.nested_value(k, t, o),
            _ => self.flat_value(k, t, o),
        }
    }

    /// The values that hold stacks or components.
    fn nested_value(self, k: Kind, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        use Kind as K;
        use wire::{write_bool as wb, write_varint as wv};
        match k {
            K::CanPlaceOn | K::CanBreak => {
                // `compactListCodec(BlockPredicate, nonEmptyList)`: a list first.
                let cx = self.deeper()?;
                match elements(t) {
                    Ok(l) => {
                        if l.is_empty() {
                            return err("List must have contents");
                        }
                        write_list(o, &l, |p, o| cx.block_predicate(p, o))?;
                    }
                    Err(_) => {
                        wv(o, 1);
                        cx.block_predicate(t, o)?;
                    }
                }
            }
            K::UseRemainder | K::SulfurCubeContent => self.template(t, o)?,
            K::ChargedProjectiles => {
                let l = limited(t, 1024)?;
                write_list(o, &l, |e, o| self.template(e, o))?;
            }
            K::BundleContents => {
                let l = elements(t)?;
                write_list(o, &l, |e, o| self.template(e, o))?;
            }
            K::Container => {
                // `ItemContainerContents.fromSlots`: as many slots as the highest index says,
                // a later slot of an index replacing an earlier one.
                let l = limited(t, 256)?;
                let mut slots: Vec<Option<Vec<u8>>> = Vec::new();
                for s in l.iter() {
                    let s = map(s)?;
                    let index = int_in(field(s, "slot")?, 0, 255)? as usize;
                    let mut item = Vec::new();
                    self.template(field(s, "item")?, &mut item)?;
                    if slots.len() <= index {
                        slots.resize(index + 1, None);
                    }
                    slots[index] = Some(item);
                }
                wv(o, slots.len() as i32);
                for s in slots {
                    write_opt(o, s, |b, o| o.extend_from_slice(&b));
                }
            }
            K::PotDecorations => {
                let c = map(t)?;
                for side in ["back", "left", "right", "front"] {
                    match c.get(side) {
                        Some(item) => {
                            wb(o, true);
                            self.template(item, o)?;
                        }
                        None => wb(o, false),
                    }
                }
            }
            _ => return err(format!("{} holds no stack", k.name())),
        }
        Ok(())
    }

    /// The values that hold no stack.
    #[inline(never)]
    fn flat_value(self, k: Kind, t: &Tag, o: &mut Vec<u8>) -> R<()> {
        use Kind as K;
        use wire::{write_bool as wb, write_f32 as wf, write_i32 as wi, write_varint as wv};
        match k {
            // No stream codec: the persistent codec's NBT.
            K::CustomData => match t {
                Tag::Compound(_) => write_nbt(o, t)?,
                _ => return err("custom data that isn't a compound is not read here"),
            },
            K::IntangibleProjectile => {
                map(t)?;
                write_nbt(o, &Tag::Compound(Compound::new()))?;
            }
            K::Lock => {
                // `ItemPredicate.CODEC`: its items and component conditions are checked
                // (written aside), the count bounds aren't; the NBT goes on as it is.
                let c = map(t)?;
                let mut aside = Vec::new();
                if let Some(items) = c.get("items") {
                    self.holder_set(Reg::Builtin(B::Item), items, &mut aside)?;
                }
                self.component_matchers(c, &mut aside)?;
                write_nbt(o, t)?;
            }
            K::MapDecorations | K::DebugStickState => {
                map(t)?;
                write_nbt(o, t)?;
            }
            K::Recipes => {
                let keys = elements(t)?
                    .iter()
                    .map(|k| ident(k).map(Tag::String))
                    .collect::<R<Vec<_>>>()?;
                write_nbt(o, &Tag::List(keys))?;
            }
            K::ContainerLoot => {
                // `SeededContainerLoot.CODEC` written again: the seed left out at 0.
                let c = map(t)?;
                let mut out = Compound::new();
                out.put("loot_table", Tag::String(ident(field(c, "loot_table")?)?));
                let seed = or(c, "seed", 0, |t| Ok(num(t)?.long()))?;
                if seed != 0 {
                    out.put("seed", Tag::Long(seed));
                }
                write_nbt(o, &Tag::Compound(out))?;
            }
            K::CreativeSlotLock | K::AdditionalTradeCost | K::MapPostProcessing => {
                return err(format!("'{}' is not a persistent component", k.name()));
            }
            K::UseRemainder
            | K::SulfurCubeContent
            | K::ChargedProjectiles
            | K::BundleContents
            | K::Container
            | K::PotDecorations
            | K::CanPlaceOn
            | K::CanBreak => return self.nested_value(k, t, o),
            K::MaxStackSize => wv(o, int_in(t, 1, 99)?),
            K::MaxDamage => wv(o, positive(t)?),
            K::Damage | K::RepairCost => wv(o, non_neg(t)?),
            K::Unbreakable | K::Glider | K::Waxed => {
                map(t)?;
            }
            K::UseEffects => {
                let c = map(t)?;
                wb(o, or(c, "can_sprint", false, boolean)?);
                wb(o, or(c, "interact_vibrations", true, boolean)?);
                wf(
                    o,
                    or(c, "speed_multiplier", 0.2, |t| float_in(t, 0.0, 1.0))?,
                );
            }
            K::CustomName | K::ItemName => text(t, o)?,
            K::MinimumAttackCharge => wf(o, float_in(t, 0.0, 1.0)?),
            K::DamageType => wv(o, self.fixed(DAMAGE_TYPE, t)?),
            K::ItemModel | K::TooltipStyle | K::NoteBlockSound => wire::write_string(o, &ident(t)?),
            K::Lore => {
                let lines = limited(t, 256)?;
                write_list(o, &lines, text)?;
            }
            K::Rarity => wv(o, enum_id(&enums::RARITY, t)?),
            K::Enchantments | K::StoredEnchantments => {
                let c = map(t)?;
                wv(o, c.len() as i32);
                for (key, level) in c.iter() {
                    wv(o, self.fixed(ENCHANTMENT, &Tag::String(key.to_owned()))?);
                    wv(o, int_in(level, 1, 255)?);
                }
            }
            K::AttributeModifiers => {
                let entries = elements(t)?;
                write_list(o, &entries, |e, o| {
                    let c = map(e)?;
                    wv(o, self.by_name(B::Attribute, field(c, "type")?)?);
                    wire::write_string(o, &ident(field(c, "id")?)?);
                    wire::write_f64(o, num(field(c, "amount")?)?.double());
                    wv(
                        o,
                        enum_id(&enums::ATTRIBUTE_OPERATION, field(c, "operation")?)?,
                    );
                    wv(
                        o,
                        or(c, "slot", 0, |t| enum_id(&enums::EQUIPMENT_SLOT_GROUP, t))?,
                    );
                    match c.get("display") {
                        None => wv(o, 0),
                        Some(d) => {
                            let d = map(d)?;
                            let ty = enum_id(&DISPLAY, field(d, "type")?)?;
                            wv(o, ty);
                            if ty == 2 {
                                text(field(d, "value")?, o)?;
                            }
                        }
                    }
                    Ok(())
                })?;
            }
            K::CustomModelData => {
                let c = map(t)?;
                let list = |name: &str| -> R<Cow<'_, [Tag]>> {
                    Ok(match c.get(name) {
                        Some(l) => elements(l)?,
                        None => Cow::Owned(Vec::new()),
                    })
                };
                write_list(o, &list("floats")?, |v, o| {
                    wf(o, float(v)?);
                    Ok(())
                })?;
                write_list(o, &list("flags")?, |v, o| {
                    wb(o, boolean(v)?);
                    Ok(())
                })?;
                write_list(o, &list("strings")?, |v, o| {
                    wire::write_string(o, string(v)?);
                    Ok(())
                })?;
                write_list(o, &list("colors")?, |v, o| {
                    wi(o, rgb(v)?);
                    Ok(())
                })?;
            }
            K::TooltipDisplay => {
                let c = map(t)?;
                wb(o, or(c, "hide_tooltip", false, boolean)?);
                // A linked set: a repeated type keeps its first place.
                let mut ids: Vec<i32> = Vec::new();
                if let Some(l) = c.get("hidden_components") {
                    for e in elements(l)?.iter() {
                        let id = self.by_name(B::DataComponentType, e)?;
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
                write_list(o, &ids, |id, o| {
                    wv(o, *id);
                    Ok(())
                })?;
            }
            K::EnchantmentGlintOverride => wb(o, boolean(t)?),
            K::Food => {
                let c = map(t)?;
                wv(o, non_neg(field(c, "nutrition")?)?);
                wf(o, float(field(c, "saturation")?)?);
                wb(o, or(c, "can_always_eat", false, boolean)?);
            }
            K::Consumable => {
                let c = map(t)?;
                wf(o, or(c, "consume_seconds", 1.6, non_neg_f)?);
                wv(
                    o,
                    or(c, "animation", 1, |t| {
                        enum_id(&enums::ITEM_USE_ANIMATION, t)
                    })?,
                );
                self.sound_or(c, "sound", "minecraft:entity.generic.eat", o)?;
                wb(o, or(c, "has_consume_particles", true, boolean)?);
                let effects = match c.get("on_consume_effects") {
                    Some(l) => elements(l)?,
                    None => Cow::Owned(Vec::new()),
                };
                write_list(o, &effects, |e, o| self.consume_effect(e, o))?;
            }
            K::UseCooldown => {
                let c = map(t)?;
                wf(o, positive_f(field(c, "seconds")?)?);
                write_opt(o, opt(c, "cooldown_group", ident)?, |s, o| {
                    wire::write_string(o, &s)
                });
            }
            K::DamageResistant => self.holder_set(DAMAGE_TYPE, field(map(t)?, "types")?, o)?,
            K::Tool => {
                let c = map(t)?;
                let rules = elements(field(c, "rules")?)?;
                write_list(o, &rules, |r, o| {
                    let r = map(r)?;
                    self.holder_set(Reg::Builtin(B::Block), field(r, "blocks")?, o)?;
                    write_opt(o, opt(r, "speed", positive_f)?, |v, o| wf(o, v));
                    write_opt(o, opt(r, "correct_for_drops", boolean)?, |v, o| wb(o, v));
                    Ok(())
                })?;
                wf(o, or(c, "default_mining_speed", 1.0, float)?);
                wv(o, or(c, "damage_per_block", 1, non_neg)?);
                wb(o, or(c, "can_destroy_blocks_in_creative", true, boolean)?);
            }
            K::Weapon => {
                let c = map(t)?;
                wv(o, or(c, "item_damage_per_attack", 1, non_neg)?);
                wf(o, or(c, "disable_blocking_for_seconds", 0.0, non_neg_f)?);
            }
            K::AttackRange => {
                let c = map(t)?;
                for (name, default, hi) in [
                    ("min_reach", 0.0, 64.0),
                    ("max_reach", 3.0, 64.0),
                    ("min_creative_reach", 0.0, 64.0),
                    ("max_creative_reach", 5.0, 64.0),
                    ("hitbox_margin", 0.3, 1.0),
                    ("mob_factor", 1.0, 2.0),
                ] {
                    wf(o, or(c, name, default, |t| float_in(t, 0.0, hi))?);
                }
            }
            K::Enchantable => wv(o, positive(field(map(t)?, "value")?)?),
            K::Equippable => {
                let c = map(t)?;
                wv(o, enum_id(&enums::EQUIPMENT_SLOT, field(c, "slot")?)?);
                self.sound_or(c, "equip_sound", "minecraft:item.armor.equip_generic", o)?;
                write_opt(o, opt(c, "asset_id", ident)?, |s, o| {
                    wire::write_string(o, &s)
                });
                write_opt(o, opt(c, "camera_overlay", ident)?, |s, o| {
                    wire::write_string(o, &s)
                });
                match c.get("allowed_entities") {
                    Some(e) => {
                        wb(o, true);
                        self.holder_set(Reg::Builtin(B::EntityType), e, o)?;
                    }
                    None => wb(o, false),
                }
                for (name, default) in [
                    ("dispensable", true),
                    ("swappable", true),
                    ("damage_on_hurt", true),
                    ("equip_on_interact", false),
                    ("can_be_sheared", false),
                ] {
                    wb(o, or(c, name, default, boolean)?);
                }
                self.sound_or(c, "shearing_sound", "minecraft:item.shears.snip", o)?;
            }
            K::Repairable => self.holder_set(Reg::Builtin(B::Item), field(map(t)?, "items")?, o)?,
            K::DeathProtection => {
                let c = map(t)?;
                let effects = match c.get("death_effects") {
                    Some(l) => elements(l)?,
                    None => Cow::Owned(Vec::new()),
                };
                write_list(o, &effects, |e, o| self.consume_effect(e, o))?;
            }
            K::BlocksAttacks => {
                let c = map(t)?;
                wf(o, or(c, "block_delay_seconds", 0.0, non_neg_f)?);
                wf(o, or(c, "disable_cooldown_scale", 1.0, non_neg_f)?);
                match c.get("damage_reductions") {
                    Some(l) => {
                        let l = elements(l)?;
                        write_list(o, &l, |d, o| {
                            let d = map(d)?;
                            wf(o, or(d, "horizontal_blocking_angle", 90.0, positive_f)?);
                            match d.get("type") {
                                Some(ty) => {
                                    wb(o, true);
                                    self.holder_set(DAMAGE_TYPE, ty, o)?;
                                }
                                None => wb(o, false),
                            }
                            wf(o, float(field(d, "base")?)?);
                            wf(o, float(field(d, "factor")?)?);
                            Ok(())
                        })?;
                    }
                    None => {
                        // One reduction: 90 degrees, any type, none taken off, all of it.
                        wv(o, 1);
                        wf(o, 90.0);
                        wb(o, false);
                        wf(o, 0.0);
                        wf(o, 1.0);
                    }
                }
                match c.get("item_damage") {
                    Some(d) => {
                        let d = map(d)?;
                        wf(o, non_neg_f(field(d, "threshold")?)?);
                        wf(o, float(field(d, "base")?)?);
                        wf(o, float(field(d, "factor")?)?);
                    }
                    None => {
                        wf(o, 1.0);
                        wf(o, 0.0);
                        wf(o, 1.0);
                    }
                }
                match c.get("bypassed_by") {
                    Some(b) => {
                        wb(o, true);
                        self.holder_set(DAMAGE_TYPE, b, o)?;
                    }
                    None => wb(o, false),
                }
                self.opt_sound(c, "block_sound", o)?;
                self.opt_sound(c, "disabled_sound", o)?;
            }
            K::PiercingWeapon => {
                let c = map(t)?;
                wb(o, or(c, "deals_knockback", true, boolean)?);
                wb(o, or(c, "dismounts", false, boolean)?);
                self.opt_sound(c, "sound", o)?;
                self.opt_sound(c, "hit_sound", o)?;
            }
            K::KineticWeapon => {
                let c = map(t)?;
                wv(o, or(c, "contact_cooldown_ticks", 10, non_neg)?);
                wv(o, or(c, "delay_ticks", 0, non_neg)?);
                for name in [
                    "dismount_conditions",
                    "knockback_conditions",
                    "damage_conditions",
                ] {
                    match c.get(name) {
                        Some(k) => {
                            let k = map(k)?;
                            wb(o, true);
                            wv(o, non_neg(field(k, "max_duration_ticks")?)?);
                            wf(o, or(k, "min_speed", 0.0, float)?);
                            wf(o, or(k, "min_relative_speed", 0.0, float)?);
                        }
                        None => wb(o, false),
                    }
                }
                wf(o, or(c, "forward_movement", 0.0, float)?);
                wf(o, or(c, "damage_multiplier", 1.0, float)?);
                self.opt_sound(c, "sound", o)?;
                self.opt_sound(c, "hit_sound", o)?;
            }
            K::AttackAnimation | K::InteractAnimation => {
                let c = map(t)?;
                wv(
                    o,
                    or(c, "type", 1, |t| enum_id(&enums::SWING_ANIMATION_TYPE, t))?,
                );
                wv(o, or(c, "duration", 6, non_neg)?);
            }
            K::BlockTransformer => wv(
                o,
                self.fixed(Reg::Synced("minecraft:block_transformer"), t)?,
            ),
            K::VillagerFood => wv(o, positive(field(map(t)?, "nutrition")?)?),
            K::Dye
            | K::BaseColor
            | K::WolfCollar
            | K::TropicalFishBaseColor
            | K::TropicalFishPatternColor
            | K::CatCollar
            | K::SheepColor
            | K::ShulkerColor
            | K::CushionColor => wv(o, enum_id(&enums::DYE_COLOR, t)?),
            K::DyedColor => wi(o, rgb(t)?),
            K::MapId => wv(o, int(t)?),
            K::PotionContents => {
                // `withAlternative(FULL_CODEC, Potion.CODEC)`.
                let (potion, color, effects, name) = match t {
                    Tag::Compound(c) => (
                        opt(c, "potion", |t| self.by_name(B::Potion, t))?,
                        opt(c, "custom_color", int)?,
                        match c.get("custom_effects") {
                            Some(l) => elements(l)?,
                            None => Cow::Owned(Vec::new()),
                        },
                        opt(c, "custom_name", string)?,
                    ),
                    _ => (
                        Some(self.by_name(B::Potion, t)?),
                        None,
                        Cow::Owned(Vec::new()),
                        None,
                    ),
                };
                write_opt(o, potion, |p, o| wv(o, p));
                write_opt(o, color, |c, o| wi(o, c));
                // Vanilla's decoder keeps a potion's custom effects without their hidden
                // effects (checked, then dropped: seen with the 26.3 classes, where a
                // consume effect's list keeps them).
                write_list(o, &effects, |e, o| {
                    let mut full = Vec::new();
                    self.mob_effect(e, &mut full)?;
                    self.mob_effect(&without_hidden(e), o)
                })?;
                write_opt(o, name, |n, o| wire::write_string(o, n));
            }
            K::PotionDurationScale => wf(o, non_neg_f(t)?),
            K::SuspiciousStewEffects => {
                let l = elements(t)?;
                write_list(o, &l, |e, o| {
                    let c = map(e)?;
                    wv(o, self.by_name(B::MobEffect, field(c, "id")?)?);
                    // `lenientOptionalFieldOf("duration", 160)`.
                    wv(
                        o,
                        c.get("duration").and_then(|t| int(t).ok()).unwrap_or(160),
                    );
                    Ok(())
                })?;
            }
            K::WritableBookContent => {
                let c = map(t)?;
                let pages = match c.get("pages") {
                    Some(l) => limited(l, 100)?,
                    None => Cow::Owned(Vec::new()),
                };
                write_list(o, &pages, |p, o| {
                    filterable(p, o, |v, o| {
                        wire::write_string(o, string_in(v, 0, 1024)?);
                        Ok(())
                    })
                })?;
            }
            K::WrittenBookContent => {
                let c = map(t)?;
                filterable(field(c, "title")?, o, |v, o| {
                    wire::write_string(o, string_in(v, 0, 32)?);
                    Ok(())
                })?;
                wire::write_string(o, string(field(c, "author")?)?);
                wv(o, or(c, "generation", 0, |t| int_in(t, 0, 3))?);
                let pages = match c.get("pages") {
                    Some(l) => elements(l)?,
                    None => Cow::Owned(Vec::new()),
                };
                write_list(o, &pages, |p, o| filterable(p, o, text))?;
                wb(o, or(c, "resolved", false, boolean)?);
            }
            K::Trim => {
                let c = map(t)?;
                self.trim_material(field(c, "material")?, o)?;
                self.file(TRIM_PATTERN, field(c, "pattern")?, o, |p, o| {
                    wire::write_string(o, &ident(field(p, "asset_id")?)?);
                    text(field(p, "description")?, o)?;
                    wb(o, or(p, "decal", false, boolean)?);
                    Ok(())
                })?;
            }
            K::ProvidesTrimMaterial => self.trim_material(t, o)?,
            K::EntityData => self.typed_entity_data(B::EntityType, t, o)?,
            K::BlockEntityData => self.typed_entity_data(B::BlockEntityType, t, o)?,
            K::BucketEntityData => match t {
                Tag::Compound(_) => write_nbt(o, t)?,
                _ => return err("bucket entity data that isn't a compound is not read here"),
            },
            K::Instrument => self.file(INSTRUMENT, t, o, |c, o| {
                self.sound(field(c, "sound_event")?, o)?;
                wf(o, non_neg_f(field(c, "use_duration")?)?);
                wf(o, positive_f(field(c, "range")?)?);
                wv(o, or(c, "durability_damage", 0, non_neg)?);
                text(field(c, "description")?, o)
            })?,
            K::OminousBottleAmplifier => wv(o, int_in(t, 0, 4)?),
            // `JukeboxSong.CODEC` is a fixed one; the stream codec is a holder.
            K::JukeboxPlayable => wv(o, self.fixed(Reg::Synced("minecraft:jukebox_song"), t)? + 1),
            K::ProvidesBannerPatterns => self.holder_set(BANNER_PATTERN, t, o)?,
            K::LodestoneTracker => {
                let c = map(t)?;
                match c.get("target") {
                    Some(target) => {
                        let target = map(target)?;
                        let dimension = ident(field(target, "dimension")?)?;
                        let pos = block_pos(field(target, "pos")?)?;
                        wb(o, true);
                        wire::write_string(o, &dimension);
                        wire::write_i64(o, pos);
                    }
                    None => wb(o, false),
                }
                wb(o, or(c, "tracked", true, boolean)?);
            }
            K::FireworkExplosion => firework_explosion(t, o)?,
            K::Fireworks => {
                let c = map(t)?;
                wv(o, or(c, "flight_duration", 0, unsigned_byte)?);
                let explosions = match c.get("explosions") {
                    Some(l) => limited(l, 256)?,
                    None => Cow::Owned(Vec::new()),
                };
                write_list(o, &explosions, firework_explosion)?;
            }
            K::Profile => self.profile(t, o)?,
            K::BannerPatterns => {
                let l = elements(t)?;
                write_list(o, &l, |layer, o| {
                    let c = map(layer)?;
                    self.file(BANNER_PATTERN, field(c, "pattern")?, o, |p, o| {
                        wire::write_string(o, &ident(field(p, "asset_id")?)?);
                        wire::write_string(o, string(field(p, "translation_key")?)?);
                        Ok(())
                    })?;
                    wv(o, enum_id(&enums::DYE_COLOR, field(c, "color")?)?);
                    Ok(())
                })?;
            }
            K::BlockState => {
                let c = map(t)?;
                wv(o, c.len() as i32);
                for (name, v) in c.iter() {
                    wire::write_string(o, name);
                    wire::write_string(o, string(v)?);
                }
            }
            K::Bees => {
                let l = elements(t)?;
                write_list(o, &l, |b, o| {
                    let c = map(b)?;
                    self.typed_entity_data(B::EntityType, field(c, "entity_data")?, o)?;
                    wv(o, int(field(c, "ticks_in_hive")?)?);
                    wv(o, int(field(c, "min_ticks_in_hive")?)?);
                    Ok(())
                })?;
            }
            K::BreakSound => self.sound(t, o)?,
            K::Compostable => resolvable(field(map(t)?, "layers")?, false, o)?,
            K::CookingFuel => {
                let c = map(t)?;
                resolvable(field(c, "burn_time")?, false, o)?;
                resolvable(field(c, "speed_multiplier")?, true, o)?;
            }
            K::BrewingFuel => {
                let c = map(t)?;
                resolvable(field(c, "uses")?, false, o)?;
                resolvable(field(c, "speed_multiplier")?, true, o)?;
            }
            K::MobVisibility => {
                let c = map(t)?;
                self.holder_set(
                    Reg::Builtin(B::EntityType),
                    field(c, "targeting_entity_types")?,
                    o,
                )?;
                wf(o, float_in(field(c, "visibility")?, 0.0, 10.0)?);
            }
            K::VillagerVariant => wv(o, self.fixed(Reg::Builtin(B::VillagerType), t)?),
            K::WolfVariant => wv(o, self.fixed(Reg::Synced("minecraft:wolf_variant"), t)?),
            K::WolfSoundVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:wolf_sound_variant"), t)?,
            ),
            K::PigVariant => wv(o, self.fixed(Reg::Synced("minecraft:pig_variant"), t)?),
            K::PigSoundVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:pig_sound_variant"), t)?,
            ),
            K::CowVariant => wv(o, self.fixed(Reg::Synced("minecraft:cow_variant"), t)?),
            K::CowSoundVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:cow_sound_variant"), t)?,
            ),
            K::ChickenVariant => wv(o, self.fixed(Reg::Synced("minecraft:chicken_variant"), t)?),
            K::ChickenSoundVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:chicken_sound_variant"), t)?,
            ),
            K::ZombieNautilusVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:zombie_nautilus_variant"), t)?,
            ),
            K::FrogVariant => wv(o, self.fixed(Reg::Synced("minecraft:frog_variant"), t)?),
            K::CatVariant => wv(o, self.fixed(Reg::Synced("minecraft:cat_variant"), t)?),
            K::CatSoundVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:cat_sound_variant"), t)?,
            ),
            K::FoxVariant => wv(o, enum_id(&enums::FOX_VARIANT, t)?),
            K::SalmonSize => wv(o, enum_id(&enums::SALMON_SIZE, t)?),
            K::ParrotVariant => wv(o, enum_id(&enums::PARROT_VARIANT, t)?),
            K::TropicalFishPattern => wv(o, enum_id(&enums::TROPICAL_FISH_PATTERN, t)?),
            K::MooshroomVariant => wv(o, enum_id(&enums::MOOSHROOM_VARIANT, t)?),
            K::RabbitVariant => wv(o, enum_id(&enums::RABBIT_VARIANT, t)?),
            K::HorseVariant => wv(o, enum_id(&enums::HORSE_VARIANT, t)?),
            K::LlamaVariant => wv(o, enum_id(&enums::LLAMA_VARIANT, t)?),
            K::AxolotlVariant => wv(o, enum_id(&enums::AXOLOTL_VARIANT, t)?),
            K::PaintingVariant => wv(
                o,
                self.fixed(Reg::Synced("minecraft:painting_variant"), t)? + 1,
            ),
            K::ProvidesPotteryPattern => wv(
                o,
                self.fixed(Reg::Synced("minecraft:decorated_pot_pattern"), t)?,
            ),
            K::SignTextFront | K::SignTextBack => {
                let c = map(t)?;
                let four = |t: &Tag| -> R<Vec<Tag>> {
                    let l = elements(t)?;
                    if l.len() != 4 {
                        return err(format!("List must have exactly 4 elements: {}", l.len()));
                    }
                    l.iter().try_for_each(|m| text_shape(m, 0))?;
                    Ok(l.into_owned())
                };
                let messages = four(field(c, "messages")?)?;
                // `lenientOptionalFieldOf`: a bad list is as none.
                let filtered = c.get("filtered_messages").and_then(|t| four(t).ok());
                for m in &messages {
                    write_nbt(o, m)?;
                }
                match filtered {
                    Some(f) => {
                        wb(o, true);
                        for m in &f {
                            write_nbt(o, m)?;
                        }
                    }
                    None => wb(o, false),
                }
                wv(o, or(c, "color", 15, |t| enum_id(&enums::DYE_COLOR, t))?);
                wb(o, or(c, "has_glowing_text", false, boolean)?);
            }
        }
        Ok(())
    }
}

/// The order a `CompoundTag` read from the network iterates its entries in: a Java
/// `HashMap` (`Maps.newHashMap()`, grown as it was filled), so by bucket of the keys'
/// `String.hashCode`, then in the order they were put.
fn java_map_order(entries: &[(&str, &Tag)]) -> Vec<usize> {
    let mut capacity = 16usize;
    while entries.len() > capacity / 4 * 3 {
        capacity *= 2;
    }
    let bucket = |key: &str| {
        let h = key
            .encode_utf16()
            .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
        let spread = h ^ ((h as u32) >> 16) as i32;
        spread as u32 as usize & (capacity - 1)
    };
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| (bucket(entries[i].0), i));
    order
}

/// Types with a stream codec and no persistent one.
fn is_transient(k: Kind) -> bool {
    matches!(
        k,
        Kind::CreativeSlotLock | Kind::AdditionalTradeCost | Kind::MapPostProcessing
    )
}

/// `DataComponentType.CODEC` (a component type by name).
fn component_type(name: &str) -> R<Kind> {
    if !valid_identifier(name) {
        return err(format!("Not a valid resource location: {name}"));
    }
    let full = full_identifier(name);
    Kind::from_name(&full).ok_or_else(|| {
        CodecError(format!(
            "Unknown registry key in minecraft:data_component_type: {full}"
        ))
    })
}

/// An effect's compound without its hidden effect.
fn without_hidden(t: &Tag) -> Tag {
    match t {
        Tag::Compound(c) => {
            let mut c = c.clone();
            c.remove("hidden_effect");
            Tag::Compound(c)
        }
        other => other.clone(),
    }
}

/// `MobEffectInstance.Details.MAP_CODEC`: amplifier, duration, ambient, particles, icon (as
/// the particles unless given), then the hidden effect's details.
fn effect_details(c: &Compound, o: &mut Vec<u8>, depth: u32) -> R<()> {
    if depth > MAX_DEPTH {
        return err("effects nested too deeply");
    }
    let amplifier = or(c, "amplifier", 0, unsigned_byte)?;
    let duration = or(c, "duration", 0, int)?;
    let ambient = or(c, "ambient", false, boolean)?;
    let show_particles = or(c, "show_particles", true, boolean)?;
    let show_icon = or(c, "show_icon", show_particles, boolean)?;
    let hidden = opt(c, "hidden_effect", map)?;
    wire::write_varint(o, amplifier);
    wire::write_varint(o, duration);
    wire::write_bool(o, ambient);
    wire::write_bool(o, show_particles);
    wire::write_bool(o, show_icon);
    match hidden {
        Some(h) => {
            wire::write_bool(o, true);
            effect_details(h, o, depth + 1)
        }
        None => {
            wire::write_bool(o, false);
            Ok(())
        }
    }
}

/// `Filterable.codec` as its stream codec: `{raw, filtered}` or the value alone; the raw value,
/// then the filtered one if there is one.
fn filterable(t: &Tag, o: &mut Vec<u8>, f: impl Fn(&Tag, &mut Vec<u8>) -> R<()>) -> R<()> {
    if let Tag::Compound(c) = t
        && let Some(raw) = c.get("raw")
    {
        let mut full = Vec::new();
        let ok = (|| -> R<()> {
            f(raw, &mut full)?;
            match c.get("filtered") {
                Some(fl) => {
                    wire::write_bool(&mut full, true);
                    f(fl, &mut full)
                }
                None => {
                    wire::write_bool(&mut full, false);
                    Ok(())
                }
            }
        })();
        if ok.is_ok() {
            o.extend_from_slice(&full);
            return Ok(());
        }
    }
    f(t, o)?;
    wire::write_bool(o, false);
    Ok(())
}

/// `FireworkExplosion.CODEC` as its stream codec.
fn firework_explosion(t: &Tag, o: &mut Vec<u8>) -> R<()> {
    let c = map(t)?;
    wire::write_varint(o, enum_id(&enums::FIREWORK_SHAPE, field(c, "shape")?)?);
    for name in ["colors", "fade_colors"] {
        let colors = match c.get(name) {
            Some(l) => elements(l)?,
            None => Cow::Owned(Vec::new()),
        };
        write_list(o, &colors, |v, o| {
            wire::write_i32(o, int(v)?);
            Ok(())
        })?;
    }
    wire::write_bool(o, or(c, "has_trail", false, boolean)?);
    wire::write_bool(o, or(c, "has_twinkle", false, boolean)?);
    Ok(())
}

/// `ResolvableInt` / `ResolvableFloat` (`Codec.either`): a constant (true) or a context
/// provider's key (false).
fn resolvable(t: &Tag, float_value: bool, o: &mut Vec<u8>) -> R<()> {
    if let Ok(n) = num(t) {
        wire::write_bool(o, true);
        if float_value {
            wire::write_f32(o, n.float());
        } else {
            wire::write_i32(o, n.int());
        }
        return Ok(());
    }
    let key = ident(t)?;
    wire::write_bool(o, false);
    wire::write_string(o, &key);
    Ok(())
}

/// A profile's properties: `(name, value, signature)`.
type Properties = Vec<(String, String, Option<String>)>;

/// `ExtraCodecs.PROPERTY_MAP`: a map of a name to its values, or a list of `{name, value,
/// signature}`; at most 16 either way.
fn properties(t: &Tag) -> R<Properties> {
    if let Tag::Compound(c) = t {
        if c.len() > 16 {
            return err(format!(
                "Cannot have more than 16 properties, but was {}",
                c.len()
            ));
        }
        let mut out = Vec::new();
        for (name, values) in c.iter() {
            for v in elements(values)?.iter() {
                out.push((name.to_owned(), string(v)?.to_owned(), None));
            }
        }
        return Ok(out);
    }
    let l = limited(t, 16)?;
    l.iter()
        .map(|p| {
            let p = map(p)?;
            Ok((
                string_in(field(p, "name")?, 0, 64)?.to_owned(),
                string_in(field(p, "value")?, 0, 32767)?.to_owned(),
                opt(p, "signature", |t| string_in(t, 0, 1024))?.map(str::to_owned),
            ))
        })
        .collect()
}

/// `ByteBufCodecs.GAME_PROFILE_PROPERTIES`.
fn write_properties(o: &mut Vec<u8>, props: &Properties) {
    wire::write_varint(o, props.len() as i32);
    for (name, value, signature) in props {
        wire::write_string(o, name);
        wire::write_string(o, value);
        write_opt(o, signature.as_deref(), |s, o| wire::write_string(o, s));
    }
}

#[cfg(test)]
mod golden;
#[cfg(test)]
mod tests;
