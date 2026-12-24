//! The container screens over the HUD (`AbstractContainerScreen.extractRenderState`
//! and each kind's `extractBackground`), laid out as vanilla lays them out, in GUI
//! units: the darkened world, the window's picture, the furnace's fire and arrow, the
//! titles, the slots with their items (an empty armour or off-hand slot shows its
//! icon), the slot under the pointer lit, a drag's slots and what it would leave in
//! them, the stack on the cursor, and the hovered item's name in a tooltip.

use std::sync::{Arc, LazyLock};

use ruthenium_assets::Font;
use ruthenium_protocol::nbt::{Compound, Tag};
use ruthenium_protocol::text::Lang;
use ruthenium_sim::item::{EquipmentSlot, Stack};
use ruthenium_sim::menu::{self, Kind, Rule};
use ruthenium_sim::session::{ContainerView, ItemTooltip};

use super::text::{HudMemory, Wrap};
use super::{
    BLACK, COOLDOWN_COLOUR, HudItem, HudItemOwner, HudLayout, HudSprites, WHITE, decimal,
    hsv_to_rgb, text_width,
};
use crate::draw::SpriteInfo;
use ruthenium_assets::meta::GuiScaling;
use ruthenium_javamath::mth;

mod bundle;
mod creative;
mod map;
mod recipe_book;
mod stations;
mod tooltip;
mod work;

pub use self::map::{MapDecorationSprites, MapPictures, shown_map};
#[cfg(test)]
mod loom_tests;

pub use work::gui_banner_result;

/// The titles' colour (`-12566464`).
const LABEL: u32 = 0xFF40_4040;
/// `ChatFormatting.YELLOW`.
const YELLOW: u32 = 0xFFFF_FF55;
/// What lies over a slot a drag fills (`-2130706433`).
const DRAG: u32 = 0x80FF_FFFF;

/// The container screens' sprites.
#[derive(Debug, Clone)]
pub(super) struct ContainerSprites {
    highlight_back: SpriteInfo,
    highlight_front: SpriteInfo,
    /// Head, chest, legs, feet, then the off hand's shield.
    icons: [SpriteInfo; 5],
    /// The furnace's, the blast furnace's and the smoker's fire and arrow.
    lit: [SpriteInfo; 3],
    burn: [SpriteInfo; 3],
    tooltip_background: SpriteInfo,
    tooltip_frame: SpriteInfo,
    /// A slot, as a window's picture has them: Container Preview's.
    slot: SpriteInfo,
    /// A bundle's tooltip picture's, by [`bundle::SPRITES`]' names.
    bundle: [SpriteInfo; 6],
    /// The sprites of the tooltip styles the packs have.
    tooltip_styles: tooltip::TooltipStyles,
    creative: creative::CreativeSprites,
    recipe_book: recipe_book::RecipeBookSprites,
    pub(in crate::hud) station: stations::StationSprites,
    work: work::WorkSprites,
}

impl ContainerSprites {
    pub(super) fn with(s: &impl Fn(&str) -> SpriteInfo) -> ContainerSprites {
        let kinds = ["furnace", "blast_furnace", "smoker"];
        ContainerSprites {
            highlight_back: s("container/slot_highlight_back"),
            highlight_front: s("container/slot_highlight_front"),
            icons: ["helmet", "chestplate", "leggings", "boots", "shield"]
                .map(|n| s(&format!("container/slot/{n}"))),
            lit: kinds.map(|k| s(&format!("container/{k}/lit_progress"))),
            burn: kinds.map(|k| s(&format!("container/{k}/burn_progress"))),
            tooltip_background: s("tooltip/background"),
            tooltip_frame: s("tooltip/frame"),
            slot: s("container/slot"),
            bundle: bundle::SPRITES.map(s),
            tooltip_styles: tooltip::TooltipStyles::default(),
            creative: creative::CreativeSprites::with(s),
            recipe_book: recipe_book::RecipeBookSprites::with(s),
            station: stations::StationSprites::with(s),
            work: work::WorkSprites::with(s),
        }
    }

    /// Finds the tooltip styles among all the sprites there are.
    pub(super) fn set_tooltip_styles(&mut self, sprites: &crate::draw::Sprites) {
        self.tooltip_styles = tooltip::TooltipStyles::of(sprites);
    }
}

