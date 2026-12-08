//! The recipe book's widget on the inventory, crafting table and furnace screens
//! (`RecipeBookComponent` with `CraftingRecipeBookComponent` and
//! `FurnaceRecipeBookComponent`, `RecipeBookPage`, `RecipeButton`,
//! `RecipeBookTabButton`, `OverlayRecipeComponent`, `GhostSlots`), and what
//! `AbstractRecipeBookScreen` adds to the screen: the book's button, the window moved
//! aside while the book shows, and the book taking clicks, keys and text first.
//!
//! The game thread runs it with the screen; drawing reads [`BookView`].

use std::collections::HashSet;

use ruthenium_protocol::packets::play;
use ruthenium_protocol::recipe::{RecipeBookType, RecipeDisplay};

use super::{ClientRecipeBook, Craftable, RecipeCollection, Resolve, StackedItemContents, Tab};
use crate::item::Stack;
use crate::menu::Kind;
use crate::menu::creative::edit_box::{EditBox, KeyPress};

/// `RecipeBookComponent.IMAGE_WIDTH`, `IMAGE_HEIGHT`.
pub const IMAGE_WIDTH: i32 = 147;
pub const IMAGE_HEIGHT: i32 = 166;
/// `OFFSET_X_POSITION`.
const OFFSET_X: i32 = 86;
/// `RecipeBookPage.ITEMS_PER_PAGE`.
const PER_PAGE: usize = 20;
/// `RecipeButton.ANIMATION_TIME`, `RecipeBookTabButton.ANIMATION_TIME`.
const ANIMATION_TIME: f32 = 15.0;
/// `TICKS_TO_SWAP_SLOT`.
const TICKS_TO_SWAP: f32 = 30.0;
/// SDL's Enter, Space and the keypad's Enter (`InputWithModifiers.isSelection`).
const SELECTION_KEYS: [u32; 3] = [40, 44, 88];

/// The screens with a recipe book: a crafting grid's (the inventory's 2x2, the crafting
/// table's 3x3) or a furnace kind's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookKind {
    /// `InventoryScreen`.
    Inventory,
    /// `CraftingScreen`.
    Crafting,
    /// `FurnaceScreen`, `BlastFurnaceScreen`, `SmokerScreen`.
    Furnace(RecipeBookType),
}

impl BookKind {
    pub fn of(kind: Kind) -> Option<BookKind> {
        Some(match kind {
            Kind::Inventory => BookKind::Inventory,
            Kind::Crafting => BookKind::Crafting,
            Kind::Furnace => BookKind::Furnace(RecipeBookType::Furnace),
            Kind::BlastFurnace => BookKind::Furnace(RecipeBookType::BlastFurnace),
            Kind::Smoker => BookKind::Furnace(RecipeBookType::Smoker),
            _ => return None,
        })
    }

    /// `RecipeBookMenu.getRecipeBookType`.
    pub fn book_type(self) -> RecipeBookType {
        match self {
            BookKind::Inventory | BookKind::Crafting => RecipeBookType::Crafting,
            BookKind::Furnace(t) => t,
        }
    }

    pub fn is_furnace(self) -> bool {
        matches!(self, BookKind::Furnace(_))
    }

    /// The crafting grid's size (`getGridWidth`, `getGridHeight`).
    fn grid(self) -> (i32, i32) {
        match self {
            BookKind::Inventory => (2, 2),
            BookKind::Crafting => (3, 3),
            BookKind::Furnace(_) => (1, 1),
        }
    }

    /// The menu's result slot (`getResultSlot`).
    pub fn result_slot(self) -> usize {
        match self {
            BookKind::Furnace(_) => 2,
            _ => 0,
        }
    }

    /// `isCraftingSlot`: the result and the grid, or a furnace's three.
    pub fn is_crafting_slot(self, slot: usize) -> bool {
        match self {
            BookKind::Inventory => slot <= 4,
            BookKind::Crafting => slot <= 9,
            BookKind::Furnace(_) => slot <= 2,
        }
    }

    /// The slots `fillCraftSlotsStackedContents` counts: the grid (each as
    /// `accountSimpleStack`), or the furnace's container (as `accountStack`).
    pub fn craft_slots(self) -> std::ops::Range<usize> {
        match self {
            BookKind::Inventory => 1..5,
            BookKind::Crafting => 1..10,
            BookKind::Furnace(_) => 0..3,
        }
    }

    /// `getRecipeBookButtonPosition` for the window at `left` on a GUI `height` tall.
    pub fn toggle_position(self, left: i32, height: i32) -> (i32, i32) {
        match self {
            BookKind::Inventory => (left + 104, height / 2 - 22),
            BookKind::Crafting => (left + 5, height / 2 - 49),
            BookKind::Furnace(_) => (left + 20, height / 2 - 49),
        }
    }

    /// `isBiggerResultSlot` (not the inventory's).
    pub fn big_result(self) -> bool {
        self != BookKind::Inventory
    }

