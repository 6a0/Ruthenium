use super::component::{BookKind, Env, RecipeBook};
use super::*;
use ruthenium_data::v26_3::registries::Item;
use ruthenium_protocol::packets::play;

fn id(i: Item) -> i32 {
    i.id() as i32
}

/// A crafting table from four planks (2x2), `id` in the misc category.
fn table_recipe(id_: i32, group: Option<i32>) -> RecipeDisplayEntry {
    let planks = SlotDisplay::Item(id(Item::OakPlanks));
    RecipeDisplayEntry {
        id: id_,
        display: RecipeDisplay::Shaped {
            width: 2,
            height: 2,
            ingredients: vec![planks.clone(), planks.clone(), planks.clone(), planks],
            result: SlotDisplay::Item(id(Item::CraftingTable)),
            station: SlotDisplay::Empty,
        },
        group,
        category: category::CRAFTING_MISC,
        crafting_requirements: Some(vec![HolderSet::Ids(vec![id(Item::OakPlanks)]); 4]),
    }
}

/// A shapeless recipe of one stick in `category`.
fn stick_recipe(id_: i32, category: i32, group: Option<i32>) -> RecipeDisplayEntry {
    RecipeDisplayEntry {
        id: id_,
        display: RecipeDisplay::Shapeless {
            ingredients: vec![SlotDisplay::Item(id(Item::Stick))],
            result: SlotDisplay::Item(id(Item::Stone)),
            station: SlotDisplay::Empty,
        },
        group,
        category,
        crafting_requirements: Some(vec![HolderSet::Ids(vec![id(Item::Stick)])]),
    }
}

fn ids(book: &ClientRecipeBook, tab: Tab) -> Vec<Vec<i32>> {
    book.collection(tab)
        .iter()
        .map(|&i| book.collections[i].entries.iter().map(|e| e.id).collect())
        .collect()
}

#[test]
fn known_recipes_iterate_in_a_java_hash_maps_order() {
    let mut m = JavaIntMap::default();
    // Buckets of a 16 table: 20 in 4, 3 in 3, 17 in 1, 33 in 1 after 17.
    for k in [20, 3, 17, 33] {
        m.put(k, k);
    }
    assert_eq!(m.values(), [&17, &33, &3, &20]);
    // Past 12 the table doubles: 17 and 33 part (17 in 17, 33 in 1), 20 and 3 stay.
    for k in 100..109 {
        m.put(k, k);
    }
    assert_eq!(m.capacity, 32);
    let v: Vec<i32> = m.values().into_iter().copied().collect();
    assert_eq!(&v[..4], [33, 3, 100, 101]);
    // A key put again keeps its place; `clear` keeps the table.
    m.put(3, 3);
    m.clear();
    assert_eq!(m.capacity, 32);
    m.put(40, 40);
    m.put(8, 8);
    assert_eq!(m.values(), [&40, &8]);
}

#[test]
fn a_crowded_bucket_grows_a_java_hash_map_only_under_64() {
    let mut m = JavaIntMap::default();
    // All in bucket 0 of any table up to 64: the ninth and the tenth double it.
    for (n, capacity) in [(8, 16), (9, 32), (10, 64), (48, 64), (49, 128), (97, 256)] {
        for i in m.entries.len() as i32..n {
            m.put(i * 64, i);
        }
        assert_eq!(m.capacity, capacity, "{n} keys");
    }
    // Four buckets of 256 hold them, each in the order they went in.
    let order: Vec<i32> = (0..4).flat_map(|b| (b..97).step_by(4)).collect();
    let v: Vec<i32> = m.values().into_iter().copied().collect();
    assert_eq!(v, order);
}

