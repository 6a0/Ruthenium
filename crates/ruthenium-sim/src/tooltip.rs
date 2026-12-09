//! What an item's tooltip says (`ItemStack.getTooltipLines`): its name, then what each
//! of its components adds in the game's order (`addDetailsToTooltip`), then, with
//! advanced tooltips, how worn it is, what it is and how many components it has. The
//! lines are text components in their NBT form: what draws them has the language.
//!
//! A stack's `tooltip_display` hides the whole tooltip (except in the creative
//! inventory, which shows the name and what does not ask a component) or single
//! components' lines.
//!
//! Not written yet, and so without lines here: a tropical fish's pattern, a sign's
//! text, a spawn egg in a peaceful world, a spawner's mob, an item of a feature the
//! server has off, the operator's warning, and the blocks of a `can_break` or
//! `can_place_on` that names a tag.

use ruthenium_data::v26_3::registries::DataComponentType as Kind;
use ruthenium_protocol::item::{Component, HolderSet, ItemStack};
use ruthenium_protocol::nbt::{Compound, Tag};

use crate::item::{Items, Stack};
use crate::item_name::{hover_name, styled_name, translation as tr};

pub mod bundle;
mod data;
mod parts;

pub use data::{
    AttributeInfo, Data, EffectInfo, EnchantmentAttribute, EnchantmentInfo, Fixed, ItemDefaults,
    LOCAL, PaintingInfo, Registries,
};
use parts::{Display, Effect, Explosion, Held, SLOT_GROUPS, Shown, Src};

#[cfg(test)]
mod golden;
#[cfg(test)]
mod tests;

/// `Item.BASE_ATTACK_DAMAGE_ID` and `BASE_ATTACK_SPEED_ID`.
const BASE_ATTACK_DAMAGE: &str = "minecraft:base_attack_damage";
const BASE_ATTACK_SPEED: &str = "minecraft:base_attack_speed";
/// `Attributes.KNOCKBACK_RESISTANCE`, shown ten times as large.
const KNOCKBACK_RESISTANCE: &str = "minecraft:knockback_resistance";
/// `MobEffects.BAD_OMEN`, which an ominous bottle gives for so long.
const BAD_OMEN: &str = "effect.minecraft.bad_omen";
const OMINOUS_TICKS: i32 = 120_000;

/// Who looks at a tooltip, and how.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub items: &'a Items,
    /// `TooltipFlag`: advanced tooltips, and the creative inventory's.
    pub advanced: bool,
    pub creative: bool,
    /// The player's base attack damage and attack speed (`getAttributeBaseValue`);
    /// none where vanilla has no player (a projectile in a crossbow).
    pub player: Option<(f64, f64)>,
    /// The level's ticks a second (`TooltipContext.tickRate`).
    pub tick_rate: f32,
}