    /// The tabs (`TabInfo`): each one's category and its icons' items.
    pub fn tabs(self) -> Vec<(Tab, Vec<&'static str>)> {
        use super::category::*;
        let search = (Tab::Search(self.book_type()), vec!["minecraft:compass"]);
        let c = Tab::Category;
        let mut tabs = vec![search];
        tabs.extend(match self.book_type() {
            RecipeBookType::Crafting => vec![
                (
                    c(CRAFTING_EQUIPMENT),
                    vec!["minecraft:iron_axe", "minecraft:golden_sword"],
                ),
                (c(CRAFTING_BUILDING_BLOCKS), vec!["minecraft:bricks"]),
                (
                    c(CRAFTING_MISC),
                    vec!["minecraft:lava_bucket", "minecraft:apple"],
                ),
                (c(CRAFTING_REDSTONE), vec!["minecraft:redstone"]),
            ],
            RecipeBookType::Furnace => vec![
                (c(FURNACE_FOOD), vec!["minecraft:porkchop"]),
                (c(FURNACE_BLOCKS), vec!["minecraft:stone"]),
                (
                    c(FURNACE_MISC),
                    vec!["minecraft:lava_bucket", "minecraft:emerald"],
                ),
            ],
            RecipeBookType::BlastFurnace => vec![
                (c(BLAST_FURNACE_BLOCKS), vec!["minecraft:redstone_ore"]),
                (
                    c(BLAST_FURNACE_MISC),
                    vec!["minecraft:iron_shovel", "minecraft:golden_leggings"],
                ),
            ],
            RecipeBookType::Smoker => vec![(c(SMOKER_FOOD), vec!["minecraft:porkchop"])],
        });
        tabs
    }

    /// `getRecipeFilterName`: the filter button's tooltip while it filters.
    pub fn filter_name(self) -> &'static str {
        match self.book_type() {
            RecipeBookType::Crafting => "gui.recipebook.toggleRecipes.craftable",
            RecipeBookType::Furnace => "gui.recipebook.toggleRecipes.smeltable",
            RecipeBookType::BlastFurnace => "gui.recipebook.toggleRecipes.blastable",
            RecipeBookType::Smoker => "gui.recipebook.toggleRecipes.smokable",
        }
    }

    /// `selectMatchingRecipes`' selector: what a crafting grid of this size can show
    /// (`canDisplay`), or a furnace's recipes.
    fn shows(self, d: &RecipeDisplay) -> bool {
        let (w, h) = self.grid();
        match (self, d) {
            (BookKind::Furnace(_), RecipeDisplay::Furnace { .. }) => true,
            (BookKind::Furnace(_), _) => false,
            (_, RecipeDisplay::Shaped { width, height, .. }) => w >= *width && h >= *height,
            (_, RecipeDisplay::Shapeless { ingredients, .. }) => {
                (w * h) as usize >= ingredients.len()
            }
            _ => false,
        }
    }
}

/// What the book reads and does around it.
pub struct Env<'a> {
    pub book: &'a mut ClientRecipeBook,
    pub resolve: Resolve<'a>,
    /// The player's inventory (`Inventory.items`: the 36 of the main inventory).
    pub inventory: &'a [Stack],
    /// The open menu's slots' stacks.
    pub menu_stacks: &'a [Stack],
    pub container_id: i32,
    pub spectator: bool,
    /// The recipe search (`searchTrees().recipes().search`): the collections, by their
    /// place in the book, whose results' names or ids match the text (lower case).
    pub search: &'a mut dyn FnMut(&ClientRecipeBook, &str) -> HashSet<usize>,
    /// Packets to send, in order.
    pub sent: Vec<Vec<u8>>,
}

impl std::fmt::Debug for Env<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Env")
            .field("container_id", &self.container_id)
            .field("spectator", &self.spectator)
            .field("sent", &self.sent.len())
            .finish_non_exhaustive()
    }
}

/// A recipe button's recipes, resolved (`RecipeButton.ResolvedEntry`).
#[derive(Debug, Clone, PartialEq)]
struct Resolved {
    id: i32,
    items: Vec<Stack>,
}

/// `RecipeButton`.
#[derive(Debug, Clone, Default)]
struct RecipeButton {
    visible: bool,
    x: i32,
    y: i32,
    /// The collection's place in the book.
    collection: usize,
    entries: Vec<Resolved>,
    same_result: bool,
    animation: f32,
}

/// `OverlayRecipeComponent.OverlayRecipeButton`: a recipe and its ingredients' places
/// in the little grid (`Pos`).
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayButton {
    pub x: i32,
    pub y: i32,
    pub recipe: i32,
    pub craftable: bool,
    pub ingredients: Vec<(i32, i32, Vec<Stack>)>,
}

/// `OverlayRecipeComponent`.
#[derive(Debug, Clone, Default)]
struct Overlay {
    visible: bool,
    x: i32,
    y: i32,
    collection: Option<usize>,
    buttons: Vec<OverlayButton>,
    last_clicked: Option<i32>,
}

/// `RecipeBookTabButton`.
#[derive(Debug, Clone)]
struct TabButton {
    tab: Tab,
    icons: Vec<&'static str>,
    x: i32,
    y: i32,
    visible: bool,
    animation: f32,
}

/// A collection kept from a click (`lastRecipeCollection`): the book's, while the book
/// is of the same generation, else what it was then.
#[derive(Debug, Clone)]
struct KeptCollection {
    generation: u64,
    index: usize,
    copy: RecipeCollection,
}

