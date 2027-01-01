//! The recipe book as the client keeps it (`ClientRecipeBook`, `RecipeBook`): the
//! recipes the player knows (`known`), the ones still to be highlighted, each book
//! type's settings, and the recipes gathered into collections by category and group
//! (`rebuildCollections`) for the tabs; what the inventory and the crafting grid
//! hold, and which recipes it makes (`StackedItemContents`, `StackedContents`); the
//! stacks a recipe's slot shows (`SlotDisplay.resolveForStacks`); and the book's
//! widget on the inventory, crafting table and furnace screens ([`component`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ruthenium_protocol::item::HolderSet;
use ruthenium_protocol::recipe::{
    RecipeBookSettings, RecipeBookType, RecipeDisplay, RecipeDisplayEntry, SlotDisplay,
};

use crate::item::{Items, Stack};
use crate::menu::work::Holders;

pub mod component;
#[cfg(test)]
mod tests;

/// `RecipeBookCategories`' ids in the `minecraft:recipe_book_category` registry.
pub mod category {
    pub const CRAFTING_BUILDING_BLOCKS: i32 = 0;
    pub const CRAFTING_REDSTONE: i32 = 1;
    pub const CRAFTING_EQUIPMENT: i32 = 2;
    pub const CRAFTING_MISC: i32 = 3;
    pub const FURNACE_FOOD: i32 = 4;
    pub const FURNACE_BLOCKS: i32 = 5;
    pub const FURNACE_MISC: i32 = 6;
    pub const BLAST_FURNACE_BLOCKS: i32 = 7;
    pub const BLAST_FURNACE_MISC: i32 = 8;
    pub const SMOKER_FOOD: i32 = 9;
}

/// `ExtendedRecipeBookCategory`: a tab's category, a search one
/// (`SearchRecipeBookCategory`, which takes in others) or a registry one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Search(RecipeBookType),
    Category(i32),
}

impl Tab {
    /// `SearchRecipeBookCategory.includedCategories`.
    pub fn included(self) -> &'static [i32] {
        use category::*;
        match self {
            Tab::Search(RecipeBookType::Crafting) => &[
                CRAFTING_EQUIPMENT,
                CRAFTING_BUILDING_BLOCKS,
                CRAFTING_MISC,
                CRAFTING_REDSTONE,
            ],
            Tab::Search(RecipeBookType::Furnace) => &[FURNACE_FOOD, FURNACE_BLOCKS, FURNACE_MISC],
            Tab::Search(RecipeBookType::BlastFurnace) => {
                &[BLAST_FURNACE_BLOCKS, BLAST_FURNACE_MISC]
            }
            Tab::Search(RecipeBookType::Smoker) => &[SMOKER_FOOD],
            Tab::Category(_) => &[],
        }
    }
}

/// The order a `java.util.HashMap` keyed by small whole numbers (`RecipeDisplayId`, whose
/// hash is its index) iterates in: by bucket of its table, which only grows (doubling
/// past three quarters full, or when a bucket of a table under 64 would pass 8), and
/// within a bucket by when the key went in.
#[derive(Debug, Clone)]
struct JavaIntMap<V> {
    entries: HashMap<i32, (u64, V)>,
    /// The table's size (0 before the first put).
    capacity: usize,
    next: u64,
}

impl<V> Default for JavaIntMap<V> {
    fn default() -> JavaIntMap<V> {
        JavaIntMap {
            entries: HashMap::new(),
            capacity: 0,
            next: 0,
        }
    }
}

impl<V> JavaIntMap<V> {
    fn bucket(key: i32, capacity: usize) -> usize {
        let h = key as u32;
        (h ^ (h >> 16)) as usize & (capacity - 1)
    }