#[test]
fn collections_group_recipes_where_the_group_first_comes() {
    let mut book = ClientRecipeBook::default();
    book.add(stick_recipe(1, category::CRAFTING_MISC, Some(7)));
    book.add(stick_recipe(2, category::CRAFTING_MISC, None));
    book.add(stick_recipe(3, category::CRAFTING_MISC, Some(7)));
    book.add(stick_recipe(4, category::CRAFTING_EQUIPMENT, Some(7)));
    book.add(stick_recipe(5, category::FURNACE_FOOD, None));
    book.rebuild_collections();
    assert_eq!(
        ids(&book, Tab::Category(category::CRAFTING_MISC)),
        [vec![1, 3], vec![2]]
    );
    // The same group in another category is another collection; the search tab takes
    // equipment before misc.
    assert_eq!(
        ids(&book, Tab::Search(RecipeBookType::Crafting)),
        [vec![4], vec![1, 3], vec![2]]
    );
    assert_eq!(ids(&book, Tab::Search(RecipeBookType::Furnace)), [vec![5]]);
    assert!(ids(&book, Tab::Search(RecipeBookType::Smoker)).is_empty());
    book.remove(3);
    book.rebuild_collections();
    assert_eq!(
        ids(&book, Tab::Category(category::CRAFTING_MISC)),
        [vec![1], vec![2]]
    );
}

#[test]
fn can_craft_gives_each_ingredient_an_item_of_its_own() {
    let mut c = StackedItemContents::default();
    let items = Items::default();
    c.account_stack(&items.new_stack(1, 1));
    c.account_stack(&items.new_stack(2, 1));
    let either = |i: i32| i == 1 || i == 2;
    let one = |i: i32| i == 1;
    let two = |i: i32| i == 2;
    // The first ingredient takes item 1 until the second needs it.
    assert!(c.can_craft(&[&either, &one]));
    assert!(c.can_craft(&[&one, &two]));
    assert!(!c.can_craft(&[&one, &one]));
    assert!(!c.can_craft(&[&either, &either, &either]));
    c.account_stack(&items.new_stack(1, 1));
    assert!(c.can_craft(&[&one, &one, &either]));
}

#[test]
fn place_recipe_centres_small_recipes() {
    let at = |w, h, n| -> Vec<i32> {
        place_recipe(3, 3, w, h, n)
            .into_iter()
            .map(|(_, i, _, _)| i)
            .collect()
    };
    assert_eq!(at(1, 1, 1), [4]);
    assert_eq!(at(2, 2, 4), [0, 1, 3, 4]);
    assert_eq!(at(3, 1, 3), [3, 4, 5]);
    assert_eq!(at(1, 3, 3), [1, 4, 7]);
    assert_eq!(place_recipe(2, 2, 2, 2, 4).len(), 4);
}

/// An inventory book on a 427 by 240 GUI with the table recipe and four planks.
struct Fixture {
    book: ClientRecipeBook,
    items: Items,
    inventory: Vec<Stack>,
    menu: Vec<Stack>,
}

impl Fixture {
    fn new(planks: usize) -> Fixture {
        let items = Items::default();
        let mut book = ClientRecipeBook::default();
        book.add(table_recipe(9, None));
        book.add(stick_recipe(4, category::CRAFTING_MISC, None));
        book.rebuild_collections();
        let mut inventory = vec![Stack::empty(); 36];
        for s in inventory.iter_mut().take(planks) {
            *s = items.new_stack(id(Item::OakPlanks), 1);
        }
        Fixture {
            book,
            items,
            inventory,
            menu: vec![Stack::empty(); 46],
        }
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut Env<'_>) -> R) -> (R, Vec<Vec<u8>>) {
        let mut search = |_: &ClientRecipeBook, _: &str| std::collections::HashSet::new();
        let mut env = Env {
            book: &mut self.book,
            resolve: Resolve {
                items: &self.items,
                item_tags: None,
            },
            inventory: &self.inventory,
            menu_stacks: &self.menu,
            container_id: 0,
            spectator: false,
            search: &mut search,
            sent: Vec::new(),
        };
        let r = f(&mut env);
        (r, env.sent)
    }
}

const W: i32 = 427;
const H: i32 = 240;
/// The book's corner on that GUI: `(427 - 147) / 2 - 86`, `(240 - 166) / 2`.
const XO: f64 = 54.0;
const YO: f64 = 37.0;

