//! The recipe book beside the inventory, crafting table and furnaces' windows, or over
//! them on a narrow GUI (`RecipeBookComponent.extractRenderState`): its picture, the
//! search box, the tabs with their icons, the craftable-only filter, the page's recipe
//! buttons (`RecipeButton`), the page arrows and number, the overlay of a collection's
//! alternatives (`OverlayRecipeComponent`), the ghost recipe in the grid
//! (`GhostSlots`), the widgets' tooltips, and the book's button on the window
//! (`AbstractRecipeBookScreen.initButton`).

use std::sync::{Arc, LazyLock};

use ruthenium_assets::Font;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::Lang;
use ruthenium_sim::item::Stack;
use ruthenium_sim::menu::creative::SearchBoxView;
use ruthenium_sim::recipe_book::component::BookView;

use super::super::text::{HudMemory, Wrap};
use super::super::{HudItem, HudItemOwner, HudLayout, HudSprites, WHITE};
use super::{ContainerDraw, PICTURE, translated};
use crate::draw::SpriteInfo;

/// `RecipeBookComponent.IMAGE_WIDTH`, `IMAGE_HEIGHT`.
const IMAGE_WIDTH: i32 = 147;
const IMAGE_HEIGHT: i32 = 166;
/// The ghost recipe's fills under and over its items (`822018048`, `822083583`).
const GHOST_UNDER: u32 = 0x30FF_0000;
const GHOST_OVER: u32 = 0x30FF_FFFF;

static NEXT_PAGE: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("gui.recipebook.next_page"));
static PREVIOUS_PAGE: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated("gui.recipebook.previous_page"));
static ALL_RECIPES: LazyLock<Arc<Tag>> =
    LazyLock::new(|| translated("gui.recipebook.toggleRecipes.all"));
/// `SEARCH_HINT`: gray and italic (`EditBox.SEARCH_HINT_STYLE`).
static SEARCH_HINT: LazyLock<Arc<Tag>> = LazyLock::new(|| {
    let mut c = Compound::new();
    c.put(
        "translate",
        Tag::String("gui.recipebook.search_hint".into()),
    );
    c.put("color", Tag::String("gray".into()));
    c.put("italic", Tag::Byte(1));
    Arc::new(Tag::Compound(c))
});

/// The recipe book's sprites.
#[derive(Debug, Clone)]
pub(in crate::hud) struct RecipeBookSprites {
    /// The book's button, plain and highlighted (`RECIPE_BUTTON_SPRITES`).
    button: [SpriteInfo; 2],
    /// A tab, plain and selected.
    tab: [SpriteInfo; 2],
    /// A recipe button: one recipe or many, by whether it can be made
    /// (craftable, many craftable, uncraftable, many uncraftable).
    slots: [SpriteInfo; 4],
    /// The page arrows, forward and back, each plain and highlighted.
    forward: [SpriteInfo; 2],
    back: [SpriteInfo; 2],
    /// The filter (`WidgetSprites`: on, off, on highlighted, off highlighted), the
    /// crafting books' and the furnaces'.
    filter: [[SpriteInfo; 4]; 2],
    overlay: SpriteInfo,
    /// An overlay button (on, on highlighted, off, off highlighted), crafting's and
    /// the furnaces'.
    overlay_buttons: [[SpriteInfo; 4]; 2],
    /// The search box's frame, plain and focused.
    text_field: [SpriteInfo; 2],
}

impl RecipeBookSprites {
    pub(in crate::hud) fn with(s: &impl Fn(&str) -> SpriteInfo) -> RecipeBookSprites {
        let r = |n: &str| s(&format!("recipe_book/{n}"));
        let filter = |p: &str| {
            [
                r(&format!("{p}filter_enabled")),
                r(&format!("{p}filter_disabled")),
                r(&format!("{p}filter_enabled_highlighted")),
                r(&format!("{p}filter_disabled_highlighted")),
            ]
        };
        let overlay = |p: &str| {
            [
                r(&format!("{p}_overlay")),
                r(&format!("{p}_overlay_highlighted")),
                r(&format!("{p}_overlay_disabled")),
                r(&format!("{p}_overlay_disabled_highlighted")),
            ]
        };
        RecipeBookSprites {
            button: [r("button"), r("button_highlighted")],
            tab: [r("tab"), r("tab_selected")],
            slots: [
                r("slot_craftable"),
                r("slot_many_craftable"),
                r("slot_uncraftable"),
                r("slot_many_uncraftable"),
            ],
            forward: [r("page_forward"), r("page_forward_highlighted")],
            back: [r("page_backward"), r("page_backward_highlighted")],
            filter: [filter(""), filter("furnace_")],
            overlay: r("overlay_recipe"),
            overlay_buttons: [overlay("crafting"), overlay("furnace")],
            text_field: [s("widget/text_field"), s("widget/text_field_highlighted")],
        }
    }
}