    /// `put`: a key already there keeps its place.
    fn put(&mut self, key: i32, value: V) {
        if self.capacity == 0 {
            self.capacity = 16;
        }
        if let Some(e) = self.entries.get_mut(&key) {
            e.1 = value;
            return;
        }
        // `putVal`: appending to a bucket that held 8 or more treeifies it, which a
        // table under 64 does by growing.
        let bucket = Self::bucket(key, self.capacity);
        let crowded = self.capacity < 64
            && self
                .entries
                .keys()
                .filter(|&&k| Self::bucket(k, self.capacity) == bucket)
                .count()
                >= 8;
        self.entries.insert(key, (self.next, value));
        self.next += 1;
        if crowded {
            self.capacity *= 2;
        }
        if self.entries.len() > self.capacity * 3 / 4 {
            self.capacity *= 2;
        }
    }

    fn remove(&mut self, key: i32) {
        self.entries.remove(&key);
    }

    /// `clear`: the table keeps its size.
    fn clear(&mut self) {
        self.entries.clear();
    }

    /// The values in the map's iteration order.
    fn values(&self) -> Vec<&V> {
        let mut v: Vec<(usize, u64, &V)> = self
            .entries
            .iter()
            .map(|(&k, (seq, v))| (Self::bucket(k, self.capacity.max(16)), *seq, v))
            .collect();
        v.sort_by_key(|&(b, seq, _)| (b, seq));
        v.into_iter().map(|(_, _, v)| v).collect()
    }
}

/// `RecipeCollection`: the recipes of a button (one, or a group's), with which of them
/// the open book shows (`selected`) and which of those the player can make.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecipeCollection {
    pub entries: Vec<Arc<RecipeDisplayEntry>>,
    craftable: HashSet<i32>,
    selected: HashSet<i32>,
}

/// `RecipeCollection.CraftableStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Craftable {
    Any,
    Craftable,
    NotCraftable,
}

impl RecipeCollection {
    pub fn new(entries: Vec<Arc<RecipeDisplayEntry>>) -> RecipeCollection {
        RecipeCollection {
            entries,
            ..RecipeCollection::default()
        }
    }

    /// `selectRecipes`: the recipes `selector` takes, and which of them the contents
    /// make.
    pub fn select_recipes(
        &mut self,
        contents: &StackedItemContents,
        item_tags: Option<&HashMap<String, Vec<i32>>>,
        selector: &dyn Fn(&RecipeDisplay) -> bool,
    ) {
        for e in &self.entries {
            let selected = selector(&e.display);
            if selected {
                self.selected.insert(e.id);
            } else {
                self.selected.remove(&e.id);
            }
            if selected && contents.can_craft_entry(e, item_tags) {
                self.craftable.insert(e.id);
            } else {
                self.craftable.remove(&e.id);
            }
        }
    }

    pub fn is_craftable(&self, recipe: i32) -> bool {
        self.craftable.contains(&recipe)
    }

    pub fn has_craftable(&self) -> bool {
        !self.craftable.is_empty()
    }

    pub fn has_any_selected(&self) -> bool {
        !self.selected.is_empty()
    }

    /// `getSelectedRecipes`, in the collection's order.
    pub fn selected_recipes(&self, status: Craftable) -> Vec<Arc<RecipeDisplayEntry>> {
        self.entries
            .iter()
            .filter(|e| match status {
                Craftable::Any => self.selected.contains(&e.id),
                Craftable::Craftable => self.craftable.contains(&e.id),
                Craftable::NotCraftable => {
                    self.selected.contains(&e.id) && !self.craftable.contains(&e.id)
                }
            })
            .cloned()
            .collect()
    }
}

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct ClientRecipeBook {
    known: JavaIntMap<Arc<RecipeDisplayEntry>>,
    highlight: HashSet<i32>,
    settings: RecipeBookSettings,
    /// Every collection, and each tab's by their place in it.
    pub collections: Vec<RecipeCollection>,
    by_tab: HashMap<Tab, Vec<usize>>,
    /// A new number for each `rebuildCollections` (a collection kept from before it
    /// is no longer the book's).
    pub generation: u64,
}

