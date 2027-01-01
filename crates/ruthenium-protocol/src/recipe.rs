//! Recipe displays and the stonecutter's recipes as the server sends them
//! (`SlotDisplay.STREAM_CODEC`, `SelectableRecipe.SingleInputSet.noRecipeCodec`): what a
//! screen draws for a recipe, and which inputs it takes; and the recipe book's recipes
//! and settings (`RecipeDisplayEntry`, `RecipeDisplay`, `RecipeBookSettings`).

use crate::item::{self, HolderSet, ItemStack, TrimPart};
use crate::wire::{ENTRY, Reader, WireError};

/// How deep displays may nest (a composite of composites...).
const MAX_DEPTH: u32 = 16;

/// `SlotDisplay`: what a recipe's slot shows. Only the parts a screen draws are kept of
/// the pattern of a smithing trim demonstration.
#[derive(Debug, Clone, PartialEq)]
pub enum SlotDisplay {
    Empty,
    AnyFuel,
    WithAnyPotion(Box<SlotDisplay>),
    /// A display filtered to the stacks with a component (its type id).
    OnlyWithComponent(Box<SlotDisplay>, i32),
    /// An item, by registry id.
    Item(i32),
    ItemStack(ItemStack),
    /// The items of a holder set.
    Tag(HolderSet),
    Dyed {
        dye: Box<SlotDisplay>,
        target: Box<SlotDisplay>,
    },
    SmithingTrim {
        base: Box<SlotDisplay>,
        material: Box<SlotDisplay>,
        pattern: TrimPart,
    },
    WithRemainder {
        input: Box<SlotDisplay>,
        remainder: Box<SlotDisplay>,
    },
    Composite(Vec<SlotDisplay>),
}

impl SlotDisplay {
    /// `SlotDisplay.STREAM_CODEC`: the `minecraft:slot_display` registry id, then the
    /// type's own fields.
    pub fn read(r: &mut Reader<'_>) -> Result<SlotDisplay, WireError> {
        read_display(r, 0)
    }
}

fn read_display(r: &mut Reader<'_>, depth: u32) -> Result<SlotDisplay, WireError> {
    if depth >= MAX_DEPTH {
        return Err(WireError::Invalid("slot display nested too deeply"));
    }
    // (Most hold others without a count.)
    r.take_up(ENTRY)?;
    let inner = |r: &mut Reader<'_>| read_display(r, depth + 1).map(Box::new);
    Ok(match r.varint()? {
        0 => SlotDisplay::Empty,
        1 => SlotDisplay::AnyFuel,
        2 => SlotDisplay::WithAnyPotion(inner(r)?),
        3 => {
            let source = inner(r)?;
            SlotDisplay::OnlyWithComponent(source, r.varint()?)
        }
        4 => SlotDisplay::Item(r.varint()?),
        5 => SlotDisplay::ItemStack(ItemStack::read_template(r)?),
        6 => SlotDisplay::Tag(HolderSet::read(r)?),
        7 => SlotDisplay::Dyed {
            dye: inner(r)?,
            target: inner(r)?,
        },
        8 => SlotDisplay::SmithingTrim {
            base: inner(r)?,
            material: inner(r)?,
            pattern: item::read_trim_pattern(r)?,
        },
        9 => SlotDisplay::WithRemainder {
            input: inner(r)?,
            remainder: inner(r)?,
        },
        10 => {
            let n = r.count(usize::MAX)?;
            let mut contents = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                contents.push(read_display(r, depth + 1)?);
            }
            SlotDisplay::Composite(contents)
        }
        _ => return Err(WireError::Invalid("slot display type")),
    })
}

/// One of the stonecutter's recipes as the client gets it
/// (`SelectableRecipe.SingleInputEntry`, without the recipe): the items it takes and
/// the button it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct StonecutterEntry {
    pub input: HolderSet,
    pub display: SlotDisplay,
}

/// `SelectableRecipe.SingleInputSet.noRecipeCodec`: the stonecutter's recipes in the
/// server's order.
pub fn read_stonecutter_recipes(r: &mut Reader<'_>) -> Result<Vec<StonecutterEntry>, WireError> {
    let n = r.count(usize::MAX)?;
    let mut entries = Vec::with_capacity(n.min(1024));
    for _ in 0..n {
        let input = HolderSet::read(r)?;
        let display = SlotDisplay::read(r)?;
        entries.push(StonecutterEntry { input, display });
    }
    Ok(entries)
}