/// What a frame's container screen is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct ContainerDraw<'a> {
    pub view: &'a ContainerView,
    /// The GUI's size in its own units, and the pointer in whole units.
    pub width: i32,
    pub height: i32,
    pub mouse: (i32, i32),
    /// The window's picture (`textures/gui/container/...`), once it has arrived: the
    /// renderer's texture index.
    pub background: Option<u32>,
    /// The recipe book's picture (`textures/gui/recipe_book.png`), likewise.
    pub recipe_book_background: Option<u32>,
    /// How far the view's tick has come (the cooldowns).
    pub partial: f32,
    /// The `minecraft:alt` font (an enchanting table's words), if there is one.
    pub alt_font: Option<&'a Font>,
    /// Ruthenium's Container Preview, while it is on.
    pub preview: Option<super::ContainerPreviewStyle>,
    /// The maps the screen can show (the cartography table's), if it is given them.
    pub map_pictures: Option<MapPictures<'a>>,
    /// The banner patterns' pictures (a loom's pattern buttons), where the renderer has
    /// them.
    pub gui_banner_pictures: Option<&'a dyn GuiBannerPictures>,
}

/// Pictures a container screen draws that the renderer holds outside the GUI's atlas.
pub trait GuiBannerPictures: std::fmt::Debug {
    /// A banner pattern's picture by the pattern's asset id (`Sheets.getBannerSprite`:
    /// `entity/banner/<path>` of the id's namespace), as a texture index, once it has
    /// arrived.
    fn gui_banner_pattern(&self, asset: &str) -> Option<u32>;
}

/// The picture a kind's window is drawn from (`textures/gui/container/<name>.png`).
pub fn background_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Inventory => "inventory",
        Kind::Chest(_) => "generic_54",
        Kind::Dispenser => "dispenser",
        Kind::ShulkerBox => "shulker_box",
        Kind::Crafting => "crafting_table",
        Kind::Furnace => "furnace",
        Kind::BlastFurnace => "blast_furnace",
        Kind::Smoker => "smoker",
        Kind::Hopper => "hopper",
        Kind::Station(s) => work::background_name(s),
        // Pieces of the chest's window.
        Kind::Placeholder(_) => "generic_54",
        Kind::Creative => "creative_inventory/tab_items",
        Kind::Beacon => "beacon",
        Kind::BrewingStand => "brewing_stand",
        Kind::Enchantment => "enchanting_table",
        Kind::Grindstone => "grindstone",
        Kind::Lectern => "book",
        Kind::Mount(m) if m.nautilus => "nautilus",
        Kind::Mount(_) => "horse",
    }
}

/// Where a window's picture is in the packs: `textures/gui/container/<name>.png`, but
/// a book's is `textures/gui/book.png`.
pub fn background_path(name: &str) -> String {
    match name {
        "book" => "textures/gui/book.png".into(),
        RECIPE_BOOK => "textures/gui/recipe_book.png".into(),
        MENU_BACKGROUND => "textures/gui/inworld_menu_background.png".into(),
        n if n.starts_with("advancements/") => format!("textures/gui/{n}.png"),
        n => format!("textures/gui/container/{n}.png"),
    }
}

/// The picture a view's window is drawn from: the creative inventory's selected tab's,
/// else its kind's.
pub fn view_background(view: &ContainerView) -> &str {
    view.creative
        .as_ref()
        .and_then(|c| {
            c.background
                .strip_prefix("textures/gui/container/")?
                .strip_suffix(".png")
        })
        .unwrap_or_else(|| background_name(view.kind))
}

/// Where a placeholder window's plain band ends: at its inventory part (96 units
/// tall), or at its bottom edge (7).
fn placeholder_body_end(inventory: bool, image_height: i32) -> i32 {
    image_height - if inventory { 96 } else { 7 }
}

/// The in-world menu background (`Screen.INWORLD_MENU_BACKGROUND`), which the dialogs'
/// screens are drawn over: kept among the screens' pictures under this name.
pub const MENU_BACKGROUND: &str = "inworld_menu_background";

/// The recipe book's picture (`RecipeBookComponent.RECIPE_BOOK_LOCATION`), kept among
/// the screens' pictures under this name.
pub const RECIPE_BOOK: &str = "recipe_book";