impl ClientRecipeBook {
    pub fn add(&mut self, entry: RecipeDisplayEntry) {
        self.known.put(entry.id, Arc::new(entry));
    }

    pub fn remove(&mut self, id: i32) {
        self.known.remove(id);
        self.highlight.remove(&id);
    }

    pub fn clear(&mut self) {
        self.known.clear();
        self.highlight.clear();
    }

    pub fn will_highlight(&self, id: i32) -> bool {
        self.highlight.contains(&id)
    }

    pub fn remove_highlight(&mut self, id: i32) {
        self.highlight.remove(&id);
    }

    pub fn add_highlight(&mut self, id: i32) {
        self.highlight.insert(id);
    }

    pub fn known_len(&self) -> usize {
        self.known.entries.len()
    }

    pub fn settings(&self) -> RecipeBookSettings {
        self.settings
    }

    pub fn set_settings(&mut self, s: RecipeBookSettings) {
        self.settings = s;
    }

    pub fn is_open(&self, t: RecipeBookType) -> bool {
        self.settings.get(t).open
    }

    pub fn set_open(&mut self, t: RecipeBookType, open: bool) {
        self.settings.get_mut(t).open = open;
    }

    pub fn is_filtering(&self, t: RecipeBookType) -> bool {
        self.settings.get(t).filtering
    }

    pub fn set_filtering(&mut self, t: RecipeBookType, filtering: bool) {
        self.settings.get_mut(t).filtering = filtering;
    }

    /// `rebuildCollections` (`categorizeAndGroupRecipes`): the known recipes in the
    /// map's order, each alone or with its group's (a group is placed where its first
    /// recipe comes), by category; a search tab takes its categories' in turn.
    pub fn rebuild_collections(&mut self) {
        let mut by_category: HashMap<i32, Vec<Vec<Arc<RecipeDisplayEntry>>>> = HashMap::new();
        let mut groups: HashMap<(i32, i32), (usize, usize)> = HashMap::new();
        let mut order: Vec<i32> = Vec::new();
        for e in self.known.values() {
            let lists = by_category.entry(e.category).or_insert_with(|| {
                order.push(e.category);
                Vec::new()
            });
            match e.group {
                None => lists.push(vec![e.clone()]),
                Some(g) => match groups.get(&(e.category, g)) {
                    Some(&(_, i)) => lists[i].push(e.clone()),
                    None => {
                        groups.insert((e.category, g), (0, lists.len()));
                        lists.push(vec![e.clone()]);
                    }
                },
            }
        }
        self.collections.clear();
        self.by_tab.clear();
        for c in order {
            let lists = by_category.remove(&c).unwrap_or_default();
            let start = self.collections.len();
            self.collections
                .extend(lists.into_iter().map(RecipeCollection::new));
            self.by_tab
                .insert(Tab::Category(c), (start..self.collections.len()).collect());
        }
        for t in RecipeBookType::ALL {
            let search = Tab::Search(t);
            let all = search
                .included()
                .iter()
                .flat_map(|c| {
                    self.by_tab
                        .get(&Tab::Category(*c))
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            self.by_tab.insert(search, all);
        }
        self.generation += 1;
    }

    /// `getCollection`: a tab's collections, by their place in [`Self::collections`].
    pub fn collection(&self, tab: Tab) -> &[usize] {
        self.by_tab.get(&tab).map_or(&[], Vec::as_slice)
    }
}

/// `StackedItemContents`: how many of each item there are to make recipes from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StackedItemContents {
    amounts: HashMap<i32, i32>,
}

impl StackedItemContents {
    pub fn clear(&mut self) {
        self.amounts.clear();
    }

    /// `accountSimpleStack` (`Inventory.isUsableForCrafting`: not damaged, not
    /// enchanted, not named).
    pub fn account_simple_stack(&mut self, s: &Stack) {
        if !s.is_damaged() && s.c.enchantments.is_empty() && s.c.custom_name.is_none() {
            self.account_stack(s);
        }
    }