/// `RecipeDisplay`: how the recipe book shows a recipe (`RecipeDisplay.STREAM_CODEC`: the
/// `minecraft:recipe_display` registry id, then the type's fields).
#[derive(Debug, Clone, PartialEq)]
pub enum RecipeDisplay {
    /// `ShapelessCraftingRecipeDisplay`.
    Shapeless {
        ingredients: Vec<SlotDisplay>,
        result: SlotDisplay,
        station: SlotDisplay,
    },
    /// `ShapedCraftingRecipeDisplay`: `ingredients` row by row, `width * height` of them.
    Shaped {
        width: i32,
        height: i32,
        ingredients: Vec<SlotDisplay>,
        result: SlotDisplay,
        station: SlotDisplay,
    },
    /// `FurnaceRecipeDisplay` (smelting, blasting, smoking, campfire cooking).
    Furnace {
        ingredient: SlotDisplay,
        fuel: SlotDisplay,
        result: SlotDisplay,
        station: SlotDisplay,
        duration: i32,
        experience: f32,
    },
    /// `StonecutterRecipeDisplay`.
    Stonecutter {
        input: SlotDisplay,
        result: SlotDisplay,
        station: SlotDisplay,
    },
    /// `SmithingRecipeDisplay`.
    Smithing {
        template: SlotDisplay,
        base: SlotDisplay,
        addition: SlotDisplay,
        result: SlotDisplay,
        station: SlotDisplay,
    },
}

impl RecipeDisplay {
    pub fn read(r: &mut Reader<'_>) -> Result<RecipeDisplay, WireError> {
        let list = |r: &mut Reader<'_>| -> Result<Vec<SlotDisplay>, WireError> {
            let n = r.count(usize::MAX)?;
            let mut v = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                v.push(SlotDisplay::read(r)?);
            }
            Ok(v)
        };
        let d = SlotDisplay::read;
        Ok(match r.varint()? {
            0 => RecipeDisplay::Shapeless {
                ingredients: list(r)?,
                result: d(r)?,
                station: d(r)?,
            },
            1 => {
                let (width, height) = (r.varint()?, r.varint()?);
                let ingredients = list(r)?;
                // (The record's constructor throws on a wrong count.)
                if i64::from(width) * i64::from(height) != ingredients.len() as i64 {
                    return Err(WireError::Invalid("shaped recipe display contents"));
                }
                RecipeDisplay::Shaped {
                    width,
                    height,
                    ingredients,
                    result: d(r)?,
                    station: d(r)?,
                }
            }
            2 => RecipeDisplay::Furnace {
                ingredient: d(r)?,
                fuel: d(r)?,
                result: d(r)?,
                station: d(r)?,
                duration: r.varint()?,
                experience: r.f32()?,
            },
            3 => RecipeDisplay::Stonecutter {
                input: d(r)?,
                result: d(r)?,
                station: d(r)?,
            },
            4 => RecipeDisplay::Smithing {
                template: d(r)?,
                base: d(r)?,
                addition: d(r)?,
                result: d(r)?,
                station: d(r)?,
            },
            _ => return Err(WireError::Invalid("recipe display type")),
        })
    }

    /// `RecipeDisplay.result`.
    pub fn result(&self) -> &SlotDisplay {
        match self {
            RecipeDisplay::Shapeless { result, .. }
            | RecipeDisplay::Shaped { result, .. }
            | RecipeDisplay::Furnace { result, .. }
            | RecipeDisplay::Stonecutter { result, .. }
            | RecipeDisplay::Smithing { result, .. } => result,
        }
    }

    /// `RecipeDisplay.craftingStation`.
    pub fn station(&self) -> &SlotDisplay {
        match self {
            RecipeDisplay::Shapeless { station, .. }
            | RecipeDisplay::Shaped { station, .. }
            | RecipeDisplay::Furnace { station, .. }
            | RecipeDisplay::Stonecutter { station, .. }
            | RecipeDisplay::Smithing { station, .. } => station,
        }
    }
}

/// `RecipeDisplayEntry`: a recipe the player knows, as the recipe book has it: its
/// display id (`RecipeDisplayId`, the server's index), how it shows, its group (recipes
/// of one group share a button), its `minecraft:recipe_book_category` id, and the items
/// each ingredient takes (`Ingredient.CONTENTS_STREAM_CODEC`), when it can be placed in a
/// grid.
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeDisplayEntry {
    pub id: i32,
    pub display: RecipeDisplay,
    pub group: Option<i32>,
    pub category: i32,
    pub crafting_requirements: Option<Vec<HolderSet>>,
}