/// `AbstractWidget.isMouseOver` of a widget at `(x, y)`, `w` by `h`.
fn hovered(d: &ContainerDraw<'_>, x: i32, y: i32, w: i32, h: i32) -> bool {
    let (mx, my) = d.mouse;
    mx >= x && my >= y && mx < x + w && my < y + h
}

impl HudLayout {
    /// The book's button on the window (`ImageButton` with `RECIPE_BUTTON_SPRITES`),
    /// highlighted under the pointer. Not while the book covers the window.
    pub(super) fn recipe_book_button(
        &mut self,
        sprites: &HudSprites,
        d: &ContainerDraw<'_>,
        b: &BookView,
    ) {
        let (x, y) = b.toggle;
        let lit = usize::from(hovered(d, x, y, 20, 18));
        let s = &sprites.container.recipe_book;
        self.under
            .blit(&s.button[lit], sprites.texture, x, y, 20, 18, WHITE);
    }

    /// The ghost recipe over the grid's slots (`GhostSlots.extractRenderState`): a red
    /// fill (the result's 24 wide in a big result slot), the item, a light fill over
    /// it, and the result's count.
    pub(super) fn recipe_book_ghost(
        &mut self,
        font: &Font,
        d: &ContainerDraw<'_>,
        b: &BookView,
        stacks: &mut Vec<Stack>,
        (left, top): (i32, i32),
    ) {
        for (slot, stack, result) in &b.ghost {
            let Some(&(x, y, _)) = d.view.slots.get(*slot) else {
                continue;
            };
            let (x, y) = (left + x, top + y);
            if *result && b.kind.big_result() {
                self.under.fill(x - 4, y - 4, x + 20, y + 20, GHOST_UNDER);
            } else {
                self.under.fill(x, y, x + 16, y + 16, GHOST_UNDER);
            }
            self.item_of(HudItemOwner::Nobody, stacks, stack.clone(), x, y, 0.0);
            self.over.fill(x, y, x + 16, y + 16, GHOST_OVER);
            if *result {
                self.decorations(font, stack, x, y, None, 0.0);
            }
        }
    }