impl<'a> Context<'a> {
    /// A player's with the usual bases, at the usual rate, tooltips not advanced.
    pub fn new(items: &'a Items) -> Context<'a> {
        Context {
            items,
            advanced: false,
            creative: false,
            player: Some((1.0, 4.0)),
            tick_rate: 20.0,
        }
    }
}

// --- Text components, as the game puts them together. ---

/// A component as an object.
fn object(t: Tag) -> Compound {
    match t {
        Tag::Compound(c) => c,
        Tag::String(s) => {
            let mut c = Compound::new();
            c.put("text", Tag::String(s));
            c
        }
        // (A list: its first is the parent of the rest; an empty parent of them all
        // reads the same.)
        other => {
            let mut c = Compound::new();
            c.put("text", Tag::String(String::new()));
            c.put("extra", Tag::List(vec![other]));
            c
        }
    }
}

/// `Component.empty()`.
fn empty() -> Tag {
    Tag::Compound(object(Tag::String(String::new())))
}

fn literal(s: &str) -> Tag {
    Tag::String(s.to_owned())
}

/// A number as a translation's argument.
fn number(n: impl std::fmt::Display) -> Tag {
    Tag::String(n.to_string())
}

/// `withStyle(ChatFormatting)` of a colour: it has that colour, whatever it had.
pub(crate) fn coloured(t: Tag, colour: &str) -> Tag {
    let mut c = object(t);
    c.put("color", literal(colour));
    Tag::Compound(c)
}

pub(crate) fn flagged(t: Tag, flag: &str) -> Tag {
    let mut c = object(t);
    c.put(flag, Tag::Byte(1));
    Tag::Compound(c)
}

/// `ComponentUtils.mergeStyles`: the colour, and the slant, where it has none of its
/// own.
fn merged(t: Tag, colour: &str, italic: bool) -> Tag {
    let mut c = object(t);
    if c.get("color").is_none() {
        c.put("color", literal(colour));
    }
    if italic && c.get("italic").is_none() {
        c.put("italic", Tag::Byte(1));
    }
    Tag::Compound(c)
}

/// `append`.
fn appended(t: Tag, child: Tag) -> Tag {
    let mut c = object(t);
    let mut extra = c.list("extra").to_vec();
    extra.push(child);
    c.put("extra", Tag::List(extra));
    Tag::Compound(c)
}

/// A style's fields in a component's object.
const STYLE: [&str; 10] = [
    "color",
    "shadow_color",
    "bold",
    "italic",
    "underlined",
    "strikethrough",
    "obfuscated",
    "font",
    "insertion",
    "click_event",
];

/// `withStyle(Style)`: every field `from` sets, it has too.
fn restyled(t: Tag, from: &Tag) -> Tag {
    let mut c = object(t);
    if let Some(style) = from.as_compound() {
        for key in STYLE {
            if let Some(v) = style.get(key) {
                c.put(key, v.clone());
            }
        }
    }
    Tag::Compound(c)
}

/// `plainCopy`: what it says, without its style and what was appended.
fn plain(t: &Tag) -> Tag {
    match t {
        Tag::Compound(c) => {
            let mut out = Compound::new();
            for (k, v) in c.iter() {
                if !STYLE.contains(&k) && k != "extra" && k != "hover_event" {
                    out.put(k, v.clone());
                }
            }
            Tag::Compound(out)
        }
        Tag::List(l) => l.first().map_or_else(empty, plain),
        other => other.clone(),
    }
}

/// `ItemAttributeModifiers.ATTRIBUTE_MODIFIER_FORMAT` (`#.##`): at most two decimals,
/// rounded half to even, none that are zero.
fn decimal(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_owned()
}

/// `StringUtil.formatTickDuration`.
fn tick_duration(ticks: i32, tick_rate: f32) -> String {
    let mut seconds = (ticks as f32 / tick_rate).floor() as i32;
    let mut minutes = seconds / 60;
    seconds %= 60;
    let hours = minutes / 60;
    minutes %= 60;
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// The colour more or less of an attribute is written in (`Attribute.getStyle`).
fn sentiment_colour(sentiment: u8, more: bool) -> &'static str {
    match (sentiment, more) {
        (1, _) => "gray",
        (0, true) | (2, false) => "blue",
        _ => "red",
    }
}

/// The tooltip of `stack`, a line each; nothing for one that hides its tooltip.
pub fn lines(stack: &Stack, cx: &Context<'_>) -> Vec<Tag> {
    lines_and_contents(stack, cx).0
}

/// The most rows of slots a container's picture shows (a large chest's).
pub const CONTENTS_ROWS: usize = 6;

/// What a container item holds, for a picture of it in its tooltip (Ruthenium's
/// Container Preview): its slots, a row of `columns` after another, empty ones
/// included, as the block's window has them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contents {
    pub slots: Vec<Stack>,
    pub columns: usize,
    /// The tooltip's lines that list what it holds
    /// (`ItemContainerContents.addToTooltip`): the ones the picture stands for.
    pub lines: std::ops::Range<usize>,
    /// For more slots than [`CONTENTS_ROWS`] rows hold: a line saying how many of the
    /// stacks left out (`item.container.more_items`, as the game's list ends).
    pub more: Option<std::sync::Arc<Tag>>,
    /// A dyed shulker box's dye, its `textureDiffuseColor` (0xRRGGBB): Container
    /// Preview's Tint by Dye tints the slots with it.
    pub dye: Option<u32>,
    /// Container Preview's Compact mode: equal stacks (the same item and components)
    /// as one each, its count the sum of theirs, in the order they first come; whole
    /// rows of `columns`, at most [`CONTENTS_ROWS`], the empty slots of the last
    /// row filled.
    pub merged: Vec<Stack>,
    /// As [`Contents::more`], for the merged stacks past those rows.
    pub merged_more: Option<std::sync::Arc<Tag>>,
}

/// A dyed shulker box's dye (`minecraft:red_shulker_box`), its `textureDiffuseColor`;
/// none for the plain one or any other item.
fn shulker_dye(name: &str) -> Option<u32> {
    let path = name.strip_prefix("minecraft:")?;
    let dye = path.strip_suffix("_shulker_box")?;
    let i = crate::item::DYE_NAMES.iter().position(|d| *d == dye)?;
    Some(crate::item::DYE_COLOURS[i])
}