/// Every picture a container screen (or a dialog's) may need.
pub const BACKGROUNDS: &[&str] = &[
    MENU_BACKGROUND,
    "inventory",
    "generic_54",
    "dispenser",
    "shulker_box",
    "crafting_table",
    "furnace",
    "blast_furnace",
    "smoker",
    "hopper",
    "creative_inventory/tab_items",
    "creative_inventory/tab_item_search",
    "creative_inventory/tab_inventory",
    "beacon",
    "brewing_stand",
    "enchanting_table",
    "grindstone",
    "book",
    "horse",
    "nautilus",
    RECIPE_BOOK,
    work::BACKGROUNDS[0],
    work::BACKGROUNDS[1],
    work::BACKGROUNDS[2],
    work::BACKGROUNDS[3],
    work::BACKGROUNDS[4],
    work::BACKGROUNDS[5],
    work::BACKGROUNDS[6],
    // F3 + F4's game mode switcher's.
    super::GAME_MODE_SWITCHER_BACKGROUND,
    // The advancements screen's window and its tabs' backgrounds.
    super::advancements::ADVANCEMENT_PICTURES[0],
    super::advancements::ADVANCEMENT_PICTURES[1],
    super::advancements::ADVANCEMENT_PICTURES[2],
    super::advancements::ADVANCEMENT_PICTURES[3],
    super::advancements::ADVANCEMENT_PICTURES[4],
    super::advancements::ADVANCEMENT_PICTURES[5],
];

/// The tooltip to draw over slot `h`, which the pointer is over in this frame. The game
/// thread makes `tooltip` for the slot it last saw the pointer over (`seen`), and sees a
/// move only after the frame that first draws it: until then the tooltip there was stays,
/// rather than being gone for that frame and back in the next.
fn tooltip_at(
    tooltip: Option<&ItemTooltip>,
    seen: Option<usize>,
    h: usize,
) -> Option<&ItemTooltip> {
    tooltip.filter(|t| t.slot == h || seen != Some(h))
}

fn translated(key: &str) -> Arc<Tag> {
    let mut c = Compound::new();
    c.put("translate", Tag::String(key.into()));
    Arc::new(Tag::Compound(c))
}

static CRAFTING: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("container.crafting"));
static INVENTORY: LazyLock<Arc<Tag>> = LazyLock::new(|| translated("container.inventory"));
/// The lines a placeholder screen shows (Ruthenium's own, not a translation key), each
/// narrower than the window.
static NOT_YET: LazyLock<[Arc<Tag>; 2]> = LazyLock::new(|| {
    ["Ruthenium can't show", "this screen yet"].map(|s| Arc::new(Tag::String(s.into())))
});

/// A whole 256 by 256 picture (`blit` with a texture size).
pub(in crate::hud) const PICTURE: SpriteInfo = SpriteInfo {
    uv: [0.0, 0.0, 1.0, 1.0],
    width: 256,
    height: 256,
    scaling: GuiScaling::Stretch,
};

impl HudLayout {
    /// `fillGradient` from top to bottom, one quad for each step of the colour.
    pub(in crate::hud) fn gradient(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        top: u32,
        bottom: u32,
    ) {
        let h = y1 - y0;
        if h <= 0 {
            return;
        }
        let channel = |c: u32, s: u32| (c >> s & 0xFF) as f32;
        let at = |y: i32| {
            let f = (y as f32 + 0.5) / h as f32;
            [24, 16, 8, 0].iter().fold(0u32, |acc, &s| {
                let v = channel(top, s) + (channel(bottom, s) - channel(top, s)) * f;
                acc | (v.round() as u32) << s
            })
        };
        let mut start = 0;
        let mut colour = at(0);
        for y in 1..=h {
            let c = if y < h { at(y) } else { !colour };
            if c != colour {
                self.under.fill(x0, y0 + start, x1, y0 + y, colour);
                start = y;
                colour = c;
            }
        }
    }