    /// The book itself, over the window's contents; its overlay goes to `front`, over
    /// all of this.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn recipe_book(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
        b: &BookView,
        stacks: &mut Vec<Stack>,
        front: &mut HudLayout,
    ) {
        if !b.visible {
            return;
        }
        let s = &sprites.container.recipe_book;
        let t = sprites.texture;
        let (xo, yo) = (b.x, b.y);
        if let Some(picture) = d.recipe_book_background {
            self.under.blit_part(
                &PICTURE,
                picture,
                [256, 256],
                [1, 1],
                xo,
                yo,
                IMAGE_WIDTH,
                IMAGE_HEIGHT,
                WHITE,
            );
        }
        // The search box: a bordered `EditBox` of 81 by 14, its text 4 in and 3 down.
        let (sx, sy) = (xo + 25, yo + 13);
        let focused = usize::from(b.search_focused);
        self.under
            .blit(&s.text_field[focused], t, sx, sy, 81, 14, WHITE);
        let sb = SearchBoxView {
            text: b.search_value.clone(),
            cursor: b.search_cursor,
            highlight: b.search_highlight,
            focused: b.search_focused,
            focused_at: b.search_focused_at,
        };
        self.search_box(font, memory, &sb, sx + 4, sy + 3, 81 - 8);
        if b.search_value.is_empty() && !b.search_focused {
            let hint = memory.lines(&SEARCH_HINT, Wrap::Single, font, lang)[0].clone();
            self.styled(&hint, [0, 0], 1, sx + 4, sy + 3, WHITE, false);
        }
        // `RecipeBookTabButton.extractContents`: a selected tab sticks out 2 to the left.
        for tab in &b.tabs {
            let shift = if tab.selected { -2 } else { 0 };
            let sprite = &s.tab[usize::from(tab.selected)];
            self.under
                .blit(sprite, t, tab.x + shift, tab.y, 35, 27, WHITE);
            let at: &[i32] = if tab.icons.len() > 1 { &[3, 14] } else { &[9] };
            for (icon, dx) in tab.icons.iter().zip(at) {
                self.push_item(
                    stacks,
                    icon.clone(),
                    [tab.x + dx + shift, tab.y + 5],
                    [1.0, tab.squeeze],
                    0.0,
                    HudItemOwner::Nobody,
                );
            }
        }
        // The filter (a `CycleButton` showing only its sprite).
        let lit = hovered(d, xo + 110, yo + 12, 26, 16);
        let set = &s.filter[usize::from(b.kind.is_furnace())];
        let sprite = &set[usize::from(!b.filtering) + 2 * usize::from(lit)];
        self.under.blit(sprite, t, xo + 110, yo + 12, 26, 16, WHITE);
        // `RecipeBookPage.extractRenderState`: the page number, the buttons, the arrows.
        if let Some((page, pages)) = b.pages {
            let mut c = Compound::new();
            c.put("translate", Tag::String("gui.recipebook.page".into()));
            c.put(
                "with",
                Tag::List(vec![
                    Tag::String(page.to_string()),
                    Tag::String(pages.to_string()),
                ]),
            );
            let line =
                memory.lines(&Arc::new(Tag::Compound(c)), Wrap::Single, font, lang)[0].clone();
            self.styled(
                &line,
                [0, 0],
                1,
                xo - line.width / 2 + 73,
                yo + 141,
                WHITE,
                true,
            );
        }
        for button in &b.buttons {
            let sprite = match (button.craftable, button.many) {
                (true, false) => &s.slots[0],
                (true, true) => &s.slots[1],
                (false, false) => &s.slots[2],
                (false, true) => &s.slots[3],
            };
            self.under
                .blit(sprite, t, button.x, button.y, 25, 25, WHITE);
            // All its recipes make the same: the stack again behind, one further in.
            let mut offset = 4;
            let squeeze = [button.squeeze; 2];
            if let Some(under) = &button.under {
                self.push_item(
                    stacks,
                    under.clone(),
                    [button.x + offset + 1, button.y + offset + 1],
                    squeeze,
                    0.0,
                    HudItemOwner::Player,
                );
                offset -= 1;
            }
            self.push_item(
                stacks,
                button.stack.clone(),
                [button.x + offset, button.y + offset],
                squeeze,
                1.0,
                HudItemOwner::Nobody,
            );
        }
        if b.forward {
            let lit = usize::from(hovered(d, xo + 93, yo + 137, 12, 17));
            self.under
                .blit(&s.forward[lit], t, xo + 93, yo + 137, 12, 17, WHITE);
        }
        if b.back {
            let lit = usize::from(hovered(d, xo + 38, yo + 137, 12, 17));
            self.under
                .blit(&s.back[lit], t, xo + 38, yo + 137, 12, 17, WHITE);
        }
        // `OverlayRecipeComponent.extractRenderState`, a stratum up: its frame, then each
        // recipe's button with its ingredients three eighths their size.
        if let Some((x, y, w, h, buttons)) = &b.overlay {
            front.under.blit(&s.overlay, t, *x, *y, *w, *h, WHITE);
            let set = &s.overlay_buttons[usize::from(b.kind.is_furnace())];
            for o in buttons {
                let lit = usize::from(hovered(d, o.x, o.y, 24, 24));
                let sprite = &set[2 * usize::from(!o.craftable) + lit];
                front.under.blit(sprite, t, o.x, o.y, 24, 24, WHITE);
                for (px, py, items) in &o.ingredients {
                    if items.is_empty() {
                        continue;
                    }
                    let stack = items[b.slot_index % items.len()].clone();
                    // Its middle at `(x + 2 + px, y + 2 + py)`; the squeeze shrinks it
                    // about `(x + 8, y + 12)` of its square (half a unit low).
                    let (cx, cy) = (o.x + 2 + px, o.y + 2 + py);
                    front.push_item(
                        stacks,
                        stack,
                        [cx - 8, cy - 10],
                        [0.375, 0.375],
                        0.0,
                        HudItemOwner::Player,
                    );
                }
            }
        }
    }

    /// The book's tooltips over the rest: a widget's under the pointer (the filter's, an
    /// arrow's), which comes before the slot's. Whether one was drawn.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn recipe_book_widget_tooltip(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
        b: &BookView,
    ) -> bool {
        if !b.visible {
            return false;
        }
        let (xo, yo) = (b.x, b.y);
        let text = if hovered(d, xo + 110, yo + 12, 26, 16) {
            if b.filtering {
                translated(b.kind.filter_name())
            } else {
                ALL_RECIPES.clone()
            }
        } else if b.forward && hovered(d, xo + 93, yo + 137, 12, 17) {
            NEXT_PAGE.clone()
        } else if b.back && hovered(d, xo + 38, yo + 137, 12, 17) {
            PREVIOUS_PAGE.clone()
        } else {
            return false;
        };
        let line = memory.lines(&text, Wrap::Single, font, lang)[0].clone();
        self.tooltip(sprites, d, &line);
        true
    }

    /// An item at `(x, y)`, squeezed about `(x + 8, y + 12)`.
    fn push_item(
        &mut self,
        stacks: &mut Vec<Stack>,
        stack: Stack,
        [x, y]: [i32; 2],
        squeeze: [f32; 2],
        z: f32,
        owner: HudItemOwner,
    ) {
        self.items.push(HudItem {
            slot: stacks.len(),
            x,
            y,
            squeeze: (squeeze != [1.0, 1.0]).then_some(squeeze),
            z,
            owner,
        });
        stacks.push(stack);
    }
}