/// Equal stacks of `slots` (the same item and components) as one each, with the sum of
/// their counts, in the order they first come.
fn merged_stacks(slots: &[ItemStack]) -> Vec<ItemStack> {
    let mut merged: Vec<ItemStack> = Vec::new();
    for s in slots.iter().filter(|s| !s.is_empty()) {
        match merged
            .iter_mut()
            .find(|m| m.item == s.item && m.patch == s.patch)
        {
            Some(m) => m.count = m.count.saturating_add(s.count),
            None => merged.push(s.clone()),
        }
    }
    merged
}

/// The line that counts the `left_out` stacks a picture has no room for
/// (`item.container.more_items`, italic as the game's list ends), if any are.
fn more_line(left_out: usize) -> Option<std::sync::Arc<Tag>> {
    (left_out > 0).then(|| {
        let line = tr("item.container.more_items", vec![number(left_out)]);
        std::sync::Arc::new(flagged(line, "italic"))
    })
}

/// How many slots a container item's block has, and in how many columns its window shows
/// them; for one the game has no window of its own for, rows of nine as long as it holds.
fn contents_grid(name: &str, held: usize) -> (usize, usize) {
    let path = name.strip_prefix("minecraft:").unwrap_or(name);
    let (columns, size) = match path {
        p if p.ends_with("shulker_box") || p.ends_with("chest") || p == "barrel" => (9, 27),
        "dispenser" | "dropper" | "crafter" => (3, 9),
        "hopper" | "brewing_stand" => (5, 5),
        "furnace" | "smoker" | "blast_furnace" => (3, 3),
        "chiseled_bookshelf" => (3, 6),
        p if p.ends_with("_shelf") => (3, 3),
        "decorated_pot" => (1, 1),
        _ => (9, 0),
    };
    (columns, size.max(held).div_ceil(columns) * columns)
}

/// The tooltip of `stack`, a line each, and what it holds if it is a container that
/// holds anything and its tooltip lists it.
pub fn lines_and_contents(stack: &Stack, cx: &Context<'_>) -> (Vec<Tag>, Option<Contents>) {
    let src = Src {
        stack,
        defaults: cx.items.tooltip.defaults_of(stack.item),
    };
    let display = parts::display(src);
    if !cx.creative && display.hide {
        return (Vec::new(), None);
    }
    let out = std::cell::RefCell::new(vec![styled_name(stack)]);
    let mut listed = None;
    let mut start = 0;
    details(
        src,
        &display,
        cx,
        &mut |line| out.borrow_mut().push(line),
        &mut |begins| {
            let at = out.borrow().len();
            if begins {
                start = at;
            } else if at > start {
                listed = Some(start..at);
            }
        },
    );
    let out = out.into_inner();
    let contents = listed.and_then(|lines| {
        let Some(Component::Container(slots)) = src.added(Kind::Container) else {
            return None;
        };
        let (columns, size) = contents_grid(stack.c.name, slots.len());
        let shown = size.min(CONTENTS_ROWS * columns);
        let left_out = slots.iter().skip(shown).filter(|s| !s.is_empty()).count();
        let more = more_line(left_out);
        let merged = merged_stacks(slots);
        let merged_shown = merged.len().min(CONTENTS_ROWS * columns);
        let merged_more = more_line(merged.len() - merged_shown);
        let merged = (0..merged_shown.div_ceil(columns) * columns)
            .map(|i| {
                merged
                    .get(i)
                    .map_or_else(Stack::empty, |s| cx.items.stack(s))
            })
            .collect();
        let slots = (0..shown)
            .map(|i| {
                slots
                    .get(i)
                    .map_or_else(Stack::empty, |s| cx.items.stack(s))
            })
            .collect();
        Some(Contents {
            slots,
            columns,
            lines,
            more,
            dye: shulker_dye(stack.c.name),
            merged,
            merged_more,
        })
    });
    (out, contents)
}

/// The sprites `stack`'s tooltip is drawn with (`tooltip_style`), if it names any.
pub fn style(stack: &Stack) -> Option<String> {
    parts::style(Src {
        stack,
        defaults: None,
    })
}