    /// `itemDecorations`: how worn it is, how long until it can be used again, and how
    /// many there are (or `count`, in its colour).
    pub(in crate::hud) fn decorations(
        &mut self,
        font: &Font,
        stack: &Stack,
        x: i32,
        y: i32,
        count: Option<(i32, u32)>,
        cooldown: f32,
    ) {
        if stack.is_empty() {
            return;
        }
        let c = &stack.c;
        let damage = c.damage.unwrap_or(0);
        if c.damageable() && damage > 0 {
            let max = c.max_damage.unwrap_or(0);
            let width = mth::floor_f32(13.0 - damage as f32 * 13.0 / max as f32 + 0.5).clamp(0, 13);
            let left = ((max as f32 - damage as f32) / max as f32).max(0.0);
            let colour = BLACK | hsv_to_rgb(left / 3.0, 1.0, 1.0);
            self.over.fill(x + 2, y + 13, x + 15, y + 15, BLACK);
            self.over.fill(x + 2, y + 13, x + 2 + width, y + 14, colour);
        }
        if cooldown > 0.0 {
            let top = y + mth::floor_f32(16.0 * (1.0 - cooldown));
            let bottom = top + (16.0 * cooldown).ceil() as i32;
            self.over.fill(x, top, x + 16, bottom, COOLDOWN_COLOUR);
        }
        if stack.count != 1 || count.is_some() {
            let (n, colour) = count.unwrap_or((stack.count, WHITE));
            let mut digits = [0u8; 12];
            let text = decimal(n, &mut digits);
            let width = text_width(font, text);
            self.text(
                format_args!("{text}"),
                x + 19 - 2 - width,
                y + 6 + 3,
                colour,
                true,
            );
        }
    }

    fn item(&mut self, stacks: &mut Vec<Stack>, stack: Stack, x: i32, y: i32, z: f32) {
        self.item_of(HudItemOwner::Player, stacks, stack, x, y, z);
    }

    fn item_of(
        &mut self,
        owner: HudItemOwner,
        stacks: &mut Vec<Stack>,
        stack: Stack,
        x: i32,
        y: i32,
        z: f32,
    ) {
        self.items.push(HudItem {
            slot: stacks.len(),
            x,
            y,
            squeeze: None,
            z,
            owner,
        });
        stacks.push(stack);
    }