/// `GhostSlots.GhostSlot` for a menu slot.
#[derive(Debug, Clone, PartialEq)]
pub struct GhostSlot {
    pub slot: usize,
    pub items: Vec<Stack>,
    pub result: bool,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct RecipeBook {
    pub kind: BookKind,
    width: i32,
    height: i32,
    narrow: bool,
    visible: bool,
    x_offset: i32,
    /// `time`: frame time in ticks while the book shows; the slots' items change every
    /// 30.
    time: f32,
    last_placed: Option<i32>,
    ghost: Vec<GhostSlot>,
    tabs: Vec<TabButton>,
    selected_tab: usize,
    search: Option<EditBox>,
    last_search: String,
    last_recipe: Option<(i32, KeptCollection)>,
    contents: StackedItemContents,
    /// What the inventory held when the contents were counted (`timesInventoryChanged`).
    inventory_seen: Vec<(i32, i32)>,
    ignore_text_input: bool,
    // `RecipeBookPage`.
    page_collections: Vec<usize>,
    total_pages: usize,
    current_page: usize,
    buttons: Vec<RecipeButton>,
    overlay: Overlay,
    filtering_shown: bool,
    /// `InventoryScreen.buttonClicked`: the book's button took the press, so its release
    /// goes no further.
    pub button_clicked: bool,
}

/// A recipe button as drawn: its sprite, the stack it shows (with another under it when
/// all its recipes show the same), and how far its highlight's bounce has come.
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonView {
    pub x: i32,
    pub y: i32,
    pub craftable: bool,
    pub many: bool,
    pub stack: Stack,
    pub under: Option<Stack>,
    /// The bounce's scale (1 when still).
    pub squeeze: f32,
}

/// A tab as drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct TabView {
    pub x: i32,
    pub y: i32,
    pub selected: bool,
    pub icons: Vec<Stack>,
    pub squeeze: f32,
}

/// What the screen reads of the book: whether it shows, whether it covers the window,
/// and its selected tab's corner (`AbstractRecipeBookScreen.isHovering`,
/// `hasClickedOutside`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub visible: bool,
    pub covers: bool,
    pub tab: Option<(i32, i32)>,
}

impl Area {
    /// `RecipeBookComponent.hasClickedOutside`: outside the window, not over the book
    /// beside it nor its selected tab.
    pub fn clicked_outside(
        &self,
        mx: f64,
        my: f64,
        left: i32,
        top: i32,
        image_width: i32,
        image_height: i32,
    ) -> bool {
        if !self.visible {
            return true;
        }
        let (l, t) = (f64::from(left), f64::from(top));
        let outside = mx < l
            || my < t
            || mx >= l + f64::from(image_width)
            || my >= t + f64::from(image_height);
        let on_book =
            l - f64::from(IMAGE_WIDTH) < mx && mx < l && t < my && my < t + f64::from(image_height);
        let on_tab = self
            .tab
            .is_some_and(|(x, y)| over(x, y, 35, 27, mx.floor(), my.floor()));
        outside && !on_book && !on_tab
    }
}

/// What drawing needs of the book.
#[derive(Debug, Clone, PartialEq)]
pub struct BookView {
    pub kind: BookKind,
    /// The book's button: where, 20 by 18.
    pub toggle: (i32, i32),
    pub visible: bool,
    /// The book covers the window (a GUI under 379 wide).
    pub narrow: bool,
    /// The book's corner (`getXOrigin`, `getYOrigin`).
    pub x: i32,
    pub y: i32,
    pub search_value: String,
    pub search_cursor: usize,
    pub search_highlight: usize,
    pub search_focused: bool,
    pub search_focused_at: std::time::Instant,
    pub tabs: Vec<TabView>,
    pub filtering: bool,
    pub buttons: Vec<ButtonView>,
    /// The page and the pages, when there is more than one.
    pub pages: Option<(usize, usize)>,
    pub forward: bool,
    pub back: bool,
    /// The alternatives' overlay: its corner, size and buttons.
    pub overlay: Option<(i32, i32, i32, i32, Vec<OverlayButton>)>,
    pub ghost: Vec<(usize, Stack, bool)>,
    /// The hovered recipe button's stack and whether it has more recipes (its tooltip),
    /// when the overlay doesn't show.
    pub hovered: Option<(Stack, bool)>,
    /// `SlotSelectTime.currentIndex`: which of a slot's items shows (the overlay's).
    pub slot_index: usize,
}

impl RecipeBook {
    /// `AbstractRecipeBookScreen.init`'s part: the book on a GUI of `width` by
    /// `height`, shown if the book says so.
    pub fn new(kind: BookKind, width: i32, height: i32, env: &mut Env<'_>) -> RecipeBook {
        let mut b = RecipeBook::placeholder(kind);
        b.init(width, height, env);
        b
    }