/// `addDetailsToTooltip`. `container` is told when the lines that list a container's
/// contents begin (`true`) and end.
fn details(
    src: Src<'_>,
    display: &Display,
    cx: &Context<'_>,
    out: &mut dyn FnMut(Tag),
    container: &mut dyn FnMut(bool),
) {
    let data = &cx.items.tooltip;
    let (fixed, registries) = (&*data.fixed, &*data.registries);
    let c = &src.stack.c;
    let shown = |kind: Kind| src.has(kind) && display.shows(kind);
    let gray = |t: Tag| coloured(t, "gray");

    // `Item.appendHoverText`: a painting's variant, else what the item's class says.
    if c.is("HangingEntityItem") {
        if c.name == "minecraft:painting" && display.shows(Kind::PaintingVariant) {
            let variant = match parts::painting(src) {
                Some(Held::Inline(p)) => Some(p),
                Some(Held::Id(id)) => usize::try_from(id)
                    .ok()
                    .and_then(|i| registries.paintings.get(i)?.clone()),
                None => None,
            };
            match variant {
                Some(p) => {
                    p.title.into_iter().for_each(&mut *out);
                    p.author.into_iter().for_each(&mut *out);
                    let size = vec![number(p.width), number(p.height)];
                    out(tr("painting.dimensions", size));
                }
                None if cx.creative && !src.has(Kind::PaintingVariant) => {
                    out(gray(tr("painting.random", Vec::new())));
                }
                None => {}
            }
        }
    } else if let Some(own) = usize::try_from(src.stack.item)
        .ok()
        .and_then(|i| fixed.item_lines.get(i))
    {
        own.iter().cloned().for_each(&mut *out);
    }

    if shown(Kind::Instrument) {
        let description = match parts::instrument(src, registries) {
            Some(Held::Inline(d)) => Some(d),
            Some(Held::Id(id)) => entry(&registries.instruments, id).cloned(),
            None => None,
        };
        if let Some(d) = description {
            out(merged(d, "gray", false));
        }
    }
    if shown(Kind::MapId)
        && let Some(id) = parts::varint(src, Kind::MapId)
    {
        // (The maps' own data is not kept: every map counts as known, and as not
        // locked unless it is about to be.)
        let processing = parts::varint(src, Kind::MapPostProcessing);
        if c.custom_name.is_none() && processing.is_none() {
            out(gray(tr("filled_map.id", vec![number(id)])));
        }
        if processing == Some(0) {
            out(gray(tr("filled_map.locked", Vec::new())));
        }
    }
    if shown(Kind::Bees)
        && let Some(n) = parts::bees(src)
    {
        let with = vec![number(n), number(3)];
        out(gray(tr("container.beehive.bees", with)));
    }
    if shown(Kind::ContainerLoot) {
        out(tr("item.container.loot_table.unknown", Vec::new()));
    }
    if shown(Kind::Container)
        && let Some(Component::Container(slots)) = src.added(Kind::Container)
    {
        container(true);
        let (mut listed, mut filled) = (0, 0);
        for item in slots.iter().filter(|s| !s.is_empty()) {
            filled += 1;
            if listed <= 4 {
                listed += 1;
                let with = vec![number(item.count), hover_name(&cx.items.stack(item))];
                out(tr("item.container.item_count", with));
            }
        }
        if filled > listed {
            let more = tr("item.container.more_items", vec![number(filled - listed)]);
            out(flagged(more, "italic"));
        }
        container(false);
    }
    if shown(Kind::BannerPatterns)
        && let Some(layers) = parts::banner_patterns(src)
    {
        for (pattern, dye) in layers.into_iter().take(6) {
            let key = match pattern {
                Held::Inline(key) => Some(key),
                Held::Id(id) => entry(&registries.banner_patterns, id).cloned(),
            };
            let dye = usize::try_from(dye).ok().and_then(|d| fixed.dyes.get(d));
            if let (Some(key), Some((dye, _))) = (key, dye) {
                out(gray(tr(&format!("{key}.{dye}"), Vec::new())));
            }
        }
    }
    if shown(Kind::PotDecorations)
        && let Some([back, left, right, front]) = parts::pot_decorations(src)
        && [&back, &left, &right, &front].iter().any(|s| s.is_some())
    {
        out(empty());
        for side in [front, left, right, back].into_iter().flatten() {
            out(gray(plain(&hover_name(&cx.items.stack(&side)))));
        }
    }
    if shown(Kind::WrittenBookContent)
        && let Some((author, generation)) = parts::written_book(src)
    {
        if !author.trim().is_empty() {
            out(gray(tr("book.byAuthor", vec![literal(&author)])));
        }
        out(gray(tr(
            &format!("book.generation.{generation}"),
            Vec::new(),
        )));
    }
    if shown(Kind::ChargedProjectiles)
        && let Some(Component::ChargedProjectiles(items)) = src.added(Kind::ChargedProjectiles)
    {
        charged(items, cx, out);
    }
    if shown(Kind::Fireworks)
        && let Some((flight, explosions)) = parts::fireworks(src)
    {
        if flight > 0 {
            let key = "item.minecraft.firework_rocket.flight_duration";
            out(gray(tr(key, vec![number(flight)])));
        }
        // Explosions that follow each other alike are counted.
        let mut at = 0;
        while at < explosions.len() {
            let e = &explosions[at];
            let count = explosions[at..].iter().take_while(|o| *o == e).count();
            let shape = shape_name(e.shape);
            let line = if count == 1 {
                tr("item.minecraft.firework_rocket.single_star", vec![shape])
            } else {
                let with = vec![number(count), shape];
                tr("item.minecraft.firework_rocket.multiple_stars", with)
            };
            out(gray(line));
            explosion_lines(e, fixed, &mut |l| out(appended(literal("  "), l)));
            at += count;
        }
    }
    if shown(Kind::FireworkExplosion)
        && let Some(e) = parts::explosion(src)
    {
        out(gray(shape_name(e.shape)));
        explosion_lines(&e, fixed, out);
    }
    if shown(Kind::PotionContents)
        && let Some((potion, own)) = parts::potion(src)
    {
        let of_potion = potion
            .and_then(|p| fixed.potions.get(usize::try_from(p).ok()?))
            .map_or(&[][..], Vec::as_slice);
        let effects: Vec<Effect> = of_potion
            .iter()
            .map(|&(id, duration, amplifier)| Effect {
                id,
                amplifier,
                duration,
            })
            .chain(own)
            .collect();
        let scale = parts::potion_duration_scale(src);
        potion_lines(&effects, scale, cx, out);
    }
    if shown(Kind::JukeboxPlayable) {
        let description = match parts::jukebox(src, registries) {
            Some(Held::Inline(d)) => Some(d),
            Some(Held::Id(id)) => entry(&registries.jukebox_songs, id).cloned(),
            None => None,
        };
        if let Some(d) = description {
            out(merged(d, "gray", false));
        }
    }
    if shown(Kind::Trim)
        && let Some((material, pattern)) = parts::trim(src)
    {
        let material = match material {
            Held::Inline(d) => Some(d),
            Held::Id(id) => entry(&registries.trim_materials, id).cloned(),
        };
        let pattern = match pattern {
            Held::Inline(d) => Some(d),
            Held::Id(id) => entry(&registries.trim_patterns, id).cloned(),
        };
        if let (Some(material), Some(pattern)) = (material, pattern) {
            let title = "item.minecraft.smithing_template.upgrade";
            out(gray(tr(title, Vec::new())));
            // The pattern's name in the material's style, then the material's.
            out(appended(literal(" "), restyled(pattern, &material)));
            out(appended(literal(" "), material));
        }
    }
    if shown(Kind::StoredEnchantments) {
        enchantment_lines(&c.stored_enchantments, registries, out);
    }
    if shown(Kind::Enchantments) {
        enchantment_lines(&c.enchantments, registries, out);
    }
    if shown(Kind::DyedColor) {
        // (As sent: a colour with more than its three bytes shows them all.)
        let rgb = match src.added(Kind::DyedColor) {
            Some(Component::DyedColor(rgb)) => *rgb,
            _ => c.dyed_color.unwrap_or(0) as i32,
        };
        out(if cx.advanced {
            gray(tr("item.color", vec![literal(&format!("#{rgb:06X}"))]))
        } else {
            flagged(gray(tr("item.dyed", Vec::new())), "italic")
        });
    }
    // A profile that has yet to be looked up.
    if shown(Kind::Profile) && c.profile.as_ref().is_some_and(|p| p.lookup().is_some()) {
        out(gray(tr("component.profile.dynamic", Vec::new())));
    }
    if shown(Kind::Lore)
        && let Some(lore) = lore(src)
    {
        for line in lore {
            out(merged(line, "dark_purple", true));
        }
    }
    if shown(Kind::SulfurCubeContent)
        && let Some(held) = parts::template(src, Kind::SulfurCubeContent)
    {
        let with = vec![hover_name(&cx.items.stack(&held))];
        let line = tr("entity.minecraft.sulfur_cube.content", with);
        out(flagged(gray(line), "italic"));
    }
    if display.shows(Kind::AttributeModifiers) {
        attribute_lines(src, cx, out);
    }
    if shown(Kind::IntangibleProjectile) {
        out(gray(tr("item.intangible", Vec::new())));
    }
    if shown(Kind::Unbreakable) {
        out(coloured(tr("item.unbreakable", Vec::new()), "blue"));
    }
    if shown(Kind::OminousBottleAmplifier)
        && let Some(amplifier) = parts::varint(src, Kind::OminousBottleAmplifier)
        && let Some(id) = fixed.effects.iter().position(|e| e.description == BAD_OMEN)
    {
        let omen = Effect {
            id: id as u32,
            amplifier,
            duration: OMINOUS_TICKS,
        };
        potion_lines(&[omen], 1.0, cx, out);
    }
    if cx.creative
        && shown(Kind::SuspiciousStewEffects)
        && let Some(effects) = parts::stew(src)
    {
        potion_lines(&effects, 1.0, cx, out);
    }
    // `BlockItemStateProperties`: a hive's honey.
    if shown(Kind::BlockState)
        && let Some(state) = &c.block_state
        && let Some(level) = state.iter().find(|(k, _)| k == "honey_level")
        && let Some(level) = level.1.parse::<i32>().ok().filter(|l| (0..=5).contains(l))
    {
        let with = vec![number(level), number(5)];
        out(gray(tr("container.beehive.honey", with)));
    }
    for (kind, predicates, header) in [
        (Kind::CanBreak, &c.can_break, "item.canBreak"),
        (Kind::CanPlaceOn, &c.can_place_on, "item.canPlace"),
    ] {
        let Some(predicates) = predicates.as_ref().filter(|_| display.shows(kind)) else {
            continue;
        };
        out(empty());
        out(gray(tr(header, Vec::new())));
        // `AdventureModePredicate.computeTooltip`: one that names no blocks makes it
        // all unknown; else each block once.
        if predicates.iter().any(|p| p.blocks.is_none()) {
            out(gray(tr("item.canUse.unknown", Vec::new())));
            continue;
        }
        let mut seen = Vec::new();
        for p in predicates.iter() {
            let Some(HolderSet::Ids(ids)) = &p.blocks else {
                continue;
            };
            for id in ids.iter().filter_map(|&i| u32::try_from(i).ok()) {
                if seen.contains(&id) {
                    continue;
                }
                seen.push(id);
                if let Some(block) = ruthenium_data::v26_3::Block::from_id(id) {
                    let (namespace, path) =
                        block.name().split_once(':').unwrap_or(("minecraft", ""));
                    let key = format!("block.{namespace}.{}", path.replace('/', "."));
                    out(coloured(tr(&key, Vec::new()), "dark_gray"));
                }
            }
        }
    }
    if cx.advanced {
        let damage = c.damage.unwrap_or(0);
        if c.damageable() && damage > 0 && display.shows(Kind::Damage) {
            let max = c.max_damage.unwrap_or(0);
            out(tr(
                "item.durability",
                vec![number(max - damage), number(max)],
            ));
        }
        out(coloured(literal(c.name), "dark_gray"));
        let count = src.count();
        if count > 0 {
            let line = tr("item.components", vec![number(count)]);
            out(coloured(line, "dark_gray"));
        }
    }
}

