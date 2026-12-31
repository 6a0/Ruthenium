//! The recipe book's side of the session: the book the player has
//! (`LocalPlayer.getRecipeBook`, kept from one level to the next until a new login), the
//! packets that fill and change it (`handleRecipeBookAdd`, `handleRecipeBookRemove`,
//! `handleRecipeBookSettings`, `handlePlaceRecipe`), and the book's widget on the
//! inventory, crafting table and furnace screens, which takes the screen's clicks, keys
//! and text before the screen does (`AbstractRecipeBookScreen`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ruthenium_protocol::recipe::{RecipeBookAddEntry, RecipeBookSettings, RecipeDisplay};

use super::{Game, ItemTooltip, SessionEvent};
use crate::item::{Items, Stack};
use crate::menu::creative::CreativeKey;
use crate::menu::creative::search::{self, FullTextTree};
use crate::recipe_book::component::{BookKind, BookView, Env, RecipeBook};
use crate::recipe_book::{ClientRecipeBook, Resolve};

type Language = Arc<HashMap<String, String>>;

/// The recipe book as drawn: the widget's view, and the tooltip of the recipe button or
/// the ghost slot under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeBookDraw {
    pub book: BookView,
    pub tooltip: Option<Arc<ItemTooltip>>,
}

/// The session's recipe book.
#[derive(Debug, Default)]
pub(super) struct RecipeBooks {
    pub(super) book: ClientRecipeBook,
    /// The widget of the screen open, if it has one.
    pub(super) screen: Option<RecipeBook>,
    /// The recipe search tree (`SessionSearchTrees.updateRecipes`), for the book's
    /// generation and the language it was made in (held, so that no later one gets its
    /// address).
    search: Option<(u64, Language, Arc<FullTextTree>)>,
    /// The book took the key whose bindings come next.
    swallow_key: bool,
    /// When the last frame drew the book (its slots' items turn with the time).
    last_frame: Option<i64>,
    /// The slots the screen's last event clicked (`slotClicked`).
    pub(super) clicked: Vec<i32>,
}

impl RecipeBooks {
    /// A new login: a new book (`handleLogin`'s `new ClientRecipeBook()`).
    pub(super) fn reset(&mut self) {
        *self = RecipeBooks::default();
    }
}

static NO_ITEMS: std::sync::LazyLock<Items> = std::sync::LazyLock::new(Items::default);

/// `StyledText` of a tooltip line, plain, for the search.
fn plain_line(
    line: &ruthenium_protocol::nbt::Tag,
    lang: &dyn ruthenium_protocol::text::Lang,
) -> Option<Vec<u16>> {
    search::search_line(&ruthenium_protocol::text::StyledText::from_nbt_in(line, lang).plain())
}