#[test]
fn the_toggle_moves_the_window_and_tells_the_server() {
    let mut f = Fixture::new(4);
    let (mut b, sent) = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    assert!(sent.is_empty() && !b.is_visible());
    assert_eq!(b.screen_left(176), 125);
    let ((), sent) = f.with(|e| b.toggle(e));
    assert_eq!(
        sent,
        [play::recipe_book_change_settings(
            RecipeBookType::Crafting,
            true,
            false
        )]
    );
    assert!(f.book.is_open(RecipeBookType::Crafting));
    assert_eq!(b.screen_left(176), 202);
    // Narrow, the book covers the window, which stays in the middle.
    let ((), _) = f.with(|e| b.init(300, H, e));
    assert!(b.covers_window());
    assert_eq!(b.screen_left(176), 62);
}

#[test]
fn a_recipe_click_asks_the_server_to_place_it() {
    let mut f = Fixture::new(4);
    f.book.set_open(RecipeBookType::Crafting, true);
    let (mut b, _) = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    // The search tab's first collection is the table's (by the map's order, 4 first? no:
    // 4 and 9 sit in buckets 4 and 9).
    let (x, y) = (XO + 11.0 + 12.0, YO + 31.0 + 12.0);
    let (took, sent) = f.with(|e| b.mouse_clicked(1, x, y, false, e));
    assert!(took);
    assert_eq!(sent, [play::place_recipe(0, 4, false)]);
    // Shift asks for as many as can be made; the second button is the table.
    let (_, sent) = f.with(|e| b.mouse_clicked(1, x + 25.0, y, true, e));
    assert_eq!(sent, [play::place_recipe(0, 9, true)]);
    // The stick can't be made: asking twice in a row sends nothing the second time.
    let _ = f.with(|e| b.mouse_clicked(1, x, y, false, e));
    let (took, sent) = f.with(|e| b.mouse_clicked(1, x, y, false, e));
    assert!(!took && sent.is_empty());
    // The filter button: craftable only, which the server is told, and the table
    // alone is left.
    let (_, sent) = f.with(|e| b.mouse_clicked(1, XO + 115.0, YO + 15.0, false, e));
    assert_eq!(
        sent,
        [play::recipe_book_change_settings(
            RecipeBookType::Crafting,
            true,
            true
        )]
    );
    let (_, sent) = f.with(|e| b.mouse_clicked(1, x, y, false, e));
    assert_eq!(sent, [play::place_recipe(0, 9, false)]);
}

#[test]
fn craftable_follows_the_inventory() {
    let mut f = Fixture::new(3);
    f.book.set_open(RecipeBookType::Crafting, true);
    let _ = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    let table = |f: &Fixture| {
        f.book
            .collections
            .iter()
            .find(|c| c.entries[0].id == 9)
            .is_some_and(|c| c.is_craftable(9))
    };
    assert!(!table(&f));
    f.inventory[3] = f.items.new_stack(id(Item::OakPlanks), 1);
    let _ = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    assert!(table(&f));
    // Named planks don't count (`isUsableForCrafting`).
    Arc::make_mut(&mut f.inventory[3].c).custom_name = Some(Arc::new(
        ruthenium_protocol::nbt::Tag::String("Named".into()),
    ));
    let _ = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    assert!(!table(&f));
}

#[test]
fn highlighted_recipes_shown_are_seen() {
    let mut f = Fixture::new(0);
    f.book.add_highlight(9);
    f.book.set_open(RecipeBookType::Crafting, true);
    let (_, sent) = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    assert_eq!(sent, [play::recipe_book_seen_recipe(9)]);
    assert!(!f.book.will_highlight(9));
}

#[test]
fn a_ghost_recipe_fills_the_grid() {
    let mut f = Fixture::new(0);
    let (mut b, _) = f.with(|e| RecipeBook::new(BookKind::Inventory, W, H, e));
    let recipe = table_recipe(9, None).display;
    let _ = f.with(|e| b.fill_ghost_recipe(&recipe, e));
    assert_eq!(
        b.ghost_stack(0).map(|s| s.item),
        Some(id(Item::CraftingTable))
    );
    for slot in 1..5 {
        assert_eq!(
            b.ghost_stack(slot).map(|s| s.item),
            Some(id(Item::OakPlanks))
        );
    }
    assert!(b.ghost_stack(5).is_none());
    // A click in the grid forgets it.
    let _ = f.with(|e| b.slot_clicked(2, e));
    assert!(b.ghost_stack(0).is_none());
}