fn entry<T>(of: &[Option<T>], id: i32) -> Option<&T> {
    of.get(usize::try_from(id).ok()?)?.as_ref()
}

/// `ItemLore`'s lines, from the patch (no item has any by itself).
fn lore(src: Src<'_>) -> Option<Vec<Tag>> {
    let Component::Other { data, .. } = src.added(Kind::Lore)? else {
        return None;
    };
    let mut r = ruthenium_protocol::wire::Reader::new(data);
    let n = r.count(256).ok()?;
    (0..n).map(|_| r.nbt().ok()?).collect()
}

/// `ItemEnchantments.addToTooltip`: those of `#tooltip_order` in its order, then the
/// others; each by `Enchantment.getFullname`.
fn enchantment_lines(of: &[(i32, i32)], registries: &Registries, out: &mut dyn FnMut(Tag)) {
    let mut line = |id: i32, level: i32| {
        let Some(e) = entry(&registries.enchantments, id) else {
            return;
        };
        let colour = if registries.curses.contains(&id) {
            "red"
        } else {
            "gray"
        };
        let mut name = merged(e.description.clone(), colour, false);
        if level != 1 || e.max_level != 1 {
            let level = tr(&format!("enchantment.level.{level}"), Vec::new());
            name = appended(appended(name, literal(" ")), level);
        }
        out(name);
    };
    for &id in &registries.tooltip_order {
        if let Some(&(_, level)) = of.iter().find(|e| e.0 == id)
            && level > 0
        {
            line(id, level);
        }
    }
    for &(id, level) in of {
        if !registries.tooltip_order.contains(&id) {
            line(id, level);
        }
    }
}