    /// `accountStack`: up to the stack's own size.
    pub fn account_stack(&mut self, s: &Stack) {
        if !s.is_empty() {
            *self.amounts.entry(s.item).or_insert(0) += s.count.min(s.max_stack_size());
        }
    }

    /// `StackedContents.tryPick` of one of each ingredient: whether each can have an
    /// item of its own (an item counted `n` times serves up to `n` ingredients).
    /// Vanilla finds it with augmenting paths over the items it holds; so does this.
    pub fn can_craft(&self, ingredients: &[&dyn Fn(i32) -> bool]) -> bool {
        let items: Vec<(i32, i32)> = {
            let mut v: Vec<(i32, i32)> = self
                .amounts
                .iter()
                .filter(|&(&item, &n)| n > 0 && ingredients.iter().any(|f| f(item)))
                .map(|(&i, &n)| (i, n))
                .collect();
            v.sort();
            v
        };
        let n = ingredients.len();
        let edges: Vec<Vec<usize>> = (0..n)
            .map(|g| {
                (0..items.len())
                    .filter(|&i| ingredients[g](items[i].0))
                    .collect()
            })
            .collect();
        let mut used = vec![0i32; items.len()];
        let mut owner: Vec<Option<usize>> = vec![None; n];
        // Each ingredient in turn finds an item with room, or takes one from an
        // ingredient that can go elsewhere.
        fn augment(
            g: usize,
            edges: &[Vec<usize>],
            items: &[(i32, i32)],
            used: &mut [i32],
            owner: &mut [Option<usize>],
            seen: &mut [bool],
        ) -> bool {
            for &i in &edges[g] {
                if seen[i] {
                    continue;
                }
                seen[i] = true;
                if used[i] < items[i].1 {
                    used[i] += 1;
                    owner[g] = Some(i);
                    return true;
                }
                for h in 0..owner.len() {
                    if owner[h] == Some(i) && h != g {
                        let before = owner[h];
                        owner[h] = None;
                        used[i] -= 1;
                        if augment(h, edges, items, used, owner, seen) {
                            used[i] += 1;
                            owner[g] = Some(i);
                            return true;
                        }
                        owner[h] = before;
                        used[i] += 1;
                    }
                }
            }
            false
        }
        for g in 0..n {
            let mut seen = vec![false; items.len()];
            if !augment(g, &edges, &items, &mut used, &mut owner, &mut seen) {
                return false;
            }
        }
        true
    }

    /// `RecipeDisplayEntry.canCraft`: never without requirements.
    pub fn can_craft_entry(
        &self,
        e: &RecipeDisplayEntry,
        item_tags: Option<&HashMap<String, Vec<i32>>>,
    ) -> bool {
        let Some(reqs) = &e.crafting_requirements else {
            return false;
        };
        let sets: Vec<Holders> = reqs.iter().map(Holders::from_network).collect();
        let tests: Vec<Box<dyn Fn(i32) -> bool + '_>> = sets
            .iter()
            .map(|h| {
                Box::new(move |item: i32| h.contains(item, "", item_tags))
                    as Box<dyn Fn(i32) -> bool>
            })
            .collect();
        let refs: Vec<&dyn Fn(i32) -> bool> = tests.iter().map(|b| b.as_ref()).collect();
        self.can_craft(&refs)
    }
}

/// What resolving a slot display reads (`SlotDisplayContext`): the items and their
/// tags.
#[derive(Debug, Clone, Copy)]
pub struct Resolve<'a> {
    pub items: &'a Items,
    pub item_tags: Option<&'a HashMap<String, Vec<i32>>>,
}