    /// Lays out a container screen over the HUD. `stacks` gets what its items show
    /// (`HudItem::slot` numbers them, in both layouts). `front` gets what is drawn
    /// over all of this one, its items and texts alike: the stack on the cursor, and
    /// the tooltips.
    #[allow(clippy::too_many_arguments)]
    pub fn container(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
        stacks: &mut Vec<Stack>,
        front: &mut HudLayout,
    ) {
        self.clear();
        front.clear();
        stacks.clear();
        memory.begin();
        let s = &sprites.container;
        let v = d.view;
        let (iw, ih) = (v.image_width, v.image_height);
        // A recipe book beside the window moves it (`updateScreenPosition`, as the screen
        // has it); one over it leaves only its picture (`AbstractRecipeBookScreen`).
        let book = v.recipe_book.as_deref().map(|r| &r.book);
        let left = match &v.recipe_book {
            Some(_) => v.screen.left,
            None => (d.width - iw) / 2,
        };
        let top = (d.height - ih) / 2;
        let covered = book.is_some_and(|b| b.visible && b.narrow);
        // `extractTransparentBackground`.
        self.gradient(0, 0, d.width, d.height, 0xC010_1010, 0xD010_1010);
        // A lectern's book isn't a container window.
        if v.kind == Kind::Lectern {
            self.lectern(sprites, font, lang, memory, d);
            return;
        }
        if let Some(cv) = &v.creative {
            self.creative_behind(sprites, cv, stacks, left, top);
        }
        if let Some(t) = d.background {
            match v.kind {
                Kind::Chest(rows) => {
                    let rows = i32::from(rows) * 18 + 17;
                    self.under.blit_part(
                        &PICTURE,
                        t,
                        [256, 256],
                        [0, 0],
                        left,
                        top,
                        iw,
                        rows,
                        WHITE,
                    );
                    self.under.blit_part(
                        &PICTURE,
                        t,
                        [256, 256],
                        [0, 126],
                        left,
                        top + rows,
                        iw,
                        96,
                        WHITE,
                    );
                }
                Kind::Placeholder(p) => {
                    // The chest window's top edge and title band, its plain band (rows 4
                    // to 16) as often as it takes, then its inventory part or its bottom
                    // edge.
                    let mut piece = |uv: [i32; 2], y: i32, h: i32| {
                        self.under.blit_part(
                            &PICTURE,
                            t,
                            [256, 256],
                            uv,
                            left,
                            top + y,
                            iw,
                            h,
                            WHITE,
                        );
                    };
                    piece([0, 0], 0, 17);
                    let end = placeholder_body_end(p.inventory, ih);
                    let mut y = 17;
                    while y < end {
                        let h = (end - y).min(13);
                        piece([0, 4], y, h);
                        y += h;
                    }
                    if p.inventory {
                        piece([0, 126], end, 96);
                    } else {
                        piece([0, 215], end, 7);
                    }
                }
                _ => {
                    let size = match v.kind {
                        Kind::Station(s) => work::background_size(s),
                        _ => [256, 256],
                    };
                    self.under
                        .blit_part(&PICTURE, t, size, [0, 0], left, top, iw, ih, WHITE)
                }
            }
        }
        if let Kind::Placeholder(p) = v.kind {
            let middle = (17 + placeholder_body_end(p.inventory, ih)) / 2;
            for (i, text) in NOT_YET.iter().enumerate() {
                let line = memory.lines(text, Wrap::Single, font, lang)[0].clone();
                let x = left + (iw - line.width) / 2;
                let y = top + middle - 10 + 11 * i as i32;
                self.styled(&line, [0, 0], 1, x, y, LABEL, false);
            }
        }
        // `AbstractFurnaceScreen.extractBackground`: the fire while it burns, the arrow
        // as far as the cooking has come.
        let furnace = match v.kind {
            Kind::Furnace => Some(0),
            Kind::BlastFurnace => Some(1),
            Kind::Smoker => Some(2),
            _ => None,
        };
        if let Some(k) = furnace
            && let [lit, duration, progress, total, ..] = v.data[..]
        {
            let t = sprites.texture;
            if lit > 0 {
                let duration = if duration == 0 { 200 } else { duration };
                let p = (lit as f32 / duration as f32).clamp(0.0, 1.0);
                let h = (p * 13.0).ceil() as i32 + 1;
                self.under.blit_part(
                    &s.lit[k],
                    t,
                    [14, 14],
                    [0, 14 - h],
                    left + 56,
                    top + 36 + 14 - h,
                    14,
                    h,
                    WHITE,
                );
            }
            let p = if total != 0 && progress != 0 {
                (progress as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let w = (p * 24.0).ceil() as i32;
            self.under.blit_part(
                &s.burn[k],
                t,
                [24, 16],
                [0, 0],
                left + 79,
                top + 34,
                w,
                16,
                WHITE,
            );
        }
        if covered {
            // `AbstractRecipeBookScreen.extractRenderState`: a book over the window leaves
            // only its picture under it, no button, slots or labels.
            if let Some(b) = book {
                self.recipe_book(sprites, font, lang, memory, d, b, stacks, front);
            }
            front.container_front(sprites, font, lang, memory, d, stacks, (left, top), None);
            return;
        }
        if let Some(b) = book {
            self.recipe_book_button(sprites, d, b);
        }
        if let Some(cv) = &v.creative {
            self.creative_front(sprites, font, lang, memory, cv, stacks, left, top);
        }
        self.station_background(sprites, font, memory, lang, d, stacks, (left, top));
        self.work_background(sprites, font, lang, memory, d, stacks, left, top);
        // `extractLabels`: the title, and the inventory's name over its rows (not in
        // the inventory screen itself; the creative screen's are above).
        let own_labels = self.station_labels(font, memory, lang, v.kind, (left, top));
        let title = v.title.clone().unwrap_or_else(|| CRAFTING.clone());
        let title = memory.lines(&title, Wrap::Single, font, lang)[0].clone();
        let title_at = match v.kind {
            Kind::Inventory => Some((97, 6)),
            Kind::Crafting => Some((29, 6)),
            Kind::Dispenser
            | Kind::Furnace
            | Kind::BlastFurnace
            | Kind::Smoker
            | Kind::BrewingStand => Some(((iw - title.width) / 2, 6)),
            Kind::Station(s) => work::title_pos(s, iw, title.width),
            _ => Some((8, 6)),
        };
        if v.creative.is_none()
            && !own_labels
            && let Some((x, y)) = title_at
        {
            self.label(&title, left + x, top + y, LABEL);
        }
        let shows_inventory = match v.kind {
            Kind::Inventory | Kind::Creative => false,
            _ if own_labels => false,
            Kind::Placeholder(p) => p.inventory,
            // (The merchant writes its own, further right.)
            Kind::Station(s) => s != ruthenium_sim::menu::work::Station::Merchant,
            _ => true,
        };
        if shows_inventory {
            let inventory = memory.lines(&INVENTORY, Wrap::Single, font, lang)[0].clone();
            self.label(&inventory, left + 8, top + ih - 94, LABEL);
        }
        self.work_labels(font, lang, memory, d, left, top);
        // `getHoveredSlot`: the first slot within a unit of the pointer.
        let (mx, my) = (d.mouse.0 - left, d.mouse.1 - top);
        let hovered = v
            .slots
            .iter()
            .position(|&(x, y, _)| mx >= x - 1 && mx < x + 17 && my >= y - 1 && my < y + 17);
        // (`isHighlightable`: not a crafter's result.)
        let highlight = hovered.filter(|&h| {
            v.slots[h].2 != Rule::Station(ruthenium_sim::menu::work::SlotRule::CrafterResult)
        });
        if let Some(h) = highlight {
            let (x, y, _) = v.slots[h];
            self.under.blit(
                &s.highlight_back,
                sprites.texture,
                left + x - 4,
                top + y - 4,
                24,
                24,
                WHITE,
            );
        }
        let carried = &v.carried;
        let drag = v
            .screen
            .quick_craft
            .as_ref()
            .filter(|_| !carried.is_empty());
        for (i, &(x, y, rule)) in v.slots.iter().enumerate() {
            // A placeholder's own slots aren't drawn, nor the creative inventory tab's
            // crafting slots (at -2000).
            if x == menu::HIDDEN || x <= -2000 {
                continue;
            }
            let (x, y) = (left + x, top + y);
            if self.work_slot(sprites, v, i, x, y) {
                continue;
            }
            let mut stack = v.stacks[i].clone();
            let mut count = None;
            let mut dragged = false;
            if let Some((slots, kind, _)) = drag
                && slots.contains(&i)
                && menu::can_item_quick_replace(Some(&stack), carried, true)
            {
                dragged = true;
                let max = carried
                    .max_stack_size()
                    .min(menu::rule_max_stack_size(rule, carried));
                let carry = if stack.is_empty() { 0 } else { stack.count };
                let mut n = menu::quick_craft_place_count(slots.len(), *kind, carried) + carry;
                if n > max {
                    n = max;
                    count = Some((max, YELLOW));
                }
                stack = carried.copy_with_count(n);
            }
            if stack.is_empty() {
                let icon = match rule {
                    Rule::Armor(EquipmentSlot::Head) => Some(&s.icons[0]),
                    Rule::Armor(EquipmentSlot::Chest) => Some(&s.icons[1]),
                    Rule::Armor(EquipmentSlot::Legs) => Some(&s.icons[2]),
                    Rule::Armor(EquipmentSlot::Feet) => Some(&s.icons[3]),
                    Rule::Offhand => Some(&s.icons[4]),
                    r => s.station.icon(r, v.kind),
                };
                if let Some(icon) = icon {
                    self.under.blit(icon, sprites.texture, x, y, 16, 16, WHITE);
                    continue;
                }
            }
            if dragged {
                self.under.fill(x, y, x + 16, y + 16, DRAG);
            }
            if stack.is_empty() {
                continue;
            }
            let cooldown = v.cooldowns.get(i).map_or(0.0, |c| c.percent(d.partial));
            self.decorations(font, &stack, x, y, count, cooldown);
            self.item(stacks, stack, x, y, 0.0);
        }
        if let Some(h) = highlight {
            let (x, y, _) = v.slots[h];
            self.over.blit(
                &s.highlight_front,
                sprites.texture,
                left + x - 4,
                top + y - 4,
                24,
                24,
                WHITE,
            );
        }
        // `AbstractRecipeBookScreen.extractSlots`: the ghost recipe after the slots, then
        // the book a stratum up.
        if let Some(b) = book {
            self.recipe_book_ghost(font, d, b, stacks, (left, top));
            self.recipe_book(sprites, font, lang, memory, d, b, stacks, front);
        }
        // `extractCarriedItem`'s `nextStratum`: the stack on the cursor, and all that
        // is drawn after it, lie over everything above, the slots' counts too.
        front.container_front(sprites, font, lang, memory, d, stacks, (left, top), hovered);
    }

    /// The part of a container screen drawn over its slots, their items and their
    /// texts: the stack on the cursor with its count, then the tooltips.
    #[allow(clippy::too_many_arguments)]
    fn container_front(
        &mut self,
        sprites: &HudSprites,
        font: &Font,
        lang: &dyn Lang,
        memory: &mut HudMemory,
        d: &ContainerDraw<'_>,
        stacks: &mut Vec<Stack>,
        (left, top): (i32, i32),
        hovered: Option<usize>,
    ) {
        let v = d.view;
        let carried = &v.carried;
        let drag = v
            .screen
            .quick_craft
            .as_ref()
            .filter(|_| !carried.is_empty());
        // `extractCarriedItem`: what a drag leaves on the cursor.
        if !carried.is_empty() {
            let shown = match drag {
                Some((slots, _, left)) if slots.len() > 1 => carried.copy_with_count(*left),
                _ => carried.clone(),
            };
            if !shown.is_empty() {
                let (x, y) = (d.mouse.0 - 8, d.mouse.1 - 8);
                self.decorations(font, &shown, x, y, None, 0.0);
                self.item_of(HudItemOwner::Cursor, stacks, shown, x, y, 0.0);
            }
        }
        self.work_front(sprites, d);
        // The recipe book's widgets set theirs while drawn, ahead of the screen's.
        let book = v.recipe_book.as_deref();
        if let Some(rb) = book
            && self.recipe_book_widget_tooltip(sprites, font, lang, memory, d, &rb.book)
        {
            return;
        }
        // A button's tooltip comes first (`extractTooltip`'s is set if none is), an
        // offer's after.
        if self.station_tooltip(sprites, font, memory, lang, d, (left, top)) {
            return;
        }
        // `extractTooltip`: the hovered stack's name, when nothing is carried (or a
        // workstation's own tooltip over it).
        if self.work_tooltip(sprites, font, lang, memory, d, left, top, hovered) {
            return;
        }
        // (A bundle's tooltip shows with a stack carried too: `showTooltipWithItemInHand`.)
        let mut shown = false;
        if let Some(h) = hovered
            && !v.stacks[h].is_empty()
            && let Some(tooltip) = tooltip_at(v.tooltip.as_deref(), v.screen.hovered, h)
            && (carried.is_empty() || tooltip.bundle.is_some())
        {
            self.tooltip_item(sprites, font, lang, memory, d, stacks, tooltip);
            shown = true;
        }
        // `RecipeBookComponent.extractTooltip`: a recipe button's, or a ghost slot's
        // (when the screen showed none).
        if !shown && let Some(tooltip) = book.and_then(|rb| rb.tooltip.as_deref()) {
            self.tooltip_item(sprites, font, lang, memory, d, stacks, tooltip);
        }
        if let Some(cv) = &v.creative {
            self.creative_tooltips(sprites, font, lang, memory, d, cv, left, top);
        }
    }

    /// `GuiGraphicsExtractor.tooltip` of one line at the pointer
    /// (`DefaultTooltipPositioner`, `TooltipRenderUtil`).
    fn tooltip(
        &mut self,
        sprites: &HudSprites,
        d: &ContainerDraw<'_>,
        line: &Arc<super::TextLine>,
    ) {
        let s = &sprites.container;
        let (w, h) = (line.width, 8);
        let (mut x, mut y) = (d.mouse.0 + 12, d.mouse.1 - 12);
        if x + w > d.width {
            x = (x - 24 - w).max(4);
        }
        if y + h + 3 > d.height {
            y = d.height - (h + 3);
        }
        let (x0, y0, pw, ph) = (x - 12, y - 12, w + 24, h + 24);
        self.over.blit(
            &s.tooltip_background,
            sprites.texture,
            x0,
            y0,
            pw,
            ph,
            WHITE,
        );
        self.over
            .blit(&s.tooltip_frame, sprites.texture, x0, y0, pw, ph, WHITE);
        self.styled(line, [0, 0], 1, x, y, WHITE, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tooltip_stays_until_the_game_has_seen_the_pointer_move() {
        let of = |slot| ItemTooltip {
            slot,
            ..Default::default()
        };
        let at = |t: &Option<ItemTooltip>, seen, h| tooltip_at(t.as_ref(), seen, h).map(|t| t.slot);
        let old = Some(of(3));
        assert_eq!(at(&old, Some(3), 3), Some(3));
        // The pointer is over the next slot, and the game does not know yet.
        assert_eq!(at(&old, Some(3), 4), Some(3));
        // It does: that slot's own, or none if it gives none.
        assert_eq!(at(&Some(of(4)), Some(4), 4), Some(4));
        assert_eq!(at(&None, Some(4), 4), None);
        assert_eq!(at(&old, Some(4), 4), None);
        // From a slot without one there is nothing to keep.
        assert_eq!(at(&None, None, 4), None);
    }
}