fn shape_name(shape: i32) -> Tag {
    const SHAPES: [&str; 5] = ["small_ball", "large_ball", "star", "creeper", "burst"];
    // (An id out of range reads as the first.)
    let name = usize::try_from(shape)
        .ok()
        .and_then(|s| SHAPES.get(s))
        .unwrap_or(&SHAPES[0]);
    tr(
        &format!("item.minecraft.firework_star.shape.{name}"),
        Vec::new(),
    )
}

/// `FireworkExplosion.addAdditionalTooltip`: its colours, what it fades to, its trail
/// and its twinkle.
fn explosion_lines(e: &Explosion, fixed: &Fixed, out: &mut dyn FnMut(Tag)) {
    let named = |mut line: Tag, colours: &[i32]| {
        for (i, colour) in colours.iter().enumerate() {
            if i > 0 {
                line = appended(line, literal(", "));
            }
            // `DyeColor.byFireworkColor`: a dye's own colour, or a custom one.
            let dye = fixed.dyes.iter().find(|d| d.1 as i32 == *colour);
            let key = match dye {
                Some((name, _)) => format!("item.minecraft.firework_star.{name}"),
                None => "item.minecraft.firework_star.custom_color".to_owned(),
            };
            line = appended(line, tr(&key, Vec::new()));
        }
        line
    };
    if !e.colors.is_empty() {
        out(named(coloured(empty(), "gray"), &e.colors));
    }
    if !e.fade.is_empty() {
        let fade = tr("item.minecraft.firework_star.fade_to", Vec::new());
        let fade = coloured(appended(fade, literal(" ")), "gray");
        out(named(fade, &e.fade));
    }
    if e.trail {
        let trail = tr("item.minecraft.firework_star.trail", Vec::new());
        out(coloured(trail, "gray"));
    }
    if e.twinkle {
        let flicker = tr("item.minecraft.firework_star.flicker", Vec::new());
        out(coloured(flicker, "gray"));
    }
}