    /// `init` (again on a resize): `widthTooNarrow` under 379, shown as the book says.
    pub fn init(&mut self, width: i32, height: i32, env: &mut Env<'_>) {
        self.width = width;
        self.height = height;
        self.narrow = width < 379;
        self.inventory_seen = seen(env.inventory);
        self.visible = env.book.is_open(self.kind.book_type());
        if self.visible {
            self.init_visuals(env);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// A book not yet laid out, to `init` with what it reads.
    pub fn placeholder(kind: BookKind) -> RecipeBook {
        RecipeBook {
            kind,
            width: 0,
            height: 0,
            narrow: false,
            visible: false,
            x_offset: 0,
            time: 0.0,
            last_placed: None,
            ghost: Vec::new(),
            tabs: Vec::new(),
            selected_tab: 0,
            search: None,
            last_search: String::new(),
            last_recipe: None,
            contents: StackedItemContents::default(),
            inventory_seen: Vec::new(),
            ignore_text_input: false,
            page_collections: Vec::new(),
            total_pages: 0,
            current_page: 0,
            buttons: vec![RecipeButton::default(); PER_PAGE],
            overlay: Overlay::default(),
            filtering_shown: false,
            button_clicked: false,
        }
    }

    /// The book shows over the window (a narrow GUI): the window's slots can't be
    /// pointed at, and a press anywhere is the book's.
    pub fn covers_window(&self) -> bool {
        self.visible && self.narrow
    }

    /// What the screen reads of the book.
    pub fn area(&self) -> Area {
        Area {
            visible: self.visible,
            covers: self.covers_window(),
            tab: self
                .tabs
                .get(self.selected_tab)
                .filter(|t| t.visible)
                .map(|t| (t.x, t.y)),
        }
    }

    /// `updateScreenPosition`: the window's left edge, moved right while the book shows
    /// beside it.
    pub fn screen_left(&self, image_width: i32) -> i32 {
        if self.visible && !self.narrow {
            177 + (self.width - image_width - 200) / 2
        } else {
            (self.width - image_width) / 2
        }
    }

    fn x_origin(&self) -> i32 {
        (self.width - IMAGE_WIDTH) / 2 - self.x_offset
    }

    fn y_origin(&self) -> i32 {
        (self.height - IMAGE_HEIGHT) / 2
    }

    fn is_offset(&self) -> bool {
        self.x_offset == OFFSET_X
    }

    fn filtering(&self, env: &Env<'_>) -> bool {
        env.book.is_filtering(self.kind.book_type())
    }

    /// `SlotSelectTime.currentIndex`.
    fn slot_index(&self) -> i32 {
        (self.time / TICKS_TO_SWAP).floor() as i32
    }

    /// `initVisuals`.
    fn init_visuals(&mut self, env: &mut Env<'_>) {
        let filtering = self.filtering(env);
        self.x_offset = if self.narrow { 0 } else { OFFSET_X };
        self.count_contents(env);
        let old = self.search.as_ref().map(EditBox::value).unwrap_or_default();
        let mut search = EditBox::new(50);
        search.set_value(&old);
        self.search = Some(search);
        let (xo, yo) = (self.x_origin(), self.y_origin());
        for (i, b) in self.buttons.iter_mut().enumerate() {
            b.x = xo + 11 + 25 * (i as i32 % 5);
            b.y = yo + 31 + 25 * (i as i32 / 5);
        }
        let selected = self.tabs.get(self.selected_tab).map(|t| t.tab);
        self.tabs = self
            .kind
            .tabs()
            .into_iter()
            .map(|(tab, icons)| TabButton {
                tab,
                icons,
                x: 0,
                y: 0,
                visible: true,
                animation: 0.0,
            })
            .collect();
        self.selected_tab = selected
            .and_then(|s| self.tabs.iter().position(|t| t.tab == s))
            .unwrap_or(0);
        self.select_matching_recipes(env);
        self.update_tabs(filtering, env);
        self.update_collections(false, filtering, env);
    }

    /// The inventory and the menu's grid counted again.
    fn count_contents(&mut self, env: &Env<'_>) {
        self.contents.clear();
        for s in env.inventory {
            self.contents.account_simple_stack(s);
        }
        for i in self.kind.craft_slots() {
            if let Some(s) = env.menu_stacks.get(i) {
                if self.kind.is_furnace() {
                    self.contents.account_stack(s);
                } else {
                    self.contents.account_simple_stack(s);
                }
            }
        }
    }

    /// `toggleVisibility` from the book's button.
    pub fn toggle(&mut self, env: &mut Env<'_>) {
        self.set_visible(!self.visible, env);
    }

    /// `setVisible`: the book's setting follows, and the server is told.
    fn set_visible(&mut self, visible: bool, env: &mut Env<'_>) {
        if visible {
            self.init_visuals(env);
        }
        self.visible = visible;
        env.book.set_open(self.kind.book_type(), visible);
        if !visible {
            self.overlay.visible = false;
        }
        self.send_settings(env);
    }

    /// `sendUpdateSettings`.
    fn send_settings(&self, env: &mut Env<'_>) {
        let t = self.kind.book_type();
        let s = env.book.settings().get(t);
        env.sent
            .push(play::recipe_book_change_settings(t, s.open, s.filtering));
    }

    /// `slotClicked`: a click on the grid or the result forgets the ghost recipe.
    pub fn slot_clicked(&mut self, slot: usize, env: &mut Env<'_>) {
        if self.kind.is_crafting_slot(slot) {
            self.last_placed = None;
            self.ghost.clear();
            if self.visible {
                self.update_stacked_contents(env);
            }
        }
    }

    /// `selectMatchingRecipes` over every tab's collections.
    fn select_matching_recipes(&mut self, env: &mut Env<'_>) {
        let kind = self.kind;
        let tags = env.resolve.item_tags;
        for t in &self.tabs {
            let ids: Vec<usize> = env.book.collection(t.tab).to_vec();
            for i in ids {
                if let Some(c) = env.book.collections.get_mut(i) {
                    c.select_recipes(&self.contents, tags, &|d| kind.shows(d));
                }
            }
        }
    }

    /// `updateCollections`.
    fn update_collections(&mut self, reset_page: bool, filtering: bool, env: &mut Env<'_>) {
        let Some(tab) = self.tabs.get(self.selected_tab).map(|t| t.tab) else {
            return;
        };
        let mut list: Vec<usize> = env
            .book
            .collection(tab)
            .iter()
            .copied()
            .filter(|&i| env.book.collections[i].has_any_selected())
            .collect();
        let text = self.search.as_ref().map(EditBox::value).unwrap_or_default();
        if !text.is_empty() {
            let hits = (env.search)(env.book, &java_lower(&text));
            list.retain(|i| hits.contains(i));
        }
        if filtering {
            list.retain(|&i| env.book.collections[i].has_craftable());
        }
        // `RecipeBookPage.updateCollections`.
        self.total_pages = list.len().div_ceil(PER_PAGE);
        self.page_collections = list;
        self.filtering_shown = filtering;
        if self.total_pages <= self.current_page || reset_page {
            self.current_page = 0;
        }
        self.update_buttons_for_page(env);
    }

    /// `updateButtonsForPage` (`RecipeButton.init`): a recipe that shows for the first
    /// time loses its highlight, and its button bounces.
    fn update_buttons_for_page(&mut self, env: &mut Env<'_>) {
        let start = PER_PAGE * self.current_page;
        let status = if self.filtering_shown {
            Craftable::Craftable
        } else {
            Craftable::Any
        };
        for i in 0..PER_PAGE {
            let Some(&c) = self.page_collections.get(start + i) else {
                self.buttons[i].visible = false;
                continue;
            };
            let fitting = env.book.collections[c].selected_recipes(status);
            let entries: Vec<Resolved> = fitting
                .iter()
                .map(|e| Resolved {
                    id: e.id,
                    items: env.resolve.result_items(e),
                })
                .collect();
            let b = &mut self.buttons[i];
            b.collection = c;
            b.same_result = same_result(&entries);
            b.entries = entries;
            b.visible = true;
            let shown: Vec<i32> = fitting
                .iter()
                .map(|e| e.id)
                .filter(|&id| env.book.will_highlight(id))
                .collect();
            if !shown.is_empty() {
                for id in shown {
                    // `LocalPlayer.removeRecipeHighlight`.
                    if env.book.will_highlight(id) {
                        env.book.remove_highlight(id);
                        env.sent.push(play::recipe_book_seen_recipe(id));
                    }
                }
                b.animation = ANIMATION_TIME;
            }
        }
    }

    /// `updateTabs`: the search tab always, the others with anything to show, in a
    /// column left of the book; a tab whose recipes are highlighted bounces.
    fn update_tabs(&mut self, filtering: bool, env: &Env<'_>) {
        let x = (self.width - IMAGE_WIDTH) / 2 - self.x_offset - 30;
        let y = (self.height - IMAGE_HEIGHT) / 2 + 3;
        let mut index = 0;
        let status = if filtering {
            Craftable::Craftable
        } else {
            Craftable::Any
        };
        for t in &mut self.tabs {
            if let Tab::Search(_) = t.tab {
                t.visible = true;
                (t.x, t.y) = (x, y + 27 * index);
                index += 1;
                continue;
            }
            let ids = env.book.collection(t.tab);
            t.visible = ids
                .iter()
                .any(|&i| env.book.collections[i].has_any_selected());
            if t.visible {
                (t.x, t.y) = (x, y + 27 * index);
                index += 1;
                // `startAnimation`.
                let highlighted = ids.iter().any(|&i| {
                    env.book.collections[i]
                        .selected_recipes(status)
                        .iter()
                        .any(|e| env.book.will_highlight(e.id))
                });
                if highlighted {
                    t.animation = ANIMATION_TIME;
                }
            }
        }
    }

    /// `tick` (`containerTick`): the book follows its setting, and counts the
    /// inventory again when it changed.
    pub fn tick(&mut self, env: &mut Env<'_>) {
        let should = env.book.is_open(self.kind.book_type());
        if self.visible != should {
            self.set_visible(should, env);
        }
        if self.visible {
            let now = seen(env.inventory);
            if now != self.inventory_seen {
                self.update_stacked_contents(env);
                self.inventory_seen = now;
            }
        }
    }

    /// `updateStackedContents`.
    fn update_stacked_contents(&mut self, env: &mut Env<'_>) {
        self.count_contents(env);
        self.select_matching_recipes(env);
        let filtering = self.filtering(env);
        self.update_collections(false, filtering, env);
    }

    /// `recipesUpdated`: the book's recipes changed.
    pub fn recipes_updated(&mut self, env: &mut Env<'_>) {
        self.select_matching_recipes(env);
        let filtering = self.filtering(env);
        self.update_tabs(filtering, env);
        if self.visible {
            self.update_collections(false, filtering, env);
        }
    }

    /// The frame's time (`extractRenderState`: `time += a`, the frame's ticks, unless
    /// Control is held), and the bounces wind down.
    pub fn advance(&mut self, ticks: f32, ctrl: bool) {
        if !self.visible {
            return;
        }
        if !ctrl {
            self.time += ticks;
        }
        for b in &mut self.buttons {
            if b.visible && b.animation > 0.0 {
                b.animation -= ticks;
            }
        }
        for t in &mut self.tabs {
            if t.visible && t.animation > 0.0 {
                t.animation -= ticks;
            }
        }
    }

    /// `mouseClicked` (SDL's buttons: 1 left, 3 right); whether the book took it.
    pub fn mouse_clicked(
        &mut self,
        button: u8,
        mx: f64,
        my: f64,
        shift: bool,
        env: &mut Env<'_>,
    ) -> bool {
        if !self.visible || env.spectator {
            return false;
        }
        let (xo, yo) = (self.x_origin(), self.y_origin());
        if let Some((recipe, collection)) = self.page_clicked(button, mx, my, xo, yo, env) {
            if let Some(recipe) = recipe {
                let Some(c) = collection else {
                    return true;
                };
                if !self.try_place_recipe(&c.copy_or(env.book), recipe, shift, env) {
                    return false;
                }
                self.last_recipe = Some((recipe, c));
                if !self.is_offset() {
                    self.set_visible(false, env);
                }
            }
            return true;
        }
        if let Some(search) = &mut self.search {
            let magnifier = over(xo + 8, yo + 13, 25, 14, mx.floor(), my.floor());
            let on_box = button == 1 && over(xo + 25, yo + 13, 81, 14, mx, my);
            if magnifier || on_box {
                search.set_focused(true);
                return true;
            }
            search.set_focused(false);
        }
        if button == 1 && over(xo + 110, yo + 12, 26, 16, mx, my) {
            // The filter button: `toggleFiltering`, `sendUpdateSettings`.
            let t = self.kind.book_type();
            let filtering = !env.book.is_filtering(t);
            env.book.set_filtering(t, filtering);
            self.send_settings(env);
            self.update_collections(false, filtering, env);
            return true;
        }
        if button == 1 {
            let hit = self
                .tabs
                .iter()
                .position(|t| t.visible && over(t.x, t.y, 35, 27, mx, my));
            if let Some(i) = hit {
                // `onTabButtonPress`.
                if i != self.selected_tab {
                    self.selected_tab = i;
                    let filtering = self.filtering(env);
                    self.update_collections(true, filtering, env);
                }
                return true;
            }
        }
        false
    }

    /// `RecipeBookPage.mouseClicked`: `None` if the page didn't take it, else the
    /// recipe clicked and its collection.
    #[allow(clippy::type_complexity)]
    fn page_clicked(
        &mut self,
        button: u8,
        mx: f64,
        my: f64,
        xo: i32,
        yo: i32,
        env: &mut Env<'_>,
    ) -> Option<(Option<i32>, Option<KeptCollection>)> {
        if self.overlay.visible {
            let hit = (button == 1)
                .then(|| {
                    self.overlay
                        .buttons
                        .iter()
                        .find(|b| over(b.x, b.y, 24, 24, mx, my))
                        .map(|b| b.recipe)
                })
                .flatten();
            return Some(match hit {
                Some(recipe) => {
                    self.overlay.last_clicked = Some(recipe);
                    let c = self.overlay.collection.map(|i| keep(env.book, i));
                    (Some(recipe), c)
                }
                None => {
                    self.overlay.visible = false;
                    (None, None)
                }
            });
        }
        let pages = self.total_pages;
        if button == 1 && pages > 1 {
            if self.current_page < pages - 1 && over(xo + 93, yo + 137, 12, 17, mx, my) {
                self.current_page += 1;
                self.update_buttons_for_page(env);
                return Some((None, None));
            }
            if self.current_page > 0 && over(xo + 38, yo + 137, 12, 17, mx, my) {
                self.current_page -= 1;
                self.update_buttons_for_page(env);
                return Some((None, None));
            }
        }
        if button != 1 && button != 3 {
            return None;
        }
        let i = self
            .buttons
            .iter()
            .position(|b| b.visible && over(b.x, b.y, 25, 25, mx, my))?;
        let b = &self.buttons[i];
        if button == 1 {
            let recipe = b.entries[(self.slot_index() as usize) % b.entries.len()].id;
            return Some((Some(recipe), Some(keep(env.book, b.collection))));
        }
        if b.entries.len() != 1 {
            let (bx, by, c) = (b.x, b.y, b.collection);
            self.overlay_init(
                c,
                bx,
                by,
                xo + IMAGE_WIDTH / 2,
                yo + 13 + IMAGE_HEIGHT / 2,
                env,
            );
        }
        Some((None, None))
    }

    /// `OverlayRecipeComponent.init`: the recipes that can be made first, then (unless
    /// filtering) the others, in rows of four (five past 16), kept near the book.
    fn overlay_init(&mut self, c: usize, bx: i32, by: i32, cx: i32, cy: i32, env: &Env<'_>) {
        let filtering = self.filtering_shown;
        let col = &env.book.collections[c];
        let craftable = col.selected_recipes(Craftable::Craftable);
        let other = if filtering {
            Vec::new()
        } else {
            col.selected_recipes(Craftable::NotCraftable)
        };
        let total = craftable.len() + other.len();
        let max_row = if total <= 16 { 4 } else { 5 };
        let rows = (total as f32 / max_row as f32).ceil() as i32;
        let (mut x, mut y) = (bx, by);
        let bw = 25.0f32;
        let right = (x + total.min(max_row) as i32 * 25) as f32;
        let max_left = (cx + 50) as f32;
        if right > max_left {
            x = (x as f32 - bw * ((right - max_left) / bw) as i32 as f32) as i32;
        }
        let bottom = (y + rows * 25) as f32;
        let max_bottom = (cy + 50) as f32;
        if bottom > max_bottom {
            y = (y as f32 - bw * ((bottom - max_bottom) / bw).ceil()) as i32;
        }
        let top = y as f32;
        let max_top = (cy - 100) as f32;
        if top < max_top {
            y = (y as f32 - bw * ((top - max_top) / bw).ceil()) as i32;
        }
        let furnace = self.kind.is_furnace();
        let buttons = craftable
            .iter()
            .map(|e| (e, true))
            .chain(other.iter().map(|e| (e, false)))
            .enumerate()
            .map(|(i, (e, can))| OverlayButton {
                x: x + 4 + 25 * (i % max_row) as i32,
                y: y + 5 + 25 * (i / max_row) as i32,
                recipe: e.id,
                craftable: can,
                ingredients: overlay_positions(&e.display, furnace, &env.resolve),
            })
            .collect();
        self.overlay = Overlay {
            visible: true,
            x,
            y,
            collection: Some(c),
            buttons,
            last_clicked: None,
        };
    }

    /// `tryPlaceRecipe`: the same recipe again that can't be made isn't asked for
    /// twice; else the server is asked to fill the grid with it (`useMaxItems` with
    /// Shift).
    fn try_place_recipe(
        &mut self,
        c: &RecipeCollection,
        recipe: i32,
        max: bool,
        env: &mut Env<'_>,
    ) -> bool {
        if !c.is_craftable(recipe) && self.last_placed == Some(recipe) {
            return false;
        }
        self.last_placed = Some(recipe);
        self.ghost.clear();
        env.sent
            .push(play::place_recipe(env.container_id, recipe, max));
        true
    }

    /// Whether the book takes a key (`keyPressed`), before the screen does: Escape
    /// closes a book over the window, the search box takes its keys (and while focused,
    /// every key but Escape), the chat key focuses it, and Enter or Space asks for the
    /// last recipe again.
    pub fn key_pressed(
        &mut self,
        k: &KeyPress,
        escape: bool,
        chat: bool,
        env: &mut Env<'_>,
    ) -> (bool, Option<String>) {
        self.ignore_text_input = false;
        if !self.visible || env.spectator {
            return (false, None);
        }
        if escape && !self.is_offset() {
            self.set_visible(false, env);
            return (true, None);
        }
        let Some(search) = &mut self.search else {
            return (false, None);
        };
        let (took, clip) = search.key_pressed(k);
        if took {
            self.check_search(env);
            return (true, clip);
        }
        if search.captures_input() && !escape {
            return (true, None);
        }
        if chat && !search.is_focused() {
            self.ignore_text_input = true;
            search.set_focused(true);
            return (true, None);
        }
        if SELECTION_KEYS.contains(&k.scancode)
            && let Some((recipe, c)) = self.last_recipe.clone()
        {
            let col = c.copy_or(env.book);
            return (self.try_place_recipe(&col, recipe, k.shift, env), None);
        }
        (false, None)
    }

    /// `keyReleased`.
    pub fn key_released(&mut self) {
        self.ignore_text_input = false;
    }

    /// `charTyped`: whether the search box took it.
    pub fn char_typed(&mut self, c: char, env: &mut Env<'_>) -> bool {
        if self.ignore_text_input || !self.visible || env.spectator {
            return false;
        }
        let Some(search) = &mut self.search else {
            return false;
        };
        if search.char_typed(c) {
            self.check_search(env);
            return true;
        }
        false
    }

    /// `capturesInput`: the search box is focused.
    pub fn captures_input(&self) -> bool {
        self.search.as_ref().is_some_and(EditBox::captures_input)
    }

    /// `checkSearchStringUpdate`.
    fn check_search(&mut self, env: &mut Env<'_>) {
        let text = java_lower(&self.search.as_ref().map(EditBox::value).unwrap_or_default());
        if text != self.last_search {
            let filtering = self.filtering(env);
            self.update_collections(false, filtering, env);
            self.last_search = text;
        }
    }

    /// `fillGhostRecipe`: the recipe the server couldn't place, shown in the grid.
    pub fn fill_ghost_recipe(&mut self, recipe: &RecipeDisplay, env: &Env<'_>) {
        self.ghost.clear();
        let r = &env.resolve;
        let kind = self.kind;
        self.ghost_set(kind.result_slot(), r.stacks(recipe.result()), true);
        match (kind, recipe) {
            (
                BookKind::Furnace(_),
                RecipeDisplay::Furnace {
                    ingredient, fuel, ..
                },
            ) => {
                self.ghost_set(0, r.stacks(ingredient), false);
                if env.menu_stacks.get(1).is_none_or(Stack::is_empty) {
                    self.ghost_set(1, r.stacks(fuel), false);
                }
            }
            (BookKind::Furnace(_), _) => {}
            (
                _,
                RecipeDisplay::Shaped {
                    width,
                    height,
                    ingredients,
                    ..
                },
            ) => {
                let (gw, gh) = kind.grid();
                for (e, index, _, _) in
                    super::place_recipe(gw, gh, *width, *height, ingredients.len())
                {
                    self.ghost_set(1 + index as usize, r.stacks(&ingredients[e]), false);
                }
            }
            (_, RecipeDisplay::Shapeless { ingredients, .. }) => {
                let slots = kind.craft_slots().len();
                for (i, d) in ingredients.iter().take(slots).enumerate() {
                    self.ghost_set(1 + i, r.stacks(d), false);
                }
            }
            _ => {}
        }
    }

    /// `GhostSlots.setSlot`: only with something to show; a slot set again keeps its
    /// place.
    fn ghost_set(&mut self, slot: usize, items: Vec<Stack>, result: bool) {
        if items.is_empty() {
            return;
        }
        let g = GhostSlot {
            slot,
            items,
            result,
        };
        match self.ghost.iter_mut().find(|g| g.slot == slot) {
            Some(old) => *old = g,
            None => self.ghost.push(g),
        }
    }

    /// The ghost recipe's stack in `slot`, as drawn now (its tooltip).
    pub fn ghost_stack(&self, slot: usize) -> Option<Stack> {
        let i = self.slot_index();
        self.ghost
            .iter()
            .find(|g| g.slot == slot)
            .map(|g| g.items[i.rem_euclid(g.items.len() as i32) as usize].clone())
    }

    /// What drawing needs, with the pointer at `(mx, my)` and the window at `left`.
    pub fn view(
        &self,
        book: &ClientRecipeBook,
        items: &crate::item::Items,
        left: i32,
        mx: f64,
        my: f64,
    ) -> BookView {
        let index = self.slot_index().max(0) as usize;
        let squeeze = |a: f32| {
            if a > 0.0 {
                1.0 + 0.1 * (a / ANIMATION_TIME * std::f32::consts::PI).sin()
            } else {
                1.0
            }
        };
        let (xo, yo) = (self.x_origin(), self.y_origin());
        let buttons: Vec<ButtonView> = self
            .buttons
            .iter()
            .filter(|b| b.visible && !b.entries.is_empty())
            .map(|b| {
                let n = b.entries.len();
                let (offset, entry) = (index / n, index % n);
                let items = &b.entries[entry].items;
                let stack = if items.is_empty() {
                    Stack::empty()
                } else {
                    items[offset % items.len()].clone()
                };
                ButtonView {
                    x: b.x,
                    y: b.y,
                    craftable: book
                        .collections
                        .get(b.collection)
                        .is_some_and(RecipeCollection::has_craftable),
                    many: n > 1,
                    under: (n > 1 && b.same_result).then(|| stack.clone()),
                    stack,
                    squeeze: squeeze(b.animation),
                }
            })
            .collect();
        let hovered = (!self.overlay.visible && self.visible)
            .then(|| {
                buttons
                    .iter()
                    .find(|b| over(b.x, b.y, 25, 25, mx.floor(), my.floor()))
                    .map(|b| (b.stack.clone(), b.many))
            })
            .flatten();
        let overlay = self.overlay.visible.then(|| {
            let n = self.overlay.buttons.len() as i32;
            let max_row = if n <= 16 { 4 } else { 5 };
            let (w, h) = (n.min(max_row), (n as f32 / max_row as f32).ceil() as i32);
            (
                self.overlay.x,
                self.overlay.y,
                w * 25 + 8,
                h * 25 + 8,
                self.overlay.buttons.clone(),
            )
        });
        let search = self.search.as_ref();
        BookView {
            kind: self.kind,
            toggle: self.kind.toggle_position(left, self.height),
            visible: self.visible,
            narrow: self.narrow,
            x: xo,
            y: yo,
            search_value: search.map(EditBox::value).unwrap_or_default(),
            search_cursor: search.map_or(0, EditBox::cursor),
            search_highlight: search.map_or(0, EditBox::highlight),
            search_focused: search.is_some_and(EditBox::is_focused),
            search_focused_at: search.map_or_else(std::time::Instant::now, |s| s.focused_at),
            tabs: self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.visible)
                .map(|(i, t)| TabView {
                    x: t.x,
                    y: t.y,
                    selected: i == self.selected_tab,
                    icons: t
                        .icons
                        .iter()
                        .filter_map(|n| ruthenium_data::v26_3::registries::Item::from_name(n))
                        .map(|it| items.new_stack(it.id() as i32, 1))
                        .collect(),
                    squeeze: squeeze(t.animation),
                })
                .collect(),
            filtering: self.filtering_shown,
            buttons,
            pages: (self.total_pages > 1).then_some((self.current_page + 1, self.total_pages)),
            forward: self.total_pages > 1 && self.current_page < self.total_pages - 1,
            back: self.total_pages > 1 && self.current_page > 0,
            overlay,
            ghost: self
                .ghost
                .iter()
                .map(|g| (g.slot, g.items[index % g.items.len()].clone(), g.result))
                .collect(),
            hovered,
            slot_index: index,
        }
    }
}

impl KeptCollection {
    fn copy_or(&self, book: &ClientRecipeBook) -> RecipeCollection {
        match book.collections.get(self.index) {
            Some(c) if book.generation == self.generation => c.clone(),
            _ => self.copy.clone(),
        }
    }
}

fn keep(book: &ClientRecipeBook, index: usize) -> KeptCollection {
    KeptCollection {
        generation: book.generation,
        index,
        copy: book.collections.get(index).cloned().unwrap_or_default(),
    }
}

/// `AbstractWidget.isMouseOver`'s rectangle.
fn over(x: i32, y: i32, w: i32, h: i32, mx: f64, my: f64) -> bool {
    mx >= f64::from(x) && my >= f64::from(y) && mx < f64::from(x + w) && my < f64::from(y + h)
}

/// What the inventory holds, to see it change.
fn seen(inventory: &[Stack]) -> Vec<(i32, i32)> {
    inventory
        .iter()
        .map(|s| {
            if s.is_empty() {
                (0, 0)
            } else {
                (s.item, s.count)
            }
        })
        .collect()
}

/// `toLowerCase(Locale.ROOT)`.
fn java_lower(s: &str) -> String {
    s.to_lowercase()
}

/// `allRecipesHaveSameResultDisplay`.
fn same_result(entries: &[Resolved]) -> bool {
    let mut all = entries.iter().flat_map(|e| e.items.iter());
    let Some(first) = all.next() else {
        return true;
    };
    all.all(|s| first.same_item_same_components(s))
}

/// The ingredients' places on an overlay button (`calculateIngredientsPositions`):
/// a 3x3 grid of 7-unit steps from (3, 3), or the furnace's one in the middle.
fn overlay_positions(
    d: &RecipeDisplay,
    furnace: bool,
    r: &Resolve<'_>,
) -> Vec<(i32, i32, Vec<Stack>)> {
    let pos = |gx: i32, gy: i32, items: Vec<Stack>| (3 + gx * 7, 3 + gy * 7, items);
    let mut out = Vec::new();
    match (furnace, d) {
        (true, RecipeDisplay::Furnace { ingredient, .. }) => {
            let items = r.stacks(ingredient);
            if !items.is_empty() {
                out.push(pos(1, 1, items));
            }
        }
        (
            false,
            RecipeDisplay::Shaped {
                width,
                height,
                ingredients,
                ..
            },
        ) => {
            for (e, _, gx, gy) in super::place_recipe(3, 3, *width, *height, ingredients.len()) {
                let items = r.stacks(&ingredients[e]);
                if !items.is_empty() {
                    out.push(pos(gx, gy, items));
                }
            }
        }
        (false, RecipeDisplay::Shapeless { ingredients, .. }) => {
            for (i, d) in ingredients.iter().enumerate() {
                let items = r.stacks(d);
                if !items.is_empty() {
                    out.push(pos(i as i32 % 3, i as i32 / 3, items));
                }
            }
        }
        _ => {}
    }
    out
}