impl Resolve<'_> {
    /// `SlotDisplay.resolveForStacks`. A dyed demonstration's targets, a trim's and a
    /// potion's are shown as their plain items (the client keeps no dye mixing, trims or
    /// potion list for them here).
    pub fn stacks(&self, d: &SlotDisplay) -> Vec<Stack> {
        let mut out = Vec::new();
        self.resolve(d, &mut out, 0);
        out
    }

    fn resolve(&self, d: &SlotDisplay, out: &mut Vec<Stack>, depth: u32) {
        if depth > 16 {
            return;
        }
        let items = self.items;
        match d {
            SlotDisplay::Empty => {}
            SlotDisplay::AnyFuel => {
                // `componentLookup().findAll(COOKING_FUEL)`: the items in registry order.
                let mut id = 0u32;
                while ruthenium_data::v26_3::registries::Item::from_id(id).is_some() {
                    let s = items.new_stack(id as i32, 1);
                    if s.c.cooking_fuel {
                        out.push(s);
                    }
                    id += 1;
                }
            }
            SlotDisplay::Item(id) => out.push(items.new_stack(*id, 1)),
            SlotDisplay::ItemStack(s) => out.push(items.stack(s)),
            SlotDisplay::Tag(set) => out.extend(
                Holders::from_network(set)
                    .entries(self.item_tags, &[])
                    .into_iter()
                    .map(|id| items.new_stack(id, 1)),
            ),
            SlotDisplay::WithRemainder { input, .. } => self.resolve(input, out, depth + 1),
            SlotDisplay::Composite(parts) => {
                for p in parts {
                    self.resolve(p, out, depth + 1);
                }
            }
            SlotDisplay::OnlyWithComponent(source, _) | SlotDisplay::WithAnyPotion(source) => {
                self.resolve(source, out, depth + 1)
            }
            SlotDisplay::Dyed { target, .. } => {
                let mut t = Vec::new();
                self.resolve(target, &mut t, depth + 1);
                out.extend(t.into_iter().take(16));
            }
            SlotDisplay::SmithingTrim { base, .. } => {
                let mut t = Vec::new();
                self.resolve(base, &mut t, depth + 1);
                out.extend(t.into_iter().take(16));
            }
        }
    }

    /// `RecipeDisplayEntry.resultItems`.
    pub fn result_items(&self, e: &RecipeDisplayEntry) -> Vec<Stack> {
        self.stacks(e.display.result())
    }
}

/// An ingredient's holder set as an item test (`Ingredient.acceptsItem`).
pub fn accepts(set: &HolderSet, item: i32, item_tags: Option<&HashMap<String, Vec<i32>>>) -> bool {
    Holders::from_network(set).contains(item, "", item_tags)
}

/// `PlaceRecipeHelper.placeRecipe`: where each of a recipe's entries goes in a grid,
/// as (entry, grid index, x, y); a recipe narrower or shorter than half the grid is
/// centred.
pub fn place_recipe(
    grid_width: i32,
    grid_height: i32,
    recipe_width: i32,
    recipe_height: i32,
    entries: usize,
) -> Vec<(usize, i32, i32, i32)> {
    let mut out = Vec::new();
    let mut next = 0;
    let mut grid_index = 0;
    let mut y = 0;
    while y < grid_height {
        let centre = (recipe_height as f32) < grid_height as f32 / 2.0;
        let start = (grid_height as f32 / 2.0 - recipe_height as f32 / 2.0).floor() as i32;
        if centre && start > y {
            grid_index += grid_width;
            y += 1;
        }
        for x in 0..grid_width {
            if next >= entries {
                return out;
            }
            let centre = (recipe_width as f32) < grid_width as f32 / 2.0;
            let start = (grid_width as f32 / 2.0 - recipe_width as f32 / 2.0).floor() as i32;
            let mut total = recipe_width;
            let mut add = x < recipe_width;
            if centre {
                total = start + recipe_width;
                add = start <= x && x < start + recipe_width;
            }
            if add {
                out.push((next, grid_index, x, y));
                next += 1;
            } else if total == x {
                grid_index += grid_width - x;
                break;
            }
            grid_index += 1;
        }
        y += 1;
    }
    out
}