/// `PotionContents.addPotionTooltip`: each effect with its strength and how long it
/// lasts, then what the effects do to attributes.
fn potion_lines(effects: &[Effect], scale: f32, cx: &Context<'_>, out: &mut dyn FnMut(Tag)) {
    let fixed = &*cx.items.tooltip.fixed;
    let mut modifiers: Vec<(u32, f64, u8)> = Vec::new();
    for e in effects {
        let Some(info) = fixed.effects.get(e.id as usize) else {
            continue;
        };
        for &(attribute, amount, operation) in &info.modifiers {
            let amount = amount * f64::from(e.amplifier + 1);
            modifiers.push((attribute, amount, operation));
        }
        let mut line = tr(&info.description, Vec::new());
        if e.amplifier > 0 {
            let potency = tr(&format!("potion.potency.{}", e.amplifier), Vec::new());
            line = tr("potion.withAmplifier", vec![line, potency]);
        }
        // (`endsWithin(20)`: one that lasts a second or less has no time.)
        if e.duration == -1 || e.duration > 20 {
            let lasts = if e.duration == -1 {
                tr("effect.duration.infinite", Vec::new())
            } else {
                let ticks = (e.duration as f32 * scale).floor() as i32;
                literal(&tick_duration(ticks, cx.tick_rate))
            };
            line = tr("potion.withDuration", vec![line, lasts]);
        }
        // (`MobEffectCategory.getTooltipFormatting`.)
        out(coloured(
            line,
            if info.category == 1 { "red" } else { "blue" },
        ));
    }
    if effects.is_empty() {
        out(coloured(tr("effect.none", Vec::new()), "gray"));
    }
    if modifiers.is_empty() {
        return;
    }
    out(empty());
    out(coloured(tr("potion.whenDrank", Vec::new()), "dark_purple"));
    for (attribute, amount, operation) in modifiers {
        let Some(info) = fixed.attributes.get(attribute as usize) else {
            continue;
        };
        let shown = if operation == 0 {
            amount
        } else {
            amount * 100.0
        };
        let name = tr(&info.description, Vec::new());
        if amount > 0.0 {
            let with = vec![literal(&decimal(shown)), name];
            let line = tr(&format!("attribute.modifier.plus.{operation}"), with);
            out(coloured(line, "blue"));
        } else if amount < 0.0 {
            let with = vec![literal(&decimal(-shown)), name];
            let line = tr(&format!("attribute.modifier.take.{operation}"), with);
            out(coloured(line, "red"));
        }
    }
}