impl Game {
    /// Runs `f` on the book's widget (if a screen with one is open) with what it reads;
    /// then sends what it sent.
    pub(super) fn with_recipe_book<R>(
        &mut self,
        f: impl FnOnce(&mut RecipeBook, &mut Env<'_>) -> R,
    ) -> Option<R> {
        let w = self.world.as_ref()?;
        let items: &Items = self.physics.as_ref().map_or(&NO_ITEMS, |p| &p.items);
        let p = &w.player;
        let m = p.menus.container();
        let menu_stacks: Vec<Stack> = (0..m.slots.len())
            .map(|i| m.item(&p.inventory, i).clone())
            .collect();
        let item_tags = self.containers.work.item_tags();
        let language = self.containers.work.language.clone();
        let RecipeBooks {
            book,
            screen,
            search,
            ..
        } = &mut self.recipe_books;
        let widget = screen.as_mut()?;
        let resolve = Resolve { items, item_tags };
        let mut find = |book: &ClientRecipeBook, text: &str| -> HashSet<usize> {
            let fresh = search
                .as_ref()
                .is_some_and(|(g, l, _)| *g == book.generation && Arc::ptr_eq(l, &language));
            if !fresh {
                let tree = recipe_search_tree(book, &resolve, &language);
                *search = Some((book.generation, language.clone(), Arc::new(tree)));
            }
            let Some((_, _, tree)) = search.as_ref() else {
                return HashSet::new();
            };
            tree.search(&text.encode_utf16().collect::<Vec<u16>>())
                .into_iter()
                .collect()
        };
        let mut env = Env {
            book,
            resolve,
            inventory: &p.inventory.items,
            menu_stacks: &menu_stacks,
            container_id: m.id,
            spectator: p.spectator,
            search: &mut find,
            sent: Vec::new(),
        };
        let r = f(widget, &mut env);
        let sent = std::mem::take(&mut env.sent);
        drop(env);
        self.recipe_book_sync();
        for packet in sent {
            log_sent(&packet);
            self.connection.send(packet);
        }
        Some(r)
    }

    /// The screen follows the book: the window's left edge, and whether its slots are
    /// under the book.
    fn recipe_book_sync(&mut self) {
        let (Some(b), Some(s)) = (&self.recipe_books.screen, &mut self.containers.screen) else {
            return;
        };
        s.recipe_book = Some(b.area());
    }

    /// `AbstractRecipeBookScreen.init`: a screen with a book opened.
    pub(super) fn recipe_book_opened(&mut self) {
        self.recipe_books.screen = None;
        let Some(s) = &self.containers.screen else {
            return;
        };
        let Some(kind) = BookKind::of(s.kind) else {
            return;
        };
        let (width, height) = (
            self.containers.pointer.width,
            self.containers.pointer.height,
        );
        self.recipe_books.screen = Some(RecipeBook::placeholder(kind));
        self.with_recipe_book(|b, env| b.init(width, height, env));
        self.recipe_book_place();
    }

    /// The window's left edge as the book has it (`updateScreenPosition`).
    fn recipe_book_place(&mut self) {
        if let (Some(b), Some(s)) = (&self.recipe_books.screen, &mut self.containers.screen) {
            s.left = b.screen_left(s.image_width);
        }
        self.recipe_book_sync();
    }

    /// The GUI changed size: `init` again.
    pub(super) fn recipe_book_resized(&mut self) {
        let (width, height) = (
            self.containers.pointer.width,
            self.containers.pointer.height,
        );
        if self
            .with_recipe_book(|b, env| b.init(width, height, env))
            .is_some()
        {
            self.recipe_book_place();
        }
    }

    /// The screen went.
    pub(super) fn recipe_book_closed(&mut self) {
        self.recipe_books.screen = None;
        self.recipe_books.swallow_key = false;
    }

    /// A press over the screen (`AbstractRecipeBookScreen.mouseClicked`): the book
    /// first, then (a book over the window takes every press) the book's button. Whether
    /// it went no further.
    pub(super) fn recipe_book_press(&mut self, button: u8, x: f64, y: f64, shift: bool) -> bool {
        let Some(taken) = self.with_recipe_book(|b, env| b.mouse_clicked(button, x, y, shift, env))
        else {
            return false;
        };
        if taken {
            return true;
        }
        let Some(b) = &self.recipe_books.screen else {
            return false;
        };
        if b.covers_window() {
            return true;
        }
        let Some(s) = &self.containers.screen else {
            return false;
        };
        let (bx, by) = b
            .kind
            .toggle_position(s.left, self.containers.pointer.height);
        let on = button == 1
            && x >= f64::from(bx)
            && y >= f64::from(by)
            && x < f64::from(bx + 20)
            && y < f64::from(by + 18);
        if !on {
            return false;
        }
        self.with_recipe_book(|b, env| {
            b.toggle(env);
            b.button_clicked = b.kind == BookKind::Inventory;
        });
        self.recipe_book_place();
        if crate::menu::log_enabled() {
            let shown = self
                .recipe_books
                .screen
                .as_ref()
                .is_some_and(RecipeBook::is_visible);
            eprintln!("[recipe book] button: shown {shown}");
        }
        true
    }

    /// A release: `InventoryScreen.mouseReleased` lets the one after the book's button's
    /// press go.
    pub(super) fn recipe_book_release(&mut self) -> bool {
        self.recipe_books
            .screen
            .as_mut()
            .is_some_and(|b| std::mem::take(&mut b.button_clicked))
    }

    /// A drag: a focused search box takes it.
    pub(super) fn recipe_book_drag(&self) -> bool {
        self.recipe_books
            .screen
            .as_ref()
            .is_some_and(|b| b.is_visible() && b.captures_input())
    }

    /// A key, ahead of the screen's: whether the book took it (then the same key's
    /// bindings go no further).
    pub(super) fn recipe_book_key(&mut self, k: &CreativeKey) {
        let (taken, copied) = self
            .with_recipe_book(|b, env| b.key_pressed(&k.key, k.binds.escape, k.chat, env))
            .unwrap_or((false, None));
        self.recipe_books.swallow_key = taken;
        // Copying or cutting in the search box: the window's clipboard takes it.
        if let Some(text) = copied {
            self.report(SessionEvent::Clipboard(text));
        }
    }

    /// Whether the book took the key whose bindings these are.
    pub(super) fn recipe_book_took_key(&mut self) -> bool {
        std::mem::take(&mut self.recipe_books.swallow_key)
    }

    pub(super) fn recipe_book_key_released(&mut self) {
        if let Some(b) = &mut self.recipe_books.screen {
            b.key_released();
        }
    }

    /// Typed text: what the book's search box takes, a character at a time; the rest is
    /// returned for the screen.
    pub(super) fn recipe_book_text(&mut self, text: &str) -> String {
        let mut rest = String::new();
        for c in text.chars() {
            let took = self
                .with_recipe_book(|b, env| b.char_typed(c, env))
                .unwrap_or(false);
            if !took {
                rest.push(c);
            }
        }
        rest
    }

    /// The screen's tick (`containerTick`).
    pub(super) fn recipe_book_tick(&mut self) {
        let before = self
            .recipe_books
            .screen
            .as_ref()
            .map(RecipeBook::is_visible);
        self.with_recipe_book(|b, env| b.tick(env));
        let after = self
            .recipe_books
            .screen
            .as_ref()
            .map(RecipeBook::is_visible);
        if before != after {
            // (`setVisible` from the tick leaves the window where it was.)
            self.recipe_book_sync();
        }
    }

    /// `AbstractRecipeBookScreen.slotClicked`, for the slots the last event clicked.
    pub(super) fn recipe_book_slots_clicked(&mut self) {
        let clicked = std::mem::take(&mut self.recipe_books.clicked);
        for slot in clicked {
            if let Ok(slot) = usize::try_from(slot) {
                self.with_recipe_book(|b, env| b.slot_clicked(slot, env));
            }
        }
    }

    /// The book's packets.
    pub(super) fn recipe_book_add(&mut self, entries: Vec<RecipeBookAddEntry>, replace: bool) {
        let book = &mut self.recipe_books.book;
        if replace {
            book.clear();
        }
        let n = entries.len();
        let mut toasts = Vec::new();
        for e in entries {
            let (id, highlight) = (e.contents.id, e.highlight());
            // `RecipeToast.addOrUpdate` for each the server notifies of.
            if e.notification() {
                toasts.push(e.contents.display.clone());
            }
            book.add(e.contents);
            if highlight {
                book.add_highlight(id);
            }
        }
        for display in &toasts {
            self.advancements_recipe_toast(display);
        }
        let book = &self.recipe_books.book;
        if crate::menu::log_enabled() {
            eprintln!(
                "[recipe book] got recipe_book_add: {n} recipes, replace {replace}; {} known",
                book.known_len()
            );
        }
        self.refresh_recipe_book();
    }

    pub(super) fn recipe_book_remove(&mut self, recipes: &[i32]) {
        for &id in recipes {
            self.recipe_books.book.remove(id);
        }
        if crate::menu::log_enabled() {
            eprintln!(
                "[recipe book] got recipe_book_remove: {} recipes; {} known",
                recipes.len(),
                self.recipe_books.book.known_len()
            );
        }
        self.refresh_recipe_book();
    }

    pub(super) fn recipe_book_settings(&mut self, s: RecipeBookSettings) {
        if crate::menu::log_enabled() {
            eprintln!("[recipe book] got recipe_book_settings: {s:?}");
        }
        self.recipe_books.book.set_settings(s);
        self.refresh_recipe_book();
    }

    /// `refreshRecipeBook`: the collections again, and the open screen's book told.
    fn refresh_recipe_book(&mut self) {
        self.recipe_books.book.rebuild_collections();
        self.with_recipe_book(|b, env| b.recipes_updated(env));
    }

    /// `handlePlaceRecipe`: for the menu open, its screen's book shows the recipe.
    pub(super) fn recipe_book_ghost(&mut self, container_id: i32, recipe: &RecipeDisplay) {
        if crate::menu::log_enabled() {
            eprintln!("[recipe book] got place_ghost_recipe container {container_id}");
        }
        let open = self.world.as_ref().map(|w| w.player.menus.container().id);
        if open != Some(container_id) {
            return;
        }
        self.with_recipe_book(|b, env| b.fill_ghost_recipe(recipe, env));
    }

    /// The frame: the book's time goes on, and what is drawn.
    pub(super) fn recipe_book_view(&mut self) -> Option<Arc<RecipeBookDraw>> {
        let now = self.millis();
        let ms = self.ms_per_tick();
        let last = self.recipe_books.last_frame.replace(now);
        let b = self.recipe_books.screen.as_mut()?;
        let ticks = last.map_or(0.0, |l| (now - l).max(0) as f32 / ms);
        b.advance(ticks, false);
        let s = self.containers.screen.as_ref()?;
        let items: &Items = self.physics.as_ref().map_or(&NO_ITEMS, |p| &p.items);
        let pointer = self.containers.pointer;
        let b = self.recipe_books.screen.as_ref()?;
        let view = b.view(&self.recipe_books.book, items, s.left, pointer.x, pointer.y);
        // The page's tooltip, else the ghost slot's under the pointer.
        let tooltip = match &view.hovered {
            Some((stack, many)) => self
                .tooltip_view(Some(0), std::slice::from_ref(stack), &Stack::empty(), -1)
                .map(|t| {
                    // (Lines only: `getTooltipFromItem` has no picture.)
                    let mut t = (*t).clone();
                    t.bundle = None;
                    t.contents = None;
                    if *many {
                        t.lines.push(Arc::new(crate::item_name::translation(
                            "gui.recipebook.moreRecipes",
                            Vec::new(),
                        )));
                    }
                    Arc::new(t)
                }),
            None => s.hovered.and_then(|h| {
                let stack = b.ghost_stack(h)?;
                let t =
                    self.tooltip_view(Some(0), std::slice::from_ref(&stack), &Stack::empty(), -1)?;
                let mut t = (*t).clone();
                t.bundle = None;
                t.contents = None;
                Some(Arc::new(t))
            }),
        };
        Some(Arc::new(RecipeBookDraw {
            book: view,
            tooltip,
        }))
    }
}

/// `SessionSearchTrees.updateRecipes`: each collection's results' tooltip lines, and
/// their items' identifiers.
fn recipe_search_tree(
    book: &ClientRecipeBook,
    resolve: &Resolve<'_>,
    language: &HashMap<String, String>,
) -> FullTextTree {
    let cx = crate::tooltip::Context::new(resolve.items);
    let results: Vec<Vec<Stack>> = book
        .collections
        .iter()
        .map(|c| {
            c.entries
                .iter()
                .flat_map(|e| resolve.result_items(e))
                .collect()
        })
        .collect();
    let names: Vec<Vec<Vec<u16>>> = results
        .iter()
        .map(|stacks| {
            stacks
                .iter()
                .flat_map(|s| crate::tooltip::lines(s, &cx))
                .filter_map(|l| plain_line(&l, language))
                .collect()
        })
        .collect();
    let ids = results.iter().map(|stacks| {
        stacks
            .iter()
            .map(|s| {
                u32::try_from(s.item)
                    .ok()
                    .and_then(ruthenium_data::v26_3::registries::Item::from_id)
                    .map_or("minecraft:air", |i| i.name())
            })
            .collect::<Vec<&str>>()
    });
    FullTextTree::new(&names, ids)
}

/// `RUTHENIUM_MENU_LOG`: the book's packets as they go.
fn log_sent(p: &[u8]) {
    use ruthenium_data::v26_3::packets::play::Serverbound as S;
    if !crate::menu::log_enabled() {
        return;
    }
    let Some(&id) = p.first() else {
        return;
    };
    let mut r = ruthenium_protocol::wire::Reader::new(&p[1..]);
    let what = match S::from_id(u32::from(id)) {
        Some(S::PlaceRecipe) => format!(
            "place_recipe container {} recipe {} max {}",
            r.varint().unwrap_or(-1),
            r.varint().unwrap_or(-1),
            r.bool().unwrap_or(false)
        ),
        Some(S::RecipeBookChangeSettings) => format!(
            "recipe_book_change_settings type {} open {} filtering {}",
            r.varint().unwrap_or(-1),
            r.bool().unwrap_or(false),
            r.bool().unwrap_or(false)
        ),
        Some(S::RecipeBookSeenRecipe) => {
            format!("recipe_book_seen_recipe {}", r.varint().unwrap_or(-1))
        }
        _ => return,
    };
    eprintln!("[recipe book] sent {what}");
}