impl RecipeDisplayEntry {
    /// `RecipeDisplayEntry.STREAM_CODEC`.
    pub fn read(r: &mut Reader<'_>) -> Result<RecipeDisplayEntry, WireError> {
        let id = r.varint()?;
        let display = RecipeDisplay::read(r)?;
        // `OPTIONAL_VAR_INT`: 0 for none, else the group plus one.
        let group = match r.varint()? {
            0 => None,
            g => Some(g - 1),
        };
        let category = r.varint()?;
        let crafting_requirements = if r.bool()? {
            let n = r.count(usize::MAX)?;
            let mut v = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                v.push(HolderSet::read(r)?);
            }
            Some(v)
        } else {
            None
        };
        Ok(RecipeDisplayEntry {
            id,
            display,
            group,
            category,
            crafting_requirements,
        })
    }
}

/// `ClientboundRecipeBookAddPacket.Entry`: a recipe and its flags.
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeBookAddEntry {
    pub contents: RecipeDisplayEntry,
    pub flags: u8,
}

impl RecipeBookAddEntry {
    /// `FLAG_NOTIFICATION`: a toast says it was unlocked.
    pub fn notification(&self) -> bool {
        self.flags & 1 != 0
    }

    /// `FLAG_HIGHLIGHT`: its button is highlighted until seen.
    pub fn highlight(&self) -> bool {
        self.flags & 2 != 0
    }
}

/// `RecipeBookType`, by its ordinal (`writeEnum`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecipeBookType {
    Crafting = 0,
    Furnace = 1,
    BlastFurnace = 2,
    Smoker = 3,
}

impl RecipeBookType {
    pub const ALL: [RecipeBookType; 4] = [
        RecipeBookType::Crafting,
        RecipeBookType::Furnace,
        RecipeBookType::BlastFurnace,
        RecipeBookType::Smoker,
    ];

    pub fn from_id(id: i32) -> Option<RecipeBookType> {
        RecipeBookType::ALL.get(usize::try_from(id).ok()?).copied()
    }
}

/// `RecipeBookSettings.TypeSettings`: whether a book type's book is open, and whether it
/// shows only what can be made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BookTypeSettings {
    pub open: bool,
    pub filtering: bool,
}

/// `RecipeBookSettings`: each book type's settings, in `RecipeBookType`'s order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecipeBookSettings(pub [BookTypeSettings; 4]);

impl RecipeBookSettings {
    /// `RecipeBookSettings.STREAM_CODEC`: crafting, furnace, blast furnace, smoker, each
    /// open then filtering.
    pub fn read(r: &mut Reader<'_>) -> Result<RecipeBookSettings, WireError> {
        let mut s = RecipeBookSettings::default();
        for t in &mut s.0 {
            t.open = r.bool()?;
            t.filtering = r.bool()?;
        }
        Ok(s)
    }

    pub fn get(&self, t: RecipeBookType) -> BookTypeSettings {
        self.0[t as usize]
    }

    pub fn get_mut(&mut self, t: RecipeBookType) -> &mut BookTypeSettings {
        &mut self.0[t as usize]
    }
}

/// `ClientboundRecipeBookAddPacket`'s body: its entries, then whether they replace the
/// whole book.
pub fn read_recipe_book_add(
    r: &mut Reader<'_>,
) -> Result<(Vec<RecipeBookAddEntry>, bool), WireError> {
    let n = r.count(usize::MAX)?;
    let mut entries = Vec::with_capacity(n.min(2048));
    for _ in 0..n {
        let contents = RecipeDisplayEntry::read(r)?;
        let flags = r.u8()?;
        entries.push(RecipeBookAddEntry { contents, flags });
    }
    Ok((entries, r.bool()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_read_as_vanilla_writes_them() {
        // A composite of an item, a stack of two of item 7 and a tag.
        let mut b = vec![10, 3, 4, 5, 5, 7, 2, 0, 0, 6, 0];
        crate::wire::write_string(&mut b, "minecraft:planks");
        let d = SlotDisplay::read(&mut Reader::new(&b)).unwrap();
        let SlotDisplay::Composite(parts) = d else {
            panic!("{d:?}");
        };
        assert_eq!(parts[0], SlotDisplay::Item(5));
        let SlotDisplay::ItemStack(s) = &parts[1] else {
            panic!();
        };
        assert_eq!((s.item, s.count), (7, 2));
        assert_eq!(
            parts[2],
            SlotDisplay::Tag(HolderSet::Tag("minecraft:planks".into()))
        );
        // The stonecutter's list: (holder set, display) pairs.
        let b = [1, 3, 1, 2, 4, 9];
        let entries = read_stonecutter_recipes(&mut Reader::new(&b)).unwrap();
        assert_eq!(
            entries,
            [StonecutterEntry {
                input: HolderSet::Ids(vec![1, 2]),
                display: SlotDisplay::Item(9),
            }]
        );
        assert!(SlotDisplay::read(&mut Reader::new(&[11])).is_err());
    }
}