/// `addAttributeTooltips`: for each slot group, the item's modifiers for it and then
/// its enchantments', under the group's heading.
fn attribute_lines(src: Src<'_>, cx: &Context<'_>, out: &mut dyn FnMut(Tag)) {
    let data = &cx.items.tooltip;
    let (fixed, registries) = (&*data.fixed, &*data.registries);
    let own = parts::modifiers(src, fixed);
    for (group, name) in SLOT_GROUPS.iter().enumerate() {
        let mut first = true;
        let mut heading = |out: &mut dyn FnMut(Tag)| {
            if std::mem::take(&mut first) {
                out(empty());
                let title = tr(&format!("item.modifiers.{name}"), Vec::new());
                out(coloured(title, "gray"));
            }
        };
        for m in own.iter().filter(|m| usize::from(m.slot) == group) {
            match &m.shown {
                Shown::Hidden => {}
                Shown::Override(text) => {
                    heading(out);
                    out(text.clone());
                }
                Shown::Default => {
                    heading(out);
                    modifier_line(m.attribute, &m.id, m.amount, m.operation, cx, out);
                }
            }
        }
        for &(id, level) in &src.stack.c.enchantments {
            let Some(e) = entry(&registries.enchantments, id) else {
                continue;
            };
            if !e.slots.iter().any(|s| s == name) {
                continue;
            }
            for a in &e.attributes {
                let Some(attribute) = fixed.attribute_id(&a.attribute) else {
                    continue;
                };
                heading(out);
                let amount = f64::from(a.amount.calculate(level));
                modifier_line(attribute, "", amount, a.operation, cx, out);
            }
        }
    }
}

/// `ItemAttributeModifiers.Display.Default.apply`.
fn modifier_line(
    attribute: u32,
    id: &str,
    amount: f64,
    operation: u8,
    cx: &Context<'_>,
    out: &mut dyn FnMut(Tag),
) {
    let Some(info) = cx.items.tooltip.fixed.attributes.get(attribute as usize) else {
        return;
    };
    // The item's own attack damage and speed are written with the player's.
    let mut amount = amount;
    let mut with_base = false;
    if let Some((damage, speed)) = cx.player {
        if id == BASE_ATTACK_DAMAGE {
            amount += damage;
            with_base = true;
        } else if id == BASE_ATTACK_SPEED {
            amount += speed;
            with_base = true;
        }
    }
    let shown = if operation != 0 {
        amount * 100.0
    } else if info.key == KNOCKBACK_RESISTANCE {
        amount * 10.0
    } else {
        amount
    };
    let name = tr(&info.description, Vec::new());
    if with_base {
        let with = vec![literal(&decimal(shown)), name];
        let line = tr(&format!("attribute.modifier.equals.{operation}"), with);
        out(coloured(appended(literal(" "), line), "dark_green"));
    } else if amount > 0.0 {
        let with = vec![literal(&decimal(shown)), name];
        let line = tr(&format!("attribute.modifier.plus.{operation}"), with);
        out(coloured(line, sentiment_colour(info.sentiment, true)));
    } else if amount < 0.0 {
        let with = vec![literal(&decimal(-shown)), name];
        let line = tr(&format!("attribute.modifier.take.{operation}"), with);
        out(coloured(line, sentiment_colour(info.sentiment, false)));
    }
}

/// `ItemStack.getDisplayName`: the name in square brackets, in its rarity's colour.
fn display_name(stack: &Stack) -> Tag {
    let styled = styled_name(stack);
    let colour = styled
        .as_compound()
        .and_then(|c| c.string("color"))
        .unwrap_or("white")
        .to_owned();
    let mut name = appended(empty(), hover_name(stack));
    if stack.c.custom_name.is_some() {
        name = flagged(name, "italic");
    }
    coloured(tr("chat.square_brackets", vec![name]), &colour)
}

/// `ChargedProjectiles.addToTooltip`: the projectiles that follow each other alike
/// are counted, and each kind's own details are set in under it.
fn charged(items: &[ItemStack], cx: &Context<'_>, out: &mut dyn FnMut(Tag)) {
    let mut at = 0;
    while at < items.len() {
        let first = &items[at];
        let count = items[at..].iter().take_while(|o| *o == first).count();
        let stack = cx.items.stack(first);
        if count == 1 {
            let key = "item.minecraft.crossbow.projectile.single";
            out(tr(key, vec![display_name(&stack)]));
        } else {
            let key = "item.minecraft.crossbow.projectile.multiple";
            out(tr(key, vec![number(count), hover_name(&stack)]));
        }
        let src = Src {
            stack: &stack,
            defaults: cx.items.tooltip.defaults_of(stack.item),
        };
        // (As nobody's, and never advanced.)
        let plain = Context {
            advanced: false,
            creative: false,
            player: None,
            ..*cx
        };
        let display = parts::display(src);
        details(
            src,
            &display,
            &plain,
            &mut |line| out(coloured(appended(literal("  "), line), "gray")),
            &mut |_| {},
        );
        at += count;
    }
}
